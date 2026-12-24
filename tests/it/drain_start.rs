//! A job whose server is drained before it began: its worker takes another role from the pool
//! (src/work.rs), whoever started it. A command that names such a role is refused.

use orkestr8r::drain;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use orkestr8r::queue::{Queue, ticket_name};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::background::wait_until;
use crate::plans::{order, writes};
use crate::support::cli::{CliOutput, run_cli};
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

/// Two servers in the pool, a role on each: `grunt` on `box`, `b` on `other`.
pub(crate) async fn two_servers(grunt: Script, b: Script) -> (Workspace, Vec<FakeModelServer>) {
    let first = FakeModelServer::with_models(grunt, &["m0"]).await;
    let second = FakeModelServer::with_models(b, &["m1"]).await;
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": first.base_url() },
            "other": { "url": second.base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "m0" },
            "b": { "server": "other", "model": "m1" },
        },
        "routing": { "pool": ["grunt", "b"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/base.txt", "base\n");
    ws.commit("initial");
    (ws, vec![first, second])
}

pub(crate) async fn ork(ws: &Workspace, args: &[&str]) -> CliOutput {
    run_cli(args, &ws.repo, ws.env.clone()).await
}

/// The command's `result` event.
pub(crate) async fn result(ws: &Workspace, args: &[&str]) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    let out = ork(ws, &args).await;
    let last = json_lines(&out.stdout).pop();
    last.unwrap_or_else(|| panic!("{args:?}: {}{}", out.stdout, out.stderr))
}

/// Drains `box` by its marker, not by the command.
pub(crate) fn drain_box(ws: &Workspace, servers: &[FakeModelServer]) {
    drain::set_drained(&ws.dir().join("state"), &servers[0].base_url(), true).unwrap();
}

/// How `ork run` starts an order of `role` that writes `src/a.txt`.
pub(crate) fn run_args<'a>(role: &'a str, more: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["run", "--goal", "Write src/a.txt", "--scope", "src/a.txt"];
    args.extend(["--check", "git grep -q --untracked AAA -- src/a.txt"]);
    args.extend(["--role", role]);
    args.extend(more);
    args
}

fn events(ws: &Workspace, job: &str) -> Vec<Value> {
    let log = JobStore::new(&ws.repo).paths(job).events;
    json_lines(&std::fs::read_to_string(log).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_names_a_drained_role_is_refused() {
    let (ws, servers) = two_servers(Script::new(), Script::new()).await;
    drain_box(&ws, &servers);

    for args in [
        run_args("grunt", &[]),
        vec![
            "ask",
            "What is it?",
            "--path",
            "src/base.txt",
            "--role",
            "grunt",
        ],
        vec![
            "plan",
            "draft",
            "Do it",
            "--role",
            "b",
            "--check-role",
            "grunt",
        ],
    ] {
        let out = ork(&ws, &args).await;
        assert_eq!(out.code, 1, "{args:?}: {}{}", out.stdout, out.stderr);
        let said = format!("{}{}", out.stdout, out.stderr);
        assert!(said.contains("ork drain box --off"), "{args:?}: {said}");
    }

    assert!(JobStore::new(&ws.repo).list().unwrap().is_empty());
    assert!(servers.iter().all(|server| server.requests().is_empty()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plans_order_and_its_review_go_elsewhere() {
    // Both are named for the drained server's role; the other one does them.
    let findings = Script::new().tool_call(
        "finish",
        json!({ "summary": "Nothing.", "answer": { "findings": [], "checked": "src/a.txt" } }),
    );
    let (ws, servers) =
        two_servers(Script::new(), writes("src/a.txt", "AAA\n").then(findings)).await;
    drain_box(&ws, &servers);
    let plan = json!({
        "review": { "role": "grunt", "prove": false },
        "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
    });
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan.to_string()).unwrap();

    let done = result(&ws, &["plan", "run", file.to_str().unwrap()]).await;

    assert_eq!(done["status"], "done", "{done:#}");
    let a = &done["data"]["plan"]["orders"][0];
    assert_eq!(a["status"], "merged", "{a:#}");
    let store = JobStore::new(&ws.repo);
    for job in [&a["job"], &a["reviews"][0]] {
        let job = job.as_str().unwrap();
        let state = store.load(job).unwrap();
        assert_eq!(state.role.as_deref(), Some("b"), "{state:?}");
        assert_eq!(state.server.as_deref(), Some("other"));
        assert_eq!(state.model.as_deref(), Some("m1"));
        let switched = events(&ws, job);
        let switched = switched.iter().find(|e| e["event"] == "drained").unwrap();
        assert_eq!(
            (&switched["server"], &switched["role"], &switched["to"]),
            (&json!("box"), &json!("grunt"), &json!("b"))
        );
    }
    assert!(
        servers[0].requests().is_empty(),
        "nobody asked the drained one"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_nothing_else_in_the_pool_the_order_is_held_and_says_why() {
    let (ws, servers) = two_servers(Script::new(), Script::new()).await;
    drain_box(&ws, &servers);
    drain::set_drained(&ws.dir().join("state"), &servers[1].base_url(), true).unwrap();
    let plan = json!({ "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])] });
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan.to_string()).unwrap();

    let held = result(&ws, &["plan", "run", file.to_str().unwrap()]).await;

    assert_eq!(held["status"], "waiting", "{held:#}");
    let a = &held["data"]["plan"]["orders"][0];
    assert_eq!(a["status"], "held", "{a:#}");
    let detail = a["detail"].as_str().unwrap();
    assert!(detail.contains("drained: box was given back"), "{detail}");
    assert!(detail.contains("ork drain box --off"), "{detail}");
}

/// A job in line for a slot is woken by the drain, and goes elsewhere instead of waiting for `--off`.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_in_line_is_woken_and_goes_elsewhere() {
    let (ws, servers) = two_servers(Script::new(), writes("src/a.txt", "AAA\n")).await;
    // Someone holds the server's only slot.
    let queue = Queue::new(&ws.dir().join("state"), &servers[0].base_url());
    let ticket = ticket_name(&ws.repo, "held");
    let cancel = CancellationToken::new();
    let _held = queue.acquire(1, &ticket, &cancel, |_| {}).await.unwrap();
    let started = result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = started["job"].as_str().unwrap().to_string();
    let store = JobStore::new(&ws.repo);
    wait_until(20, "the job to stand in line", || {
        events(&ws, &job).iter().any(|e| e["event"] == "queued")
    })
    .await;
    assert_eq!(store.load(&job).unwrap().status, JobStatus::Queued);

    drain_box(&ws, &servers);

    let done = result(&ws, &["wait", &job, "--timeout", "60"]).await;
    assert_eq!(done["status"], "passed", "{done:#}");
    assert_eq!(store.load(&job).unwrap().role.as_deref(), Some("b"));
    assert!(servers[0].requests().is_empty());
}
