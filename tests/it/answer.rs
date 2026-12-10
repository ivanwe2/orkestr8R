//! The waiting pause (v0.6 T08): a grunt that can't go on without an answer calls `ask`; its job
//! waits (exit 3), and `ork answer` resumes the same conversation from the transcript, the answer
//! as the `ask` call's result.

use orkestr8r::cli::exit;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

/// Asks first; once answered, adds Sum and finishes.
fn asks_then_works() -> Script {
    Script::new()
        .tool_call("ask", json!({ "question": "What should the function be called?" }))
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "added Sum" }))
}

fn workspace(server: &FakeModelServer) -> Workspace {
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws
}

async fn ork(ws: &Workspace, args: &[&str]) -> (i32, Value) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap_or(Value::Null);
    assert!(result != Value::Null, "{}{}", out.stdout, out.stderr);
    (out.code, result)
}

fn tool_names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grunt_that_asks_waits_and_the_answer_resumes_it() {
    let server = FakeModelServer::start(asks_then_works()).await;
    let ws = workspace(&server);

    let (code, result) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "Add a sum function",
            "--scope",
            "src/**",
            "--check",
            CHECK,
        ],
    )
    .await;

    assert_eq!(code, exit::WAITING, "{result:#}");
    assert_eq!(result["status"], "waiting");
    let report = &result["report"];
    assert_eq!(
        report["open_questions"],
        json!(["What should the function be called?"])
    );
    let job = result["job"].as_str().unwrap().to_string();
    assert!(tool_names(&server.requests()[0]).contains(&"ask".to_string()));
    // `ork wait` on it says it waits for you, too.
    let (code, _) = ork(&ws, &["wait", &job]).await;
    assert_eq!(code, exit::WAITING);
    let asked = server.requests().len();

    let (code, result) = ork(&ws, &["answer", &job, "Call it Sum"]).await;
    assert_eq!(code, exit::OK, "{result:#}");
    let (code, result) = ork(&ws, &["wait", &job, "--timeout", "60"]).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    // The same conversation: the first request after the answer carries everything before, and
    // ends with the answer as the `ask` call's result.
    let requests = server.requests();
    let resumed = &requests[asked];
    let messages = resumed["messages"].as_array().unwrap();
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "tool");
    assert!(
        last["content"].as_str().unwrap().contains("Call it Sum"),
        "{last}"
    );
    let ask_call = messages
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(ask_call["tool_calls"][0]["id"], last["tool_call_id"]);
    assert_eq!(messages[0]["role"], "system");
    assert!(messages.len() > 3, "the whole history: {messages:#?}");
    // The report covers both runs.
    let report = &result["report"];
    assert!(report["turns"].as_u64().unwrap() >= 3, "{report}");
    let calc =
        std::fs::read_to_string(ws.repo.join(format!(".ork/worktrees/{job}/src/calc.rs"))).unwrap();
    assert!(calc.contains("Sum"), "{calc}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_waiting_job_takes_an_answer() {
    let server =
        FakeModelServer::start(Script::new().tool_call("finish", json!({ "summary": "nothing" })))
            .await;
    let ws = workspace(&server);
    let (_, result) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "Add Sum",
            "--scope",
            "src/**",
            "--check",
            CHECK,
            "--max-repairs",
            "0",
        ],
    )
    .await;
    let job = result["job"].as_str().unwrap().to_string();

    let (code, result) = ork(&ws, &["answer", &job, "Sum"]).await;

    assert_eq!(code, exit::ERROR);
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("only a job that asked"),
        "{result:#}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_that_says_ask_false_has_no_ask_tool() {
    let server =
        FakeModelServer::start(Script::new().tool_call("finish", json!({ "summary": "nothing" })))
            .await;
    let ws = workspace(&server);
    let order = ws.dir().join("order.json");
    std::fs::write(
        &order,
        json!({ "goal": "Add Sum", "write_scope": ["src/**"], "checks": [CHECK],
                "max_repairs": 0, "ask": false })
        .to_string(),
    )
    .unwrap();

    let (code, _) = ork(&ws, &["run", order.to_str().unwrap()]).await;

    assert_eq!(code, exit::CHECKS_FAILED);
    let names = tool_names(&server.requests()[0]);
    assert!(!names.contains(&"ask".to_string()), "{names:?}");
    assert!(names.contains(&"finish".to_string()));
}
