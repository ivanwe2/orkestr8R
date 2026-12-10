//! Verifiers (v0.6 T09): `ork verify JOB`, another model's try at breaking a passed change.

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_openrouter::FakeOpenRouter;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn adds_sum() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "added Sum" }))
}

/// A verifier whose "test" breaks a check (it rewrites the file the check reads: the mechanism,
/// not good manners).
fn breaks_it() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "pub fn Sum(", "new": "pub fn Total(" }),
        )
        .tool_call("finish", json!({ "summary": "Sum can go missing" }))
}

fn finds_nothing() -> Script {
    Script::new().tool_call("finish", json!({ "summary": "tried overflow; it holds" }))
}

/// `grunt` (model small) does the job; `merc` (model big) can verify it.
async fn workspace(grunt: Script, merc: Script) -> (Workspace, Vec<FakeModelServer>) {
    let servers = vec![
        FakeModelServer::start(grunt).await,
        FakeModelServer::start(merc).await,
    ];
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": servers[0].base_url() },
            "cloud": { "url": servers[1].base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "small" },
            "merc": { "server": "cloud", "model": "big" },
        },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    (ws, servers)
}

async fn ork(ws: &Workspace, args: &[&str]) -> (i32, Value) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap_or(Value::Null);
    assert!(result != Value::Null, "{}{}", out.stdout, out.stderr);
    (out.code, result)
}

async fn passed_job(ws: &Workspace) -> String {
    let (code, result) = ork(
        ws,
        &[
            "run", "--goal", "Add Sum", "--scope", "src/**", "--check", CHECK, "--role", "grunt",
        ],
    )
    .await;
    assert_eq!(code, exit::OK, "{result:#}");
    result["job"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verifier_whose_test_fails_has_found_something() {
    let (ws, servers) = workspace(adds_sum(), breaks_it()).await;
    let job = passed_job(&ws).await;

    let (code, result) = ork(&ws, &["verify", &job, "--role", "merc"]).await;

    assert_eq!(code, exit::CHECKS_FAILED, "{result:#}");
    assert_eq!(result["status"], "found");
    let verification = &result["data"]["verification"];
    assert_eq!(verification["files"], json!(["src/calc.rs"]));
    assert!(
        verification["check"].as_str().unwrap().starts_with(CHECK),
        "{verification}"
    );
    // The verifier was told of the change and the order, with no repairs and no `ask`.
    let request = &servers[1].requests()[0];
    let first = request["messages"][1]["content"].as_str().unwrap();
    assert!(first.contains("Find a bug in it"), "{first}");
    assert!(first.contains("pub fn Sum"), "the diff: {first}");
    let tools: Vec<&str> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(!tools.contains(&"ask"), "{tools:?}");
    // The verdict is in the verified job's report; the verifier's job stays, for its test.
    let store = JobStore::new(&ws.repo);
    let report = store.load_report(&job).unwrap().unwrap();
    let recorded = report.verification.unwrap();
    assert_eq!(recorded.verdict, "found");
    let verifier = store.load(&recorded.job).unwrap();
    assert_eq!(verifier.status, JobStatus::FailedChecks);
    assert_eq!(verifier.base_job.as_deref(), Some(job.as_str()));
    assert_eq!(verifier.role.as_deref(), Some("merc"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verifier_that_finds_nothing_holds_it_up() {
    let (ws, _servers) = workspace(adds_sum(), finds_nothing()).await;
    let job = passed_job(&ws).await;

    let (code, result) = ork(&ws, &["verify", &job, "--role", "merc"]).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "held_up");
    let store = JobStore::new(&ws.repo);
    let recorded = store
        .load_report(&job)
        .unwrap()
        .unwrap()
        .verification
        .unwrap();
    assert_eq!(recorded.verdict, "held_up");
    assert_eq!(
        store.load(&recorded.job).unwrap().status,
        JobStatus::Discarded,
        "nothing to keep"
    );
    // The verified job still applies as before.
    let (code, _) = ork(&ws, &["apply", &job]).await;
    assert_eq!(code, exit::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_passed_job_is_verified() {
    let (ws, _servers) = workspace(
        Script::new().tool_call("finish", json!({ "summary": "nothing" })),
        finds_nothing(),
    )
    .await;
    let (_, result) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "Add Sum",
            "--scope",
            "src/**",
            "--check",
            CHECK,
            "--max-repairs",
            "0",
        ],
    )
    .await;
    let job = result["job"].as_str().unwrap().to_string();

    let (code, result) = ork(&ws, &["verify", &job]).await;

    assert_eq!(code, exit::ERROR);
    assert!(
        result["error"].as_str().unwrap().contains("passed"),
        "{result:#}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_pool_the_verifier_is_another_model() {
    let servers = [
        FakeModelServer::with_models(adds_sum(), &["small"]).await,
        FakeModelServer::with_models(finds_nothing(), &["big"]).await,
    ];
    let prices = FakeOpenRouter::start(false).await;
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": servers[0].base_url() },
            "box2": { "url": servers[1].base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "small", "benchmark": "qwen/qwen4-35b-a3b" },
            "max": { "server": "box2", "model": "big", "benchmark": "qwen/qwen4-max" },
        },
        "routing": { "pool": ["grunt", "max"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    let env = ws
        .env
        .clone()
        .with("ORK_OPENROUTER_URL", prices.url.clone())
        .with("OPENROUTER_API_KEY", "k");
    let out = run_cli(
        &[
            "run", "--goal", "Add Sum", "--scope", "src/**", "--check", CHECK, "--role", "grunt",
            "--json",
        ],
        &ws.repo,
        env.clone(),
    )
    .await;
    let job = json_lines(&out.stdout).pop().unwrap()["job"]
        .as_str()
        .unwrap()
        .to_string();

    let out = run_cli(&["verify", &job, "--json"], &ws.repo, env).await;

    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(out.code, exit::OK, "{result:#}\n{}", out.stderr);
    let verifier = result["data"]["verification"]["job"].as_str().unwrap();
    let state = JobStore::new(&ws.repo).load(verifier).unwrap();
    assert_eq!(state.role.as_deref(), Some("max"));
}
