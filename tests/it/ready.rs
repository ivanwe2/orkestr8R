//! "Ready" means that a test has run (v0.9.8 T04, #289): nobody pays for work that can't be checked.

use orkestr8r::cli::exit;
use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::CheckResult;
use orkestr8r::ready::{self, Counted, Next, Ready, Tried};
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

/// memos on Windows: 4 tests of 2,504 compare paths written with `/`.
const A_FEW_RED: &str =
    " Test Files  2 failed | 254 passed (256)\n      Tests  4 failed | 2500 passed (2504)\n";

/// A project whose tests print `said` and fail.
fn fails_saying() -> String {
    format!("{} fail test.txt", env!("CARGO_BIN_EXE_ork-testtool"))
}

#[tokio::test]
async fn a_few_red_tests_dont_stop_an_order_thats_about_something_else() {
    let tests = fails_saying();
    let server = FakeModelServer::start(adds_sum(2)).await;
    let ws = Workspace::new(&server.base_url(), &[&tests, "git grep"]);
    ws.write("src/calc.rs", "one\n");
    ws.write("test.txt", A_FEW_RED);
    ws.commit("initial");

    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let said = warned(&events, "partly_red").unwrap();
    assert!(said.starts_with("4 of 2504 tests that"), "{said}");
    assert!(matches!(
        ready::state(&ws.repo, &OrkConfig::default()),
        Ready::Yes(tried) if tried.check == tests && !tried.passed
    ));

    // Known now: nobody runs them again.
    let (code, events) = job(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(warned(&events, "first_job"), None);
    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap();
    let checks = result["data"]["checks"].as_array().unwrap();
    let line = checks
        .iter()
        .find(|check| check["name"] == "tests")
        .unwrap();
    assert_eq!(line["ok"], true, "{line}");
    let detail = line["detail"].as_str().unwrap();
    assert!(detail.contains("4 of 2504 fail"), "{detail}");
}

/// Its check would still be red after the best of changes.
#[tokio::test]
async fn an_order_whose_own_check_has_red_tests_is_told_to_run_less() {
    let tests = fails_saying();
    let server = FakeModelServer::start(adds_sum(1)).await;
    let ws = Workspace::new(&server.base_url(), &[&tests, "git grep"]);
    ws.write("src/calc.rs", "one\n");
    ws.write("test.txt", A_FEW_RED);
    ws.commit("initial");
    let args = [
        "run", "--goal", "Add Sum", "--scope", "src/**", "--check", &tests, "--json",
    ];

    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let events = json_lines(&out.stdout);
    let why = events.last().unwrap()["error"].as_str().unwrap_or_default();
    assert!(why.contains("4 of 2504 tests"), "{events:?}");
    assert!(
        why.contains("can't change that. Give the order a check that runs less"),
        "{why}"
    );
    assert!(server.requests().is_empty());

    // Making them pass may be the order: again, and it goes on.
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let events = json_lines(&out.stdout);
    assert!(warned(&events, "unproven").is_some(), "{events:?}");
    assert!(!server.requests().is_empty());
}

/// Twelve orders of a plan ran a suite of three minutes twelve times, at once, on a laptop.
#[tokio::test]
async fn jobs_that_begin_together_try_the_tests_once() {
    let (ws, server) = project("broken\n", Script::new(), &[]).await;
    let order = |id: &str| json!({ "id": id, "goal": "Add Sum", "write_scope": ["src/**"], "checks": [CHECK] });
    let plan = json!({ "orders": [order("a"), order("b"), order("c")] });
    ws.write("plan.json", &plan.to_string());

    let out = run_cli(
        &["plan", "run", "plan.json", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    // They write the same files, so each begins when the one before it has ended.
    let store = JobStore::new(&ws.repo);
    let jobs = store.list().unwrap();
    assert_eq!(jobs.len(), 3, "{}", out.stdout);
    let mut tries = 0;
    for job in &jobs {
        let why = job.reason.clone().unwrap_or_default();
        assert!(why.starts_with("no model was asked"), "{job:?}");
        let events = std::fs::read_to_string(store.paths(&job.id).events).unwrap();
        tries += events.matches("\"first_job\"").count();
    }
    assert_eq!(tries, 1);
    assert!(server.requests().is_empty());

    // The same order again is what someone asked for.
    let plan = jobs[0].plan.clone().unwrap();
    let args = ["plan", "retry", &plan, "a", "--json"];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    run_cli(&["plan", "wait", &plan, "--json"], &ws.repo, ws.env.clone()).await;

    assert!(!server.requests().is_empty());
}

/// The same, with nothing in each other's way: they begin together, and wait for the first one's try.
#[tokio::test]
async fn jobs_side_by_side_wait_for_the_first_try() {
    // Tests that take a second, and a server that takes three at once: without the wait all three would be at it.
    let tests = format!("{} lock tests.lock 1", env!("CARGO_BIN_EXE_ork-testtool"));
    let server = FakeModelServer::start(adds_sum(3)).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url(), "max_concurrent": 3 } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": [&tests, "git grep"],
    }));
    ws.write("src/calc.rs", "one\n");
    ws.commit("initial");
    let order = |id: &str| json!({ "id": id, "goal": "Add Sum", "write_scope": [format!("{id}/**")], "checks": [CHECK] });
    ws.write(
        "plan.json",
        &json!({ "orders": [order("a"), order("b"), order("c")] }).to_string(),
    );

    run_cli(
        &["plan", "run", "plan.json", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    let store = JobStore::new(&ws.repo);
    let mut tries = 0;
    for job in store.list().unwrap() {
        let events = std::fs::read_to_string(store.paths(&job.id).events).unwrap();
        tries += events.matches("\"first_job\"").count();
    }
    assert_eq!(tries, 1);
}

/// hono: 8 of its 6,931 tests are about what it publishes, so they need it built. Whoever does as they're told isn't sent on
/// with a build that nobody has tried.
#[test]
fn what_needs_a_build_is_said_and_tried_once_its_allowed() {
    let config = OrkConfig::default();
    let failed = |tail: &str| CheckResult {
        cmd: "pnpm test".into(),
        exit: 1,
        seconds: 9.0,
        tail: tail.into(),
    };
    for tail in ["Tests  8 failed | 6923 passed (6931)", "Cannot find module"] {
        let why = ready::stopped(&failed(tail), &config, Some("pnpm run build"));
        assert!(
            why.contains(r#"ork init --allow "pnpm run build""#),
            "{why}"
        );
        assert!(
            why.contains("both checks, in this order: `pnpm run build`, `pnpm test`"),
            "{why}"
        );

        let mut tried = Tried::new(&config, &failed(tail));
        tried.stopped = true;
        let checks = ["pnpm test".to_string()];
        let next = |tried: &Tried, can_build| {
            let known = match tried.works() {
                true => Ready::Yes(tried.clone()),
                false => Ready::No(tried.clone()),
            };
            ready::next(&known, &checks, |_| false, can_build)
        };
        assert_eq!(next(&tried, false), Next::GoOn(tried.clone()));
        assert_eq!(next(&tried, true), Next::Try);
        // It was built then, and that didn't help.
        tried.built = true;
        assert_eq!(next(&tried, true), Next::GoOn(tried.clone()));
    }
}

#[test]
fn how_many_passed_is_read_from_what_the_runner_says() {
    for (said, passed, failed) in [
        (A_FEW_RED, 2500, 4),
        ("Tests:       1 failed, 5 passed, 6 total", 5, 1),
        ("=== 3 failed, 120 passed, 2 warnings in 2.31s ===", 120, 3),
        (
            "test result: FAILED. 10 passed; 2 failed; 1 ignored; 0 measured",
            10,
            2,
        ),
        ("  12 passing (1s)\n  3 failing", 12, 3),
        (
            "Failed!  - Failed:     1, Passed:    10, Skipped:     0, Total:    11",
            10,
            1,
        ),
        ("Tests run: 10, Failures: 1, Errors: 2, Skipped: 0", 7, 3),
        ("10 examples, 2 failures", 8, 2),
        (
            "10 runs, 20 assertions, 1 failures, 0 errors, 0 skips",
            9,
            1,
        ),
        (
            "ok  \tex.com/a\t0.1s\nFAIL\tex.com/b\t0.2s\nok  \tex.com/c\t(cached)",
            2,
            1,
        ),
    ] {
        assert_eq!(
            Counted::read(said),
            Some(Counted { passed, failed }),
            "{said}"
        );
    }
    for nothing in [
        "error[E0425]: cannot find value",
        "2 errors generated.",
        "Test Suites: 1 failed, 1 total",
        "Permission denied",
        "",
    ] {
        assert_eq!(Counted::read(nothing), None, "{nothing}");
    }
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

    // Nor does the next one wait for it again.
    let (_, events) = job(&ws).await;

    assert_eq!(warned(&events, "first_job"), None);
}

/// One order's own check that hangs says nothing about the plan's others: they try the project's tests themselves.
#[tokio::test]
async fn an_order_isnt_stopped_for_a_check_that_only_another_one_has() {
    let hangs = format!("{} lock tests.lock 30", env!("CARGO_BIN_EXE_ork-testtool"));
    let server = FakeModelServer::start(adds_sum(1)).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": [TESTS, "git grep", &hangs],
        "defaults": { "check_timeout_seconds": 1 },
    }));
    ws.write("src/calc.rs", "one\n");
    ws.write("test.txt", "ready\n");
    ws.write(".gitignore", "tests.lock\n");
    ws.commit("initial");
    let order = |id: &str, check: &str| json!({ "id": id, "goal": "Add Sum", "write_scope": ["src/**"], "checks": [check] });
    let plan = json!({ "orders": [order("a", &hangs), order("b", CHECK)] });
    ws.write("plan.json", &plan.to_string());

    let args = ["plan", "run", "plan.json", "--json"];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let result = json_lines(&out.stdout).pop().unwrap();
    let orders = &result["data"]["plan"]["orders"];
    assert_eq!(orders[0]["status"], "held", "{result:#}");
    assert_eq!(orders[1]["status"], "merged", "{result:#}");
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

/// An order that builds the project first hears how its tests do after that, not how they did without it.
#[tokio::test]
async fn an_order_that_builds_first_hears_what_fails_after_the_build() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = Workspace::new(&server.base_url(), &["npm test", "npm run build"]);
    if orkestr8r::process::find("npm", &ws.env, &ws.repo).is_none() {
        assert!(ws.env.get("CI").is_none(), "GitHub's machines have npm");
        return;
    }
    ws.write(".gitignore", "dist/\n");
    ws.write(
        "package.json",
        r#"{"scripts": {"test": "node test.js", "build": "node build.js"}}"#,
    );
    ws.write("build.js", "require('fs').mkdirSync('dist');");
    ws.write(
        "test.js",
        "const red = require('fs').existsSync('dist') ? 1 : 8;\n\
         console.log(`Tests  ${red} failed | ${200 - red} passed (200)`);\nprocess.exit(1);\n",
    );
    ws.write("src/calc.rs", "one\n");
    ws.commit("initial");
    let args = [
        "run",
        "--goal",
        "Add Sum",
        "--scope",
        "src/**",
        "--check",
        "npm run build",
        "--check",
        "npm test",
        "--json",
    ];

    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let events = json_lines(&out.stdout);
    let why = events.last().unwrap()["error"].as_str().unwrap();
    assert!(why.contains("1 of 200 tests"), "{why}");
    assert!(server.requests().is_empty());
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
