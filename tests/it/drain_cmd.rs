//! `ork drain`: the switch, what still runs there, and `--now`.

use orkestr8r::jobs::JobStore;
use serde_json::json;

use crate::drain_move::{at_work, finishes, writes_then_hangs};
use crate::drain_start::{ork, result, run_args, two_servers};
use crate::plans::{order, writes};
use crate::support::fake_server::Script;

#[tokio::test(flavor = "multi_thread")]
async fn it_marks_the_server_and_off_takes_it_back() {
    let (ws, _servers) = two_servers(Script::new(), Script::new()).await;
    assert!(
        ork(&ws, &["drain"])
            .await
            .stdout
            .contains("no server is drained")
    );

    let drained = result(&ws, &["drain", "box", "--wait"]).await;

    let expected = json!({ "server": "box", "drained": true, "running": [] });
    assert_eq!(drained["data"], expected);
    let list = result(&ws, &["drain"]).await;
    let expected = json!({ "servers": [{ "server": "box", "running": [] }] });
    assert_eq!(list["data"], expected);

    let back = result(&ws, &["drain", "box", "--off"]).await;

    assert_eq!(back["data"], json!({ "server": "box", "drained": false }));
    let list = result(&ws, &["drain"]).await;
    assert_eq!(list["data"], json!({ "servers": [] }));
    let unknown = result(&ws, &["drain", "nobody"]).await;
    let error = unknown["error"].as_str().unwrap();
    assert!(error.contains("it has: box, other"), "{error}");
    assert_eq!(ork(&ws, &["drain", "box", "--off", "--now"]).await.code, 1);
    assert_eq!(ork(&ws, &["drain", "--now"]).await.code, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_what_still_runs_there() {
    let (ws, _servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), Script::new()).await;
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = at_work(&ws, "src/a.txt").await;

    let drained = ork(&ws, &["drain", "box"]).await;

    let left = format!("still running there: {job} · ork drain box --now moves it");
    assert!(drained.stdout.contains(&left), "{}", drained.stdout);
    let list = result(&ws, &["drain"]).await;
    assert_eq!(list["data"]["servers"][0]["running"], json!([job]));
    ork(&ws, &["cancel", &job]).await;
}

/// The mark of v0.9.5: the server is taken away in the middle of a plan, and the plan finishes.
#[tokio::test(flavor = "multi_thread")]
async fn a_plan_finishes_with_its_server_drained_in_the_middle() {
    // `a` is half way on the box, with its file written. `b` runs elsewhere. `c` needs `a` and is named for
    // the box too: it starts after the drain.
    let (ws, servers) = two_servers(
        writes_then_hangs("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n")
            .then(finishes())
            .then(writes("src/c.txt", "CCC\n")),
    )
    .await;
    let plan = json!({ "orders": [
        order("a", "grunt", "src/a.txt", "AAA", &[]),
        order("b", "b", "src/b.txt", "BBB", &[]),
        order("c", "grunt", "src/c.txt", "CCC", &["a", "b"]),
    ]});
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan.to_string()).unwrap();
    let started = result(&ws, &["plan", "run", file.to_str().unwrap(), "--detach"]).await;
    let id = started["data"]["plan"]["id"].as_str().unwrap().to_string();
    let old = at_work(&ws, "src/a.txt").await;
    let store = JobStore::new(&ws.repo);
    crate::background::wait_until(30, "b to be done", || servers[1].requests().len() >= 2).await;
    let asked_before = servers[0].requests().len();

    let drained = result(&ws, &["drain", "box", "--now", "--wait"]).await;

    assert_eq!(drained["status"], "ok", "{drained:#}");
    assert_eq!(
        drained["data"]["moved"][0]["from"],
        json!(old),
        "{drained:#}"
    );
    assert_eq!(drained["data"]["stayed"], json!([]));
    let done = result(&ws, &["plan", "wait", &id, "--timeout", "90"]).await;
    assert_eq!(done["status"], "done", "{done:#}");
    let orders = done["data"]["plan"]["orders"].as_array().unwrap();
    assert!(orders.iter().all(|o| o["status"] == "merged"), "{done:#}");
    let c = store.load(orders[2]["job"].as_str().unwrap()).unwrap();
    assert_eq!(
        c.role.as_deref(),
        Some("b"),
        "named for the box, done elsewhere"
    );
    assert_eq!(
        servers[0].requests().len(),
        asked_before,
        "nothing new there"
    );
}
