//! `ork mcp` (v0.3 T01): the six tools, driven by rmcp's own client, in process over a pipe, and
//! once through the real binary over stdio.

use std::time::Duration;

use orkestr8r::mcp::OrkServer;
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::Workspace;

type Client = RunningService<RoleClient, ()>;

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn workspace(server: &FakeModelServer) -> Workspace {
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws
}

fn adds_sum() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "added Sum" }))
}

fn order() -> Value {
    json!({ "goal": "Add Sum to src/calc.rs", "write_scope": ["src/**"], "checks": [CHECK] })
}

/// The server in a task, at the workspace, and a client talking to it over an in-memory pipe.
async fn connect(ws: &Workspace) -> Client {
    let (server_end, client_end) = tokio::io::duplex(1 << 20);
    let server = OrkServer::new(ws.repo.clone(), ws.env.clone(), CancellationToken::new());
    tokio::spawn(async move {
        if let Ok(running) = server.serve(server_end).await {
            let _ = running.waiting().await;
        }
    });
    ().serve(client_end).await.expect("the client connects")
}

/// Calls `tool` and returns whether it's an error result, and its structured content.
async fn call(client: &Client, tool: &str, args: Value) -> (bool, Value) {
    let params = CallToolRequestParams::new(tool.to_string())
        .with_arguments(args.as_object().expect("arguments are an object").clone());
    let result = client
        .call_tool(params)
        .await
        .expect("the call gets a result");
    let content = result.structured_content.expect("structured content");
    // The text content is the same JSON, for clients that don't read structured content.
    let text = result.content[0]
        .as_text()
        .expect("text content")
        .text
        .clone();
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), content);
    (result.is_error == Some(true), content)
}

/// `ork_wait` until the job has ended (each call waits at most `timeout_s`).
async fn wait_for(client: &Client, job: &str) -> Value {
    for _ in 0..10 {
        let (error, result) = call(
            client,
            "ork_wait",
            json!({ "jobs": [job], "timeout_s": 20 }),
        )
        .await;
        assert!(!error, "{result}");
        if result["data"]["timed_out"] != json!(true) {
            return result;
        }
    }
    panic!("job {job} didn't end");
}

#[tokio::test]
async fn tools_list_has_the_six_tools() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let tools = client.list_all_tools().await.unwrap();

    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "ork_apply",
            "ork_ask",
            "ork_delegate",
            "ork_discard",
            "ork_result",
            "ork_wait"
        ]
    );
    for tool in &tools {
        assert_eq!(
            tool.input_schema.get("type"),
            Some(&json!("object")),
            "{}",
            tool.name
        );
        assert!(
            tool.description.as_deref().is_some_and(|d| !d.is_empty()),
            "{}",
            tool.name
        );
    }
    let delegate = tools
        .iter()
        .find(|tool| tool.name == "ork_delegate")
        .unwrap();
    assert_eq!(delegate.input_schema["required"], json!(["goal"]));
}

#[tokio::test]
async fn delegate_wait_result_and_apply() {
    let server = FakeModelServer::start(adds_sum()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let (error, queued) = call(&client, "ork_delegate", order()).await;
    assert!(!error, "{queued}");
    assert_eq!(queued["event"], "result");
    let job = queued["job"].as_str().expect("the job id").to_string();

    let ended = wait_for(&client, &job).await;
    assert_eq!(ended["status"], "passed", "{ended}");

    let (error, result) = call(
        &client,
        "ork_result",
        json!({ "job": job, "include_diff": true }),
    )
    .await;
    assert!(!error, "{result}");
    assert_eq!(result["status"], "passed");
    assert!(
        result["data"]["diff"]
            .as_str()
            .unwrap()
            .contains("pub fn Sum"),
        "{result}"
    );

    let (error, applied) = call(&client, "ork_apply", json!({ "job": job })).await;
    assert!(!error, "{applied}");
    let calc = std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap();
    assert!(calc.contains("pub fn Sum"), "{calc}");
}

#[tokio::test]
async fn a_long_diff_is_cut() {
    let server = FakeModelServer::start(adds_sum()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let (_, queued) = call(&client, "ork_delegate", order()).await;
    let job = queued["job"].as_str().unwrap().to_string();
    wait_for(&client, &job).await;

    let (_, result) = call(
        &client,
        "ork_result",
        json!({ "job": job, "include_diff": true, "max_diff_lines": 2 }),
    )
    .await;

    assert_eq!(result["data"]["diff"].as_str().unwrap().lines().count(), 2);
    assert_eq!(result["data"]["diff_truncated"], true);
    assert!(result["data"]["diff_lines"].as_u64().unwrap() > 2);
}

#[tokio::test]
async fn a_bad_order_is_an_error_result_naming_the_problem() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let (error, result) = call(&client, "ork_delegate", json!({ "goal": "Add Sum" })).await;

    assert!(error, "{result}");
    assert_eq!(result["status"], "error");
    let message = result["error"].as_str().unwrap();
    assert!(message.contains("checks"), "{message}");
    assert!(message.contains("write_scope"), "{message}");
}

#[tokio::test]
async fn wait_on_a_slow_job_times_out_and_says_so() {
    let slow = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .delay(30_000)
        .tool_call("finish", json!({ "summary": "never reached" }));
    let server = FakeModelServer::start(slow).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let (_, queued) = call(&client, "ork_delegate", order()).await;
    let job = queued["job"].as_str().unwrap().to_string();

    let started = std::time::Instant::now();
    let (error, result) = call(
        &client,
        "ork_wait",
        json!({ "jobs": [job], "timeout_s": 1 }),
    )
    .await;

    assert!(!error, "{result}");
    assert_eq!(result["data"]["timed_out"], true, "{result}");
    assert!(started.elapsed() < Duration::from_secs(10));
    run_cli(&["cancel", &job, "--json"], &ws.repo, ws.env.clone()).await;
}

#[tokio::test]
async fn discard_drops_the_jobs() {
    let server = FakeModelServer::start(adds_sum()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let (_, queued) = call(&client, "ork_delegate", order()).await;
    let job = queued["job"].as_str().unwrap().to_string();
    wait_for(&client, &job).await;

    let (error, result) = call(&client, "ork_discard", json!({ "jobs": [job] })).await;

    assert!(!error, "{result}");
    let (_, status) = call(&client, "ork_result", json!({ "job": job })).await;
    assert_eq!(status["status"], "discarded", "{status}");
}

/// The real `ork mcp` over stdio: the handshake and `tools/list` work, so nothing but the
/// protocol reached stdout.
#[tokio::test]
async fn ork_mcp_speaks_mcp_on_stdio() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &[]);
    let command = tokio::process::Command::new(env!("CARGO_BIN_EXE_ork")).configure(|cmd| {
        cmd.arg("mcp").current_dir(&ws.repo);
    });
    let transport = TokioChildProcess::new(command).expect("ork mcp starts");
    let client = ().serve(transport).await.expect("the handshake");

    let tools = client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 6);
    let info = client.peer_info().expect("the server's info");
    assert_eq!(
        info.server_info.as_ref().map(|server| server.name.as_str()),
        Some("orkestr8r")
    );

    client.cancel().await.unwrap();
}
