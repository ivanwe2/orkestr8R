//! The escalation ladder (v0.3 T04): a failed job whose order says `escalate` starts again on its
//! role's `escalate_to`; `ork run` and `ork wait` follow it to the last rung.

use orkestr8r::cli::exit;
use orkestr8r::config::OrkConfig;
use orkestr8r::escalation::{Climb, decide, next_order};
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::{Order, Report};
use serde_json::{Value, json};

use crate::support::cli::run_cli;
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

/// Says it's done without doing anything: its check fails.
fn lazy() -> Script {
    Script::new().tool_call(
        "finish",
        json!({ "summary": "done", "open_questions": ["Where does Sum go?"] }),
    )
}

/// `grunt` climbs to `merc`; each on its own fake server (one script serves one job).
async fn workspace(grunt: Script, merc: Script) -> (Workspace, FakeModelServer, FakeModelServer) {
    let first = FakeModelServer::start(grunt).await;
    let second = FakeModelServer::start(merc).await;
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": first.base_url() },
            "cloud": { "url": second.base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "small", "escalate_to": "merc" },
            "merc": { "server": "cloud", "model": "big" },
        },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    (ws, first, second)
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
        "--max-repairs",
        "0",
        "--max-cost",
        "0.1",
        "--json",
    ];
    args.extend(extra);
    args
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_job_climbs_and_run_and_wait_follow_it() {
    let (ws, _grunt, _merc) = workspace(lazy(), passing()).await;

    let out = run_cli(&run_args(&["--escalate"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    let escalated = events
        .iter()
        .find(|e| e["event"] == "escalated")
        .unwrap_or_else(|| panic!("no escalated event: {}", out.stdout));
    let from = escalated["from"].as_str().unwrap().to_string();
    let to = escalated["to"].as_str().unwrap().to_string();
    assert_eq!(escalated["role"], "merc");
    assert!(
        escalated["reason"]
            .as_str()
            .unwrap()
            .starts_with("failed_checks"),
        "{escalated}"
    );

    // `ork run` ends with the last rung's result.
    let result = events.last().unwrap();
    assert_eq!(result["status"], "passed", "{result}");
    assert_eq!(result["job"], to.as_str());
    assert_eq!(result["data"]["escalated"], json!([to]));

    // `ork wait` on the first job follows the ladder too.
    let out = run_cli(&["wait", &from, "--json"], &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "passed", "{result}");
    assert_eq!(result["data"]["escalated"], json!([to]));

    // The two jobs are linked, and the next rung knows about the first attempt.
    let store = JobStore::new(&ws.repo);
    let (old, new) = (store.load(&from).unwrap(), store.load(&to).unwrap());
    assert_eq!(old.escalated_to.as_deref(), Some(to.as_str()));
    assert_eq!(new.escalated_from.as_deref(), Some(from.as_str()));
    assert_eq!(new.role.as_deref(), Some("merc"));
    assert_eq!(
        new.base_sha, old.base_sha,
        "a fresh start from the same base"
    );
    let order = store.load_order(&to).unwrap();
    let context = order.context.unwrap();
    assert!(
        context.contains(&format!(
            "A previous attempt (role grunt, job {from}) ended failed_checks"
        )),
        "{context}"
    );
    assert!(context.contains("Where does Sum go?"), "{context}");
    assert_eq!(
        order.max_cost, None,
        "the new role's budget, not the old order's"
    );
    // Both jobs' events have the climb.
    for id in [&from, &to] {
        let text = std::fs::read_to_string(store.paths(id).events).unwrap();
        assert!(text.contains(r#""event":"escalated""#), "{id}: {text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_climb_without_escalate() {
    let (ws, _grunt, _merc) = workspace(lazy(), passing()).await;

    let out = run_cli(&run_args(&[]), &ws.repo, ws.env.clone()).await;

    assert_eq!(
        out.code,
        exit::CHECKS_FAILED,
        "{}{}",
        out.stdout,
        out.stderr
    );
    let events = json_lines(&out.stdout);
    assert!(
        !events.iter().any(|e| e["event"] == "escalated"),
        "{}",
        out.stdout
    );
    let job = events.last().unwrap()["job"].as_str().unwrap().to_string();
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().escalated_to,
        None
    );
}

/// Changes a file, but not the one the check looks at: the check fails as it does on the base.
fn beside_the_point() -> Script {
    Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "src/notes.rs", "content": "// notes\n" }),
        )
        .tool_call("finish", json!({ "summary": "done" }))
}

#[tokio::test(flavor = "multi_thread")]
async fn no_climb_when_the_change_made_no_difference_to_the_failing_check() {
    // The v0.5 dogfood's case (#161): the check fails on the base commit the same way, though the
    // job changed files: the environment or the check, which a stronger model can't fix.
    let (ws, _grunt, _merc) = workspace(beside_the_point(), passing()).await;

    let out = run_cli(&run_args(&["--escalate"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(
        out.code,
        exit::CHECKS_FAILED,
        "{}{}",
        out.stdout,
        out.stderr
    );
    let events = json_lines(&out.stdout);
    assert!(
        !events.iter().any(|e| e["event"] == "escalated"),
        "{}",
        out.stdout
    );
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "warning" && e["code"] == "escalation_skipped"),
        "{}",
        out.stdout
    );
    let job = events.last().unwrap()["job"].as_str().unwrap().to_string();
    let report = JobStore::new(&ws.repo).load_report(&job).unwrap().unwrap();
    assert!(report.failing_alike, "{report:?}");
    assert_eq!(report.failing_before, [CHECK]);
}

// --- the rule ------------------------------------------------------------------------------------

#[test]
fn a_change_that_made_no_difference_holds_the_climb_back() {
    let mut failed = report("failed_checks", None);
    failed.failing_before = vec![CHECK.to_string()];
    failed.failing_alike = true;
    assert_eq!(decide(&order(true, "grunt"), &failed, &config(1), 0), None);
    // giving up isn't held back by it
    let mut gave_up = report("gave_up", Some("max_turns"));
    gave_up.failing_alike = true;
    assert!(decide(&order(true, "grunt"), &gave_up, &config(1), 0).is_some());
}

#[test]
fn two_runs_fail_alike_when_only_numbers_and_names_with_digits_differ() {
    use orkestr8r::checks::alike;
    use orkestr8r::orders::CheckResult;
    let result = |exit: i32, tail: &str| CheckResult {
        cmd: "cargo fmt --check".into(),
        exit,
        seconds: 0.2,
        tail: tail.into(),
    };
    // The dogfood's rustup failure, twice: a random temp file name and a time differ.
    let base = result(
        1,
        "info: syncing channel updates\nerror: could not download to '/usr/local/rustup/tmp/tra3n9z96c43jvj0_file'\nfinished in 0.24s\n",
    );
    let job = result(
        1,
        "info: syncing channel updates\nerror: could not download to '/usr/local/rustup/tmp/qk1x0p8m2b7c5d4_file'\nfinished in 0.31s\n",
    );
    assert!(alike(&base, &job));
    // A different failing test is a different failure, whatever the counts.
    let one = result(
        101,
        "failures:\n    stats::old_test\ntest result: FAILED. 37 passed; 1 failed\n",
    );
    let two = result(
        101,
        "failures:\n    stats::new_test\ntest result: FAILED. 37 passed; 1 failed\n",
    );
    assert!(!alike(&one, &two));
    // A different exit code too.
    assert!(!alike(&base, &result(2, &base.tail)));
}

fn config(max_escalations: u32) -> OrkConfig {
    serde_json::from_value(json!({
        "servers": { "box": { "url": "http://box/v1" } },
        "roles": {
            "grunt": { "server": "box", "model": "small", "escalate_to": "merc" },
            "merc": { "server": "box", "model": "big" },
        },
        "defaults": { "max_escalations": max_escalations },
    }))
    .unwrap()
}

fn order(escalate: bool, role: &str) -> Order {
    serde_json::from_value(json!({
        "goal": "Add Sum",
        "context": "Use i32.",
        "role": role,
        "escalate": escalate,
        "max_cost": 0.1,
    }))
    .unwrap()
}

fn report(status: &str, reason: Option<&str>) -> Report {
    let mut report: Value = json!({
        "job": "a1b2", "status": status, "summary": "", "files_changed": [],
        "checks": [{ "cmd": CHECK, "exit": 1, "seconds": 0.1, "tail": "" }],
        "repairs_used": 0, "turns": 3, "tokens": { "in": 10, "out": 5 }, "model": "small",
        "branch": "ork/a1b2", "open_questions": ["Which file?"],
    });
    if let Some(reason) = reason {
        report["reason"] = json!(reason);
    }
    serde_json::from_value(report).unwrap()
}

#[test]
fn it_climbs_on_failed_checks_and_on_giving_up() {
    let config = config(1);
    assert_eq!(
        decide(
            &order(true, "grunt"),
            &report("gave_up", Some("max_turns")),
            &config,
            0
        ),
        Some(Climb {
            role: "merc".into(),
            reason: "gave_up: max_turns".into()
        })
    );
    let climb = decide(
        &order(true, "grunt"),
        &report("failed_checks", None),
        &config,
        0,
    );
    assert_eq!(climb.map(|c| c.reason), Some("failed_checks".into()));
}

#[test]
fn a_check_failing_on_the_base_doesnt_hold_it_back() {
    // How most feature orders start: the check for the new code fails until the code exists.
    let mut failed = report("failed_checks", None);
    failed.failing_before = vec![CHECK.to_string()];
    assert!(decide(&order(true, "grunt"), &failed, &config(1), 0).is_some());
}

#[test]
fn it_stays_put_otherwise() {
    let config = config(1);
    let failed = report("failed_checks", None);
    // the order didn't ask
    assert_eq!(decide(&order(false, "grunt"), &failed, &config, 0), None);
    // an error is infrastructure; a pass needs nothing
    assert_eq!(
        decide(
            &order(true, "grunt"),
            &report("error", Some("server down")),
            &config,
            0
        ),
        None
    );
    assert_eq!(
        decide(&order(true, "grunt"), &report("passed", None), &config, 0),
        None
    );
    // the role has no next rung
    assert_eq!(decide(&order(true, "merc"), &failed, &config, 0), None);
    // it already climbed max_escalations times
    assert_eq!(decide(&order(true, "grunt"), &failed, &config, 1), None);
    assert!(decide(&order(true, "grunt"), &failed, &self::config(2), 1).is_some());
    assert_eq!(
        decide(&order(true, "grunt"), &failed, &self::config(0), 0),
        None
    );
}

#[test]
fn the_next_order_tells_of_the_attempt_and_drops_the_budget() {
    let old = order(true, "grunt");
    let job: orkestr8r::jobs::JobState = serde_json::from_value(json!({
        "id": "a1b2", "status": "failed_checks", "goal": "Add Sum", "base_sha": "abc123",
        "branch": "ork/a1b2", "worktree": ".ork/worktrees/a1b2",
        "created_at": "2026-12-06T10:00:00Z", "updated_at": "2026-12-06T10:01:00Z",
    }))
    .unwrap();
    let climb = Climb {
        role: "merc".into(),
        reason: "failed_checks".into(),
    };

    let next = next_order(&old, &job, &report("failed_checks", None), &climb);

    assert_eq!(next.role.as_deref(), Some("merc"));
    assert_eq!(next.max_cost, None);
    assert!(
        next.escalate,
        "a later rung may climb again, up to max_escalations"
    );
    assert_eq!(
        next.context.as_deref(),
        Some(
            "Use i32.\n\nA previous attempt (role grunt, job a1b2) ended failed_checks. Its open questions: Which file?"
        )
    );
}

// --- v0.4 T05: climbing by strength ---------------------------------------------------------

use crate::support::fake_openrouter::FakeOpenRouter;

/// Three local roles in a pool: `grunt` and `twin` score 25 (the 35B), `max` 43; each on its own
/// fake server (`max_url` overrides max's, to have it down). `grunt` gets `grunt_extra`'s keys.
async fn pool_workspace(
    grunt: Script,
    twin: Script,
    max: Script,
    grunt_extra: Value,
    max_down: bool,
) -> (
    Workspace,
    Vec<FakeModelServer>,
    FakeOpenRouter,
    orkestr8r::env::Env,
) {
    let servers = vec![
        FakeModelServer::with_models(grunt, &["small"]).await,
        FakeModelServer::with_models(twin, &["small-twin"]).await,
        FakeModelServer::with_models(max, &["big"]).await,
    ];
    let prices = FakeOpenRouter::start(false).await;
    let mut grunt_role =
        json!({ "server": "box", "model": "small", "benchmark": "qwen/qwen4-35b-a3b" });
    for (key, value) in grunt_extra.as_object().unwrap() {
        grunt_role[key] = value.clone();
    }
    let max_url = if max_down {
        "http://127.0.0.1:1/v1".to_string()
    } else {
        servers[2].base_url()
    };
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": servers[0].base_url() },
            "box2": { "url": servers[1].base_url() },
            "box3": { "url": max_url },
        },
        "roles": {
            "grunt": grunt_role,
            "twin": { "server": "box2", "model": "small-twin", "benchmark": "qwen/qwen4-35b-a3b" },
            "max": { "server": "box3", "model": "big", "benchmark": "qwen/qwen4-max" },
        },
        "routing": { "pool": ["grunt", "twin", "max"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    let env = ws
        .env
        .clone()
        .with("ORK_OPENROUTER_URL", prices.url.clone())
        .with("OPENROUTER_API_KEY", "k");
    (ws, servers, prices, env)
}

fn escalated(stdout: &str) -> Option<Value> {
    json_lines(stdout)
        .into_iter()
        .find(|e| e["event"] == "escalated")
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_pool_a_failed_job_climbs_past_its_twin_to_a_stronger_role() {
    let (ws, _servers, _prices, env) =
        pool_workspace(lazy(), passing(), passing(), json!({}), false).await;

    let out = run_cli(&run_args(&["--escalate", "--role", "grunt"]), &ws.repo, env).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let climb = escalated(&out.stdout).unwrap_or_else(|| panic!("no climb: {}", out.stdout));
    assert_eq!(climb["role"], "max", "the twin is as strong: not a rung");
    assert!(
        climb["reason"]
            .as_str()
            .unwrap()
            .contains("stronger: 25 → 43"),
        "{climb}"
    );
    assert_eq!(json_lines(&out.stdout).last().unwrap()["status"], "passed");
}

#[tokio::test(flavor = "multi_thread")]
async fn escalate_to_wins_over_strength() {
    let (ws, _servers, _prices, env) = pool_workspace(
        lazy(),
        passing(),
        passing(),
        json!({ "escalate_to": "twin" }),
        false,
    )
    .await;

    let out = run_cli(&run_args(&["--escalate", "--role", "grunt"]), &ws.repo, env).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    assert_eq!(escalated(&out.stdout).unwrap()["role"], "twin");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_role_with_no_strength_climbs_only_by_escalate_to() {
    let (ws, _servers, _prices, env) = pool_workspace(
        lazy(),
        passing(),
        passing(),
        json!({ "benchmark": null }),
        false,
    )
    .await;

    let out = run_cli(&run_args(&["--escalate", "--role", "grunt"]), &ws.repo, env).await;

    assert_eq!(
        out.code,
        exit::CHECKS_FAILED,
        "{}{}",
        out.stdout,
        out.stderr
    );
    assert!(escalated(&out.stdout).is_none(), "{}", out.stdout);
    assert!(
        json_lines(&out.stdout)
            .iter()
            .any(|e| e["code"] == "no_climb"),
        "{}",
        out.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_stronger_up_means_no_climb() {
    let (ws, _servers, _prices, env) =
        pool_workspace(lazy(), passing(), passing(), json!({}), true).await;

    let out = run_cli(&run_args(&["--escalate", "--role", "grunt"]), &ws.repo, env).await;

    assert_eq!(
        out.code,
        exit::CHECKS_FAILED,
        "{}{}",
        out.stdout,
        out.stderr
    );
    assert!(escalated(&out.stdout).is_none(), "{}", out.stdout);
    assert!(
        json_lines(&out.stdout)
            .iter()
            .any(|e| e["code"] == "no_climb"),
        "{}",
        out.stdout
    );
}
