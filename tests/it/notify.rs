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

use crate::support::events::CollectSink;
use crate::support::fake_notify::FakeNotifyServer;
use crate::support::fake_server::unreachable_url;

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

fn header<'a>(
    request: &'a crate::support::fake_notify::RecordedNotify,
    name: &str,
) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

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
        header(&requests[0], "title"),
        Some("plan-tests waits for you")
    );
    assert_eq!(
        header(&requests[0], "authorization"),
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
    assert_eq!(header(&server.requests()[0], "authorization"), None);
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
