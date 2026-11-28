//! Jobs as processes see them: `queued` → `running` → an end, `ork cancel`, and (from T07) jobs
//! that run in the background.

use std::path::PathBuf;
use std::time::Duration;

use orkestr8r::cli::exit;
use orkestr8r::env::Env;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::{JobStatus, Order};
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn add_sum() -> Value {
    json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" })
}

fn workspace(server: &FakeModelServer) -> Workspace {
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws
}

fn run_args() -> Vec<String> {
    [
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/**",
        "--check",
        CHECK,
        "--json",
    ]
    .map(String::from)
    .to_vec()
}

/// A model that reads a file, then takes 30 s over its next reply: a run to stop half way.
fn slow_script() -> Script {
    Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .delay(30_000)
        .tool_call("finish", json!({ "summary": "never reached" }))
}

/// Polls `check` every 50 ms until it's true; panics after `seconds`.
pub async fn wait_until(seconds: u64, what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    while !check() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Starts `ork run` in a task and returns it with the job's id, once the job is running.
async fn start_slow_run(
    ws: &Workspace,
) -> (
    tokio::task::JoinHandle<crate::support::cli::CliOutput>,
    String,
) {
    let (repo, env): (PathBuf, Env) = (ws.repo.clone(), ws.env.clone());
    let run = tokio::spawn(async move {
        let args = run_args();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        run_cli(&args, &repo, env).await
    });
    let store = JobStore::new(&ws.repo);
    wait_until(10, "the job to start running", || {
        store
            .list()
            .unwrap()
            .first()
            .is_some_and(|job| job.status == JobStatus::Running)
    })
    .await;
    let id = store.list().unwrap()[0].id.clone();
    (run, id)
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_a_running_job_and_keeps_its_work() {
    let server = FakeModelServer::start(slow_script()).await;
    let ws = workspace(&server);
    let (run, id) = start_slow_run(&ws).await;

    let cancel = run_cli(&["cancel", &id, "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(cancel.code, exit::OK, "{}", cancel.stderr);
    let result = json_lines(&cancel.stdout).pop().unwrap();
    assert_eq!(result["data"]["state"]["status"], "error");
    let ran = run.await.unwrap();
    assert_eq!(ran.code, exit::ERROR, "{}", ran.stderr);
    let end = json_lines(&ran.stdout).pop().unwrap();
    assert_eq!(end["status"], "error");
    assert_eq!(end["report"]["reason"], "cancelled");

    let store = JobStore::new(&ws.repo);
    let state = store.load(&id).unwrap();
    assert_eq!(state.reason.as_deref(), Some("cancelled"));
    assert!(store.worktree_path(&id).exists(), "the work is kept");
    assert!(store.load_report(&id).unwrap().is_some(), "and reported");
    assert!(!store.cancel_requested(&id), "the request is cleared");
    // the events end with exactly one result
    let log = std::fs::read_to_string(store.paths(&id).events).unwrap();
    let events = json_lines(&log);
    assert_eq!(events.first().unwrap()["event"], "start");
    assert_eq!(events.iter().filter(|e| e["event"] == "result").count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn discard_cancels_a_running_job_first() {
    let server = FakeModelServer::start(slow_script()).await;
    let ws = workspace(&server);
    let (run, id) = start_slow_run(&ws).await;

    let discard = run_cli(&["discard", &id, "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(discard.code, exit::OK, "{}", discard.stderr);
    assert_eq!(run.await.unwrap().code, exit::ERROR);
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&id).unwrap().status, JobStatus::Discarded);
    assert!(!store.worktree_path(&id).exists());
}

#[tokio::test]
async fn cancel_of_a_job_that_ended_is_fine() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = workspace(&server);
    let args = run_args();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let id = json_lines(&ran.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();

    let cancel = run_cli(&["cancel", &id], &ws.repo, ws.env.clone()).await;

    assert_eq!(cancel.code, exit::OK);
    assert!(
        cancel.stdout.contains("already ended: passed"),
        "{}",
        cancel.stdout
    );
    // a run's state says when it started; its duration counts from there
    let state = JobStore::new(&ws.repo).load(&id).unwrap();
    assert!(state.started_at.unwrap() >= state.created_at);
}

#[test]
fn a_queued_job_whose_heartbeat_went_quiet_reads_stopped() {
    let repo = crate::support::temp_repo::TempRepo::new();
    let store = JobStore::new(&repo.path);
    let job = store
        .create(
            &Order {
                goal: "Waits".into(),
                ..Default::default()
            },
            "abc123",
        )
        .unwrap();
    assert_eq!(store.load(&job.id).unwrap().status, JobStatus::Queued);
    let old = (chrono::Utc::now() - chrono::Duration::seconds(300)).to_rfc3339();
    std::fs::write(store.paths(&job.id).heartbeat, old).unwrap();

    let state = store.load(&job.id).unwrap();

    assert_eq!(state.status, JobStatus::Error);
    assert!(state.reason.unwrap().contains("ork stopped"));
}
