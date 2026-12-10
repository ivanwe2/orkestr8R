//! T11: an order built on another job's work (`--base JOB`), and the warnings when open jobs
//! change the same files.

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use serde_json::{Value, json};

use crate::background::wait_until;
use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";

fn add_sum() -> Value {
    json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" })
}

/// Only works where Sum is already there: the child sees its parent's work.
fn add_mul() -> Value {
    json!({ "path": "src/calc.rs", "old": "{ a + b }", "new": "{ a + b }\n\npub fn Mul(a: i32, b: i32) -> i32 { a * b }" })
}

fn edit(args: Value) -> Script {
    Script::new()
        .tool_call("edit_file", args)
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
    (out.code, json_lines(&out.stdout), out.stderr)
}

/// `ork run` checking that `word` ends up in src/calc.rs; returns the job id and its events.
async fn run(ws: &Workspace, word: &str, extra: &[&str]) -> (String, Vec<Value>) {
    let check = format!("git grep --untracked -q {word} -- src/calc.rs");
    let goal = format!("Add {word} to src/calc.rs");
    let mut args = vec![
        "run", "--goal", &goal, "--scope", "src/**", "--check", &check,
    ];
    args.extend_from_slice(extra);
    let (code, events, stderr) = ork(ws, &args).await;
    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    (events[0]["job"].as_str().unwrap().to_string(), events)
}

fn read(ws: &Workspace) -> String {
    std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap()
}

fn warnings(events: &[Value], code: &str) -> Vec<String> {
    events
        .iter()
        .filter(|e| e["event"] == "warning" && e["code"] == code)
        .map(|e| e["message"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_child_sees_its_parents_work_and_its_diff_is_its_own() {
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_mul()))).await;
    let (parent, _) = run(&ws, "Sum", &[]).await;

    let (child, events) = run(&ws, "Mul", &["--base", &parent]).await;

    assert_eq!(events[0]["base"], parent.as_str());
    let state = JobStore::new(&ws.repo).load(&child).unwrap();
    assert_eq!(state.base_job.as_deref(), Some(parent.as_str()));
    assert_eq!(
        state.base_sha,
        git(&ws.repo, &["rev-parse", &format!("ork/{parent}")]).trim()
    );
    let (_, diff, _) = ork(&ws, &["diff", &child]).await;
    let diff = diff.last().unwrap()["data"]["diff"].as_str().unwrap();
    assert!(diff.contains("+pub fn Mul"), "{diff}");
    assert!(!diff.contains("+pub fn Sum"), "only its own work:\n{diff}");
}

#[tokio::test]
async fn the_parent_lands_first_then_the_child() {
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_mul()))).await;
    let (parent, _) = run(&ws, "Sum", &[]).await;
    let (child, _) = run(&ws, "Mul", &["--base", &format!("ork/{parent}")]).await;

    let (code, events, _) = ork(&ws, &["apply", &parent]).await;
    assert_eq!(code, exit::OK, "{events:?}");
    assert!(
        warnings(&events, "scope_overlap").is_empty(),
        "its child isn't an overlap"
    );
    let (code, events, _) = ork(&ws, &["apply", &child]).await;
    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(events.last().unwrap()["data"]["mode"], "merge");
    assert_eq!(events.last().unwrap()["data"]["landed"], "commit");
    assert!(events.last().unwrap()["data"]["commit"].is_string());

    let calc = read(&ws);
    assert!(calc.contains("Sum") && calc.contains("Mul"), "{calc}");
}

#[tokio::test]
async fn after_a_squashed_parent_the_child_is_squashed_too() {
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_mul()))).await;
    let (parent, _) = run(&ws, "Sum", &[]).await;
    let (child, _) = run(&ws, "Mul", &["--base", &parent]).await;
    // A commit of yours first: a squash on the same parent within the same second can be byte for
    // byte the job's own commit (same tree, parent, identity, message and time), so an ancestor.
    ws.write(
        "README.md",
        "# calc, mine
",
    );
    ws.commit("readme");
    assert_eq!(ork(&ws, &["apply", &parent, "--squash"]).await.0, exit::OK);

    let (code, events, stderr) = ork(&ws, &["apply", &child]).await;

    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    assert_eq!(events.last().unwrap()["data"]["mode"], "squash");
    assert!(stderr.contains("applied as one commit"), "{stderr}");
    let calc = read(&ws);
    assert!(calc.contains("Sum") && calc.contains("Mul"), "{calc}");
}

#[tokio::test]
async fn a_passed_child_applies_its_unapplied_parents_first() {
    // The parent's edit doesn't make its check pass; the child, built on it, passes.
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_mul()))).await;
    let (code, events, _) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "Add Sum",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q Nope -- src/calc.rs",
            "--max-repairs",
            "0",
        ],
    )
    .await;
    assert_eq!(code, exit::CHECKS_FAILED);
    let parent = events[0]["job"].as_str().unwrap().to_string();
    let (child, _) = run(&ws, "Mul", &["--base", &parent]).await;

    let (code, events, stderr) = ork(&ws, &["apply", &child]).await;

    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&parent).unwrap().status, JobStatus::Applied);
    assert_eq!(store.load(&child).unwrap().status, JobStatus::Applied);
    let calc = read(&ws);
    assert!(calc.contains("Sum") && calc.contains("Mul"), "{calc}");
    // The parent's commit is in the branch's history, before the child's (log: newest first).
    let log = git(&ws.repo, &["log", "--format=%s"]);
    let parent_at = log
        .lines()
        .position(|s| s.starts_with(&format!("ork({parent}):")))
        .unwrap_or_else(|| panic!("no parent commit:\n{log}"));
    let child_at = log
        .lines()
        .position(|s| s.starts_with(&format!("ork({child}):")))
        .unwrap_or_else(|| panic!("no child commit:\n{log}"));
    assert!(parent_at > child_at, "parent before child:\n{log}");
}

#[tokio::test]
async fn a_failed_child_still_needs_its_parent_applied() {
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_mul()))).await;
    let (parent, _) = run(&ws, "Sum", &[]).await;
    // The child's edit doesn't make its check pass.
    let (code, events, _) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "Add Mul",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q Nope -- src/calc.rs",
            "--max-repairs",
            "0",
            "--base",
            &parent,
        ],
    )
    .await;
    assert_eq!(code, exit::CHECKS_FAILED);
    let child = events[0]["job"].as_str().unwrap().to_string();

    let (code, events, _) = ork(&ws, &["apply", &child, "--force"]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert_eq!(
        error,
        format!("apply {parent} first: {child} starts from its work")
    );
    assert!(!read(&ws).contains("Sum"), "nothing landed");
}

#[tokio::test]
async fn a_child_of_a_discarded_parent_needs_patch() {
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_mul()))).await;
    let (parent, _) = run(&ws, "Sum", &[]).await;
    let (child, _) = run(&ws, "Mul", &["--base", &parent]).await;

    let (code, events, _) = ork(&ws, &["discard", &parent]).await;
    assert_eq!(code, exit::OK);
    let warned = warnings(&events, "base_discarded");
    assert_eq!(warned.len(), 1, "{events:?}");
    assert!(warned[0].contains(&child), "{}", warned[0]);

    let (code, events, _) = ork(&ws, &["apply", &child]).await;
    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(
        error.contains("was discarded") && error.contains("--patch"),
        "{error}"
    );
}

#[tokio::test]
async fn a_base_must_be_a_job_with_work_on_its_branch() {
    let (ws, _server) = workspace(edit(add_sum())).await;

    let (code, events, _) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "g",
            "--scope",
            "src/**",
            "--check",
            "git grep -q one -- src/calc.rs",
            "--base",
            "zzzz",
        ],
    )
    .await;
    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("there's no job zzzz"), "{error}");

    let (parent, _) = run(&ws, "Sum", &[]).await;
    assert_eq!(ork(&ws, &["apply", &parent]).await.0, exit::OK);
    let (code, events, _) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "g",
            "--scope",
            "src/**",
            "--check",
            "git grep -q one -- src/calc.rs",
            "--base",
            &parent,
        ],
    )
    .await;
    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(
        error.contains("was applied") && error.contains("start from head"),
        "{error}"
    );
}

#[tokio::test]
async fn building_on_a_job_that_didnt_pass_is_a_warning() {
    // The parent's edit doesn't make its check pass.
    let script = edit(add_sum()).then(edit(add_mul()));
    let (ws, _server) = workspace(script).await;
    let check = "git grep --untracked -q Nope -- src/calc.rs";
    let (code, events, _) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "g",
            "--scope",
            "src/**",
            "--check",
            check,
            "--max-repairs",
            "0",
        ],
    )
    .await;
    assert_eq!(code, exit::CHECKS_FAILED);
    let parent = events[0]["job"].as_str().unwrap().to_string();

    let (_, events) = run(&ws, "Mul", &["--base", &parent]).await;

    let warned = warnings(&events, "base_not_passed");
    assert_eq!(warned.len(), 1, "{events:?}");
    assert!(warned[0].contains("failed_checks"), "{}", warned[0]);
}

#[tokio::test]
async fn a_chain_from_your_working_tree_lands_as_uncommitted_changes() {
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_mul()))).await;
    ws.write("notes.txt", "my notes\n");
    let (parent, events) = run(&ws, "Sum", &[]).await;
    assert_eq!(events[0]["base"], "worktree");
    let (child, _) = run(&ws, "Mul", &["--base", &parent]).await;
    let head = git(&ws.repo, &["rev-parse", "HEAD"]);

    let (code, events, _) = ork(&ws, &["apply", &parent]).await;
    assert_eq!(
        (code, events.last().unwrap()["data"]["mode"].clone()),
        (exit::OK, json!("patch"))
    );
    let (code, events, _) = ork(&ws, &["apply", &child]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(events.last().unwrap()["data"]["mode"], "patch");
    let calc = read(&ws);
    assert!(calc.contains("Sum") && calc.contains("Mul"), "{calc}");
    assert_eq!(git(&ws.repo, &["rev-parse", "HEAD"]), head, "no commit");
}

#[tokio::test]
async fn two_open_jobs_on_one_file_get_a_warning_at_apply() {
    let (ws, _server) = workspace(edit(add_sum()).then(edit(add_sum()))).await;
    let (first, _) = run(&ws, "Sum", &[]).await;
    let (second, _) = run(&ws, "Sum", &[]).await;

    let (code, events, _) = ork(&ws, &["apply", &first]).await;

    assert_eq!(code, exit::OK, "the apply still goes on");
    let warned = warnings(&events, "scope_overlap");
    assert_eq!(warned.len(), 1, "{events:?}");
    assert!(
        warned[0].contains(&second) && warned[0].contains("src/calc.rs"),
        "{}",
        warned[0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_jobs_scope_gets_a_warning_at_apply() {
    let script = edit(add_sum()).then(
        Script::new()
            .tool_call("read_file", json!({ "path": "src/calc.rs" }))
            .delay(30_000),
    );
    let (ws, _server) = workspace(script).await;
    let (done, _) = run(&ws, "Sum", &[]).await;
    let env = ws.env.clone();
    let repo = ws.repo.clone();
    let slow = tokio::spawn(async move {
        run_cli(
            &[
                "run",
                "--goal",
                "slow",
                "--scope",
                "src/**",
                "--check",
                "git grep -q one -- src/calc.rs",
                "--json",
            ],
            &repo,
            env,
        )
        .await
    });
    let store = JobStore::new(&ws.repo);
    wait_until(30, "the slow job to run", || {
        store.list().is_ok_and(|jobs| {
            jobs.iter()
                .any(|j| j.id != done && j.status == JobStatus::Running)
        })
    })
    .await;
    let running = store
        .list()
        .unwrap()
        .into_iter()
        .find(|j| j.id != done)
        .unwrap()
        .id;

    let (code, events, _) = ork(&ws, &["apply", &done]).await;

    assert_eq!(code, exit::OK);
    let warned = warnings(&events, "scope_overlap");
    assert_eq!(warned.len(), 1, "{events:?}");
    assert!(
        warned[0].contains(&running) && warned[0].contains("may change"),
        "{}",
        warned[0]
    );
    assert_eq!(ork(&ws, &["cancel", &running]).await.0, exit::OK);
    slow.await.unwrap();
}
