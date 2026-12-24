//! `ork move` (src/escalation.rs, `move_job`): a job stops, and another model goes on from its work.

use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use serde_json::json;

use crate::background::wait_until;
use crate::drain_start::{ork, result, run_args, two_servers};
use crate::plans::{order, writes};
use crate::support::fake_server::Script;
use crate::support::workspace::Workspace;

/// A model that writes `path`, then takes half a minute over its next reply.
pub(crate) fn writes_then_hangs(path: &str, content: &str) -> Script {
    Script::new()
        .tool_call("write_file", json!({ "path": path, "content": content }))
        .delay(30_000)
        .tool_call("finish", json!({ "summary": "never reached" }))
}

/// Finishes at once: the work is there already.
pub(crate) fn finishes() -> Script {
    Script::new().tool_call("finish", json!({ "summary": "It was done." }))
}

/// Waits until the job has written its file, so there's work to keep; its id.
pub(crate) async fn at_work(ws: &Workspace, path: &str) -> String {
    let store = JobStore::new(&ws.repo);
    let mut found = None;
    wait_until(30, "a job with work to keep", || {
        found = store.list().unwrap().into_iter().find(|job| {
            job.status == JobStatus::Running
                && job.escalated_from.is_none()
                && store.worktree_path(&job.id).join(path).exists()
        });
        found.is_some()
    })
    .await;
    found.unwrap().id
}

#[tokio::test(flavor = "multi_thread")]
async fn another_model_goes_on_from_the_work() {
    let (ws, servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), finishes()).await;
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let old = at_work(&ws, "src/a.txt").await;

    let moved = result(&ws, &["move", &old]).await;

    assert_eq!(moved["status"], "ok", "{moved:#}");
    let new = moved["data"]["to"].as_str().unwrap().to_string();
    assert_eq!(
        moved["data"],
        json!({ "from": old, "to": new, "role": "b" })
    );
    // Whoever waits for the old one gets the new one's result, with the old one's file in it.
    let done = result(&ws, &["wait", &old, "--timeout", "60"]).await;
    assert_eq!(done["status"], "passed", "{done:#}");
    assert_eq!(done["report"]["files_changed"][0]["path"], "src/a.txt");
    let store = JobStore::new(&ws.repo);
    let state = store.load(&old).unwrap();
    assert_eq!(
        (state.status, state.reason.as_deref()),
        (JobStatus::Error, Some("moved"))
    );
    assert_eq!(state.escalated_to.as_deref(), Some(new.as_str()));
    // The next model is told what it finds.
    let told = servers[1].requests()[0]["messages"].to_string();
    assert!(told.contains("You go on from an earlier attempt"), "{told}");
    assert!(
        told.contains("in your worktree already: src/a.txt"),
        "{told}"
    );
    // It says nothing about either model: not on the scoreboard, and no climb used up.
    let stats = result(&ws, &["stats", "--by", "role"]).await;
    let rows = stats["data"]["rows"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["key"] != "grunt"), "{stats:#}");
    let out = ork(&ws, &["status", &old]).await;
    assert!(
        out.stdout.contains(&format!("{old} went on as {new}")),
        "{}",
        out.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cant_be_moved_says_why() {
    let (ws, _servers) = two_servers(
        writes("src/a.txt", "AAA\n").then(writes_then_hangs("src/a.txt", "AAA\n")),
        Script::new(),
    )
    .await;
    let passed = result(&ws, &run_args("grunt", &[])).await;
    let passed = passed["job"].as_str().unwrap();
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let runs = at_work(&ws, "src/a.txt").await;

    for (args, says) in [
        (vec!["move", passed], "is passed: only one that runs"),
        (
            vec!["move", &runs, "--role", "grunt"],
            "runs on grunt already",
        ),
        (vec!["move", &runs, "--role", "nobody"], "nobody"),
    ] {
        let refused = result(&ws, &args).await;
        let error = refused["error"].as_str().unwrap_or_default();
        assert!(error.contains(says), "{args:?}: {refused:#}");
    }

    let state = JobStore::new(&ws.repo).load(&runs).unwrap();
    assert_eq!(state.status, JobStatus::Running, "left alone");
    assert_eq!(state.escalated_to, None);
    ork(&ws, &["cancel", &runs]).await;
}

/// The plan's own process follows the link: nobody tells it, and nobody else writes its state.
#[tokio::test(flavor = "multi_thread")]
async fn a_plan_follows_a_moved_job_to_its_end() {
    let (ws, _servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), finishes()).await;
    let plan = json!({ "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])] });
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan.to_string()).unwrap();
    let started = result(&ws, &["plan", "run", file.to_str().unwrap(), "--detach"]).await;
    let id = started["data"]["plan"]["id"].as_str().unwrap().to_string();
    let old = at_work(&ws, "src/a.txt").await;

    let moved = result(&ws, &["move", &old, "--role", "b"]).await;
    assert_eq!(moved["status"], "ok", "{moved:#}");

    let done = result(&ws, &["plan", "wait", &id, "--timeout", "60"]).await;
    assert_eq!(done["status"], "done", "{done:#}");
    let a = &done["data"]["plan"]["orders"][0];
    assert_eq!((&a["status"], &a["job"]), (&json!("merged"), &json!(old)));
    let new = JobStore::new(&ws.repo).last_rung(&old).unwrap().0;
    assert_eq!(json!(new), moved["data"]["to"]);
}
