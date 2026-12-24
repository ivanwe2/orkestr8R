//! `src/web/api.rs`.
//!
//! Over HTTP, through `server::bind` on port 0, with the real routes and a repo that has a passed
//! job (`crate::jobs::passing_job`).

use std::sync::Arc;
use std::time::Duration;

use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use orkestr8r::web::api::Api;
use orkestr8r::web::server::Server;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::jobs::passing_job;
use crate::plans::{held_plan, order, plan_workspace, wait_done, writes};
use crate::support::fake_server::Script;
use crate::support::temp_repo::git;
use crate::support::workspace::Workspace;

/// A running server over a workspace's repo, with its token for `/api` calls.
struct Running {
    base: String,
    token: String,
    client: reqwest::Client,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Running {
    async fn start(ws: &Workspace) -> Self {
        let config = orkestr8r::config::load(&ws.repo, &ws.env).unwrap().config;
        let api = Api::new(
            ws.repo.clone(),
            ws.env.clone(),
            CancellationToken::new(),
            &config,
        )
        .await
        .unwrap();
        let server = Server::bind(0, Api::routes(Arc::new(api))).await.unwrap();
        let addr = server.addr();
        let token = server.token().to_string();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let task = tokio::spawn(async move { server.run(stop).await });
        Self {
            base: format!("http://127.0.0.1:{}", addr.port()),
            token,
            client: reqwest::Client::new(),
            cancel,
            task,
        }
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn post_json(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    async fn stop(self) {
        self.cancel.cancel();
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("the server stops on cancel")
            .expect("the server task doesn't panic")
            .expect("the server ends cleanly");
    }
}

const WITH_SUM: &str =
    "pub fn one() -> i32 {\n    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }\n";

#[tokio::test]
async fn state_has_the_job_and_the_branch() {
    let (ws, _server, job) = passing_job().await;
    let running = Running::start(&ws).await;

    let (status, state) = running.get("/api/state").await;

    assert_eq!(status, StatusCode::OK, "{state}");
    assert_eq!(
        state["branch"],
        git(&ws.repo, &["rev-parse", "--abbrev-ref", "HEAD"]).trim()
    );
    assert_eq!(state["repo"], "repo");
    let jobs = state["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["id"], job.as_str());
    assert_eq!(jobs[0]["status"], "passed");
    running.stop().await;
}

#[tokio::test]
async fn a_jobs_detail_and_its_diff() {
    let (ws, _server, job) = passing_job().await;
    let running = Running::start(&ws).await;

    let (status, detail) = running.get(&format!("/api/jobs/{job}")).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["job"]["id"], job.as_str());
    assert_eq!(detail["summary"], "Added Sum");
    assert_eq!(detail["branch"], format!("ork/{job}"));
    assert_eq!(detail["files"][0]["path"], "src/calc.rs");

    let (status, diff) = running.get(&format!("/api/jobs/{job}/diff")).await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(diff["truncated"], false);
    let text = diff["diff"].as_str().unwrap();
    assert!(
        text.contains("+pub fn Sum(a: i32, b: i32) -> i32 { a + b }"),
        "{text}"
    );
    running.stop().await;
}

#[tokio::test]
async fn the_scoreboard_has_the_jobs_row() {
    let (ws, _server, _job) = passing_job().await;
    let running = Running::start(&ws).await;

    let (status, board) = running.get("/api/scoreboard").await;

    assert_eq!(status, StatusCode::OK, "{board}");
    let rows = board["rows"].as_array().unwrap();
    let overall = rows
        .iter()
        .find(|row| row["kind"].is_null())
        .unwrap_or_else(|| panic!("no row for every kind: {board}"));
    assert!(
        overall["key"].as_str().unwrap().contains("fake-model"),
        "{board}"
    );
    assert_eq!(overall["n"], 1);
    assert_eq!(overall["first_try"], 1.0);
    running.stop().await;
}

#[tokio::test]
async fn unknown_ids_are_404() {
    let (ws, _server, _job) = passing_job().await;
    let running = Running::start(&ws).await;

    let (status, body) = running.get("/api/jobs/aaaa").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "no job aaaa");

    let (status, body) = running.get("/api/jobs/aaaa/diff").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "no job aaaa");

    // A traversal attempt never reaches a command: not a job id.
    let (status, body) = running.get("/api/jobs/..%2Fx").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body["error"].as_str().unwrap().starts_with("no job "),
        "{body}"
    );

    // A plan's 404: an id in the right shape that no plan has.
    let (status, body) = running.get("/api/plans/p-aaaa").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "no plan p-aaaa");

    // Moves check the id before a command sees it: a shape that isn't an id is the same 404.
    let (status, body) = running
        .post_json("/api/jobs/..%2Fx/discard", json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body["error"].as_str().unwrap().starts_with("no job "),
        "{body}"
    );
    let (status, body) = running
        .post_json("/api/plans/not%2Faplan/cancel", json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Nor does a well-shaped one that no job or plan has.
    let (status, body) = running
        .post_json("/api/plans/p-aaaa/cancel", json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "no plan p-aaaa");

    running.stop().await;
}

#[tokio::test]
async fn a_bad_body_an_unknown_mode_and_a_wrong_content_type() {
    let (ws, _server, job) = passing_job().await;
    let running = Running::start(&ws).await;

    // Not JSON at all.
    let response = running
        .client
        .post(format!("{}/api/jobs/{job}/discard", running.base))
        .bearer_auth(&running.token)
        .header("Content-Type", "application/json")
        .body("not json")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response.json().await.unwrap();
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("doesn't fit this route"),
        "{body}"
    );

    // A missing field.
    let (status, body) = running
        .post_json(&format!("/api/jobs/{job}/answer"), json!({}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap().contains("answer"), "{body}");

    // An unknown field.
    let (status, body) = running
        .post_json(&format!("/api/jobs/{job}/discard"), json!({ "nope": true }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap().contains("nope"), "{body}");

    // An unknown mode.
    let (status, body) = running
        .post_json(
            &format!("/api/jobs/{job}/apply"),
            json!({ "mode": "rebase", "force": false }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"].as_str().unwrap().contains("rebase"), "{body}");

    // A wrong content type.
    let response = running
        .client
        .post(format!("{}/api/jobs/{job}/discard", running.base))
        .bearer_auth(&running.token)
        .header("Content-Type", "text/plain")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let body: Value = response.json().await.unwrap();
    assert!(body["error"].as_str().is_some(), "{body}");

    running.stop().await;
}

#[tokio::test]
async fn discard_really_discards_and_a_second_one_is_409() {
    let (ws, _server, job) = passing_job().await;
    let running = Running::start(&ws).await;

    let (status, body) = running
        .post_json(&format!("/api/jobs/{job}/discard"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["event"], "result");
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::Discarded
    );

    let (_, state) = running.get("/api/state").await;
    assert_eq!(state["jobs"][0]["status"], "discarded");

    // A discarded job can't be applied: the command refuses, 409 with its own words.
    let (status, body) = running
        .post_json(
            &format!("/api/jobs/{job}/apply"),
            json!({ "mode": "merge", "force": false }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("discarded"),
        "{body}"
    );

    // Applied then discarded: the command refuses too, with its message as `error`.
    let (ws2, _server2, job2) = passing_job().await;
    let running2 = Running::start(&ws2).await;
    let (status, body) = running2
        .post_json(
            &format!("/api/jobs/{job2}/apply"),
            json!({ "mode": "merge", "force": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = running2
        .post_json(&format!("/api/jobs/{job2}/discard"), json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("applied already"),
        "{body}"
    );
    running2.stop().await;
    running.stop().await;
}

#[tokio::test]
async fn apply_with_squash_lands_the_change_on_the_branch() {
    let (ws, _server, job) = passing_job().await;
    let running = Running::start(&ws).await;

    let (status, body) = running
        .post_json(
            &format!("/api/jobs/{job}/apply"),
            json!({ "mode": "squash", "force": false }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["mode"], "squash");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap(),
        WITH_SUM
    );
    let parents = git(&ws.repo, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 2, "one parent");
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::Applied
    );
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_plan_is_retried_finished_and_applied_from_the_page() {
    // f's first job writes the wrong thing; its second, the right one.
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n").then(writes("src/f.txt", "FFF\n")),
        writes("src/g.txt", "GGG\n"),
    ])
    .await;
    let plan = json!({ "orders": [
        order("f", "grunt", "src/f.txt", "FFF", &[]),
        order("g", "b", "src/g.txt", "GGG", &["f"]),
    ]});
    let id = held_plan(&ws, plan).await;
    let running = Running::start(&ws).await;

    let (status, detail) = running.get(&format!("/api/plans/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["plan"]["status"], "waiting");
    assert_eq!(detail["orders"][0]["status"], "held");
    assert_eq!(detail["orders"][1]["needs"], json!(["f"]));
    assert_eq!(detail["orders"][0]["refused_writes"], json!([]));
    assert_eq!(detail["orders"][1]["refused_writes"], json!([]));

    // The plan as a whole doesn't wait, an order does: the command says which.
    let retry = format!("/api/plans/{id}/retry");
    let (status, body) = running.post_json(&retry, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("held: f"),
        "{body}"
    );
    // A check is a command: the page can't bring one.
    let (status, body) = running
        .post_json(&retry, json!({ "order": "f", "plan_checks": ["git push"] }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // A scope is a list of files, not one string.
    let (status, body) = running
        .post_json(&retry, json!({ "order": "f", "scope": "src/f.txt" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = running
        .post_json(&retry, json!({ "order": "f", "context": "Write FFF" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    wait_done(&ws, &id).await;

    let (status, body) = running
        .post_json(
            &format!("/api/plans/{id}/apply"),
            json!({ "mode": "squash", "force": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/g.txt")).unwrap(),
        "GGG\n"
    );
    let (_, state) = running.get("/api/state").await;
    assert_eq!(state["plans"][0]["status"], "applied");
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_order_whose_scope_missed_a_file_is_retried_with_scope_and_keep() {
    // f's first job writes src/f.txt, tries src/extra.txt (refused), and finishes; its check fails
    // because src/extra.txt isn't there. Its second job writes only src/extra.txt.
    let first = Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "src/f.txt", "content": "FFF\n" }),
        )
        .tool_call(
            "write_file",
            json!({ "path": "src/extra.txt", "content": "XXX\n" }),
        )
        .tool_call("finish", json!({ "summary": "done" }));
    let second = Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "src/extra.txt", "content": "XXX\n" }),
        )
        .tool_call("finish", json!({ "summary": "done" }));
    let (ws, _servers) = plan_workspace(vec![first.then(second)]).await;
    let mut f = order("f", "grunt", "src/f.txt", "FFF", &[]);
    f["checks"] = json!([
        "git grep -q --untracked FFF -- src/f.txt",
        "git grep -q --untracked XXX -- src/extra.txt",
    ]);
    let id = held_plan(&ws, json!({ "orders": [f] })).await;
    let running = Running::start(&ws).await;

    let (status, detail) = running.get(&format!("/api/plans/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["orders"][0]["status"], "held");
    assert_eq!(
        detail["orders"][0]["refused_writes"],
        json!(["src/extra.txt"])
    );

    let (status, body) = running
        .post_json(
            &format!("/api/plans/{id}/retry"),
            json!({ "order": "f", "scope": ["src/extra.txt"], "keep": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    wait_done(&ws, &id).await;

    let (status, detail) = running.get(&format!("/api/plans/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["plan"]["status"], "done");
    let job = detail["orders"][0]["job"].as_str().unwrap().to_string();
    let (status, diff) = running.get(&format!("/api/jobs/{job}/diff")).await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    let text = diff["diff"].as_str().unwrap();
    assert!(
        text.contains("src/f.txt") && text.contains("src/extra.txt"),
        "{text}"
    );

    let (status, body) = running
        .post_json(
            &format!("/api/plans/{id}/apply"),
            json!({ "mode": "squash", "force": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/f.txt")).unwrap(),
        "FFF\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/extra.txt")).unwrap(),
        "XXX\n"
    );
    running.stop().await;
}

#[tokio::test]
async fn every_route_is_401_without_the_token() {
    let (ws, _server, job) = passing_job().await;
    let running = Running::start(&ws).await;

    let plan_id = "p-aaaa";
    for (method, path) in [
        ("GET", "/api/state".to_string()),
        ("GET", format!("/api/jobs/{job}")),
        ("GET", format!("/api/jobs/{job}/diff")),
        ("GET", format!("/api/plans/{plan_id}")),
        ("GET", "/api/scoreboard".to_string()),
        ("POST", format!("/api/jobs/{job}/answer")),
        ("POST", format!("/api/jobs/{job}/apply")),
        ("POST", format!("/api/jobs/{job}/discard")),
        ("POST", format!("/api/jobs/{job}/cancel")),
        ("POST", format!("/api/plans/{plan_id}/retry")),
        ("POST", format!("/api/plans/{plan_id}/drop")),
        ("POST", format!("/api/plans/{plan_id}/apply")),
        ("POST", format!("/api/plans/{plan_id}/discard")),
        ("POST", format!("/api/plans/{plan_id}/cancel")),
        ("POST", "/api/servers/box/drain".to_string()),
    ] {
        let response = if method == "GET" {
            running
                .client
                .get(format!("{}{path}", running.base))
                .send()
                .await
                .unwrap()
        } else {
            running
                .client
                .post(format!("{}{path}", running.base))
                .header("Content-Type", "application/json")
                .body("{}")
                .send()
                .await
                .unwrap()
        };
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        let body: Value = response.json().await.unwrap();
        assert!(body["error"].as_str().is_some(), "{method} {path}: {body}");
    }

    running.stop().await;
}

/// The button on your machine's card: `ork drain`, and back.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_given_back_and_used_again() {
    let (ws, _servers) = crate::drain_start::two_servers(Script::new(), Script::new()).await;
    let running = Running::start(&ws).await;
    let drained = async || {
        let (_, state) = running.get("/api/state").await;
        let servers = state["servers"].as_array().unwrap().clone();
        let box_ = servers.iter().find(|s| s["name"] == "box").unwrap();
        assert_eq!(box_["place"], "local", "{box_}");
        box_["drained"].clone()
    };
    assert_eq!(drained().await, false);

    let give = json!({ "on": true, "now": true });
    let (status, body) = running.post_json("/api/servers/box/drain", give).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["moved"], json!([]));
    assert_eq!(drained().await, true);

    let back = json!({ "on": false, "now": false });
    let (status, body) = running.post_json("/api/servers/box/drain", back).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(drained().await, false);

    let any = json!({ "on": true, "now": false });
    let (status, _) = running.post_json("/api/servers/nobody/drain", any).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = running.post_json("/api/servers/box/drain", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    running.stop().await;
}
