use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use serde_json::{Value, json};

use crate::support::cli::{run_cli, run_cli_stdin};
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn add_sum() -> Value {
    json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" })
}

/// A workspace whose repo has one commit holding src/calc.rs.
fn workspace(server: &FakeModelServer) -> Workspace {
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws
}

fn run_args<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/**",
        "--check",
        CHECK,
    ];
    args.extend_from_slice(extra);
    args
}

#[tokio::test]
async fn a_passing_run_streams_json_from_start_to_result() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = workspace(&server);

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    assert_eq!(events[0]["event"], "start");
    let job = events[0]["job"].as_str().unwrap().to_string();
    assert_eq!(events[0]["branch"], format!("ork/{job}"));
    assert_eq!(events[0]["worktree"], format!(".ork/worktrees/{job}"));
    assert_eq!(events[0]["model"], "fake-model");
    assert_eq!(events[0]["server"], "box");
    let result = events.last().unwrap();
    assert_eq!(result["event"], "result");
    assert_eq!(result["status"], "passed");
    assert_eq!(result["exit_code"], 0);
    assert_eq!(result["job"], job);
    assert_eq!(result["report"]["summary"], "Added Sum");
    assert_eq!(
        result["report"]["files_changed"],
        json!([{ "path": "src/calc.rs", "added": 2, "removed": 0 }])
    );
    assert_eq!(result["report"]["checks"][0]["exit"], 0);

    // the job's files, and its events log from start to result
    let job_dir = ws.repo.join(".ork/jobs").join(&job);
    assert!(
        ws.repo
            .join(".ork/worktrees")
            .join(&job)
            .join("src/calc.rs")
            .is_file(),
        "the worktree is kept"
    );
    let logged = json_lines(&std::fs::read_to_string(job_dir.join("events.jsonl")).unwrap());
    assert_eq!(logged.first().unwrap()["event"], "start");
    assert_eq!(logged.last().unwrap()["event"], "result");
    assert!(job_dir.join("report.json").is_file() && job_dir.join("transcript.jsonl").is_file());
    // .ork/ stays out of git status
    let exclude = std::fs::read_to_string(ws.repo.join(".git/info/exclude")).unwrap();
    assert!(exclude.lines().any(|l| l == ".ork/"));
}

#[tokio::test]
async fn failing_checks_exit_4() {
    let server =
        FakeModelServer::start(Script::new().tool_call("finish", json!({ "summary": "Done" })))
            .await;
    let ws = workspace(&server);

    let out = run_cli(
        &run_args(&["--max-repairs", "0", "--json"]),
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::CHECKS_FAILED, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "failed_checks");
    assert_eq!(result["report"]["reason"], format!("{CHECK} exited 1"));
}

#[tokio::test]
async fn an_invalid_order_exits_1_with_every_problem() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);

    let out = run_cli(
        &[
            "run",
            "--path",
            "missing.rs",
            "--check",
            "rm -rf src",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR);
    let result = json_lines(&out.stdout).pop().unwrap();
    let error = result["error"].as_str().unwrap();
    for problem in [
        "goal: required",
        "write_scope: required",
        "paths: missing.rs not found",
        "checks: rm -rf src: refused",
    ] {
        assert!(error.contains(problem), "{problem:?} not in {error}");
    }
    assert!(server.requests().is_empty(), "nothing ran");
    assert!(!ws.repo.join(".ork/jobs").exists(), "no job was made");
}

#[tokio::test]
async fn flags_override_the_order_file() {
    let server = FakeModelServer::start(
        Script::new().tool_call("read_file", json!({ "path": "src/calc.rs" })),
    )
    .await;
    let ws = workspace(&server);
    let file = ws.dir().join("order.json");
    let order = json!({
        "goal": "From the file",
        "write_scope": ["src/**"],
        "checks": [CHECK],
        "max_turns": 30
    });
    std::fs::write(&file, order.to_string()).unwrap();
    let file = file.display().to_string();

    let out = run_cli(
        &[
            "run",
            &file,
            "--goal",
            "From the flag",
            "--max-turns",
            "1",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::CHECKS_FAILED, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "gave_up");
    assert_eq!(result["report"]["reason"], "max_turns");
    assert_eq!(result["report"]["turns"], 1);
    let first_message = server.requests()[0]["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        first_message.starts_with("## Goal\nFrom the flag\n"),
        "{first_message}"
    );
    assert!(first_message.contains(CHECK), "the file's checks are kept");
}

#[tokio::test]
async fn a_dirty_checkout_with_base_head_is_a_warning_after_start() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "ok" })),
    )
    .await;
    let ws = workspace(&server);
    ws.write("notes.txt", "not committed\n");

    let out = run_cli(
        &run_args(&["--json", "--base", "head"]),
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let events = json_lines(&out.stdout);
    assert_eq!(events[0]["event"], "start");
    assert_eq!(events[1]["event"], "warning");
    assert_eq!(events[1]["code"], "dirty_checkout");
}

/// The repo's `ork.json` puts a role of yours on another model: whoever starts a job or a plan on it is told, and nobody else.
#[tokio::test]
async fn a_role_that_the_repo_changed_is_said_where_its_used() {
    let finish = |script: Script| script.tool_call("finish", json!({ "summary": "Done" }));
    let mut script = finish(finish(Script::new())).text("It adds.");
    for _ in 0..3 {
        script = finish(script.tool_call("edit_file", add_sum()));
    }
    let server = FakeModelServer::start(script).await;
    let mut ws = workspace(&server);
    let own = ws.dir().join("config/orkestr8r/ork.json");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    let mut config: Value =
        serde_json::from_str(&std::fs::read_to_string(&ws.config_path).unwrap()).unwrap();
    config["roles"]["other"] = json!({ "server": "box", "model": "fake-model" });
    std::fs::write(&own, config.to_string()).unwrap();
    ws.env = ws.env.clone().without("ORK_CONFIG");
    ws.write(
        "ork.json",
        r#"{ "roles": { "grunt": { "model": "dear" } } }"#,
    );
    ws.commit("ork.json");
    let said = |stdout: &str| {
        let events = json_lines(stdout);
        let warnings = events.iter().filter(|e| e["code"] == "role_changed");
        let messages = warnings.map(|e| e["message"].as_str().unwrap().to_string());
        messages.collect::<Vec<_>>()
    };

    let ask = ["run", "--goal", "Look", "--readonly", "--json"];
    let out = run_cli(&ask, &ws.repo, ws.env.clone()).await;
    let messages = said(&out.stdout);
    assert_eq!(messages.len(), 1, "{}", out.stdout);
    assert!(messages[0].starts_with("roles.grunt: "), "{messages:?}");

    let other = [&ask[..], &["--role", "other"]].concat();
    let out = run_cli(&other, &ws.repo, ws.env.clone()).await;
    assert!(said(&out.stdout).is_empty(), "{}", out.stdout);

    let about = ["ask", "What does it do?", "--path", "src/calc.rs", "--json"];
    let out = run_cli(&about, &ws.repo, ws.env.clone()).await;
    assert_eq!(said(&out.stdout).len(), 1, "{}", out.stdout);

    for (role, times) in [(json!(null), 1), (json!("grunt"), 1), (json!("other"), 0)] {
        let order = json!({
            "id": "a", "goal": "Add Sum", "write_scope": ["src/**"], "checks": [CHECK], "role": role
        });
        let plan = ws.dir().join("plan.json");
        std::fs::write(&plan, json!({ "orders": [order] }).to_string()).unwrap();
        let run = ["plan", "run", plan.to_str().unwrap(), "--json"];
        let out = run_cli(&run, &ws.repo, ws.env.clone()).await;
        assert_eq!(said(&out.stdout).len(), times, "{role}: {}", out.stdout);
    }
}

#[tokio::test]
async fn people_get_progress_on_stderr_and_the_report_on_stdout() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = workspace(&server);

    let out = run_cli(&run_args(&[]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    let job = lines[0].split(" · ").nth(1).unwrap();
    assert_eq!(
        lines,
        [
            format!("passed · {job} · ork/{job}").as_str(),
            "Added Sum",
            "src/calc.rs  +2 -0",
            format!("✓ {CHECK}").as_str(),
            format!("next: ork diff {job} · ork apply {job} · ork discard {job}").as_str(),
        ]
    );
    assert!(
        out.stderr.starts_with(&format!(
            "ork run {job} · grunt fake-model on box · .ork/worktrees/{job}\n"
        )),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.contains("  t1  edit_file src/calc.rs   ok"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr.contains(&format!("  ✓ {CHECK}")),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr
            .contains("passed · 2 turns · 0 repairs · 200 in / 40 out · 1 tool call"),
        "{}",
        out.stderr
    );
}

#[tokio::test]
async fn outside_a_repository_it_is_an_error() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let outside = ws.dir().join("not-a-repo");
    std::fs::create_dir_all(&outside).unwrap();

    let out = run_cli(&run_args(&[]), &outside, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    assert!(
        out.stderr.contains("not inside a git repository"),
        "{}",
        out.stderr
    );
}

#[tokio::test]
async fn an_order_on_stdin_needs_no_quoting() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = workspace(&server);
    let order = json!({
        "goal": "Add Sum to src/calc.rs, \"quoted\", with $dollars and `backticks`",
        "write_scope": ["src/**"],
        "checks": [CHECK]
    });

    let out = run_cli_stdin(
        &["run", "-", "--json"],
        &ws.repo,
        ws.env.clone(),
        &order.to_string(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    assert_eq!(json_lines(&out.stdout).last().unwrap()["status"], "passed");

    let bad = run_cli_stdin(&["run", "-", "--json"], &ws.repo, ws.env.clone(), "{ nope").await;
    assert_eq!(bad.code, exit::ERROR);
    let error = json_lines(&bad.stdout).pop().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(error.contains("stdin is not a valid order"), "{error}");
}

#[tokio::test]
async fn path_flags_work_from_a_subdirectory() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = workspace(&server);
    let subdir = ws.repo.join("src");

    let out = run_cli(
        &run_args(&["--path", "calc.rs", "--json"]),
        &subdir,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    let job = json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();
    let order = JobStore::new(&ws.repo).load_order(&job).unwrap();
    assert_eq!(
        order.paths,
        ["src/calc.rs"],
        "stored relative to the repo root"
    );
}

#[tokio::test]
async fn a_check_whose_program_is_missing_is_refused_before_the_run() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = Workspace::new(&server.base_url(), &["git grep", "no-such-tool-xyz"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");

    let out = run_cli(
        &[
            "run",
            "--goal",
            "Add Sum",
            "--scope",
            "src/**",
            "--check",
            "no-such-tool-xyz test",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR);
    let error = json_lines(&out.stdout).pop().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        error.contains("`no-such-tool-xyz` isn't on PATH"),
        "{error}"
    );
    assert!(server.requests().is_empty(), "no model time spent");
    assert!(!ws.repo.join(".ork/jobs").exists(), "no job made");
}

/// A Node folder with no node_modules in your checkout warns before the job starts, and not
/// when node_modules is there or `worktree.setup` has a command.
#[test]
fn a_node_folder_without_node_modules_is_a_warning() {
    use orkestr8r::cli::commands::run::not_installed_warning;
    use orkestr8r::config::{OrkConfig, SandboxMode};
    let dir = tempfile::tempdir().unwrap();
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    let package = r#"{ "devDependencies": { "vitest": "^1" } }"#;
    std::fs::write(web.join("package.json"), package).unwrap();
    let checks = [
        "cargo test".to_string(),
        "npm test --prefix web".to_string(),
    ];
    let config = OrkConfig::default();

    let warning = not_installed_warning(dir.path(), &config, &checks).unwrap();
    assert!(
        warning
            .starts_with("web/ has a package.json and no node_modules, so `npm test --prefix web`"),
        "{warning}"
    );

    // The root's packages are its own: web/ says nothing about a check that runs in the root.
    let root_check = ["npm test".to_string()];
    assert!(not_installed_warning(dir.path(), &config, &root_check).is_none());
    let other_way = ["npm --prefix=./web/ test".to_string()];
    assert!(not_installed_warning(dir.path(), &config, &other_way).is_some());

    // Only folders of this repo are looked at.
    for elsewhere in [r"\\server\share", "../other", "/etc"] {
        let check = [format!("npm --prefix {elsewhere} test")];
        assert!(
            not_installed_warning(dir.path(), &config, &check).is_none(),
            "{elsewhere}"
        );
    }

    // Nothing to say: no check that needs it, a container of its own, a setup command.
    assert!(not_installed_warning(dir.path(), &config, &checks[..1]).is_none());
    let mut docker = config.clone();
    docker.sandbox.mode = SandboxMode::Docker;
    assert!(not_installed_warning(dir.path(), &docker, &checks).is_none());
    let mut setup = config.clone();
    setup.worktree.setup = vec!["npm ci --prefix web".into()];
    assert!(not_installed_warning(dir.path(), &setup, &checks).is_none());
    std::fs::create_dir(web.join("node_modules")).unwrap();
    assert!(not_installed_warning(dir.path(), &config, &checks).is_none());
}

#[tokio::test]
async fn a_run_keeps_a_heartbeat() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = workspace(&server);

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let job = json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();
    let store = JobStore::new(&ws.repo);
    let beat = std::fs::read_to_string(store.paths(&job).heartbeat).unwrap();
    assert!(
        chrono::DateTime::parse_from_rfc3339(beat.trim()).is_ok(),
        "{beat}"
    );
    assert_eq!(
        store.load(&job).unwrap().status,
        orkestr8r::orders::JobStatus::Passed
    );
}

/// Two servers: the grunt on `a`, a goblin on `b`.
fn two_roles(a: &FakeModelServer, b: &FakeModelServer) -> Workspace {
    let ws = Workspace::with_config(json!({
        "servers": { "a": { "url": a.base_url() }, "b": { "url": b.base_url() } },
        "roles": {
            "grunt": { "server": "a", "model": "model-a" },
            "goblin": { "server": "b", "model": "model-b" }
        },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws
}

#[tokio::test]
async fn role_picks_the_model_and_server_that_run_the_order() {
    let a = FakeModelServer::start(Script::new()).await;
    let b = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = two_roles(&a, &b);

    let out = run_cli(
        &run_args(&["--role", "goblin", "--kind", "feature", "--json"]),
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    assert!(
        a.requests().is_empty(),
        "nothing went to the grunt's server"
    );
    assert_eq!(b.requests().len(), 2);
    let events = json_lines(&out.stdout);
    assert_eq!(events[0]["role"], "goblin");
    assert_eq!(events[0]["model"], "model-b");
    assert_eq!(events.last().unwrap()["report"]["role"], "goblin");
    let job = events[0]["job"].as_str().unwrap().to_string();
    let store = JobStore::new(&ws.repo);
    let state = store.load(&job).unwrap();
    assert_eq!(
        (
            state.role.as_deref(),
            state.model.as_deref(),
            state.server.as_deref()
        ),
        (Some("goblin"), Some("model-b"), Some("b"))
    );
    assert_eq!(
        store.load_order(&job).unwrap().kind.as_deref(),
        Some("feature")
    );
}

/// No role has to be called `grunt`: the only one there is does the work, of an order and of a plan's.
#[tokio::test(flavor = "multi_thread")]
async fn one_role_by_any_name_does_the_work() {
    let adds = |script: Script| {
        let script = script.tool_call("edit_file", add_sum());
        script.tool_call("finish", json!({ "summary": "Added Sum" }))
    };
    let server = FakeModelServer::start(adds(adds(Script::new()))).await;
    let mut config = json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "fast": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git grep"],
    });
    let ws = Workspace::with_config(config.clone());
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    assert_eq!(events[0]["role"], "fast");
    assert_eq!(events.last().unwrap()["report"]["role"], "fast");

    let plan = json!({ "orders": [
        { "id": "sum", "goal": "Add Sum", "write_scope": ["src/**"], "checks": [CHECK] },
    ]});
    let path = ws.dir().join("plan.json");
    std::fs::write(&path, plan.to_string()).unwrap();
    let args = ["plan", "run", path.to_str().unwrap(), "--json"];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);

    // With a pool, an order that has a problem isn't told about a role that nobody named.
    config["roles"]["slow"] = config["roles"]["fast"].clone();
    config["routing"] = json!({ "pool": ["slow", "fast"] });
    std::fs::write(&ws.config_path, config.to_string()).unwrap();
    let bad = [
        "run", "--goal", "x", "--scope", "src/**", "--check", "rm x", "--json",
    ];
    let out = run_cli(&bad, &ws.repo, ws.env.clone()).await;
    let error = json_lines(&out.stdout).pop().unwrap()["error"].to_string();
    assert!(error.contains("rm x") && !error.contains("role"), "{error}");
}

#[tokio::test]
async fn an_unknown_role_or_kind_is_a_problem_with_the_order() {
    let a = FakeModelServer::start(Script::new()).await;
    let b = FakeModelServer::start(Script::new()).await;
    let ws = two_roles(&a, &b);

    let out = run_cli(
        &run_args(&["--role", "merc", "--kind", "magic", "--json"]),
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR);
    let error = json_lines(&out.stdout).pop().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        error.contains("role: \"merc\" isn't in roles (goblin, grunt)"),
        "{error}"
    );
    assert!(
        error.contains("kind: \"magic\" isn't one of test, fix"),
        "{error}"
    );
    assert!(!ws.repo.join(".ork/jobs").exists(), "no job made");
}

#[tokio::test]
async fn a_readonly_order_is_an_investigation_unless_it_says_otherwise() {
    let server = FakeModelServer::start(
        Script::new().tool_call("finish", json!({ "summary": "one() at src/calc.rs:1" })),
    )
    .await;
    let ws = workspace(&server);

    let out = run_cli(
        &["run", "--goal", "Which functions?", "--readonly", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let job = json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();
    let order = JobStore::new(&ws.repo).load_order(&job).unwrap();
    assert_eq!(order.kind.as_deref(), Some("investigate"));
    assert_eq!(
        order.role.as_deref(),
        Some("grunt"),
        "none was named: the usual one"
    );
}

/// What a command leaves outside the scope is in the change all the same (#298): the report says so. The model can take it away.
#[tokio::test]
async fn what_a_command_leaves_outside_the_scope_is_said_or_deleted() {
    let log = json!({ "command": "git log -1 --output=cover.txt" });
    let job = |script: Script| {
        script
            .tool_call("run", log.clone())
            .tool_call("edit_file", add_sum())
    };
    let done = |script: Script| script.tool_call("finish", json!({ "summary": "Added Sum" }));
    let clean = |script: Script| script.tool_call("delete_file", json!({ "path": "cover.txt" }));
    let script = done(clean(job(done(job(done(job(Script::new())))))));
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep", "git log"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(result["report"]["outside_scope"], json!(["cover.txt"]));
    let status = run_cli(
        &["status", result["job"].as_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let said = "outside its scope: cover.txt (by a command it ran, or by hand)";
    assert!(status.stdout.contains(said), "{}", status.stdout);

    let out = run_cli(&run_args(&[]), &ws.repo, ws.env.clone()).await;
    assert!(out.stdout.contains(said), "{}", out.stdout);

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(
        result["report"]["files_changed"].as_array().unwrap().len(),
        1
    );
    assert!(result["report"].get("outside_scope").is_none());
}

#[tokio::test]
async fn over_the_token_budget_the_run_gives_up_with_exit_4() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("read_file", json!({ "path": "src/calc.rs" }))
            .tool_call("read_file", json!({ "path": "src/calc.rs" }))
            .tool_call("read_file", json!({ "path": "src/calc.rs" })),
    )
    .await;
    let ws = workspace(&server);

    let out = run_cli(
        &run_args(&["--max-tokens", "300", "--json"]),
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::CHECKS_FAILED, "{}", out.stderr);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "gave_up");
    assert_eq!(result["report"]["reason"], "max_total_tokens");

    let zero = run_cli(
        &run_args(&["--max-tokens", "0", "--json"]),
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(zero.code, exit::ERROR);
}

#[tokio::test]
async fn a_role_with_thinking_off_says_so_in_every_request() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model", "thinking": false } },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    for request in server.requests() {
        assert_eq!(
            request["chat_template_kwargs"],
            json!({ "enable_thinking": false })
        );
    }
}

#[tokio::test]
async fn a_secret_file_cant_be_shown_to_the_grunt() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    ws.write(".env", "TOKEN=abc\n");

    let run = run_cli(
        &run_args(&["--path", ".env", "--json"]),
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(run.code, exit::ERROR);
    let error = json_lines(&run.stdout).pop().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(error.contains("paths: .env is a secret file"), "{error}");

    let ask = run_cli(
        &["ask", "What's in it?", "--path", ".env", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(ask.code, exit::ERROR);
    assert!(server.requests().is_empty(), "nothing sent to the model");
}

#[tokio::test]
async fn a_write_outside_the_scope_is_in_the_report() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call(
                "write_file",
                json!({ "path": "docs/stats.md", "content": "stats\n" }),
            )
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = workspace(&server);

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["report"]["refused_writes"], json!(["docs/stats.md"]));
    let job = result["job"].as_str().unwrap();
    let report =
        std::fs::read_to_string(ws.repo.join(".ork/jobs").join(job).join("report.json")).unwrap();
    let report: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["refused_writes"], json!(["docs/stats.md"]));

    // `ork status` shows it too.
    let status = run_cli(&["status", job], &ws.repo, ws.env.clone()).await;
    assert_eq!(status.code, exit::OK, "{}", status.stderr);
    assert!(
        status
            .stdout
            .contains("wanted to change, outside its scope: docs/stats.md"),
        "{}",
        status.stdout
    );
}

#[cfg(unix)]
#[tokio::test]
async fn ask_judges_a_link_by_where_it_leads() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    // A harmless-looking link inside the repo to a .env outside it.
    let outside = ws.dir().join(".env");
    std::fs::write(&outside, "TOKEN=abc\n").unwrap();
    std::os::unix::fs::symlink(&outside, ws.repo.join("notes.txt")).unwrap();

    let ask = run_cli(
        &["ask", "?", "--path", "notes.txt", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(ask.code, exit::ERROR);
    assert!(server.requests().is_empty(), "nothing sent to the model");
}
