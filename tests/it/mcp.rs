//! `ork mcp` (v0.3 T01): the twelve tools (`ork_plan`, `ork_plan_act`, `ork_answer` and `ork_verify`
//! since v0.6, `ork_plan_draft` since v0.7, `ork_review` since v0.9), driven by rmcp's own client, in
//! process over a pipe, and once through the real binary over stdio.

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

#[tokio::test]
async fn answer_with_scope_widens_the_stored_order() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("ask", json!({ "question": "Where should the note go?" }))
            .tool_call(
                "write_file",
                json!({ "path": "docs/extra.txt", "content": "extra\n" }),
            )
            .tool_call("finish", json!({ "summary": "wrote the note" })),
    )
    .await;
    let ws = workspace(&server);
    ws.write("docs/keep.txt", "keep\n");
    ws.commit("a docs folder");
    let client = connect(&ws).await;

    let (error, queued) = call(
        &client,
        "ork_delegate",
        json!({
            "goal": "Write the note",
            "write_scope": ["src/**"],
            "checks": ["git grep --untracked -q extra -- docs/extra.txt"],
        }),
    )
    .await;
    assert!(!error, "{queued}");
    let job = queued["job"].as_str().expect("the job id").to_string();
    let ended = wait_for(&client, &job).await;
    assert_eq!(ended["status"], "waiting", "{ended}");

    let (error, answered) = call(
        &client,
        "ork_answer",
        json!({ "job": job, "answer": "docs/extra.txt", "scope": ["docs/**"] }),
    )
    .await;
    assert!(!error, "{answered}");
    assert_eq!(answered["status"], "queued", "{answered}");
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    assert_eq!(
        store.load_order(&job).unwrap().write_scope,
        vec!["src/**".to_string(), "docs/**".to_string()]
    );

    let ended = wait_for(&client, &job).await;
    assert_eq!(ended["status"], "passed", "{ended}");
}

/// The server in a task, at the workspace, and a client talking to it over an in-memory pipe.
pub(crate) async fn connect(ws: &Workspace) -> Client {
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
async fn tools_list_has_the_twelve_tools() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let tools = client.list_all_tools().await.unwrap();

    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "ork_answer",
            "ork_apply",
            "ork_ask",
            "ork_delegate",
            "ork_discard",
            "ork_plan",
            "ork_plan_act",
            "ork_plan_draft",
            "ork_result",
            "ork_review",
            "ork_verify",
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

/// A places job's one reply: `answer` and `places` in a JSON block at the end of `finish`'s summary.
fn hands_in_places(answer: &Value) -> Script {
    let answer = serde_json::to_string_pretty(answer).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Here it is.\n\n```json\n{answer}\n```") }),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn ork_ask_without_paths_returns_places_with_their_text() {
    let answer = json!({
        "answer": "one is on line 1, two on line 2.",
        "places": [
            { "path": "src/a.rs", "from": 1, "to": 2, "why": "one and two", "text": "made up" },
        ],
    });
    let server = FakeModelServer::start(hands_in_places(&answer)).await;
    let ws = workspace(&server);
    ws.write("src/a.rs", "fn one() {}\nfn two() {}\nfn three() {}\n");
    ws.commit("a file");
    let client = connect(&ws).await;

    let (error, result) = call(&client, "ork_ask", json!({ "question": "Where is one?" })).await;

    assert!(!error, "{result}");
    assert_eq!(result["data"]["answer"], "one is on line 1, two on line 2.");
    let place = &result["data"]["places"][0];
    assert_eq!(place["path"], "src/a.rs");
    assert_eq!(place["from"], 1);
    assert_eq!(place["to"], 2);
    assert_eq!(place["why"], "one and two");
    let text = place["text"].as_str().expect("the place's text");
    assert!(text.contains("    1 │ fn one() {}"), "{result}");
    assert!(text.contains("    2 │ fn two() {}"), "{result}");
    assert!(
        !text.contains("made up"),
        "the text comes from the disk: {result}"
    );
}

#[tokio::test]
async fn ork_ask_schema_makes_paths_and_lines_optional() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let tools = client.list_all_tools().await.unwrap();
    let ask = tools.iter().find(|tool| tool.name == "ork_ask").unwrap();

    assert_eq!(ask.input_schema["required"], json!(["question"]));
    let properties = &ask.input_schema["properties"];
    assert_eq!(properties["paths"]["type"], json!("array"));
    assert!(
        properties["paths"]["description"]
            .as_str()
            .is_some_and(|d| d.contains("leave it out")),
        "paths has no description: {properties}"
    );
    assert_eq!(properties["lines"]["type"], json!(["integer", "null"]));
    assert!(
        properties["lines"]["description"]
            .as_str()
            .is_some_and(|d| d.contains("400")),
        "lines has no description: {properties}"
    );
    assert!(
        ask.description
            .as_deref()
            .is_some_and(|d| d.contains("exact lines")),
        "ork_ask's description doesn't promise the exact lines: {:?}",
        ask.description
    );
}

#[tokio::test]
async fn ork_review_schema_makes_job_and_since_optional() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let tools = client.list_all_tools().await.unwrap();
    let review = tools.iter().find(|tool| tool.name == "ork_review").unwrap();

    assert!(
        review
            .input_schema
            .get("required")
            .is_none_or(|required| required.as_array().is_some_and(Vec::is_empty)),
        "job and since are alternatives, neither required: {:?}",
        review.input_schema
    );
    let properties = &review.input_schema["properties"];
    for field in ["job", "since", "goal", "role"] {
        assert_ne!(properties[field], Value::Null, "ork_review has no {field}");
        assert!(
            properties[field]["description"]
                .as_str()
                .is_some_and(|d| !d.is_empty()),
            "{field} has no description: {properties}"
        );
    }
    let description = review.description.as_deref().unwrap_or_default();
    assert!(
        description.contains("Read the diff yourself first"),
        "{description}"
    );
    assert!(description.contains("opinions"), "{description}");
    assert!(description.lines().count() <= 3, "{description}");
}

/// A reviewer that hands in one finding on the new line.
fn finds_one() -> Script {
    hands_in_places(&json!({
        "findings": [{ "path": "src/calc.rs", "line": 5, "what": "no overflow check", "case": "a + b overflows" }],
        "checked": "Read src/calc.rs; the diff is small.",
    }))
}

#[tokio::test(flavor = "multi_thread")]
async fn ork_review_returns_the_findings() {
    let server = FakeModelServer::start(adds_sum().then(finds_one())).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let (_, queued) = call(&client, "ork_delegate", order()).await;
    let job = queued["job"].as_str().unwrap().to_string();
    wait_for(&client, &job).await;

    let (error, result) = call(&client, "ork_review", json!({ "job": job })).await;

    assert!(!error, "{result}");
    assert_eq!(result["status"], "ok", "{result}");
    assert_eq!(
        result["data"]["review"]["findings"],
        json!([{ "path": "src/calc.rs", "line": 5, "what": "no overflow check", "case": "a + b overflows" }])
    );
    assert!(
        result["data"]["review"].get("no_answer").is_none(),
        "{result}"
    );
    assert_eq!(
        result["data"]["checked"],
        "Read src/calc.rs; the diff is small."
    );
    let (_, status) = call(&client, "ork_result", json!({ "job": job })).await;
    assert_eq!(
        status["report"]["review"]["findings"][0]["what"],
        "no overflow check"
    );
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
    assert_eq!(tools.len(), 12);
    let info = client.peer_info().expect("the server's info");
    assert_eq!(
        info.server_info.as_ref().map(|server| server.name.as_str()),
        Some("orkestr8r")
    );

    client.cancel().await.unwrap();
}

// --- MCP Tasks (v0.3 T02) ------------------------------------------------------------------------

type TasksClient = RunningService<RoleClient, rmcp::model::ClientConfig>;

/// A client that declares the Tasks extension, connected to the server at the workspace.
async fn connect_with_tasks(ws: &Workspace) -> TasksClient {
    use rmcp::model::{ClientCapabilities, ClientConfig, Implementation};
    let (server_end, client_end) = tokio::io::duplex(1 << 20);
    let server = OrkServer::new(ws.repo.clone(), ws.env.clone(), CancellationToken::new());
    tokio::spawn(async move {
        if let Ok(running) = server.serve(server_end).await {
            let _ = running.waiting().await;
        }
    });
    let config = ClientConfig::new(
        ClientCapabilities::builder().enable_tasks().build(),
        Implementation::from_build_env(),
    );
    config.serve(client_end).await.expect("the client connects")
}

async fn delegate_once(client: &TasksClient, args: Value) -> rmcp::model::CallToolResponse {
    let params = CallToolRequestParams::new("ork_delegate")
        .with_arguments(args.as_object().unwrap().clone());
    client.call_tool_once(params).await.expect("a response")
}

/// Polls `tasks/get` until the task is terminal; panics after `seconds`.
async fn settled(client: &TasksClient, id: &str, seconds: u64) -> rmcp::model::DetailedTask {
    use rmcp::model::GetTaskParams;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    loop {
        let info = client
            .peer()
            .get_task(GetTaskParams::new(id.to_string()))
            .await
            .unwrap();
        if info.task.status().is_terminal() {
            return info.task;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "task {id} didn't settle"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_tasks_a_delegated_job_is_a_task_that_completes_with_its_result() {
    use rmcp::model::{CallToolResponse, CallToolResult, TaskPayload};
    let server = FakeModelServer::start(adds_sum()).await;
    let ws = workspace(&server);
    let client = connect_with_tasks(&ws).await;

    let created = match delegate_once(&client, order()).await {
        CallToolResponse::Task(created) => created,
        other => panic!("expected a task, got {other:?}"),
    };
    assert_eq!(
        created.task.ttl_ms, None,
        "no TTL: a job takes as long as it takes"
    );

    let task = settled(&client, &created.task.task_id, 60).await;

    let TaskPayload::Completed { result } = task.payload else {
        panic!("expected a completed task, got {:?}", task.payload);
    };
    let result: CallToolResult = serde_json::from_value(Value::Object(result)).unwrap();
    let content = result.structured_content.expect("structured content");
    assert_eq!(content["status"], "passed", "{content}");
    let calc = std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap();
    assert!(!calc.contains("Sum"), "the task waits; it doesn't apply");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_task_cancels_the_job() {
    use rmcp::model::{CallToolResponse, CancelTaskParams, TaskStatus};
    let slow = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .delay(30_000)
        .tool_call("finish", json!({ "summary": "never reached" }));
    let server = FakeModelServer::start(slow).await;
    let ws = workspace(&server);
    let client = connect_with_tasks(&ws).await;
    let created = match delegate_once(&client, order()).await {
        CallToolResponse::Task(created) => created,
        other => panic!("expected a task, got {other:?}"),
    };

    client
        .peer()
        .cancel_task(CancelTaskParams::new(created.task.task_id.clone()))
        .await
        .unwrap();
    let task = settled(&client, &created.task.task_id, 20).await;

    assert_eq!(task.status(), TaskStatus::Cancelled);
    // The job got `ork cancel`: it ends as error, reason cancelled.
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    let job = store
        .list()
        .unwrap()
        .into_iter()
        .next()
        .expect("the job")
        .id;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let state = store.load(&job).unwrap();
        if !state.status.is_live() {
            assert_eq!(state.reason.as_deref(), Some("cancelled"), "{state:?}");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "job {job} still {:?}",
            state.status
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn with_tasks_a_bad_order_is_an_error_result_not_a_task() {
    use rmcp::model::CallToolResponse;
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect_with_tasks(&ws).await;

    let response = delegate_once(&client, json!({ "goal": "Add Sum" })).await;

    let CallToolResponse::Complete(result) = response else {
        panic!("expected a plain result, got {response:?}");
    };
    assert_eq!(result.is_error, Some(true));
    let content = result.structured_content.unwrap();
    assert!(
        content["error"].as_str().unwrap().contains("checks"),
        "{content}"
    );
}

#[tokio::test]
async fn the_server_says_it_has_tasks() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect_with_tasks(&ws).await;

    let info = client.peer_info().expect("the server's info");

    assert!(
        info.capabilities.supports_tasks(),
        "{:?}",
        info.capabilities
    );
}

// --- Plans (v0.6 T06) ----------------------------------------------------------------------------

/// Gives up without changing anything: its check fails.
fn lazy() -> Script {
    Script::new().tool_call("finish", json!({ "summary": "done" }))
}

fn writes_b() -> Script {
    Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "src/b.txt", "content": "BBB\n" }),
        )
        .tool_call("finish", json!({ "summary": "wrote b" }))
}

/// `a` adds Sum; `b` needs it (so the one fake server serves them one after the other).
fn two_orders() -> Value {
    json!({
        "name": "sum and b",
        "orders": [
            { "id": "a", "goal": "Add Sum to src/calc.rs", "write_scope": ["src/calc.rs"],
              "checks": [CHECK], "max_repairs": 0 },
            { "id": "b", "needs": ["a"], "goal": "Write src/b.txt", "write_scope": ["src/b.txt"],
              "checks": ["git grep --untracked -q BBB -- src/b.txt"] },
        ],
    })
}

/// `ork_wait` on a plan until it isn't running.
async fn wait_plan(client: &Client, id: &str) -> Value {
    for _ in 0..10 {
        let (error, result) =
            call(client, "ork_wait", json!({ "jobs": [id], "timeout_s": 20 })).await;
        assert!(!error, "{result}");
        if result["data"]["timed_out"] != json!(true) {
            return result;
        }
    }
    panic!("plan {id} didn't stop");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_through_the_tools() {
    let server = FakeModelServer::start(adds_sum().then(writes_b())).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let (error, started) = call(&client, "ork_plan", json!({ "plan": two_orders() })).await;
    assert!(!error, "{started}");
    assert_eq!(started["status"], "running");
    let id = started["data"]["plan"]["id"].as_str().unwrap().to_string();

    let waited = wait_plan(&client, &id).await;
    assert_eq!(waited["status"], "done", "{waited}");
    let (error, result) = call(&client, "ork_result", json!({ "job": id })).await;
    assert!(!error, "{result}");
    assert_eq!(result["data"]["plan"]["orders"][1]["status"], "merged");

    let (error, applied) = call(&client, "ork_apply", json!({ "job": id })).await;
    assert!(!error, "{applied}");
    let calc = std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap();
    assert!(calc.contains("Sum"), "{calc}");
    assert!(ws.repo.join("src/b.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_order_retried_through_ork_plan_act() {
    let server = FakeModelServer::start(lazy().then(adds_sum()).then(writes_b())).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let (_, started) = call(&client, "ork_plan", json!({ "plan": two_orders() })).await;
    let id = started["data"]["plan"]["id"].as_str().unwrap().to_string();
    let waited = wait_plan(&client, &id).await;
    assert_eq!(waited["status"], "waiting", "{waited}");

    let (error, result) = call(
        &client,
        "ork_plan_act",
        json!({ "plan": id, "action": "retry", "order": "a", "context": "Add Sum" }),
    )
    .await;
    assert!(!error, "{result}");

    let waited = wait_plan(&client, &id).await;
    assert_eq!(waited["status"], "done", "{waited}");
    // A merge, by both its names, and another plan check get through to the command, which refuses them here.
    let old = json!({ "plan": id, "action": "retry", "order": "a", "same_job": true });
    for again in [json!({ "plan": id, "action": "merge", "order": "a" }), old] {
        let (error, result) = call(&client, "ork_plan_act", again).await;
        assert!(error, "{result}");
        assert!(
            result
                .to_string()
                .contains("only a held order can be merged"),
            "{result}"
        );
    }
    let checks = json!({ "plan": id, "action": "retry", "plan_checks": ["rm -rf x"] });
    let (error, result) = call(&client, "ork_plan_act", checks).await;
    assert!(error, "{result}");
    assert!(result.to_string().contains("rm -rf x"), "{result}");
    // A move without the order it needs is an error the agent reads.
    let (error, result) = call(
        &client,
        "ork_plan_act",
        json!({ "plan": id, "action": "drop" }),
    )
    .await;
    assert!(error, "{result}");
}

#[tokio::test]
async fn ork_plan_act_schema_has_scope_and_keep_for_a_retry() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let tools = client.list_all_tools().await.unwrap();
    let act = tools
        .iter()
        .find(|tool| tool.name == "ork_plan_act")
        .unwrap();
    let properties = &act.input_schema["properties"];
    for field in ["scope", "keep"] {
        let property = &properties[field];
        assert_ne!(property, &Value::Null, "ork_plan_act has no {field}");
        assert!(
            property["description"]
                .as_str()
                .is_some_and(|d| !d.is_empty()),
            "{field} has no description: {property}"
        );
    }
    assert_eq!(properties["scope"]["type"], json!("array"));
    assert_eq!(properties["keep"]["type"], json!("boolean"));
    // Both are retry-only extras: a retry without them still works.
    assert!(
        !act.input_schema["required"]
            .as_array()
            .is_some_and(|required| required.contains(&json!("scope"))),
        "scope is required: {:?}",
        act.input_schema
    );
    assert!(
        !act.input_schema["required"]
            .as_array()
            .is_some_and(|required| required.contains(&json!("keep"))),
        "keep is required: {:?}",
        act.input_schema
    );
    assert!(
        act.description
            .as_deref()
            .is_some_and(|d| d.contains("refused_writes")),
        "ork_plan_act's description doesn't point at refused_writes: {:?}",
        act.description
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ork_plan_act_schema_has_findings_and_note_for_a_fix() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let tools = client.list_all_tools().await.unwrap();
    let act = tools
        .iter()
        .find(|tool| tool.name == "ork_plan_act")
        .unwrap();
    let properties = &act.input_schema["properties"];
    for field in ["findings", "note"] {
        let property = &properties[field];
        assert_ne!(property, &Value::Null, "ork_plan_act has no {field}");
        assert!(
            property["description"]
                .as_str()
                .is_some_and(|d| !d.is_empty()),
            "{field} has no description: {property}"
        );
    }
    assert_eq!(properties["findings"]["type"], json!("array"));
    assert!(
        properties["note"]["type"].is_array()
            && properties["note"]["type"]
                .as_array()
                .unwrap()
                .contains(&json!("string")),
        "note is not a string: {:?}",
        properties["note"]
    );
    assert!(
        !act.input_schema["required"]
            .as_array()
            .is_some_and(|required| required.contains(&json!("findings"))),
        "findings is required: {:?}",
        act.input_schema
    );
    assert!(
        !act.input_schema["required"]
            .as_array()
            .is_some_and(|required| required.contains(&json!("note"))),
        "note is required: {:?}",
        act.input_schema
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_tasks_a_plan_is_a_task_that_completes_when_it_is_done() {
    use rmcp::model::{CallToolResponse, CallToolResult, TaskPayload};
    let server = FakeModelServer::start(adds_sum().then(writes_b())).await;
    let ws = workspace(&server);
    let client = connect_with_tasks(&ws).await;

    let params = CallToolRequestParams::new("ork_plan")
        .with_arguments(json!({ "plan": two_orders() }).as_object().unwrap().clone());
    let created = match client.call_tool_once(params).await.expect("a response") {
        CallToolResponse::Task(created) => created,
        other => panic!("expected a task, got {other:?}"),
    };

    let task = settled(&client, &created.task.task_id, 90).await;

    let TaskPayload::Completed { result } = task.payload else {
        panic!("expected a completed task, got {:?}", task.payload);
    };
    let result: CallToolResult = serde_json::from_value(Value::Object(result)).unwrap();
    let content = result.structured_content.expect("structured content");
    assert_eq!(content["status"], "done", "{content}");
}

// --- Drafts (v0.7 T02) ---------------------------------------------------------------------------

/// A draft job's one reply: `plan` in a JSON block at the end of `finish`'s summary.
fn hands_in(plan: &Value) -> Script {
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Two orders.\n```json\n{plan:#}\n```") }),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drafted_plan_runs_from_its_file() {
    let script = hands_in(&two_orders()).then(adds_sum()).then(writes_b());
    let server = FakeModelServer::start(script).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    // The job's id at once; its report says where the plan is.
    let (error, started) = call(
        &client,
        "ork_plan_draft",
        json!({ "goal": "Add Sum, and b" }),
    )
    .await;
    assert!(!error, "{started}");
    assert_eq!(started["status"], "queued", "{started}");
    let drafted = wait_for(&client, started["job"].as_str().unwrap()).await;
    assert_eq!(drafted["status"], "passed", "{drafted}");
    let file = drafted["report"]["draft"]["file"].as_str().unwrap();
    assert!(file.ends_with(".toml"), "{file}");
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    let given = orkestr8r::plan_file::PlanFile::parse(&written, orkestr8r::plan_file::Format::Toml)
        .unwrap();
    let mut asked = two_orders();
    asked["notes"] = json!("Add Sum, and b");
    assert_eq!(given.to_json(), asked);

    let (error, started) = call(&client, "ork_plan", json!({ "file": file })).await;
    assert!(!error, "{started}");
    let id = started["data"]["plan"]["id"].as_str().unwrap().to_string();
    let waited = wait_plan(&client, &id).await;
    assert_eq!(waited["status"], "done", "{waited}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_from_decisions_takes_from_as_text() {
    let server = FakeModelServer::start(hands_in(&two_orders())).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let decisions = "Pieces:\n- a: add Sum to src/calc.rs, decided: keep the name Sum\n- b: write src/b.txt, needs a";

    let (error, started) = call(&client, "ork_plan_draft", json!({ "from": decisions })).await;
    assert!(!error, "{started}");
    assert_eq!(started["status"], "queued", "{started}");
    let drafted = wait_for(&client, started["job"].as_str().unwrap()).await;
    assert_eq!(drafted["status"], "passed", "{drafted}");
    let file = drafted["report"]["draft"]["file"].as_str().unwrap();
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    assert!(written.contains("keep the name Sum"), "{written}");
    // The decisions went through stdin, into the model's first message.
    let requests = server.requests();
    let told = requests[0]["messages"][1]["content"].as_str().unwrap();
    assert!(told.contains(decisions), "{told}");
    assert!(told.contains("This stands."), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_can_be_revised_by_job_id() {
    let mut revised = two_orders();
    revised["name"] = json!("sum and b, renamed");
    let server = FakeModelServer::start(hands_in(&two_orders()).then(hands_in(&revised))).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let (error, started) = call(
        &client,
        "ork_plan_draft",
        json!({ "goal": "Add Sum, and b" }),
    )
    .await;
    assert!(!error, "{started}");
    let first = started["job"].as_str().unwrap().to_string();
    let drafted = wait_for(&client, &first).await;
    assert_eq!(drafted["status"], "passed", "{drafted}");

    let (error, started) = call(
        &client,
        "ork_plan_draft",
        json!({ "revise": first, "goal": "Rename the plan" }),
    )
    .await;
    assert!(!error, "{started}");
    assert_eq!(started["status"], "queued", "{started}");
    let second = started["job"].as_str().unwrap().to_string();
    assert_ne!(second, first);
    let drafted = wait_for(&client, &second).await;
    assert_eq!(drafted["status"], "passed", "{drafted}");
    let file = drafted["report"]["draft"]["file"].as_str().unwrap();
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    assert!(written.contains("sum and b, renamed"), "{written}");
    assert!(written.contains("Then: Rename the plan"), "{written}");
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn ork_plan_takes_one_plan_from_inside_the_repo() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let plan = two_orders();
    std::fs::write(ws.dir().join("outside.json"), plan.to_string()).unwrap();
    let outside = ws.dir().join("outside.json").display().to_string();

    for (args, says) in [
        (json!({}), "give one of"),
        (json!({ "plan": plan, "file": "plan.json" }), "give one of"),
        (
            json!({ "file": "../outside.json" }),
            "outside the repository",
        ),
        (json!({ "file": outside }), "outside the repository"),
        (json!({ "file": ".git/config" }), "off limits"),
        (json!({ "file": "gone.json" }), "can't read the plan"),
    ] {
        let (error, result) = call(&client, "ork_plan", args.clone()).await;
        assert!(error, "{args}: {result}");
        let message = result["error"].as_str().unwrap();
        assert!(message.contains(says), "{args}: {message}");
    }
    assert!(!ws.repo.join(".ork/plans").exists(), "nothing started");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_tasks_a_draft_is_a_task_that_completes_with_its_report() {
    use rmcp::model::{CallToolResponse, CallToolResult, TaskPayload};
    let server = FakeModelServer::start(hands_in(&two_orders())).await;
    let ws = workspace(&server);
    let client = connect_with_tasks(&ws).await;

    let args = json!({ "goal": "Add Sum, and b" });
    let params = CallToolRequestParams::new("ork_plan_draft")
        .with_arguments(args.as_object().unwrap().clone());
    let created = match client.call_tool_once(params).await.expect("a response") {
        CallToolResponse::Task(created) => created,
        other => panic!("expected a task, got {other:?}"),
    };
    let task = settled(&client, &created.task.task_id, 60).await;

    let TaskPayload::Completed { result } = task.payload else {
        panic!("expected a completed task, got {:?}", task.payload);
    };
    let result: CallToolResult = serde_json::from_value(Value::Object(result)).unwrap();
    let content = result.structured_content.expect("structured content");
    let file = content["report"]["draft"]["file"].as_str().unwrap();
    assert!(ws.repo.join(file).is_file(), "{content}");
}

#[tokio::test]
async fn a_plan_file_your_config_calls_secret_is_refused() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git grep"],
        "secrets": { "deny": ["private/**"] },
    }));
    ws.write("private/plan.json", &two_orders().to_string());
    let client = connect(&ws).await;

    let args = json!({ "file": "private/plan.json" });
    let (error, result) = call(&client, "ork_plan", args).await;

    assert!(error, "{result}");
    let message = result["error"].as_str().unwrap();
    assert!(message.contains("is a secret file"), "{message}");
}

/// A text in a repo may tell your agent to ask about a file of yours, and its `ork.json` may say which model hears it.
#[tokio::test]
async fn ork_ask_reads_only_the_projects_files() {
    let server = FakeModelServer::start(Script::new().text("It adds.")).await;
    let ws = workspace(&server);
    ws.write("src/calc.rs", "fn sum() {}\n");
    let yours = ws.dir().join("diary.txt");
    std::fs::write(&yours, "private\n").unwrap();
    let client = connect(&ws).await;
    let about = |path: &str| json!({ "question": "What is it?", "paths": ["src/calc.rs", path] });

    for path in [&yours.display().to_string(), "../diary.txt", ".git/config"] {
        let (error, result) = call(&client, "ork_ask", about(path)).await;
        assert!(error, "{path}: {result}");
        let message = result["error"].as_str().unwrap();
        assert!(message.starts_with("refused: "), "{path}: {message}");
    }
    assert!(server.requests().is_empty());

    let whole = ws.repo.join("src/calc.rs").display().to_string();
    let (error, result) = call(&client, "ork_ask", about(&whole)).await;
    assert!(!error, "{result}");
}

/// Only asking Windows whether such a path exists would connect to the server and sign in to it.
#[cfg(windows)]
#[tokio::test]
async fn a_path_on_another_machine_is_refused_by_its_text() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    for path in [r"\\server\share\x", "//server/share/x", r"\/server\share\x"] {
        assert!(orkestr8r::cli::commands::on_another_machine(path), "{path}");
        for (tool, args) in [
            ("ork_plan", json!({ "file": path })),
            ("ork_plan_draft", json!({ "goal": "x", "paths": [path] })),
            ("ork_ask", json!({ "question": "x", "paths": [path] })),
        ] {
            let started = std::time::Instant::now();
            let (error, result) = call(&client, tool, args).await;
            assert!(error, "{tool} {path}: {result}");
            let message = result["error"].as_str().unwrap();
            assert!(
                message.contains("outside the repository")
                    || message.contains("on another machine"),
                "{tool} {path}: {message}"
            );
            // A look-up of a server that isn't there takes seconds.
            assert!(started.elapsed() < Duration::from_secs(5), "{tool} {path}");
        }
    }
    assert!(server.requests().is_empty());
}

/// A running plan, written by hand: its state and one merged event in its events file.
fn hand_plan(ws: &Workspace, id: &str) -> String {
    use orkestr8r::plans::{OrderState, PlanState, PlanStatus};
    let now = chrono::Utc::now();
    let state = PlanState {
        id: id.to_string(),
        name: None,
        status: PlanStatus::Running,
        branch: format!("ork/{id}"),
        base: "head".to_string(),
        base_sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
        orders: vec![OrderState::pending("one")],
        created_at: now,
        updated_at: now,
        finished_at: None,
        reason: None,
        start_checks: None,
        width: None,
        findings: Vec::new(),
        unreviewed: Vec::new(),
        flaky: Vec::new(),
        preparing: None,
    };
    let dir = ws.repo.join(".ork").join("plans").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    let event = json!({
        "event": "merge",
        "plan": id,
        "order": "one",
        "job": "j1",
        "ok": true,
        "commit": "0123456789abcdef0123456789abcdef01234567",
    });
    let text = format!("{}\n", event);
    std::fs::write(dir.join("events.jsonl"), &text).unwrap();
    text.len().to_string()
}

#[tokio::test]
async fn ork_wait_until_change_on_a_plan_returns_the_change_and_cursor() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let id = "p-abcd1234";
    let cursor = hand_plan(&ws, id);

    let (error, result) = call(
        &client,
        "ork_wait",
        json!({ "jobs": [id], "until": "change", "timeout_s": 5 }),
    )
    .await;

    assert!(!error, "{result}");
    let changes = json!([{ "kind": "merged", "order": "one", "job": "j1" }]);
    assert_eq!(result["data"]["changes"], changes, "{result}");
    assert_eq!(result["data"]["cursor"].to_string(), cursor, "{result}");

    // The cursor goes back as it came, a number: nothing more has happened since.
    let since = result["data"]["cursor"].clone();
    let (error, result) = call(
        &client,
        "ork_wait",
        json!({ "jobs": [id], "until": "change", "since": since, "timeout_s": 1 }),
    )
    .await;
    assert!(!error, "{result}");
    assert_eq!(result["data"]["timed_out"], true, "{result}");
}

#[tokio::test]
async fn ork_wait_until_change_on_a_job_is_an_error() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let (error, result) = call(
        &client,
        "ork_wait",
        json!({ "jobs": ["j1"], "until": "change", "timeout_s": 5 }),
    )
    .await;

    assert!(error, "{result}");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("is for a plan: j1 is a job"),
        "{result}"
    );
}

#[tokio::test]
async fn ork_result_report_on_a_plan_returns_the_report() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let id = "p-abcd1234";
    hand_plan(&ws, id);
    // A plan.json the report loads, with the one order.
    let plan = json!({ "orders": [{ "id": "one", "goal": "do it", "write_scope": ["src/**"], "checks": ["true"] }] });
    let dir = ws.repo.join(".ork").join("plans").join(id);
    std::fs::write(
        dir.join("plan.json"),
        serde_json::to_string_pretty(&plan).unwrap(),
    )
    .unwrap();

    let (error, result) = call(&client, "ork_result", json!({ "job": id, "report": true })).await;

    assert!(!error, "{result}");
    assert_eq!(result["data"]["plan"], id, "{result}");
    assert_eq!(result["data"]["branch"], format!("ork/{id}"), "{result}");
    assert_eq!(result["data"]["orders"][0]["id"], "one", "{result}");
}

#[tokio::test]
async fn ork_result_with_no_job_returns_the_open_list() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;

    let (error, result) = call(&client, "ork_result", json!({})).await;

    assert!(!error, "{result}");
    assert_eq!(result["data"]["open"], json!([]), "{result}");
}

#[test]
fn a_local_path_isnt_on_another_machine() {
    for path in ["src/a.rs", "../a.rs", "/tmp/a.rs", r"C:\repo\a.rs", "", "/"] {
        assert!(
            !orkestr8r::cli::commands::on_another_machine(path),
            "{path}"
        );
    }
}

/// What the command line refuses, the tool has to refuse itself.
#[tokio::test]
async fn ork_plan_draft_says_what_is_missing_or_too_much() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    for (args, says) in [
        (json!({}), "what should the plan do?"),
        (
            json!({ "goal": "x", "revise": "abcd", "from": "notes" }),
            "no draft abcd",
        ),
    ] {
        let (error, result) = call(&client, "ork_plan_draft", args).await;
        assert!(error, "{result}");
        assert!(result["error"].as_str().unwrap().contains(says), "{result}");
    }
    assert!(server.requests().is_empty());
}

/// A plan with 20 findings briefs to under 6 KB: the whole state would carry every order's
/// jobs, verifiers, reviews and proofs, and each finding's case.
#[test]
fn a_plan_with_20_findings_briefs_to_under_6_kb() {
    use orkestr8r::mcp::brief::brief;
    use orkestr8r::plans::{
        FindingProof, OrderState, PlanFinding, PlanState, PlanStatus, ProofStatus,
    };
    use orkestr8r::review::Finding;
    let now = chrono::Utc::now();
    let mut order = OrderState::pending("one");
    order.job = Some("abcd1234".to_string());
    order.jobs = vec!["abcd1234".to_string()];
    order.reviews = vec!["ef01".to_string()];
    let findings = (0..20)
        .map(|i| PlanFinding {
            order: "one".to_string(),
            job: "ef01".to_string(),
            finding: Finding {
                path: format!("src/file_{i}.rs"),
                line: i + 1,
                what: format!(
                    "finding {i}: the value is used before it is checked, and the check \
                     that should catch it runs only after the work is done"
                ),
                case: "do the thing, then watch it fail in a way that is hard to see".to_string(),
            },
            proof: Some(FindingProof::of(ProofStatus::Proved, Some("ef02"))),
        })
        .collect();
    let state = PlanState {
        id: "p-abcd1234".to_string(),
        name: Some("twenty findings".to_string()),
        status: PlanStatus::Done,
        branch: "ork/p-abcd1234".to_string(),
        base: "head".to_string(),
        base_sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
        orders: vec![order],
        created_at: now,
        updated_at: now,
        finished_at: None,
        reason: Some("why it waits".to_string()),
        start_checks: None,
        width: None,
        findings,
        unreviewed: vec!["two".to_string()],
        flaky: Vec::new(),
        preparing: None,
    };
    let brief = brief(&state);
    assert_eq!(brief["id"], "p-abcd1234");
    assert_eq!(brief["merged"], "0 of 1");
    assert_eq!(brief["findings"].as_array().unwrap().len(), 20);
    assert_eq!(brief["findings"][0]["number"], 1);
    assert_eq!(brief["findings"][19]["number"], 20);
    assert_eq!(brief["findings"][0]["outcome"], "fixing");
    let what = brief["findings"][0]["what"].as_str().unwrap();
    assert!(what.chars().count() <= 111, "{what}");
    assert_eq!(brief["reason"], "why it waits");
    let size = serde_json::to_string(&brief).unwrap().len();
    assert!(size < 6 * 1024, "brief is {size} bytes: {brief}");
}

/// `ork_result` with a plan id and `findings: true` returns the findings in full — `what`
/// untruncated, with `case` and `proof` — and nothing else: no brief, no other state.
#[tokio::test]
async fn ork_result_with_findings_returns_full_findings_and_nothing_else() {
    use orkestr8r::plans::{
        FindingProof, OrderState, PlanFinding, PlanState, PlanStatus, ProofStatus,
    };
    use orkestr8r::review::Finding;

    let server = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let id = "p-abcd1234";
    let now = chrono::Utc::now();
    let mut proof = FindingProof::of(ProofStatus::Proved, Some("ef02"));
    proof.test = Some("test_overflow".to_string());
    proof.sentence = Some("a + b overflows".to_string());
    proof.source = Some("src/calc.rs".to_string());
    let state = PlanState {
        id: id.to_string(),
        name: Some("findings".to_string()),
        status: PlanStatus::Done,
        branch: format!("ork/{id}"),
        base: "head".to_string(),
        base_sha: "0123456789abcdef0123456789abcdef01234567".to_string(),
        orders: vec![OrderState::pending("one")],
        created_at: now,
        updated_at: now,
        finished_at: None,
        reason: None,
        start_checks: None,
        width: None,
        findings: vec![
            PlanFinding {
                order: "one".to_string(),
                job: "ef01".to_string(),
                finding: Finding {
                    path: "src/calc.rs".to_string(),
                    line: 5,
                    what: "no overflow check: the value is used before it is checked, and the check comes too late to matter".to_string(),
                    case: "a + b overflows".to_string(),
                },
                proof: Some(proof),
            },
            PlanFinding {
                order: "one".to_string(),
                job: "ef01".to_string(),
                finding: Finding {
                    path: "src/calc.rs".to_string(),
                    line: 9,
                    what: "second finding".to_string(),
                    case: "call it twice".to_string(),
                },
                proof: None,
            },
        ],
        unreviewed: Vec::new(),
        flaky: Vec::new(),
        preparing: None,
    };
    let dir = ws.repo.join(".ork").join("plans").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    let plan = json!({ "orders": [{ "id": "one", "goal": "x", "checks": ["x"] }] });
    std::fs::write(dir.join("plan.json"), plan.to_string()).unwrap();

    // Without `findings`: the brief, with one move to make beside it, not the whole state.
    let (error, result) = call(&client, "ork_result", json!({ "job": id })).await;
    assert!(!error, "{result}");
    let plan = &result["data"]["plan"];
    assert_eq!(plan["merged"], "0 of 1", "{result}");
    assert!(plan["findings"][0].get("case").is_none(), "{result}");
    assert_eq!(result["data"]["next"], format!("ork plan apply {id}"));

    let (error, result) = call(
        &client,
        "ork_result",
        json!({ "job": id, "findings": true }),
    )
    .await;

    assert!(!error, "{result}");
    assert_eq!(result["status"], "done", "{result}");
    // Nothing else: no brief, no other state.
    let mut keys: Vec<&str> = result["data"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["findings"], "{result}");
    assert_eq!(result["data"]["findings"].as_array().unwrap().len(), 2);
    let first = &result["data"]["findings"][0];
    assert_eq!(first["number"], 1);
    assert_eq!(first["order"], "one");
    assert_eq!(first["job"], "ef01");
    assert_eq!(first["path"], "src/calc.rs");
    assert_eq!(first["line"], 5);
    assert_eq!(
        first["what"],
        "no overflow check: the value is used before it is checked, and the check comes too late to matter"
    );
    assert_eq!(first["case"], "a + b overflows");
    assert_eq!(first["proof"]["status"], "proved");
    assert_eq!(first["proof"]["job"], "ef02");
    assert_eq!(first["proof"]["test"], "test_overflow");
    assert_eq!(first["proof"]["sentence"], "a + b overflows");
    assert_eq!(first["proof"]["source"], "src/calc.rs");
    let second = &result["data"]["findings"][1];
    assert_eq!(second["number"], 2);
    assert_eq!(second["case"], "call it twice");
    assert!(second["proof"].is_null(), "{result}");
}

/// A passed check's `tail` is noise for the agent: `ork_result` drops it, and keeps a failing
/// check's whole.
#[tokio::test]
async fn ork_result_drops_a_passed_checks_tail_and_keeps_a_failing_ones() {
    let finish = || Script::new().tool_call("finish", json!({ "summary": "done" }));
    let server =
        FakeModelServer::start(adds_sum().then(finish()).then(finish()).then(finish())).await;
    let ws = workspace(&server);
    let client = connect(&ws).await;
    let (_, queued) = call(
        &client,
        "ork_delegate",
        json!({
            "goal": "Add Sum to src/calc.rs",
            "write_scope": ["src/**"],
            "checks": [
                "git grep --untracked Sum -- src/calc.rs",
                "git grep --untracked --bogus Sum",
            ],
        }),
    )
    .await;
    let job = queued["job"].as_str().unwrap().to_string();
    let ended = wait_for(&client, &job).await;
    assert_eq!(ended["status"], "failed_checks", "{ended}");

    let (error, result) = call(&client, "ork_result", json!({ "job": job })).await;

    assert!(!error, "{result}");
    let checks = result["report"]["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 2, "{result}");
    assert_eq!(checks[0]["exit"], 0, "{result}");
    assert_eq!(checks[0]["tail"], "", "{result}");
    assert_ne!(checks[1]["exit"], 0, "{result}");
    assert!(
        checks[1]["tail"].as_str().is_some_and(|t| !t.is_empty()),
        "{result}"
    );
}

/// Codex stops a tool call at 60 s; Claude Code doesn't, and each call costs it a step.
#[test]
fn a_wait_is_as_long_as_the_client_allows() {
    use orkestr8r::mcp::wait_s;
    assert_eq!(wait_s(None), (45, 50));
    assert_eq!(wait_s(Some("codex-mcp-client")), (45, 50));
    assert_eq!(wait_s(Some("claude-code")), (600, 600));
}

/// Since protocol 2026-07-28 there's no handshake: a client says who it is with each request. ork
/// didn't look there, and Claude Code's waits ended after 50 s instead of ten minutes.
#[tokio::test]
async fn claude_code_is_recognised_with_and_without_a_handshake() {
    use rmcp::model::{ClientCapabilities, ClientConfig, Implementation, ProtocolVersion};
    use rmcp::{ClientLifecycleMode, serve_client_with_lifecycle};
    let model = FakeModelServer::start(Script::new()).await;
    let ws = workspace(&model);
    let modern = ClientLifecycleMode::Discover {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
    };
    for (name, lifecycle, waits) in [
        ("claude-code", ClientLifecycleMode::Initialize, (600, 600)),
        ("claude-code", modern.clone(), (600, 600)),
        ("another", modern, orkestr8r::mcp::wait_s(None)),
    ] {
        let (server_end, client_end) = tokio::io::duplex(1 << 20);
        let server = OrkServer::new(ws.repo.clone(), ws.env.clone(), CancellationToken::new());
        let running = server.clone();
        tokio::spawn(async move {
            if let Ok(running) = running.serve(server_end).await {
                let _ = running.waiting().await;
            }
        });
        let info = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new(name, "1.0.0"),
        );
        let client = serve_client_with_lifecycle(info, client_end, lifecycle)
            .await
            .expect("the client connects");

        client
            .call_tool(CallToolRequestParams::new("ork_result"))
            .await
            .expect("a result");

        assert_eq!(server.wait_s(), waits, "{name}");
    }
}
