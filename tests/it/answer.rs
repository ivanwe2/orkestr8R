//! The waiting pause (v0.6 T08): a grunt that can't go on without an answer calls `ask`; its job
//! waits (exit 3), and `ork answer` resumes the same conversation from the transcript, the answer
//! as the `ask` call's result.

use orkestr8r::cli::exit;
use orkestr8r::orders::Order;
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

/// A job reads `waiting` before its worker is done tidying up. Answered at once, it used to stay queued for good: the new
/// worker found the lock taken and left.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_waits_for_the_last_worker_to_leave() {
    let server = FakeModelServer::start(asks_then_works()).await;
    let ws = workspace(&server);
    let order = ["--goal", "Add a sum function", "--scope", "src/**"];
    let run = [&["run"], &order[..], &["--check", CHECK]].concat();
    let (code, result) = ork(&ws, &run).await;
    assert_eq!(code, exit::WAITING, "{result:#}");
    let job = result["job"].as_str().unwrap().to_string();

    let path = ws.repo.join(format!(".ork/jobs/{job}/lock"));
    let lock = std::fs::File::create(path).unwrap();
    lock.lock().unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2_500));
        drop(lock);
    });
    let (code, result) = ork(&ws, &["answer", &job, "Call it Sum"]).await;
    assert_eq!(code, exit::OK, "{result:#}");
    let (code, result) = ork(&ws, &["wait", &job, "--timeout", "60"]).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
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

/// A `finish` with `summary` and `answer` as a field, as the tool now offers it.
fn hands_in_field(answer: &Value) -> Script {
    Script::new().tool_call(
        "finish",
        json!({ "summary": "Here it is.", "answer": answer }),
    )
}

/// A `finish` whose summary is a sentence and `answer` in a JSON block.
fn hands_in(answer: &Value) -> Script {
    let answer = serde_json::to_string_pretty(answer).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Here it is.\n\n```json\n{answer}\n```") }),
    )
}

/// A repo with `src/a.rs` (three lines) and a secret `.env`, and a model that answers with `script`.
async fn placing(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/a.rs", "fn one() {}\nfn two() {}\nfn three() {}\n");
    ws.write(".env", "TOKEN=secret\n");
    ws.commit("a file");
    (ws, server)
}

/// `ork run ORDER --json` for an order whose answer is places.
async fn places_order(ws: &Workspace, order: &Value) -> (i32, Value) {
    let file = ws.dir().join("order.json");
    std::fs::write(&file, order.to_string()).unwrap();
    let out = run_cli(
        &["run", file.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let result = json_lines(&out.stdout).pop().unwrap_or(Value::Null);
    assert!(result != Value::Null, "{}{}", out.stdout, out.stderr);
    (out.code, result)
}

fn places_order_json() -> Value {
    json!({
        "goal": "Where is one defined?",
        "mode": "readonly",
        "answer": "places",
        "max_repairs": 0,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn good_places_are_in_the_report_with_the_answer_as_its_summary() {
    let answer = json!({
        "answer": "In src/a.rs, one is defined on line 1.",
        "places": [{ "path": "src/a.rs", "from": 1, "to": 2, "why": "one and two" }],
    });
    let (ws, server) = placing(hands_in(&answer)).await;

    let (code, result) = places_order(&ws, &places_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let report = &result["report"];
    assert_eq!(report["summary"], "In src/a.rs, one is defined on line 1.");
    assert_eq!(
        report["places"],
        json!([{
            "path": "src/a.rs",
            "from": 1,
            "to": 2,
            "why": "one and two",
            "text": "    1 │ fn one() {}\n    2 │ fn two() {}\n",
        }])
    );
    // The model was told the form, and could only read.
    let request = &server.requests()[0];
    let names = tool_names(request);
    assert_eq!(names, ["read_file", "list_dir", "grep", "finish"]);
    let told = request["messages"][1]["content"].as_str().unwrap();
    assert!(told.contains("\"places\""), "{told}");
    assert!(!told.contains("## Files you may change"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finish_with_answer_as_a_field_is_accepted() {
    let answer = json!({
        "answer": "In src/a.rs, one is defined on line 1.",
        "places": [{ "path": "src/a.rs", "from": 1, "to": 2, "why": "one and two" }],
    });
    let (ws, server) = placing(hands_in_field(&answer)).await;

    let (code, result) = places_order(&ws, &places_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(server.requests().len(), 1);
    let report = &result["report"];
    assert_eq!(report["summary"], "In src/a.rs, one is defined on line 1.");
    assert_eq!(
        report["places"],
        json!([{
            "path": "src/a.rs",
            "from": 1,
            "to": 2,
            "why": "one and two",
            "text": "    1 │ fn one() {}\n    2 │ fn two() {}\n",
        }])
    );
    // The first request offered `answer` as required, in the places shape.
    let requests = server.requests();
    let finish = requests[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["function"]["name"] == "finish")
        .unwrap();
    assert_eq!(
        finish["function"]["parameters"]["required"],
        json!(["summary", "answer"])
    );
    assert_eq!(
        finish["function"]["parameters"]["properties"]["answer"]["required"],
        json!(["answer", "places"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finish_without_answer_gets_the_example_back() {
    let good = hands_in_field(&json!({
        "answer": "In src/a.rs, one is defined on line 1.",
        "places": [{ "path": "src/a.rs", "from": 1, "to": 1, "why": "one" }],
    }));
    let (ws, server) = placing(
        Script::new()
            .tool_call("finish", json!({ "summary": "Here it is." }))
            .then(good),
    )
    .await;

    let (code, result) = places_order(&ws, &places_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let feedback = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(
        feedback.contains("`answer` is missing: call finish with `answer`"),
        "{feedback}"
    );
    assert!(
        feedback.contains(r#"{"answer": "the answer in a few sentences", "places": [{"path": "src/a.rs", "from": 1, "to": 20, "why": "one short line"}]}"#),
        "{feedback}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_file_a_range_past_the_end_a_secret_and_too_many_places_go_back() {
    let thirteen: Vec<Value> = (0..13)
        .map(|_| json!({ "path": "src/a.rs", "from": 1, "to": 1, "why": "one" }))
        .collect();
    let cases = [
        (
            json!([{ "path": "src/gone.rs", "from": 1, "to": 1, "why": "x" }]),
            "src/gone.rs",
        ),
        (
            json!([{ "path": "src/a.rs", "from": 1, "to": 9, "why": "x" }]),
            "3 lines",
        ),
        (
            json!([{ "path": ".env", "from": 1, "to": 1, "why": "x" }]),
            "secret",
        ),
        (json!(thirteen), "13 places"),
    ];
    for (places, expected) in cases {
        let bad = hands_in(&json!({ "answer": "Here.", "places": places }));
        let good = hands_in(&json!({
            "answer": "Here.",
            "places": [{ "path": "src/a.rs", "from": 1, "to": 1, "why": "one" }],
        }));
        let (ws, server) = placing(bad.then(good)).await;

        let (code, result) = places_order(&ws, &places_order_json()).await;

        assert_eq!(code, exit::OK, "{expected}: {result:#}");
        assert_eq!(result["status"], "passed", "{expected}: {result:#}");
        let requests = server.requests();
        assert_eq!(requests.len(), 2, "{expected}");
        let feedback = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap();
        assert!(feedback.contains(expected), "{expected}: {feedback}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn three_bad_tries_give_up() {
    let bad = hands_in(&json!({
        "answer": "Here.",
        "places": [{ "path": "src/gone.rs", "from": 1, "to": 1, "why": "x" }],
    }));
    let (ws, server) = placing(bad.clone().then(bad.clone()).then(bad)).await;

    let (code, result) = places_order(&ws, &places_order_json()).await;

    assert_eq!(code, exit::CHECKS_FAILED, "{result:#}");
    assert_eq!(result["status"], "gave_up", "{result:#}");
    assert_eq!(server.requests().len(), 3);
    assert_eq!(result["report"]["reason"], "no valid places in 3 tries");
}

#[tokio::test(flavor = "multi_thread")]
async fn after_three_tries_the_places_that_are_right_are_kept() {
    let half = hands_in(&json!({
        "answer": "Here.",
        "places": [
            { "path": "src/a.rs", "from": 1, "to": 1, "why": "one" },
            { "path": "src/gone.rs", "from": 1, "to": 1, "why": "x" },
        ],
    }));
    let (ws, server) = placing(half.clone().then(half.clone()).then(half)).await;

    let (code, result) = places_order(&ws, &places_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(server.requests().len(), 3);
    let report = &result["report"];
    let places = report["places"].as_array().unwrap();
    assert_eq!(places.len(), 1, "{report:#}");
    assert_eq!(places[0]["path"], "src/a.rs");
    let summary = report["summary"].as_str().unwrap();
    assert!(
        summary.starts_with("Here.\n(left out: places[1] src/gone.rs"),
        "{summary}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_place_is_cut_not_sent_back() {
    let answer = json!({
        "answer": "The whole file.",
        "places": [{ "path": "src/long.rs", "from": 11, "to": 110, "why": "all of it" }],
    });
    let (ws, server) = placing(hands_in(&answer)).await;
    let long: String = (1..=120).map(|n| format!("line {n}\n")).collect();
    ws.write("src/long.rs", &long);
    ws.commit("a long file");

    let (code, result) = places_order(&ws, &places_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(server.requests().len(), 1);
    let place = &result["report"]["places"][0];
    assert_eq!((&place["from"], &place["to"]), (&json!(11), &json!(110)));
    let text = place["text"].as_str().unwrap();
    assert!(text.starts_with("   11 │ line 11\n"), "{text}");
    assert!(
        text.ends_with("   90 │ line 90\n… 20 more lines\n"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_with_an_answer_that_can_write_is_refused() {
    let (ws, server) = placing(Script::new()).await;
    let order = json!({
        "goal": "Where is one defined?",
        "answer": "places",
        "write_scope": ["src/**"],
        "checks": ["git grep x"],
    });

    let (code, result) = places_order(&ws, &order).await;

    assert_eq!(code, exit::ERROR, "{result:#}");
    let error = result["error"].as_str().unwrap();
    assert!(error.contains("answer: places"), "{error}");
    assert!(server.requests().is_empty());
}

/// Asks first; once answered, writes `docs/extra.txt` (outside `src/**`) and finishes.
fn asks_then_writes_outside() -> Script {
    Script::new()
        .tool_call("ask", json!({ "question": "Where should the note go?" }))
        .tool_call(
            "write_file",
            json!({ "path": "docs/extra.txt", "content": "extra\n" }),
        )
        .tool_call("finish", json!({ "summary": "wrote the note" }))
}

#[tokio::test(flavor = "multi_thread")]
async fn answer_with_scope_persists_the_glob_and_the_resumed_run_writes_it() {
    let server = FakeModelServer::start(asks_then_writes_outside()).await;
    let ws = workspace(&server);
    ws.write("docs/keep.txt", "keep\n");
    ws.commit("a docs folder");

    let (code, result) = ork(
        &ws,
        &[
            "run",
            "--goal",
            "Write the note",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q extra -- docs/extra.txt",
        ],
    )
    .await;
    assert_eq!(code, exit::WAITING, "{result:#}");
    let job = result["job"].as_str().unwrap().to_string();
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    assert_eq!(
        store.load_order(&job).unwrap().write_scope,
        vec!["src/**".to_string()]
    );

    // The same glob twice, plus one already there: each lands once.
    let (code, result) = ork(
        &ws,
        &[
            "answer",
            &job,
            "docs/extra.txt",
            "--scope",
            "docs/**",
            "--scope",
            "docs/**",
            "--scope",
            "src/**",
        ],
    )
    .await;
    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(
        store.load_order(&job).unwrap().write_scope,
        vec!["src/**".to_string(), "docs/**".to_string()]
    );
    // The guard built from the stored order accepts the file now.
    let guard = orkestr8r::tools::PathGuard::new(
        &ws.repo.join(format!(".ork/worktrees/{job}")),
        &store.load_order(&job).unwrap().write_scope,
        orkestr8r::secrets::Secrets::built_in(),
    )
    .unwrap();
    assert!(guard.resolve("docs/extra.txt", true).is_ok());

    let (code, result) = ork(&ws, &["wait", &job, "--timeout", "60"]).await;
    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let extra =
        std::fs::read_to_string(ws.repo.join(format!(".ork/worktrees/{job}/docs/extra.txt")))
            .unwrap();
    assert_eq!(extra, "extra\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn answer_with_a_bad_glob_is_refused_and_the_job_stays_waiting() {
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
    let job = result["job"].as_str().unwrap().to_string();

    let (code, result) = ork(&ws, &["answer", &job, "Sum", "--scope", "[bad"]).await;
    assert_eq!(code, exit::ERROR, "{result:#}");
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    assert_eq!(
        store.load_order(&job).unwrap().write_scope,
        vec!["src/**".to_string()]
    );
    assert_eq!(
        store.load(&job).unwrap().status,
        orkestr8r::orders::JobStatus::Waiting
    );
}

#[test]
fn an_old_order_with_draft_true_reads_as_a_plan() {
    let order: Order = serde_json::from_value(json!({
        "goal": "Plan it",
        "mode": "readonly",
        "draft": true,
    }))
    .unwrap();
    assert_eq!(order.answer, Some(orkestr8r::orders::Form::Plan));
    // And a form's name reads as itself; false and null are no form.
    let places: Order = serde_json::from_value(json!({ "goal": "x", "answer": "places" })).unwrap();
    assert_eq!(places.answer, Some(orkestr8r::orders::Form::Places));
    let none: Order = serde_json::from_value(json!({ "goal": "x", "draft": false })).unwrap();
    assert_eq!(none.answer, None);
    let null: Order = serde_json::from_value(json!({ "goal": "x", "answer": null })).unwrap();
    assert_eq!(null.answer, None);
}
