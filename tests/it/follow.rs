//! T08: `ork watch` follows a job's events; `ork wait` blocks until jobs end.

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use serde_json::{Value, json};

use crate::background::wait_until;
use crate::support::cli::{CliOutput, run_cli};
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn passing() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

/// Says it's done without doing it: the check fails.
fn failing() -> Script {
    Script::new().tool_call("finish", json!({ "summary": "Done" }))
}

/// Reads a file, then takes 30 s over its next reply.
fn slow() -> Script {
    Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .delay(30_000)
        .tool_call("finish", json!({ "summary": "never reached" }))
}

async fn workspace(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    (ws, server)
}

async fn ork(ws: &Workspace, args: &[&str]) -> CliOutput {
    run_cli(args, &ws.repo, ws.env.clone()).await
}

/// `ork run … --detach --json`: the job id.
async fn detach(ws: &Workspace, extra: &[&str]) -> String {
    let mut args = vec![
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/**",
        "--check",
        CHECK,
        "--detach",
        "--json",
    ];
    args.extend_from_slice(extra);
    let out = ork(ws, &args).await;
    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn wait_for(ws: &Workspace, id: &str, status: JobStatus) {
    let store = JobStore::new(&ws.repo);
    wait_until(60, &format!("{id} to be {}", status.as_str()), || {
        store.load(id).is_ok_and(|s| s.status == status)
    })
    .await;
}

fn last(out: &CliOutput) -> Value {
    json_lines(&out.stdout).pop().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn watch_follows_a_job_to_its_end_and_ends_with_its_result() {
    let (ws, _server) = workspace(passing()).await;
    let id = detach(&ws, &[]).await;

    let out = ork(&ws, &["watch", &id, "--json"]).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let lines = json_lines(&out.stdout);
    let results: Vec<&Value> = lines.iter().filter(|e| e["event"] == "result").collect();
    assert_eq!(results.len(), 1, "only watch's own result");
    assert_eq!(lines.last().unwrap()["status"], "passed");
    assert_eq!(lines.last().unwrap()["job"], id.as_str());
    assert!(lines.last().unwrap()["report"].is_object());
    // Everything the job wrote, in order, but its own result line.
    let log = std::fs::read_to_string(JobStore::new(&ws.repo).paths(&id).events).unwrap();
    let logged: Vec<Value> = json_lines(&log)
        .into_iter()
        .filter(|e| e["event"] != "result")
        .collect();
    assert_eq!(&lines[..lines.len() - 1], &logged[..]);
    assert_eq!(logged[0]["event"], "start");
}

#[tokio::test]
async fn watch_on_a_job_that_ended_prints_its_log_at_once() {
    let (ws, _server) = workspace(passing()).await;
    let run = ork(
        &ws,
        &[
            "run", "--goal", "g", "--scope", "src/**", "--check", CHECK, "--json",
        ],
    )
    .await;
    let id = json_lines(&run.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();
    let started = std::time::Instant::now();

    let out = ork(&ws, &["watch", &format!("ork/{id}")]).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let shown = format!("{}{}", out.stdout, out.stderr);
    assert!(
        shown.contains(&format!("ork run {id}")),
        "the start line: {shown}"
    );
}

#[tokio::test]
async fn watch_of_an_unknown_job_says_so() {
    let (ws, _server) = workspace(passing()).await;

    let out = ork(&ws, &["watch", "zzzz", "--json"]).await;

    assert_eq!(out.code, exit::ERROR);
    assert!(last(&out)["error"].as_str().unwrap().contains("zzzz"));
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_gives_the_same_result_as_the_run() {
    let (ws, _server) = workspace(passing().then(failing())).await;
    let passed = detach(&ws, &[]).await;
    let out = ork(&ws, &["wait", &passed, "--json"]).await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let result = last(&out);
    assert_eq!(
        (result["status"].as_str(), result["job"].as_str()),
        (Some("passed"), Some(passed.as_str()))
    );
    assert_eq!(result["report"]["status"], "passed");

    let failed = detach(&ws, &["--max-repairs", "0"]).await;
    let out = ork(&ws, &["wait", &failed, "--json"]).await;
    assert_eq!(out.code, exit::CHECKS_FAILED, "{}", out.stdout);
    assert_eq!(last(&out)["status"], "failed_checks");
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_for_several_gives_each_and_the_worst_exit_code() {
    let (ws, _server) = workspace(passing().then(failing())).await;
    let passed = detach(&ws, &[]).await;
    wait_for(&ws, &passed, JobStatus::Passed).await;
    let failed = detach(&ws, &["--max-repairs", "0"]).await;

    let out = ork(&ws, &["wait", &passed, &failed, "--json"]).await;

    assert_eq!(out.code, exit::CHECKS_FAILED, "{}", out.stdout);
    let result = last(&out);
    assert_eq!(result["status"], "ok");
    let jobs = result["data"]["jobs"].as_array().unwrap();
    assert_eq!(
        jobs.iter()
            .map(|j| (j["job"].as_str().unwrap(), j["status"].as_str().unwrap()))
            .collect::<Vec<_>>(),
        [
            (passed.as_str(), "passed"),
            (failed.as_str(), "failed_checks")
        ]
    );
    assert_eq!(jobs[1]["exit_code"], exit::CHECKS_FAILED);
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_any_returns_the_first_to_end() {
    let (ws, _server) = workspace(passing().then(slow())).await;
    let done = detach(&ws, &[]).await;
    wait_for(&ws, &done, JobStatus::Passed).await;
    let going = detach(&ws, &[]).await;
    wait_for(&ws, &going, JobStatus::Running).await;

    let out = ork(&ws, &["wait", &going, &done, "--any", "--json"]).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let result = last(&out);
    assert_eq!(result["job"], done.as_str());
    assert_eq!(result["data"]["waiting"], json!([going]));
    assert_eq!(ork(&ws, &["cancel", &going, "--json"]).await.code, exit::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_timeout_gives_the_state_so_far() {
    let (ws, _server) = workspace(slow()).await;
    let id = detach(&ws, &[]).await;
    wait_for(&ws, &id, JobStatus::Running).await;
    let started = std::time::Instant::now();

    let out = ork(&ws, &["wait", &id, "--timeout", "1", "--json"]).await;

    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let result = last(&out);
    assert_eq!(
        (result["status"].as_str(), result["job"].as_str()),
        (Some("running"), Some(id.as_str()))
    );
    assert_eq!(result["data"]["timed_out"], true);
    assert_eq!(ork(&ws, &["cancel", &id, "--json"]).await.code, exit::OK);
}

#[tokio::test]
async fn wait_for_an_unknown_job_fails_at_once() {
    let (ws, _server) = workspace(passing()).await;

    let out = ork(&ws, &["wait", "zzzz", "--json"]).await;

    assert_eq!(out.code, exit::ERROR);
}
