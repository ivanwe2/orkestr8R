//! T07: `ork apply A B C` — several finished jobs through the merge queue, one at a time, each
//! job's checks after its merge; the first that conflicts or breaks stops it.

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";

fn edit(args: Value) -> Script {
    Script::new()
        .tool_call("edit_file", args)
        .tool_call("finish", json!({ "summary": "done" }))
}

fn writes(path: &str, content: &str) -> Script {
    Script::new()
        .tool_call("write_file", json!({ "path": path, "content": content }))
        .tool_call("finish", json!({ "summary": "done" }))
}

async fn workspace(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.write("README.md", "# calc\n");
    ws.commit("initial");
    (ws, server)
}

async fn ork(ws: &Workspace, args: &[&str]) -> (i32, Vec<Value>, String) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    // `ctx.say` lines go to stdout before the JSON events; keep them with stderr for assertions.
    let said: String = out
        .stdout
        .lines()
        .filter(|l| !l.trim_start().starts_with('{'))
        .map(|l| format!("{l}\n"))
        .collect();
    (
        out.code,
        json_lines(&out.stdout),
        format!("{said}{}", out.stderr),
    )
}

/// `ork run` checking that `word` ends up in src/calc.rs; returns the job id.
async fn run(ws: &Workspace, word: &str, extra: &[&str]) -> String {
    let check = format!("git grep --untracked -q {word} -- src/calc.rs");
    let goal = format!("Add {word} to src/calc.rs");
    let mut args = vec![
        "run", "--goal", &goal, "--scope", "src/**", "--check", &check,
    ];
    args.extend_from_slice(extra);
    let (code, events, stderr) = ork(ws, &args).await;
    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    events[0]["job"].as_str().unwrap().to_string()
}

/// A job writing a new file `path` with `content`, its check finding `content` there.
async fn run_write(ws: &Workspace, path: &str, content: &str) -> String {
    let check = format!("git grep --untracked -q {content} -- {path}");
    let goal = format!("Write {path}");
    let (code, events, stderr) = ork(
        ws,
        &["run", "--goal", &goal, "--scope", path, "--check", &check],
    )
    .await;
    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    events[0]["job"].as_str().unwrap().to_string()
}

fn read(ws: &Workspace, path: &str) -> String {
    std::fs::read_to_string(ws.repo.join(path)).unwrap()
}

#[tokio::test]
async fn three_jobs_land_one_at_a_time() {
    let script = edit(json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }))
        .then(writes("src/two.rs", "pub fn two() -> i32 { 2 }\n"))
        .then(writes("src/three.rs", "pub fn three() -> i32 { 3 }\n"));
    let (ws, _server) = workspace(script).await;
    let a = run(&ws, "Sum", &[]).await;
    let b = run_write(&ws, "src/two.rs", "two").await;
    let c = run_write(&ws, "src/three.rs", "three").await;

    let (code, events, stderr) = ork(&ws, &["apply", &a, &b, &c]).await;

    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    let data = &events.last().unwrap()["data"];
    assert_eq!(data["applied"], json!([a, b, c]), "{data:?}");
    assert!(data["stopped"].is_null(), "{data:?}");
    assert_eq!(data["not_tried"], json!([]), "{data:?}");
    assert!(data["commit"].is_string(), "{data:?}");
    assert!(read(&ws, "src/calc.rs").contains("Sum"));
    assert!(read(&ws, "src/two.rs").contains("two"));
    assert!(read(&ws, "src/three.rs").contains("three"));
    let store = JobStore::new(&ws.repo);
    for id in [&a, &b, &c] {
        assert_eq!(store.load(id).unwrap().status, JobStatus::Applied);
    }
}

/// The warning codes among `events`.
fn warnings(events: &[Value]) -> Vec<&str> {
    let warnings = events.iter().filter(|e| e["event"] == "warning");
    warnings.filter_map(|e| e["code"].as_str()).collect()
}

/// Has git refuse to remove a job's worktree, as Windows does while a program sits in it (#216).
fn hold(ws: &Workspace, id: &str) {
    let worktree = ws.repo.join(format!(".ork/worktrees/{id}"));
    git(&ws.repo, &["worktree", "lock", worktree.to_str().unwrap()]);
}

#[tokio::test]
async fn work_that_landed_stays_landed_when_its_folder_cant_go() {
    let script = writes("src/two.rs", "pub fn two() -> i32 { 2 }\n")
        .then(writes("src/three.rs", "pub fn three() -> i32 { 3 }\n"))
        .then(writes("src/four.rs", "pub fn four() -> i32 { 4 }\n"));
    let (ws, _server) = workspace(script).await;
    let a = run_write(&ws, "src/two.rs", "two").await;
    let b = run_write(&ws, "src/three.rs", "three").await;
    let c = run_write(&ws, "src/four.rs", "four").await;
    for id in [&a, &b, &c] {
        hold(&ws, id);
    }

    // One job, then two at once.
    for args in [vec!["apply", &a], vec!["apply", &b, &c]] {
        let (code, events, stderr) = ork(&ws, &args).await;
        assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
        assert!(warnings(&events).contains(&"worktree_left"), "{events:?}");
    }

    assert!(read(&ws, "src/two.rs").contains("two"));
    assert!(read(&ws, "src/three.rs").contains("three"));
    assert!(read(&ws, "src/four.rs").contains("four"));
    let store = JobStore::new(&ws.repo);
    for id in [&a, &b, &c] {
        assert_eq!(store.load(id).unwrap().status, JobStatus::Applied);
    }
}

#[tokio::test]
async fn a_job_that_breaks_the_next_ones_checks_stops_there() {
    // The third job's check demands that src/calc.rs still holds "1"; the first job replaces it
    // with "2". Each job passes alone; on the merged result, after the first two land, the third's
    // check fails.
    let script = edit(json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    2\n}" }))
        .then(writes("src/two.rs", "pub fn two() -> i32 { 2 }\n"))
        .then(writes("src/three.rs", "pub fn three() -> i32 { 3 }\n"));
    let (ws, _server) = workspace(script).await;
    let a = run(&ws, "2", &[]).await;
    let b = run_write(&ws, "src/two.rs", "two").await;
    let goal = "Write src/three.rs";
    let (code, events, stderr) = ork(
        &ws,
        &[
            "run",
            "--goal",
            goal,
            "--scope",
            "src/three.rs",
            "--check",
            "git grep --untracked -q three -- src/three.rs",
            "--check",
            "git grep --untracked -q 1 -- src/calc.rs",
        ],
    )
    .await;
    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    let c = events[0]["job"].as_str().unwrap().to_string();

    let (code, events, stderr) = ork(&ws, &["apply", &a, &b, &c]).await;

    assert_eq!(code, exit::CHECKS_FAILED, "{events:?}\n{stderr}");
    let data = &events.last().unwrap()["data"];
    assert_eq!(data["applied"], json!([a, b]), "{data:?}");
    assert_eq!(data["stopped"]["job"], json!(c), "{data:?}");
    assert!(
        data["stopped"]["why"].as_str().unwrap().contains("exited"),
        "{data:?}"
    );
    assert_eq!(data["not_tried"], json!([]), "{data:?}");
    // What merged before the stop landed; the third's change didn't.
    assert!(read(&ws, "src/calc.rs").contains("    2"));
    assert!(read(&ws, "src/two.rs").contains("two"));
    assert!(!ws.repo.join("src/three.rs").exists());
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&a).unwrap().status, JobStatus::Applied);
    assert_eq!(store.load(&b).unwrap().status, JobStatus::Applied);
    assert_eq!(store.load(&c).unwrap().status, JobStatus::Passed);
}

#[tokio::test]
async fn a_conflict_stops_it_too() {
    let script = edit(json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    2\n}" })).then(
        edit(json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    3\n}" })),
    );
    let (ws, _server) = workspace(script).await;
    let a = run(&ws, "2", &[]).await;
    let b = run(&ws, "3", &[]).await;

    let (code, events, stderr) = ork(&ws, &["apply", &a, &b]).await;

    assert_eq!(code, exit::CHECKS_FAILED, "{events:?}\n{stderr}");
    let data = &events.last().unwrap()["data"];
    assert_eq!(data["applied"], json!([a]), "{data:?}");
    assert_eq!(data["stopped"]["job"], json!(b), "{data:?}");
    assert!(
        data["stopped"]["why"]
            .as_str()
            .unwrap()
            .starts_with("conflicts in"),
        "{data:?}"
    );
    assert_eq!(
        read(&ws, "src/calc.rs"),
        "pub fn one() -> i32 {\n    2\n}\n"
    );
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&a).unwrap().status, JobStatus::Applied);
    assert_eq!(store.load(&b).unwrap().status, JobStatus::Passed);
}
