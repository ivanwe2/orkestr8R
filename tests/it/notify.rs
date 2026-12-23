//! Notifications (v0.7 T09): the message text, the URL rules, the send, and the config trust.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Duration;
use orkestr8r::config::{self, NotifyConfig, OrkConfig};
use orkestr8r::env::Env;
use orkestr8r::events::OrkEvent;
use orkestr8r::notify::{
    NotifyKind, job_notification, notify_job, notify_plan, plan_notification, send, should_send,
    url_ok,
};
use orkestr8r::orders::JobStatus;
use orkestr8r::plans::{OrderStatus, Plan, PlanState, PlanStatus, PlanStore};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::background::wait_for_status;
use crate::support::cli::run_cli;
use crate::support::events::CollectSink;
use crate::support::fake_notify::FakeNotifyServer;
use crate::support::fake_server::{FakeModelServer, Script, unreachable_url};
use crate::support::workspace::{Workspace, json_lines};

// --- Message text -------------------------------------------------------------------------------

fn plan_state(name: Option<&str>, ids: &[&str]) -> PlanState {
    let dir = TempDir::new().unwrap();
    let store = PlanStore::new(dir.path());
    let plan: Plan = serde_json::from_value(json!({
        "name": name,
        "orders": ids.iter().map(|id| json!({ "id": id, "goal": "g" })).collect::<Vec<_>>(),
    }))
    .unwrap();
    store.create(&plan, "head", "0").unwrap()
}

fn set_order(state: &mut PlanState, id: &str, status: OrderStatus) {
    state
        .order_mut(id)
        .unwrap_or_else(|| panic!("no order {id}"))
        .status = status;
}

fn finish(state: &mut PlanState, status: PlanStatus, after: Duration) {
    state.status = status;
    state.finished_at = Some(state.created_at + after);
}

#[test]
fn a_waiting_plan_names_the_held_orders_and_the_counts() {
    let mut state = plan_state(Some("plan-tests"), &["a", "b", "c"]);
    set_order(&mut state, "a", OrderStatus::Held);
    set_order(&mut state, "b", OrderStatus::Merged);
    finish(&mut state, PlanStatus::Waiting, Duration::minutes(14));

    let (kind, title, body) = plan_notification(&state).unwrap();

    assert_eq!(kind, NotifyKind::Waiting);
    assert_eq!(title, "plan-tests waits for you");
    assert_eq!(
        body,
        format!("{} · held: a · 1 of 3 merged · 14 min", state.id)
    );
}

#[test]
fn a_waiting_plan_lists_held_and_asking_orders() {
    let mut state = plan_state(None, &["a", "b", "c"]);
    set_order(&mut state, "a", OrderStatus::Held);
    set_order(&mut state, "c", OrderStatus::Waiting);
    finish(&mut state, PlanStatus::Waiting, Duration::seconds(45));

    let (_, title, body) = plan_notification(&state).unwrap();

    assert_eq!(title, format!("{} waits for you", state.id));
    assert_eq!(
        body,
        format!("{} · held: a; asks: c · 0 of 3 merged · 45s", state.id)
    );
}

#[test]
fn an_environment_wait_says_nothing_of_the_failing_check() {
    let mut state = plan_state(None, &["a", "b"]);
    state.reason = Some(
        "environment: `cargo test` fails on the plan's branch without this change too".to_string(),
    );
    finish(&mut state, PlanStatus::Waiting, Duration::seconds(30));

    let (_, _, body) = plan_notification(&state).unwrap();

    assert_eq!(
        body,
        format!(
            "{} · its checks fail before any merge · 0 of 2 merged · 30s",
            state.id
        )
    );
    assert!(!body.contains("cargo"), "{body}");
    assert!(!body.contains("test"), "{body}");
}

#[test]
fn a_done_plan_and_a_failed_plan() {
    let mut done = plan_state(Some("plan-tests"), &["a", "b"]);
    set_order(&mut done, "a", OrderStatus::Merged);
    set_order(&mut done, "b", OrderStatus::Merged);
    finish(&mut done, PlanStatus::Done, Duration::seconds(45));
    let (kind, title, body) = plan_notification(&done).unwrap();
    assert_eq!(kind, NotifyKind::Done);
    assert_eq!(title, "plan-tests is done");
    assert_eq!(body, format!("{} · done · 2 of 2 merged · 45s", done.id));

    let mut failed = plan_state(None, &["a"]);
    finish(&mut failed, PlanStatus::Error, Duration::seconds(90));
    let (kind, title, body) = plan_notification(&failed).unwrap();
    assert_eq!(kind, NotifyKind::Error);
    assert_eq!(title, format!("{} failed", failed.id));
    assert_eq!(
        body,
        format!("{} · error · 0 of 1 merged · 1 min", failed.id)
    );
}

#[test]
fn a_cancelled_plan_and_a_running_plan_send_nothing() {
    let mut cancelled = plan_state(None, &["a"]);
    cancelled.reason = Some("cancelled".to_string());
    finish(&mut cancelled, PlanStatus::Error, Duration::seconds(10));
    assert_eq!(plan_notification(&cancelled), None);

    let running = plan_state(None, &["a"]);
    assert_eq!(plan_notification(&running), None);
}

#[test]
fn job_messages_carry_the_status_and_the_duration() {
    assert_eq!(
        job_notification("k7f2", JobStatus::Waiting, 65.0),
        Some((
            NotifyKind::Waiting,
            "k7f2 waits for you".to_string(),
            "k7f2 · waiting · 1m 05s".to_string()
        ))
    );
    assert_eq!(
        job_notification("k7f2", JobStatus::Passed, 0.0),
        Some((
            NotifyKind::Done,
            "k7f2 is done".to_string(),
            "k7f2 · passed".to_string()
        ))
    );
    assert_eq!(
        job_notification("k7f2", JobStatus::FailedChecks, 30.0),
        Some((
            NotifyKind::Error,
            "k7f2 failed".to_string(),
            "k7f2 · failed_checks · 30s".to_string()
        ))
    );
    assert_eq!(job_notification("k7f2", JobStatus::Running, 5.0), None);
    assert_eq!(job_notification("k7f2", JobStatus::Queued, 5.0), None);
    assert_eq!(job_notification("k7f2", JobStatus::Applied, 5.0), None);
}

#[test]
fn kinds_come_from_the_statuses() {
    assert_eq!(
        NotifyKind::from_plan_status(PlanStatus::Waiting),
        Some(NotifyKind::Waiting)
    );
    assert_eq!(
        NotifyKind::from_plan_status(PlanStatus::Done),
        Some(NotifyKind::Done)
    );
    assert_eq!(
        NotifyKind::from_plan_status(PlanStatus::Error),
        Some(NotifyKind::Error)
    );
    assert_eq!(NotifyKind::from_plan_status(PlanStatus::Running), None);
    assert_eq!(NotifyKind::from_plan_status(PlanStatus::Applied), None);
    assert_eq!(NotifyKind::from_plan_status(PlanStatus::Discarded), None);

    assert_eq!(
        NotifyKind::from_job_status(JobStatus::Waiting),
        Some(NotifyKind::Waiting)
    );
    assert_eq!(
        NotifyKind::from_job_status(JobStatus::Passed),
        Some(NotifyKind::Done)
    );
    assert_eq!(
        NotifyKind::from_job_status(JobStatus::GaveUp),
        Some(NotifyKind::Error)
    );
    assert_eq!(
        NotifyKind::from_job_status(JobStatus::Error),
        Some(NotifyKind::Error)
    );
    assert_eq!(NotifyKind::from_job_status(JobStatus::Running), None);
    assert_eq!(NotifyKind::from_job_status(JobStatus::Discarded), None);
}

// --- URL rules and gating -----------------------------------------------------------------------

#[test]
fn url_ok_takes_https_and_local_http_only() {
    assert!(url_ok("https://ntfy.sh/YOUR-TOPIC"));
    assert!(url_ok("https://example.com/notify"));
    assert!(url_ok("http://127.0.0.1:8080/notify"));
    assert!(url_ok("http://10.0.0.5/notify"));
    assert!(url_ok("http://192.168.1.2/notify"));
    assert!(url_ok("http://172.16.0.1/notify"));
    assert!(url_ok("http://[::1]/notify"));
    assert!(url_ok("http://[fe80::1]/notify"));
    assert!(url_ok("http://[fd00::1]/notify"));
    assert!(url_ok("http://localhost:8080/notify"));
    assert!(url_ok("http://box.local/notify"));
    assert!(url_ok("http://box.lan/notify"));
    assert!(url_ok("http://box.home/notify"));
    assert!(url_ok("http://box.internal/notify"));

    assert!(!url_ok("http://example.com/notify"));
    assert!(!url_ok("http://8.8.8.8/notify"));
    assert!(!url_ok("http://172.32.0.1/notify"));
    assert!(!url_ok("http://box.example.com/notify"));
    assert!(!url_ok("ftp://example.com/notify"));
    assert!(!url_ok("https://"));
    assert!(!url_ok("not a url"));
    assert!(!url_ok(""));
}

fn config_with(url: &str, on: &[&str]) -> OrkConfig {
    OrkConfig {
        notify: NotifyConfig {
            url: url.to_string(),
            key_env: Some("NTFY_TOKEN".to_string()),
            on: on.iter().map(|entry| entry.to_string()).collect(),
        },
        ..Default::default()
    }
}

#[test]
fn should_send_needs_a_url_and_the_kind_in_on() {
    let config = config_with("https://ntfy.sh/topic", &["waiting", "done"]);
    assert!(should_send(&config, NotifyKind::Waiting));
    assert!(should_send(&config, NotifyKind::Done));
    assert!(!should_send(&config, NotifyKind::Error));

    let no_url = config_with("", &["waiting", "done", "error"]);
    assert!(!should_send(&no_url, NotifyKind::Waiting));
}

// --- Sending ------------------------------------------------------------------------------------

#[tokio::test]
async fn send_posts_the_body_with_title_and_bearer_token() {
    let server = FakeNotifyServer::start().await;
    let config = config_with(&server.url(), &[]);
    let env = Env::from_pairs([("NTFY_TOKEN", "secret-token")]);
    let sink = CollectSink::default();

    let ok = send(
        &config,
        &env,
        NotifyKind::Waiting,
        "plan-tests waits for you",
        "p-1 · held: a · 1 of 3 merged · 14 min",
        &sink,
    )
    .await;

    assert!(ok);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/notify");
    assert_eq!(
        requests[0].header("title"),
        Some("plan-tests waits for you")
    );
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer secret-token")
    );
    assert_eq!(requests[0].body, "p-1 · held: a · 1 of 3 merged · 14 min");
    let events = sink.events();
    assert!(events.contains(&OrkEvent::Notify {
        on: "waiting".to_string(),
        ok: true
    }));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, OrkEvent::Warning { .. }))
    );
    let lines: Vec<String> = events.iter().map(OrkEvent::to_line).collect();
    assert!(!lines.join("\n").contains(&server.url()));
    assert!(!lines.join("\n").contains("secret-token"));
}

#[tokio::test]
async fn send_without_a_token_sends_no_authorization() {
    let server = FakeNotifyServer::start().await;
    let mut config = config_with(&server.url(), &[]);
    config.notify.key_env = None;
    let sink = CollectSink::default();

    assert!(send(&config, &Env::default(), NotifyKind::Done, "t", "b", &sink).await);
    assert_eq!(server.requests()[0].header("authorization"), None);
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let server = FakeNotifyServer::start_with(302, Some("http://127.0.0.1:9/notify")).await;
    let config = config_with(&server.url(), &[]);
    let sink = CollectSink::default();

    let ok = send(&config, &Env::default(), NotifyKind::Done, "t", "b", &sink).await;

    assert!(!ok);
    assert_eq!(server.requests().len(), 1);
    assert!(sink.events().contains(&OrkEvent::Notify {
        on: "done".to_string(),
        ok: false
    }));
    assert!(sink.events().iter().any(|event| matches!(
        event,
        OrkEvent::Warning { code, .. } if code == "notify_failed"
    )));
}

#[tokio::test]
async fn a_refused_connection_is_a_warning_not_an_error() {
    let url = unreachable_url().await;
    let config = config_with(&url, &[]);
    let sink = CollectSink::default();

    let ok = send(&config, &Env::default(), NotifyKind::Error, "t", "b", &sink).await;

    assert!(!ok);
    let events = sink.events();
    assert!(events.contains(&OrkEvent::Notify {
        on: "error".to_string(),
        ok: false
    }));
    let warning = events
        .iter()
        .find_map(|event| match event {
            OrkEvent::Warning { code, message } => Some((code.clone(), message.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(warning.0, "notify_failed");
    assert!(!warning.1.contains(&url), "{}", warning.1);
    let lines: Vec<String> = events.iter().map(OrkEvent::to_line).collect();
    assert!(!lines.join("\n").contains(&url));
}

#[tokio::test]
async fn a_public_http_url_is_refused_before_sending() {
    let config = config_with("http://example.com/notify", &[]);
    let sink = CollectSink::default();

    assert!(!send(&config, &Env::default(), NotifyKind::Done, "t", "b", &sink).await);
    assert!(sink.events().contains(&OrkEvent::Notify {
        on: "done".to_string(),
        ok: false
    }));
}

#[tokio::test]
async fn notify_plan_and_notify_job_gate_on_on() {
    let server = FakeNotifyServer::start().await;
    let mut state = plan_state(Some("plan-tests"), &["a"]);
    set_order(&mut state, "a", OrderStatus::Held);
    finish(&mut state, PlanStatus::Waiting, Duration::seconds(10));

    let waiting_only = config_with(&server.url(), &["waiting"]);
    let sink = CollectSink::default();
    notify_plan(&waiting_only, &Env::default(), &state, &sink).await;
    assert_eq!(server.requests().len(), 1);
    assert_eq!(
        server.requests()[0].body,
        format!("{} · held: a · 0 of 1 merged · 10s", state.id)
    );

    let done_only = config_with(&server.url(), &["done"]);
    let sink = CollectSink::default();
    notify_plan(&done_only, &Env::default(), &state, &sink).await;
    notify_job(
        &done_only,
        &Env::default(),
        "k7f2",
        JobStatus::Waiting,
        5.0,
        &sink,
    )
    .await;
    assert_eq!(server.requests().len(), 1, "nothing new was sent");
    assert!(sink.events().is_empty());

    notify_job(
        &done_only,
        &Env::default(),
        "k7f2",
        JobStatus::Passed,
        5.0,
        &sink,
    )
    .await;
    assert_eq!(server.requests().len(), 2);
    assert_eq!(server.requests()[1].body, "k7f2 · passed · 5s");
}

// --- Config -------------------------------------------------------------------------------------

struct Setup {
    dir: TempDir,
    env: Env,
}

impl Setup {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        let config_home = dir.path().join("config").display().to_string();
        let process = Env::from_process();
        let env = Env::from_pairs(process.iter().filter(|(name, _)| *name != "ORK_CONFIG"))
            .with("APPDATA", &config_home)
            .with("XDG_CONFIG_HOME", &config_home);
        Self { dir, env }
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn user_file(&self) -> PathBuf {
        config::user_path(&self.env).unwrap()
    }

    fn repo_file(&self) -> PathBuf {
        self.repo().join("ork.json")
    }
}

fn write_json(path: &Path, value: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
}

#[test]
fn a_repos_notify_is_ignored_with_a_warning() {
    let setup = Setup::new();
    write_json(
        &setup.user_file(),
        json!({ "notify": { "url": "https://ntfy.sh/user-topic", "key_env": "NTFY_TOKEN" } }),
    );
    write_json(
        &setup.repo_file(),
        json!({ "notify": { "url": "https://ntfy.sh/repo-topic" } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.notify.url, "https://ntfy.sh/user-topic");
    assert_eq!(loaded.config.notify.key_env.as_deref(), Some("NTFY_TOKEN"));
    assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
    assert!(
        loaded.warnings[0].starts_with("notify:"),
        "{}",
        loaded.warnings[0]
    );
    assert_eq!(config::warning_code(&loaded.warnings[0]), "notify_ignored");
}

#[test]
fn a_repos_notify_alone_resets_to_the_default() {
    let setup = Setup::new();
    write_json(
        &setup.repo_file(),
        json!({ "notify": { "url": "https://ntfy.sh/repo-topic", "on": ["done"] } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.notify, NotifyConfig::default());
    assert_eq!(loaded.warnings.len(), 1);
    assert_eq!(config::warning_code(&loaded.warnings[0]), "notify_ignored");
}

#[test]
fn notify_defaults_to_all_three_kinds() {
    let config: OrkConfig = serde_json::from_value(json!({
        "notify": { "url": "https://ntfy.sh/topic" }
    }))
    .unwrap();
    assert_eq!(config.notify.on, ["waiting", "done", "error"]);
    assert_eq!(config.notify.key_env, None);
}

#[test]
fn validate_names_a_bad_notify_url_and_kind() {
    let mut config = OrkConfig::default();
    config.notify.url = "ntfy.sh/topic".to_string();
    config.notify.on = vec!["waiting".to_string(), "bogus".to_string()];
    let problems = config.validate();
    assert!(
        problems.iter().any(|p| p.starts_with("notify.url:")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.starts_with("notify.on:")),
        "{problems:?}"
    );

    config.notify.url = "https://ntfy.sh/topic".to_string();
    config.notify.on = vec!["waiting".to_string()];
    assert!(!config.validate().iter().any(|p| p.starts_with("notify.")));
}

// --- Background runs (T09) -----------------------------------------------------------------------
//
// The background process is the real binary (Workspace sets ORK_EXE), so these run `plan run
// --detach` / `run --detach` and poll the fake notify server for the request.

const TOKEN: &str = "notify-test-token";

/// A workspace whose grunt is `server`, with notifications pointed at `notify_url` and
/// `NTFY_TOKEN` set in its env.
fn notify_workspace(server: &FakeModelServer, notify_url: &str) -> Workspace {
    let mut ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git grep"],
        "notify": { "url": notify_url, "key_env": "NTFY_TOKEN" },
    }));
    ws.env.set("NTFY_TOKEN", TOKEN);
    ws.write("src/base.txt", "base\n");
    ws.commit("initial");
    ws
}

/// Polls `server` up to 10 s for its first request, then waits 300 ms more and asserts there is
/// exactly one. Returns it.
async fn exactly_one(server: &FakeNotifyServer) -> crate::support::fake_notify::RecordedNotify {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while server.requests().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "no notification arrived"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        1,
        "expected exactly one notification: {requests:#?}"
    );
    requests.into_iter().next().unwrap()
}

/// Waits for a plan's state file to reach `status` (up to 90 s), returning the state.
async fn wait_plan_status(ws: &Workspace, id: &str, status: &str) -> Value {
    let path = ws.repo.join(format!(".ork/plans/{id}/state.json"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        let state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if state["status"] == status {
            return state;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "plan {id} never became {status}: {state:#}\n{}",
            std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/worker.log")))
                .unwrap_or_default()
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// A plan with one order writing `path` with `content`, checked by finding it there.
fn plan_order(id: &str, path: &str, content: &str) -> Value {
    json!({
        "id": id,
        "goal": format!("Write {path}"),
        "write_scope": [path],
        "checks": [format!("git grep -q --untracked {content} -- {path}")],
        "max_repairs": 0,
    })
}

fn writes(path: &str, content: &str) -> Script {
    Script::new()
        .tool_call("write_file", json!({ "path": path, "content": content }))
        .tool_call("finish", json!({ "summary": "done" }))
}

async fn run_plan_detached(ws: &Workspace, plan: Value) -> String {
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
    let out = run_cli(
        &["plan", "run", file.to_str().unwrap(), "--detach", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    json_lines(&out.stdout).last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn run_detached(ws: &Workspace, extra: &[&str]) -> String {
    let mut args = vec![
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/**",
        "--check",
        "git grep --untracked -q Sum -- src/calc.rs",
        "--detach",
        "--json",
    ];
    args.extend_from_slice(extra);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    json_lines(&out.stdout).first().unwrap()["job"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Whether `events` has a `notify` event for `on` with the given `ok` (the `ts` sits between
/// `event` and `on` in a written line, so the two halves are checked apart).
fn has_notify(events: &str, on: &str, ok: bool) -> bool {
    events.lines().any(|line| {
        line.contains(r#""event":"notify""#) && line.contains(&format!(r#""on":"{on}","ok":{ok}"#))
    })
}

fn assert_no_secret(text: &str, url: &str) {
    assert!(!text.contains(url), "the URL leaked into:\n{text}");
    assert!(!text.contains(TOKEN), "the token leaked into:\n{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detached_plan_that_is_done_notifies_once() {
    let notify = FakeNotifyServer::start().await;
    let server = FakeModelServer::start(writes("src/a.txt", "AAA\n")).await;
    let ws = notify_workspace(&server, &notify.url());
    let id = run_plan_detached(
        &ws,
        json!({ "name": "notify-plan", "orders": [plan_order("a", "src/a.txt", "AAA")] }),
    )
    .await;

    let state = wait_plan_status(&ws, &id, "done").await;
    assert_eq!(state["status"], "done");
    let request = exactly_one(&notify).await;

    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/notify");
    assert_eq!(request.header("title"), Some("notify-plan is done"));
    let bearer = format!("Bearer {TOKEN}");
    assert_eq!(request.header("authorization"), Some(bearer.as_str()));
    assert!(
        request
            .body
            .starts_with(&format!("{id} · done · 1 of 1 merged · ")),
        "{}",
        request.body
    );
    assert!(
        !request.body.contains("AAA"),
        "no goal or content: {}",
        request.body
    );
    let events =
        std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/events.jsonl"))).unwrap();
    assert!(has_notify(&events, "done", true), "{events}");
    assert_no_secret(&events, &notify.url());
    assert_no_secret(
        &std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/worker.log")))
            .unwrap_or_default(),
        &notify.url(),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detached_plan_that_waits_notifies_once() {
    let notify = FakeNotifyServer::start().await;
    // The grunt writes the wrong thing: its check fails, no repairs, no climb.
    let server = FakeModelServer::start(writes("src/f.txt", "nope\n")).await;
    let ws = notify_workspace(&server, &notify.url());
    let id = run_plan_detached(
        &ws,
        json!({ "orders": [plan_order("f", "src/f.txt", "FFF")] }),
    )
    .await;

    let state = wait_plan_status(&ws, &id, "waiting").await;
    assert_eq!(state["orders"][0]["status"], "held");
    let request = exactly_one(&notify).await;

    let title = format!("{id} waits for you");
    assert_eq!(request.header("title"), Some(title.as_str()));
    assert!(
        request
            .body
            .starts_with(&format!("{id} · held: f · 0 of 1 merged · ")),
        "{}",
        request.body
    );
    let events =
        std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/events.jsonl"))).unwrap();
    assert!(has_notify(&events, "waiting", true), "{events}");
    assert_no_secret(&events, &notify.url());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detached_job_that_passes_notifies_once() {
    let notify = FakeNotifyServer::start().await;
    let server = FakeModelServer::start(
        Script::new()
            .tool_call(
                "edit_file",
                json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
            )
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = notify_workspace(&server, &notify.url());
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("calc");
    let id = run_detached(&ws, &[]).await;

    wait_for_status(&ws, &id, JobStatus::Passed).await;
    let request = exactly_one(&notify).await;

    assert_eq!(
        request.header("title"),
        Some(format!("{id} is done").as_str())
    );
    assert!(
        request.body.starts_with(&format!("{id} · passed")),
        "{}",
        request.body
    );
    assert!(!request.body.contains("Sum"), "no goal: {}", request.body);
    let events =
        std::fs::read_to_string(ws.repo.join(format!(".ork/jobs/{id}/events.jsonl"))).unwrap();
    assert!(has_notify(&events, "done", true), "{events}");
    assert_no_secret(&events, &notify.url());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detached_job_that_asks_notifies_once() {
    let notify = FakeNotifyServer::start().await;
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("ask", json!({ "question": "What should the function be called?" }))
            .tool_call(
                "edit_file",
                json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
            )
            .tool_call("finish", json!({ "summary": "added Sum" })),
    )
    .await;
    let ws = notify_workspace(&server, &notify.url());
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("calc");
    let id = run_detached(&ws, &[]).await;

    wait_for_status(&ws, &id, JobStatus::Waiting).await;
    let request = exactly_one(&notify).await;

    assert_eq!(
        request.header("title"),
        Some(format!("{id} waits for you").as_str())
    );
    assert!(
        request.body.starts_with(&format!("{id} · waiting")),
        "{}",
        request.body
    );
    assert!(
        !request.body.contains("What should"),
        "no question: {}",
        request.body
    );
    let events =
        std::fs::read_to_string(ws.repo.join(format!(".ork/jobs/{id}/events.jsonl"))).unwrap();
    assert!(has_notify(&events, "waiting", true), "{events}");
    assert_no_secret(&events, &notify.url());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_job_sends_nothing() {
    let notify = FakeNotifyServer::start().await;
    let server = FakeModelServer::start(Script::new().delay(20_000)).await;
    let ws = notify_workspace(&server, &notify.url());
    let id = run_detached(&ws, &[]).await;
    wait_for_status(&ws, &id, JobStatus::Running).await;

    let out = run_cli(&["cancel", &id], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, 0, "{}", out.stderr);
    wait_for_status(&ws, &id, JobStatus::Error).await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(notify.requests().is_empty(), "{:#?}", notify.requests());
}

/// The plan stands still and nobody would know: its process couldn't even start on it.
#[tokio::test]
async fn a_plan_whose_process_stops_with_an_error_notifies() {
    let notify = FakeNotifyServer::start().await;
    let server = FakeModelServer::start(Script::new()).await;
    let ws = notify_workspace(&server, &notify.url());
    let plan: Plan =
        serde_json::from_value(json!({ "orders": [plan_order("a", "src/a.txt", "AAA")] })).unwrap();
    // No commit has this name.
    let state = PlanStore::new(&ws.repo)
        .create(&plan, "head", &"0".repeat(40))
        .unwrap();

    let out = run_cli(&["__plan", &state.id], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, 1, "{}\n{}", out.stdout, out.stderr);
    let requests = notify.requests();
    assert_eq!(requests.len(), 1, "{requests:#?}");
    let title = format!("{} failed", state.id);
    assert_eq!(requests[0].header("title"), Some(title.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_foreground_job_sends_nothing() {
    let notify = FakeNotifyServer::start().await;
    let server = FakeModelServer::start(
        Script::new()
            .tool_call(
                "edit_file",
                json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
            )
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = notify_workspace(&server, &notify.url());
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("calc");

    let out = run_cli(
        &[
            "run",
            "--goal",
            "Add Sum to src/calc.rs",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q Sum -- src/calc.rs",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(notify.requests().is_empty(), "{:#?}", notify.requests());
    assert_no_secret(&out.stdout, &notify.url());
    assert_no_secret(&out.stderr, &notify.url());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_foreground_plan_sends_nothing() {
    let notify = FakeNotifyServer::start().await;
    let server = FakeModelServer::start(writes("src/a.txt", "AAA\n")).await;
    let ws = notify_workspace(&server, &notify.url());
    let file = ws.dir().join("plan.json");
    std::fs::write(
        &file,
        serde_json::to_string_pretty(&json!({ "orders": [plan_order("a", "src/a.txt", "AAA")] }))
            .unwrap(),
    )
    .unwrap();

    let out = run_cli(
        &["plan", "run", file.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(notify.requests().is_empty(), "{:#?}", notify.requests());
    assert_no_secret(&out.stdout, &notify.url());
    assert_no_secret(&out.stderr, &notify.url());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_connection_leaves_the_plan_done_with_a_warning() {
    let url = unreachable_url().await;
    let server = FakeModelServer::start(writes("src/a.txt", "AAA\n")).await;
    let ws = notify_workspace(&server, &url);
    let id = run_plan_detached(
        &ws,
        json!({ "orders": [plan_order("a", "src/a.txt", "AAA")] }),
    )
    .await;

    let state = wait_plan_status(&ws, &id, "done").await;
    assert_eq!(state["status"], "done");
    // The warning lands just after the state does; poll for it.
    let events_path = ws.repo.join(format!(".ork/plans/{id}/events.jsonl"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let events = loop {
        let events = std::fs::read_to_string(&events_path).unwrap_or_default();
        if events.contains(r#""code":"notify_failed""#) {
            break events;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no notify_failed in:\n{events}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert!(has_notify(&events, "done", false), "{events}");
    assert_no_secret(&events, &url);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_leaves_the_plan_done_with_a_warning() {
    let notify = FakeNotifyServer::start_with(302, Some("http://127.0.0.1:9/notify")).await;
    let server = FakeModelServer::start(writes("src/a.txt", "AAA\n")).await;
    let ws = notify_workspace(&server, &notify.url());
    let id = run_plan_detached(
        &ws,
        json!({ "orders": [plan_order("a", "src/a.txt", "AAA")] }),
    )
    .await;

    let state = wait_plan_status(&ws, &id, "done").await;
    assert_eq!(state["status"], "done");
    let events_path = ws.repo.join(format!(".ork/plans/{id}/events.jsonl"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let events = loop {
        let events = std::fs::read_to_string(&events_path).unwrap_or_default();
        if events.contains(r#""code":"notify_failed""#) {
            break events;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no notify_failed in:\n{events}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert!(has_notify(&events, "done", false), "{events}");
    assert_eq!(notify.requests().len(), 1, "the redirect was not followed");
    assert_no_secret(&events, &notify.url());
}

/// `notify_workspace` with a second rung: `grunt` climbs to `merc`, on `second`'s server.
fn ladder_workspace(
    first: &FakeModelServer,
    second: &FakeModelServer,
    notify_url: &str,
) -> Workspace {
    let mut ws = Workspace::with_config(json!({
        "servers": { "box": { "url": first.base_url() }, "cloud": { "url": second.base_url() } },
        "roles": {
            "grunt": { "server": "box", "model": "small", "escalate_to": "merc" },
            "merc": { "server": "cloud", "model": "big" },
        },
        "allow_commands": ["git grep"],
        "notify": { "url": notify_url, "key_env": "NTFY_TOKEN" },
    }));
    ws.env.set("NTFY_TOKEN", TOKEN);
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("initial");
    ws
}

fn adds_sum() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum() {}" }),
        )
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

/// Says it's done without doing anything: its check fails.
fn lazy() -> Script {
    Script::new().tool_call("finish", json!({ "summary": "done" }))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_climbs_notifies_once_under_the_id_it_was_started_as() {
    let notify = FakeNotifyServer::start().await;
    let first = FakeModelServer::start(lazy()).await;
    let second = FakeModelServer::start(adds_sum()).await;
    let ws = ladder_workspace(&first, &second, &notify.url());

    let id = run_detached(&ws, &["--escalate", "--max-repairs", "0"]).await;
    let request = exactly_one(&notify).await;

    let title = format!("{id} is done");
    assert_eq!(request.header("title"), Some(title.as_str()));
    assert!(
        request.body.starts_with(&format!("{id} · passed")),
        "{}",
        request.body
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_that_climbs_stays_its_plans_and_sends_nothing_of_its_own() {
    let notify = FakeNotifyServer::start().await;
    let first = FakeModelServer::start(lazy()).await;
    let second = FakeModelServer::start(writes("src/a.txt", "AAA\n")).await;
    let ws = ladder_workspace(&first, &second, &notify.url());
    let mut order = plan_order("a", "src/a.txt", "AAA");
    order["escalate"] = json!(true);
    order["max_repairs"] = json!(0);

    let id = run_plan_detached(&ws, json!({ "name": "climb", "orders": [order] })).await;
    let state = wait_plan_status(&ws, &id, "done").await;
    let request = exactly_one(&notify).await;

    assert_eq!(request.header("title"), Some("climb is done"));
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    let job = state["orders"][0]["job"].as_str().unwrap();
    let (last, climbed) = store.last_rung(job).unwrap();
    assert_eq!(climbed.len(), 1, "it climbed");
    let last = store.load(&last).unwrap();
    assert_eq!(last.plan.as_deref(), Some(id.as_str()));
    assert_eq!(last.plan_order.as_deref(), Some("a"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_you_watch_climb_sends_nothing() {
    let notify = FakeNotifyServer::start().await;
    let first = FakeModelServer::start(lazy()).await;
    let second = FakeModelServer::start(adds_sum()).await;
    let ws = ladder_workspace(&first, &second, &notify.url());

    let out = run_cli(
        &[
            "run",
            "--goal",
            "Add Sum to src/calc.rs",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q Sum -- src/calc.rs",
            "--max-repairs",
            "0",
            "--escalate",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(notify.requests().is_empty(), "{:#?}", notify.requests());
}
