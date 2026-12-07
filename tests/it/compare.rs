//! #80: `ork run` with several roles runs the same order on each, side by side: one job per
//! role, one base, one group.

use orkestr8r::cli::exit;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn passing_script() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

/// Two roles on two servers (each script serves one job: requests from two jobs on one script
/// would interleave).
async fn workspace() -> (Workspace, FakeModelServer, FakeModelServer) {
    let first = FakeModelServer::start(passing_script()).await;
    let second = FakeModelServer::start(passing_script()).await;
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": first.base_url() },
            "other_box": { "url": second.base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "fake-model" },
            "other": { "server": "other_box", "model": "other-model" },
        },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    (ws, first, second)
}

fn run_args<'a>(roles: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/**",
        "--check",
        CHECK,
        "--json",
    ];
    for role in roles {
        args.extend(["--role", role]);
    }
    args
}

#[tokio::test(flavor = "multi_thread")]
async fn two_roles_run_the_same_order_side_by_side_and_one_is_applied() {
    let (ws, _first, _second) = workspace().await;

    let out = run_cli(&run_args(&["grunt", "other"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    let starts: Vec<&Value> = events.iter().filter(|e| e["event"] == "start").collect();
    assert_eq!(starts.len(), 2, "{}", out.stdout);
    let result = events.last().unwrap();
    assert_eq!(result["status"], "queued");
    let jobs = result["data"]["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    let a = jobs[0]["id"].as_str().unwrap().to_string();
    let b = jobs[1]["id"].as_str().unwrap().to_string();
    // One base, one group (the first job's id), a role each.
    assert_eq!(jobs[0]["base_sha"], jobs[1]["base_sha"]);
    assert_eq!(result["data"]["group"], a.as_str());
    for job in jobs {
        assert_eq!(job["group"], a.as_str());
    }
    assert_eq!(
        (jobs[0]["role"].as_str(), jobs[1]["role"].as_str()),
        (Some("grunt"), Some("other"))
    );
    assert_eq!(
        (starts[0]["model"].as_str(), starts[1]["model"].as_str()),
        (Some("fake-model"), Some("other-model"))
    );

    let out = run_cli(
        &["wait", &a, &b, "--timeout", "60", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, exit::OK, "{}", out.stdout);

    // Applying one says nothing about its sibling: they change the same file by design.
    let out = run_cli(&["apply", &a, "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(
        !json_lines(&out.stdout)
            .iter()
            .any(|e| e["code"] == "scope_overlap"),
        "{}",
        out.stdout
    );
    let out = run_cli(&["discard", &b, "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stdout);
}

/// #109: `--wait` starts the comparison and waits for it in the same command, ending with `ork
/// wait`'s result.
#[tokio::test(flavor = "multi_thread")]
async fn a_comparison_with_wait_ends_with_every_jobs_result() {
    let (ws, _first, _second) = workspace().await;

    let mut args = run_args(&["grunt", "other"]);
    args.extend(["--wait", "--timeout", "60"]);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    let starts: Vec<&Value> = events.iter().filter(|e| e["event"] == "start").collect();
    assert_eq!(starts.len(), 2, "{}", out.stdout);
    let jobs = events.last().unwrap()["data"]["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{}", out.stdout);
    for job in jobs {
        assert_eq!(job["status"], "passed", "{}", out.stdout);
    }

    for start in &starts {
        let id = start["job"].as_str().unwrap();
        let out = run_cli(&["discard", id, "--json"], &ws.repo, ws.env.clone()).await;
        assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    }
}

#[tokio::test]
async fn wait_with_one_role_is_refused() {
    let (ws, _first, _second) = workspace().await;

    let mut args = run_args(&["grunt"]);
    args.push("--wait");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR, "{}{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    assert!(
        !events.iter().any(|e| e["event"] == "start"),
        "{}",
        out.stdout
    );
    assert!(
        events.last().unwrap()["error"]
            .as_str()
            .unwrap()
            .contains("--wait is for several roles"),
        "{}",
        out.stdout
    );
}

#[tokio::test]
async fn a_role_given_twice_or_unknown_starts_nothing() {
    let (ws, _first, _second) = workspace().await;

    let twice = run_cli(&run_args(&["grunt", "grunt"]), &ws.repo, ws.env.clone()).await;
    let unknown = run_cli(&run_args(&["grunt", "nope"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(twice.code, exit::ERROR);
    assert!(
        twice.stdout.contains("\\\"grunt\\\" is given twice"),
        "{}",
        twice.stdout
    );
    assert_eq!(unknown.code, exit::ERROR);
    assert!(
        unknown.stdout.contains("\\\"nope\\\" isn't in roles"),
        "{}",
        unknown.stdout
    );
    assert!(
        !ws.repo.join(".ork/jobs").exists()
            || std::fs::read_dir(ws.repo.join(".ork/jobs"))
                .unwrap()
                .next()
                .is_none()
    );
}
