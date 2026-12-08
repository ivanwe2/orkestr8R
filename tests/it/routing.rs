//! Routing (v0.4): whether a role is up and free (T02).

use std::time::{Duration, Instant};

use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::routing;
use serde_json::json;
use tempfile::TempDir;

use crate::support::fake_server::{FakeModelServer, Script};

fn config(local_url: &str) -> OrkConfig {
    serde_json::from_value(json!({
        "servers": {
            "box": { "url": local_url },
            "router": { "url": "https://openrouter.ai/api/v1", "key_env": "ORK_TEST_ROUTER_KEY" },
        },
        "roles": {
            "grunt": { "server": "box", "model": "fake-model" },
            "other": { "server": "box", "model": "not-loaded" },
            "twin": { "server": "router", "model": "qwen/qwen4-35b-a3b" },
        },
    }))
    .unwrap()
}

/// A refused connection: at once on Linux; on Windows, connecting to a closed port is retried for
/// about two seconds, so the probe's timeout ends it first.
fn refused(detail: &str) -> bool {
    detail == "doesn't answer" || detail == "no answer in 2 s"
}

fn roles(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[tokio::test]
async fn a_local_role_is_up_when_its_server_lists_the_model() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let config = config(&server.base_url());

    let up = routing::probe_all(&config, &roles(&["grunt", "other"]), &Env::default()).await;

    assert!(up["grunt"].up, "{:?}", up["grunt"]);
    assert!(!up["other"].up);
    assert!(
        up["other"].detail.contains("doesn't list not-loaded"),
        "{:?}",
        up["other"]
    );
    let asked = server
        .recorded()
        .iter()
        .filter(|r| r.path == "/v1/models")
        .count();
    assert_eq!(
        asked, 1,
        "one probe per server, however many roles it serves"
    );
}

#[tokio::test]
async fn a_local_server_that_is_down_is_not_up() {
    // Nobody listens on port 1: refused at once.
    let config = config("http://127.0.0.1:1/v1");
    let up = routing::probe_all(&config, &roles(&["grunt"]), &Env::default()).await;
    assert!(!up["grunt"].up);
    assert!(refused(&up["grunt"].detail), "{:?}", up["grunt"]);
}

#[tokio::test]
async fn a_local_server_that_never_answers_is_not_up_within_two_seconds() {
    // It takes the connection and never replies, like a box busy or half asleep.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let config = config(&format!("http://{addr}/v1"));

    let started = Instant::now();
    let up = routing::probe_all(&config, &roles(&["grunt"]), &Env::default()).await;

    assert!(!up["grunt"].up);
    assert_eq!(up["grunt"].detail, "no answer in 2 s");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_cloud_role_is_up_when_its_key_is_set_and_never_probed() {
    let config = config("http://127.0.0.1:1/v1");

    let without = routing::probe_all(&config, &roles(&["twin"]), &Env::default()).await;
    let with = routing::probe_all(
        &config,
        &roles(&["twin"]),
        &Env::from_pairs([("ORK_TEST_ROUTER_KEY", "k")]),
    )
    .await;

    assert!(!without["twin"].up);
    assert_eq!(without["twin"].detail, "ORK_TEST_ROUTER_KEY isn't set");
    assert!(with["twin"].up, "{:?}", with["twin"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn free_follows_the_servers_queue() {
    let state = TempDir::new().unwrap();
    let config = config("http://127.0.0.1:1/v1");
    let env = Env::from_pairs([("ORK_STATE_DIR", state.path().display().to_string())]);

    let idle = routing::free(&config, "grunt", &env).unwrap();
    assert!(idle.free, "{idle:?}");
    // A cloud server has no limit: always free.
    assert!(routing::free(&config, "twin", &env).is_none());

    let queue = orkestr8r::queue::Queue::new(state.path(), "http://127.0.0.1:1/v1");
    let slot = queue
        .acquire(
            1,
            "001-r-a",
            &tokio_util::sync::CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
    let busy = routing::free(&config, "grunt", &env).unwrap();
    assert_eq!((busy.free, busy.running, busy.waiting), (false, 1, 0));
    drop(slot);
}

// --- T03: the pick -------------------------------------------------------------------------

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::queue::Queue;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::support::cli::run_cli;
use crate::support::fake_openrouter::FakeOpenRouter;
use crate::support::workspace::{Workspace, json_lines};

/// A local grunt and two cloud roles; the pool lists the dearest first, so the pick is by price,
/// not by place in the list.
fn pool_config(local_url: &str) -> Value {
    json!({
        "servers": {
            "box": { "url": local_url },
            "router": { "url": "https://openrouter.ai/api/v1", "key_env": "ORK_TEST_ROUTER_KEY" },
        },
        "roles": {
            "grunt": { "server": "box", "model": "fake-model", "benchmark": "qwen/qwen4-35b-a3b" },
            "twin": { "server": "router", "model": "qwen/qwen4-35b-a3b" },
            "max": { "server": "router", "model": "qwen/qwen4-max" },
        },
        "routing": { "pool": ["max", "twin", "grunt"] },
        "allow_commands": ["git grep"],
    })
}

struct Pool {
    config: OrkConfig,
    env: Env,
    state: TempDir,
    _prices: FakeOpenRouter,
}

async fn pool(local_url: &str, key: bool) -> Pool {
    let prices = FakeOpenRouter::start(false).await;
    let state = TempDir::new().unwrap();
    let mut env = Env::from_pairs([
        ("ORK_STATE_DIR", state.path().display().to_string()),
        ("ORK_OPENROUTER_URL", prices.url.clone()),
    ]);
    if key {
        env.set("ORK_TEST_ROUTER_KEY", "k");
    }
    Pool {
        config: serde_json::from_value(pool_config(local_url)).unwrap(),
        env,
        state,
        _prices: prices,
    }
}

fn why<'a>(routed: &'a routing::Routed, role: &str) -> &'a str {
    &routed.skipped.iter().find(|s| s.role == role).unwrap().why
}

#[tokio::test]
async fn an_idle_local_model_is_picked_first() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let pool = pool(&server.base_url(), true).await;

    let decision = routing::decide(&pool.config, &pool.env, None, &[]).await;

    let routed = decision.pick.expect("a pick");
    assert_eq!(routed.role, "grunt");
    assert!(routed.reason.contains("free"), "{}", routed.reason);
    assert_eq!(why(&routed, "twin"), "pricier");
    assert_eq!(why(&routed, "max"), "pricier");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_local_model_sends_the_order_to_the_cheapest_cloud_role() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let pool = pool(&server.base_url(), true).await;
    let slot = Queue::new(pool.state.path(), &server.base_url())
        .acquire(1, "001-r-a", &CancellationToken::new(), |_| {})
        .await
        .unwrap();

    let decision = routing::decide(&pool.config, &pool.env, None, &[]).await;

    let routed = decision.pick.expect("a pick");
    assert_eq!(routed.role, "twin", "{routed:?}");
    assert_eq!(why(&routed, "grunt"), "busy (1 running, 0 waiting)");
    assert_eq!(why(&routed, "max"), "pricier");
    assert!(routed.reason.contains("~$0.02 a job"), "{}", routed.reason);
    drop(slot);
}

#[tokio::test]
async fn a_local_model_that_is_down_sends_it_to_the_cloud() {
    let pool = pool("http://127.0.0.1:1/v1", true).await;

    let routed = routing::decide(&pool.config, &pool.env, None, &[])
        .await
        .pick
        .expect("a pick");

    assert_eq!(routed.role, "twin");
    let grunt = why(&routed, "grunt");
    let detail = grunt
        .strip_prefix("not up (")
        .and_then(|d| d.strip_suffix(')'));
    assert!(detail.is_some_and(refused), "{grunt}");
}

#[tokio::test]
async fn nothing_up_is_an_error_that_says_why() {
    let pool = pool("http://127.0.0.1:1/v1", false).await;

    let decision = routing::decide(&pool.config, &pool.env, None, &[]).await;

    assert!(decision.pick.is_none());
    let error = decision.error.unwrap();
    assert!(
        error.starts_with("no role in routing.pool is up"),
        "{error}"
    );
    assert!(
        error.contains("grunt (doesn't answer)") || error.contains("grunt (no answer in 2 s)"),
        "{error}"
    );
    assert!(error.contains("ORK_TEST_ROUTER_KEY isn't set"), "{error}");
}

#[tokio::test]
async fn a_claim_sends_the_next_order_elsewhere() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let pool = pool(&server.base_url(), true).await;
    // An order routed to the local model a moment ago, whose worker hasn't got its slot yet.
    routing::claim(&pool.config, "grunt", &pool.env, pool.state.path(), "abcd").unwrap();

    let routed = routing::decide(&pool.config, &pool.env, None, &[])
        .await
        .pick
        .expect("a pick");

    assert_eq!(routed.role, "twin");
    assert_eq!(why(&routed, "grunt"), "busy (0 running, 1 waiting)");
}

#[tokio::test(flavor = "multi_thread")]
async fn when_every_role_up_is_busy_it_waits_for_the_cheapest() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let mut pool = pool(&server.base_url(), true).await;
    pool.config.routing.pool = vec!["grunt".into()];
    let slot = Queue::new(pool.state.path(), &server.base_url())
        .acquire(1, "001-r-a", &CancellationToken::new(), |_| {})
        .await
        .unwrap();

    let routed = routing::decide(&pool.config, &pool.env, None, &[])
        .await
        .pick
        .expect("a pick");

    assert_eq!(routed.role, "grunt");
    assert!(routed.reason.contains("busy"), "{}", routed.reason);
    drop(slot);
}

// --- T04: your own record on the kind ---------------------------------------------------------

use orkestr8r::orders::JobStatus;

/// A finished job of `kind` on `role`, with the report's `status`.
fn record(role: &str, kind: &str, status: JobStatus) -> orkestr8r::stats::JobRecord {
    let mut job = crate::stats::job("m", Some(kind), status, 0, status);
    job.state.role = Some(role.to_string());
    job
}

#[tokio::test]
async fn a_role_that_keeps_failing_a_kind_is_skipped_for_it() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let pool = pool(&server.base_url(), true).await;
    let mut records: Vec<orkestr8r::stats::JobRecord> = (0..3)
        .map(|_| record("grunt", "test", JobStatus::Passed))
        .collect();
    records.extend((0..9).map(|_| record("grunt", "test", JobStatus::FailedChecks)));

    let decision = routing::decide(&pool.config, &pool.env, Some("test"), &records).await;

    let routed = decision.pick.expect("a pick");
    assert_eq!(routed.role, "twin", "{routed:?}");
    assert_eq!(why(&routed, "grunt"), "record: 3/12 passed on test");

    // Another kind: the record says nothing about it.
    let decision = routing::decide(&pool.config, &pool.env, Some("docs"), &records).await;
    assert_eq!(decision.pick.expect("a pick").role, "grunt");
}

#[tokio::test]
async fn nine_jobs_are_too_few_to_skip_a_role() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let pool = pool(&server.base_url(), true).await;
    let records: Vec<orkestr8r::stats::JobRecord> = (0..9)
        .map(|_| record("grunt", "test", JobStatus::FailedChecks))
        .collect();

    let decision = routing::decide(&pool.config, &pool.env, Some("test"), &records).await;

    assert_eq!(decision.pick.expect("a pick").role, "grunt");
}

#[tokio::test]
async fn a_poor_record_on_every_role_up_is_ignored_with_a_warning() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let mut pool = pool(&server.base_url(), true).await;
    pool.config.routing.pool = vec!["grunt".into(), "twin".into()];
    let records: Vec<orkestr8r::stats::JobRecord> = (0..12)
        .flat_map(|_| {
            [
                record("grunt", "test", JobStatus::FailedChecks),
                record("twin", "test", JobStatus::FailedChecks),
            ]
        })
        .collect();

    let decision = routing::decide(&pool.config, &pool.env, Some("test"), &records).await;

    assert_eq!(decision.pick.expect("a pick").role, "grunt");
    assert!(
        decision
            .warnings
            .iter()
            .any(|(code, _)| *code == "routing_record_ignored"),
        "{:?}",
        decision.warnings
    );
}

fn passing_script() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

/// A repo whose config has the pool, with the local model on `server`.
fn pool_workspace(server: &FakeModelServer, prices: &FakeOpenRouter) -> (Workspace, Env) {
    let ws = Workspace::with_config(pool_config(&server.base_url()));
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("initial");
    let env = ws
        .env
        .clone()
        .with("ORK_OPENROUTER_URL", prices.url.clone())
        .with("ORK_TEST_ROUTER_KEY", "k");
    (ws, env)
}

const RUN: [&str; 8] = [
    "run",
    "--goal",
    "Add Sum to src/calc.rs",
    "--scope",
    "src/**",
    "--check",
    "git grep --untracked -q Sum -- src/calc.rs",
    "--json",
];

#[tokio::test(flavor = "multi_thread")]
async fn an_order_with_no_role_is_routed_and_says_why() {
    let server = FakeModelServer::with_models(passing_script(), &["fake-model"]).await;
    let prices = FakeOpenRouter::start(false).await;
    let (ws, env) = pool_workspace(&server, &prices);

    let out = run_cli(&RUN, &ws.repo, env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    let kinds: Vec<&str> = events
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    let start = kinds.iter().position(|k| *k == "start").unwrap();
    let routed = kinds
        .iter()
        .position(|k| *k == "routed")
        .expect("a routed event");
    assert_eq!(start, 0, "start comes first: {kinds:?}");
    assert!(routed > start, "{kinds:?}");
    assert_eq!(events[routed]["role"], "grunt");
    assert_eq!(events[start]["role"], "grunt");
    let job = events[start]["job"].as_str().unwrap();
    let state = JobStore::new(&ws.repo).load(job).unwrap();
    assert!(
        state.routed.as_deref().is_some_and(|r| r.contains("free")),
        "{state:?}"
    );
    // The claim is gone once the job had its slot.
    let claims = ws.dir().join("state").join("queue");
    let left: Vec<_> = walk(&claims)
        .into_iter()
        .filter(|p| p.to_string_lossy().contains("claims"))
        .filter(|p| p.is_file())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_named_role_is_not_routed() {
    let server = FakeModelServer::with_models(passing_script(), &["fake-model"]).await;
    let prices = FakeOpenRouter::start(false).await;
    let (ws, env) = pool_workspace(&server, &prices);
    let mut args = RUN.to_vec();
    args.extend(["--role", "grunt"]);

    let out = run_cli(&args, &ws.repo, env).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    assert!(
        !json_lines(&out.stdout)
            .iter()
            .any(|e| e["event"] == "routed"),
        "{}",
        out.stdout
    );
}

#[tokio::test]
async fn ork_route_shows_the_pool_and_the_pick_and_creates_nothing() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let prices = FakeOpenRouter::start(false).await;
    let (ws, env) = pool_workspace(&server, &prices);

    let out = run_cli(&["route", "--json"], &ws.repo, env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["data"]["pick"], "grunt");
    let roles = result["data"]["roles"].as_array().unwrap();
    assert_eq!(roles.len(), 3);
    let twin = roles.iter().find(|r| r["role"] == "twin").unwrap();
    assert_eq!(twin["strength"], 25.0);
    assert_eq!(twin["skipped"], "pricier");
    assert!(!ws.repo.join(".ork").join("jobs").exists(), "no job made");
    let claims = ws.dir().join("state").join("queue");
    assert!(
        walk(&claims)
            .iter()
            .all(|p| !p.to_string_lossy().contains("claims")),
        "no claim written"
    );

    // For people: an arrow at the pick, and the reason.
    let out = run_cli(&["route"], &ws.repo, env).await;
    let text = format!("{}{}", out.stdout, out.stderr);
    assert!(text.contains("→ grunt"), "{text}");
    assert!(
        text.contains("an order with no role goes to grunt"),
        "{text}"
    );
}

/// Every path under `dir` (none when it doesn't exist).
fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        }
        out.push(path);
    }
    out
}

/// Only jobs ork made count: a repo that commits files under `.ork/` could ship fake failures to
/// rule out your local model, so its records are skipped (a security review finding).
#[tokio::test]
async fn a_repo_that_ships_job_records_is_not_counted() {
    let repo = crate::support::temp_repo::TempRepo::new();
    let state = TempDir::new().unwrap();
    let env = Env::from_process().with("ORK_STATE_DIR", state.path().display().to_string());
    let order = orkestr8r::orders::Order {
        goal: "g".into(),
        kind: Some("test".into()),
        ..Default::default()
    };
    // A base commit is hex, or the store reads the job as damaged.
    JobStore::new(&repo.path).create(&order, "abc").unwrap();

    let ours = routing::known_records(&env, Some(&repo.path)).await;
    assert_eq!(ours.len(), 1, "a job ork made counts");

    repo.git(&["add", "-f", ".ork"]);
    repo.git(&["commit", "-q", "-m", "ship some job records"]);
    let shipped = routing::known_records(&env, Some(&repo.path)).await;
    assert!(shipped.is_empty(), "records a commit carries don't count");
}

/// On a filesystem that ignores case (Windows, macOS), a committed `.ORK/` is read as `.ork/`: files
/// tracked under it in any case count as shipped. (Each case on a fresh repo: such a filesystem
/// can't hold `.ork` and `.ORK` side by side.)
#[tokio::test]
async fn ork_files_tracked_in_any_case_count_as_shipped() {
    let env = Env::from_process();
    let ours = crate::support::temp_repo::TempRepo::new();
    std::fs::create_dir_all(ours.path.join(".ork").join("jobs")).unwrap();
    assert!(
        !routing::ships_ork_files(&env, &ours.path).await,
        "untracked: ork's own"
    );

    let shipped = crate::support::temp_repo::TempRepo::new();
    shipped.write(".ORK/jobs/note.txt", "shipped\n");
    shipped.git(&["add", "-f", ".ORK"]);
    shipped.git(&["commit", "-q", "-m", "ship .ORK"]);
    assert!(routing::ships_ork_files(&env, &shipped.path).await);
}

/// `ork route --kind` refuses a kind that isn't one of the order kinds, as `ork stats --kind` does.
#[tokio::test]
async fn ork_route_refuses_an_unknown_kind() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let ws = Workspace::new(&server.base_url(), &[]);

    let out = run_cli(
        &["route", "--kind", "nonsense", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR, "{}{}", out.stdout, out.stderr);
    let error = json_lines(&out.stdout).pop().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(error.contains("--kind: nonsense isn't one of"), "{error}");
}

/// With no `routing.pool` in the config, an order with no role runs on the default role.
#[tokio::test]
async fn ork_route_without_a_pool_says_grunt() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let ws = Workspace::new(&server.base_url(), &[]);

    let out = run_cli(&["route", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["data"]["pick"], "grunt");
    assert_eq!(result["data"]["reason"], "no routing.pool");
    assert_eq!(result["data"]["roles"], json!([]));
}

/// A busy role's reason is its state already: `ork route` says it once.
#[tokio::test(flavor = "multi_thread")]
async fn ork_route_says_a_busy_roles_reason_once() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let prices = FakeOpenRouter::start(false).await;
    let (ws, env) = pool_workspace(&server, &prices);
    let slot = Queue::new(&ws.dir().join("state"), &server.base_url())
        .acquire(1, "001-r-a", &CancellationToken::new(), |_| {})
        .await
        .unwrap();

    let out = run_cli(&["route"], &ws.repo, env).await;

    let text = format!("{}{}", out.stdout, out.stderr);
    assert_eq!(
        text.matches("busy (1 running, 0 waiting)").count(),
        1,
        "{text}"
    );
    drop(slot);
}
