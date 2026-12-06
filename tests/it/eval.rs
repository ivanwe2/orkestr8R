//! `ork eval` (v0.3 T05): a two-task suite (tests/it/fixtures/eval) on two roles, each on its own
//! fake server: one writes `Sum` right, the other passes the visible check with a stub.

use std::path::{Path, PathBuf};

use orkestr8r::cli::exit;
use orkestr8r::eval::copy_dir;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

fn adds_sum(body: &str) -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": format!("    1\n}}\n\npub fn Sum(a: i32, b: i32) -> i32 {{ {body} }}") }),
        )
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

/// `good` writes `a + b`; `sloppy` returns 0, which the visible check can't tell from right.
async fn workspace() -> (Workspace, FakeModelServer, FakeModelServer) {
    let good = FakeModelServer::start(adds_sum("a + b")).await;
    let sloppy = FakeModelServer::start(adds_sum("0")).await;
    let ws = Workspace::with_config(json!({
        "servers": {
            "a": { "url": good.base_url() },
            "b": { "url": sloppy.base_url() },
        },
        "roles": {
            "grunt": { "server": "a", "model": "small" },
            "good": { "server": "a", "model": "good-model" },
            "sloppy": { "server": "b", "model": "sloppy-model" },
        },
    }));
    (ws, good, sloppy)
}

/// A copy of the fixture suite, so its results/ doesn't land in the repo.
fn suite() -> TempDir {
    let dir = TempDir::new().unwrap();
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/it/fixtures/eval");
    copy_dir(&fixtures, dir.path()).unwrap();
    dir
}

fn task<'a>(result: &'a Value, name: &str) -> &'a Value {
    result["data"]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task"] == name)
        .unwrap_or_else(|| panic!("no task {name}: {result}"))
}

fn cell<'a>(task: &'a Value, role: &str) -> &'a Value {
    task["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["role"] == role)
        .unwrap_or_else(|| panic!("no {role} cell: {task}"))
}

async fn eval(ws: &Workspace, suite: &Path, extra: &[&str]) -> (i32, Value, String) {
    let suite = suite.display().to_string();
    let mut args = vec![
        "eval",
        "--suite",
        suite.as_str(),
        "--role",
        "good",
        "--role",
        "sloppy",
    ];
    args.extend(extra);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let result = if extra.contains(&"--json") {
        json_lines(&out.stdout).pop().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    (out.code, result, format!("{}{}", out.stdout, out.stderr))
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_checks_tell_the_roles_apart() {
    let (ws, _good, _sloppy) = workspace().await;
    let suite = suite();

    let (code, result, out) = eval(&ws, suite.path(), &["--json"]).await;

    assert_eq!(code, exit::OK, "{out}");
    let add_sum = task(&result, "add-sum");
    let good = cell(add_sum, "good");
    assert_eq!(good["status"], "passed", "{good}");
    assert_eq!(
        good["verified"], true,
        "the hidden files arrived and both checks pass: {good}"
    );
    let sloppy = cell(add_sum, "sloppy");
    assert_eq!(
        sloppy["status"], "passed",
        "the visible check can't tell: {sloppy}"
    );
    assert_eq!(sloppy["verified"], false, "the hidden one can: {sloppy}");
    // A task whose program isn't on PATH is skipped, and says why.
    let skipped = task(&result, "needs-tool")["skipped"].as_str().unwrap();
    assert!(skipped.contains("definitely-not-a-tool-9z"), "{skipped}");
    // The totals and the results file.
    assert_eq!(
        result["data"]["totals"][0],
        json!({ "role": "good", "verified": 1, "ran": 1, "cost": null })
    );
    let file = PathBuf::from(result["data"]["results_file"].as_str().unwrap());
    assert!(
        file.starts_with(suite.path().join("results")),
        "{}",
        file.display()
    );
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["tasks"], result["data"]["tasks"]);
    // The throwaway repos stay out of the list `ork stats --all` reads.
    let repos = ws.repo.parent().unwrap().join("state").join("repos.txt");
    let listed = std::fs::read_to_string(repos).unwrap_or_default();
    assert!(!listed.contains("ork-eval-"), "{listed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_table_has_a_column_per_role() {
    let (ws, _good, _sloppy) = workspace().await;
    let suite = suite();

    let (code, _, out) = eval(&ws, suite.path(), &["--task", "add-sum"]).await;

    assert_eq!(code, exit::OK, "{out}");
    assert!(
        out.contains("task") && out.contains("good") && out.contains("sloppy"),
        "{out}"
    );
    let row = out
        .lines()
        .find(|l| l.starts_with("add-sum"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(
        row.contains("✓ ") && row.contains("free") && row.contains("✗ verify"),
        "{row}"
    );
    assert!(
        !out.contains("needs-tool"),
        "only the task asked for: {out}"
    );
    let total = out
        .lines()
        .find(|l| l.starts_with("total"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(total.contains("1/1") && total.contains("0/1"), "{total}");
}

#[tokio::test]
async fn an_unknown_task_is_an_error() {
    let (ws, _good, _sloppy) = workspace().await;
    let suite = suite();

    let (code, result, _) = eval(&ws, suite.path(), &["--task", "nope", "--json"]).await;

    assert_eq!(code, exit::ERROR);
    let error = result["error"].as_str().unwrap();
    assert!(
        error.contains("no task \"nope\"") && error.contains("add-sum"),
        "{error}"
    );
}
