//! "Ready" means that a test has run (v0.9.8 T04, #289): nobody pays for work that can't be checked.

use orkestr8r::cli::exit;
use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::jobs::JobStore;
use orkestr8r::ready::{self, Ready};
use orkestr8r::sandbox::trial;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::{TempRepo, git};
use crate::support::workspace::{Workspace, json_lines};

/// The project's tests, as ork sees it: they pass when test.txt says so.
const TESTS: &str = "git grep -q ready -- test.txt";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn adds_sum(times: usize) -> Script {
    let mut script = Script::new();
    for _ in 0..times {
        script = script
            .tool_call(
                "edit_file",
                json!({ "path": "src/calc.rs", "old": "one", "new": "one\nSum" }),
            )
            .tool_call("finish", json!({ "summary": "Added Sum" }));
    }
    script
}

/// A project whose tests say `text`.
async fn project(text: &str, script: Script, more: &[&str]) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let allow: Vec<&str> = [&[TESTS, "git grep"], more].concat();
    let ws = Workspace::new(&server.base_url(), &allow);
    ws.write("src/calc.rs", "one\n");
    ws.write("test.txt", text);
    ws.commit("initial");
    (ws, server)
}

async fn job(ws: &Workspace) -> (i32, Vec<Value>) {
    let args = [
        "run", "--goal", "Add Sum", "--scope", "src/**", "--check", CHECK, "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout))
}

fn warned<'a>(events: &'a [Value], code: &str) -> Option<&'a str> {
    let one = events.iter().find(|event| event["code"] == code)?;
    one["message"].as_str()
}

#[tokio::test]
async fn where_no_test_can_pass_the_first_job_ends_before_a_model_is_asked() {
    let (ws, server) = project("broken\n", adds_sum(1), &[]).await;

    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::ERROR);
    let why = events.last().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        why.contains("no model was asked: `git grep -q ready -- test.txt` fails"),
        "{why}"
    );
    assert!(server.requests().is_empty());

    // Whoever gave the order may know better: again, and it goes on.
    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert!(warned(&events, "unproven").is_some(), "{events:?}");
}

#[tokio::test]
async fn once_a_test_has_passed_nobody_asks_again() {
    let (ws, _server) = project("ready\n", adds_sum(2), &[]).await;

    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert!(
        warned(&events, "first_job").unwrap().contains(TESTS),
        "{events:?}"
    );
    let config = OrkConfig::default();
    assert!(matches!(ready::state(&ws.repo, &config), Ready::Yes(tried) if tried.check == TESTS));

    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(warned(&events, "first_job"), None);
}

/// A repo that's in use: its old jobs say enough.
#[tokio::test]
async fn a_repo_whose_jobs_have_passed_tests_isnt_tried() {
    let (ws, _server) = project("ready\n", adds_sum(2), &[]).await;
    let args = [
        "run", "--goal", "Add Sum", "--scope", "src/**", "--check", TESTS, "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    std::fs::remove_file(ws.repo.join(".ork/ready.json")).unwrap();

    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(warned(&events, "first_job"), None);
}

/// Tests that write files leave nothing in the job's work.
#[tokio::test]
async fn what_the_tests_write_isnt_the_jobs_work() {
    let writes = format!("{} write tests/out.txt", env!("CARGO_BIN_EXE_ork-testtool"));
    let server = FakeModelServer::start(adds_sum(1)).await;
    let ws = Workspace::new(&server.base_url(), &[&writes, "git grep"]);
    ws.write("src/calc.rs", "one\n");
    ws.write("tests/a.txt", "a\n");
    ws.commit("initial");

    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert!(warned(&events, "first_job").is_some(), "{events:?}");
    let id = events[0]["job"].as_str().unwrap();
    let changed = git(
        &ws.repo,
        &["diff", "--name-only", "HEAD", &format!("ork/{id}")],
    );
    assert_eq!(changed, "src/calc.rs\n");
}

/// In a sandbox what was refused is the reason, and tools go on talking after it.
#[test]
fn what_was_refused_is_said_first() {
    let end = "a\nb\nc\nd\n";
    assert_eq!(ready::in_short(end), "a / b / c / d");
    let refused = format!("start\n  open /x: Permission denied\nmore\n{end}");
    assert_eq!(
        ready::in_short(&refused),
        "open /x: Permission denied / … / a / b / c / d"
    );
    let at_the_end = "a\nb\nEACCES: /x";
    assert_eq!(ready::in_short(at_the_end), "a / b / EACCES: /x");
}

/// A check of the order's that hangs would hang after the change too. That all of the project's tests take too long says
/// nothing about an order with a smaller check.
#[tokio::test]
async fn an_orders_check_that_never_ends_is_found_out_before_a_model_is_asked() {
    let hangs = format!("{} lock tests.lock 30", env!("CARGO_BIN_EXE_ork-testtool"));
    let server = FakeModelServer::start(adds_sum(1)).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": [&hangs, "git grep"],
        "defaults": { "check_timeout_seconds": 1 },
    }));
    ws.write("src/calc.rs", "one\n");
    ws.write(".gitignore", "tests.lock\n");
    ws.commit("initial");
    let args = [
        "run", "--goal", "Add Sum", "--scope", "src/**", "--check", &hangs, "--json",
    ];

    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let events = json_lines(&out.stdout);
    let why = events.last().unwrap()["error"].as_str().unwrap_or_default();
    assert!(why.contains("didn't end within 1 s"), "{events:?}");
    assert!(server.requests().is_empty());
    std::fs::remove_file(ws.repo.join(".ork/ready.json")).unwrap();

    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert!(
        warned(&events, "first_job").unwrap().contains("tests.lock"),
        "{events:?}"
    );
}

/// A job that goes on after an answer has work in its folder: nothing is tried there, and nothing put back.
#[tokio::test]
async fn work_thats_there_is_never_undone() {
    let script = Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "src/new.rs", "content": "Sum\n" }),
        )
        .tool_call("ask", json!({ "question": "Enough?" }))
        .tool_call("finish", json!({ "summary": "Done" }));
    let (ws, _server) = project("ready\n", script, &[]).await;
    let check = "git grep --untracked -q Sum -- src/new.rs";
    let args = [
        "run", "--goal", "Add Sum", "--scope", "src/**", "--check", check, "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::WAITING, "{}", out.stdout);
    let id = json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();
    // As if ork had never seen a test pass here.
    std::fs::remove_file(ws.repo.join(".ork/ready.json")).unwrap();

    run_cli(&["answer", &id, "Yes", "--json"], &ws.repo, ws.env.clone()).await;
    let out = run_cli(&["wait", &id, "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let work = JobStore::new(&ws.repo)
        .worktree_path(&id)
        .join("src/new.rs");
    assert_eq!(std::fs::read_to_string(work).unwrap(), "Sum\n");
}

/// `dist/` isn't in git, so a job doesn't have it: ork says that the project has to be built first, and with what.
#[tokio::test]
async fn a_project_that_has_to_be_built_first_is_found_out() {
    let env = Env::from_process();
    let repo = TempRepo::with_files(&[
        (".gitignore", "dist/\n"),
        (
            "package.json",
            r#"{"scripts": {"test": "node test.js", "build": "node build.js"}}"#,
        ),
        (
            "build.js",
            "const fs = require('fs'); fs.mkdirSync('dist'); fs.writeFileSync('dist/one.js', 'module.exports = 1');",
        ),
        (
            "test.js",
            "require('assert').equal(require('./dist/one.js'), 1);",
        ),
    ]);
    if orkestr8r::process::find("npm", &env, &repo.path).is_none() {
        assert!(env.get("CI").is_none(), "GitHub's machines have npm");
        return;
    }
    let mut config = OrkConfig {
        allow_commands: vec!["npm test".into()],
        ..Default::default()
    };
    let tests = trial::checks_of(&repo.path, &config, &env);
    assert_eq!(tests, ["npm test"]);
    let cancel = CancellationToken::new();

    // Nobody has allowed the build: it's named, not run.
    let tried = trial::try_here(&repo.path, &config, &env, &tests, &cancel)
        .await
        .unwrap();
    assert_ne!(tried[0].result.exit, 0, "{tried:?}");
    assert_eq!(tried[0].after, None);
    let build = trial::build_not_allowed(&repo.path, &config);
    assert_eq!(build.as_deref(), Some("npm run build"));
    let why = ready::stopped(&tried[0].result, &config, build.as_deref());
    assert!(why.contains(r#"ork init --allow "npm run build""#), "{why}");
    assert!(
        why.contains("both checks, in this order: `npm run build`, `npm test`"),
        "{why}"
    );

    config.allow_commands.push("npm run build".into());
    assert_eq!(trial::build_not_allowed(&repo.path, &config), None);

    let tried = trial::try_here(&repo.path, &config, &env, &tests, &cancel)
        .await
        .unwrap();

    assert_eq!(tried[0].result.exit, 0, "{tried:?}");
    assert_eq!(tried[0].after.as_deref(), Some("npm run build"));
    assert!(
        !repo.path.join("dist").exists(),
        "your checkout is as it was"
    );
}

#[tokio::test]
async fn the_doctor_says_whats_known_and_tries_when_asked() {
    let (ws, _server) = project("ready\n", Script::new(), &[]).await;
    let line = |out: &str| -> Value {
        let result = json_lines(out).pop().unwrap();
        let checks = result["data"]["checks"].as_array().unwrap().clone();
        checks
            .into_iter()
            .find(|check| check["name"] == "tests")
            .unwrap()
    };
    let doctor = async |more: &[&str]| {
        let args = [&["doctor", "--json"], more].concat();
        line(&run_cli(&args, &ws.repo, ws.env.clone()).await.stdout)
    };

    let before = doctor(&[]).await;
    assert_eq!(before["ok"], true);
    assert_eq!(before["detail"], "not tried in a job's folder yet");

    let tried = doctor(&["--try"]).await;
    assert_eq!(tried["ok"], true, "{tried}");
    assert!(
        tried["detail"]
            .as_str()
            .unwrap()
            .contains("passes in a job's folder"),
        "{tried}"
    );

    ws.write("test.txt", "broken\n");
    ws.commit("broken");
    let tried = doctor(&["--try"]).await;
    assert_eq!(tried["ok"], false, "{tried}");
}

#[test]
fn what_runs_tests_is_known_by_its_words() {
    for yes in [
        "npm test",
        "npm run test:unit",
        "pytest",
        "uv run pytest",
        "python -m unittest",
        "go test ./...",
        "bundle exec rspec",
        "vendor/bin/phpunit --no-coverage",
        "make check",
        "./gradlew test",
        "npx vitest run",
    ] {
        assert!(trial::is_test(yes), "{yes}");
    }
    for no in [
        "cargo fmt --check",
        "npm run lint",
        "npm run build",
        "cargo clippy",
        "git grep -q x",
        "test -f dist/tests.js",
    ] {
        assert!(!trial::is_test(no), "{no}");
    }
}
