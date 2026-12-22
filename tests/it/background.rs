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

// --- ork run --detach and the worker (T07) -----------------------------------------------------

fn passing_script() -> Script {
    Script::new()
        .tool_call("edit_file", add_sum())
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

fn detach_args() -> Vec<String> {
    let mut args = run_args();
    args.push("--detach".into());
    args
}

async fn detach(
    ws: &Workspace,
    cwd: &std::path::Path,
    env: Env,
) -> (crate::support::cli::CliOutput, String) {
    let args = detach_args();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run_cli(&args, cwd, env).await;
    let id = json_lines(&out.stdout)
        .first()
        .and_then(|e| e["job"].as_str().map(String::from))
        .unwrap_or_default();
    let _ = ws;
    (out, id)
}

pub async fn wait_for_status(ws: &Workspace, id: &str, status: JobStatus) {
    let store = JobStore::new(&ws.repo);
    wait_until(60, &format!("{id} to be {}", status.as_str()), || {
        store.load(id).is_ok_and(|s| s.status == status)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn detach_returns_at_once_and_the_job_runs_in_the_background() {
    let server = FakeModelServer::start(passing_script()).await;
    let ws = workspace(&server);
    let started = std::time::Instant::now();

    let (out, id) = detach(&ws, &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "it doesn't wait for the job"
    );
    let events = json_lines(&out.stdout);
    assert_eq!(events[0]["event"], "start");
    let result = events.last().unwrap();
    assert_eq!(
        (result["status"].as_str(), result["exit_code"].as_i64()),
        (Some("queued"), Some(0))
    );
    assert_eq!(result["job"], id.as_str());

    wait_for_status(&ws, &id, JobStatus::Passed).await;
    let store = JobStore::new(&ws.repo);
    // The status turns passed a moment before the worker writes the result line.
    let events_file = store.paths(&id).events;
    wait_until(10, "the result line", || {
        std::fs::read_to_string(&events_file).is_ok_and(|log| log.contains("\"event\":\"result\""))
    })
    .await;
    let log = json_lines(&std::fs::read_to_string(store.paths(&id).events).unwrap());
    assert_eq!(log.first().unwrap()["event"], "start");
    assert_eq!(log.iter().filter(|e| e["event"] == "start").count(), 1);
    assert_eq!(log.iter().filter(|e| e["event"] == "result").count(), 1);
    assert_eq!(log.last().unwrap()["status"], "passed");
    assert!(store.paths(&id).dir.join("worker.log").is_file());

    // The worker won't run a job twice.
    let again = run_cli(&["__work", &id], &ws.repo, ws.env.clone()).await;
    assert_eq!(again.code, exit::ERROR);
    assert!(again.stderr.contains("not queued"), "{}", again.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relative_ork_config_still_reaches_the_worker() {
    let server = FakeModelServer::start(passing_script()).await;
    let ws = workspace(&server);
    let subdir = ws.repo.join("src");
    // the config sits next to the repo: `../../ork.json` from src/, wrong from the repo root
    let env = ws.env.clone().with("ORK_CONFIG", "../../ork.json");

    let (out, id) = detach(&ws, &subdir, env).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    wait_for_status(&ws, &id, JobStatus::Passed).await;
}

#[tokio::test]
async fn a_bad_order_starts_no_job_and_no_worker() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);

    let out = run_cli(
        &["run", "--goal", "x", "--detach", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR);
    assert!(!ws.repo.join(".ork/jobs").exists());
}

#[tokio::test]
async fn the_worker_is_hidden_and_takes_one_job_once() {
    let help = run_cli(&["--help"], &std::env::temp_dir(), Env::default()).await;
    assert!(!help.stdout.contains("__work"), "{}", help.stdout);

    // A job whose lock someone holds already has a worker.
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let store = JobStore::new(&ws.repo);
    let job = store
        .create(
            &Order {
                goal: "Waits".into(),
                ..Default::default()
            },
            "abc123",
        )
        .unwrap();
    let lock = std::fs::File::create(store.paths(&job.id).dir.join("lock")).unwrap();
    lock.lock().unwrap();

    let out = run_cli(&["__work", &job.id], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    assert!(
        out.stderr.contains("already has a worker"),
        "{}",
        out.stderr
    );
    assert_eq!(
        store.load(&job.id).unwrap().status,
        JobStatus::Queued,
        "untouched"
    );
}

/// An agent's shell tool reads `ork run --detach`'s output until the pipe closes. If the worker
/// held the pipe (Windows hands every inheritable handle to a child), the tool would wait for the
/// whole job.
#[tokio::test(flavor = "multi_thread")]
async fn detach_closes_its_stdout_at_once() {
    let server = FakeModelServer::start(slow_script()).await;
    let ws = workspace(&server);
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ork"));
    command
        .args(detach_args())
        .current_dir(&ws.repo)
        .env_clear()
        .envs(ws.env.iter())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        let _ = tx.send(text);
    });

    let text = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the output pipe stayed open: the worker holds it");
    child.wait().unwrap();

    let id = json_lines(&text)[0]["job"].as_str().unwrap().to_string();
    wait_for_status(&ws, &id, JobStatus::Running).await;
    let cancel = run_cli(&["cancel", &id], &ws.repo, ws.env.clone()).await;
    assert_eq!(cancel.code, exit::OK, "{}", cancel.stderr);
}
