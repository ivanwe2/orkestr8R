use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

#[tokio::test]
async fn the_request_carries_the_numbered_files() {
    let server = FakeModelServer::start(Script::new().text("Sum is at src/calc.rs:2.")).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    ws.write(
        "src/calc.rs",
        "pub struct Calc;\npub fn sum(a: i32, b: i32) -> i32 { a + b }\n",
    );

    let out = run_cli(
        &["ask", "Where is sum?", "--path", "src/calc.rs"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let request = &server.requests()[0];
    assert!(request.get("tools").is_none(), "no tools for ask");
    assert_eq!(
        request["messages"][0]["content"],
        "Answer the question about the files below. Be concise. Cite file:line where it helps."
    );
    let user = request["messages"][1]["content"].as_str().unwrap();
    assert!(user.starts_with("Where is sum?\n"), "{user}");
    assert!(
        user.contains("## src/calc.rs\n```\n    1 │ pub struct Calc;\n    2 │ pub fn sum"),
        "{user}"
    );
}

#[tokio::test]
async fn the_answer_is_printed_without_think_blocks() {
    let server =
        FakeModelServer::start(Script::new().text("<think>it's on line 2</think>Line 2.")).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    ws.write("a.txt", "x\n");

    let out = run_cli(
        &["ask", "Where?", "--path", "a.txt"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert_eq!(out.stdout, "Line 2.\n");
}

#[tokio::test]
async fn with_json_the_answer_is_in_data() {
    let server = FakeModelServer::start(Script::new().text("Line 2.")).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    ws.write("a.txt", "x\n");

    let out = run_cli(
        &["ask", "Where?", "--path", "a.txt", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK);
    let events = json_lines(&out.stdout);
    assert_eq!(events[0]["event"], "call");
    assert_eq!(events[0]["server"], "box");
    let data = &events.last().unwrap()["data"];
    assert_eq!(data["answer"], "Line 2.");
    assert_eq!(data["model"], "fake-model");
    assert_eq!(
        (data["tokens_in"].as_u64(), data["tokens_out"].as_u64()),
        (Some(100), Some(20))
    );
}

#[tokio::test]
async fn big_files_are_cut_with_a_warning() {
    let server = FakeModelServer::start(Script::new().text("ok")).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    let long: String = (1..=500).map(|i| format!("line {i}\n")).collect();
    ws.write("long.txt", &long);

    let out = run_cli(
        &["ask", "?", "--path", "long.txt", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK);
    let warning = &json_lines(&out.stdout)[0];
    assert_eq!(warning["event"], "warning");
    assert_eq!(warning["code"], "truncated");
    let user = server.requests()[0]["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        user.contains("  400 │ line 400\n```"),
        "capped at 400 lines"
    );
    assert!(!user.contains("line 401"));
}

#[tokio::test]
async fn a_wider_window_shows_more_lines() {
    let server = FakeModelServer::start(Script::new().text("ok")).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model", "context_tokens": 65536 } },
        "allow_commands": [],
    }));
    let long: String = (1..=900).map(|i| format!("line {i}\n")).collect();
    ws.write("long.txt", &long);

    let out = run_cli(
        &["ask", "?", "--path", "long.txt", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let events = json_lines(&out.stdout);
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "warning" && e["code"] == "truncated"),
        "{events:?}"
    );
    let user = server.requests()[0]["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        user.contains("  800 │ line 800\n```"),
        "capped at 800 lines"
    );
    assert!(!user.contains("line 801"));
}

#[tokio::test]
async fn a_missing_file_exits_1_before_asking() {
    let server = FakeModelServer::start(Script::new().text("never")).await;
    let ws = Workspace::new(&server.base_url(), &[]);

    let out = run_cli(&["ask", "?", "--path", "nope.rs"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    assert_eq!(out.stderr, "error: not found: nope.rs\n");
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn paths_work_from_a_subdirectory_either_way() {
    let server = FakeModelServer::start(Script::new().text("ok")).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    ws.write("src/calc.rs", "pub fn one() -> i32 { 1 }\n");
    let subdir = ws.repo.join("src");

    // relative to where you are, and relative to the repo root: both found
    let out = run_cli(
        &["ask", "?", "--path", "calc.rs", "--path", "src/calc.rs"],
        &subdir,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let user = server.requests()[0]["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        user.contains("## calc.rs\n") && user.contains("## src/calc.rs\n"),
        "{user}"
    );
}

#[tokio::test]
async fn ask_and_doctor_take_a_role() {
    let a = FakeModelServer::start(Script::new()).await;
    let b = FakeModelServer::start(
        Script::new()
            .text("Sum is at src/calc.rs:2.")
            .tool_call("ping", serde_json::json!({ "value": "pong" })),
    )
    .await;
    let ws = Workspace::with_config(serde_json::json!({
        "servers": { "a": { "url": a.base_url() }, "b": { "url": b.base_url() } },
        "roles": {
            "grunt": { "server": "a", "model": "model-a" },
            "goblin": { "server": "b", "model": "model-b" }
        },
    }));
    ws.write(
        "src/calc.rs",
        "pub fn sum(a: i32, b: i32) -> i32 { a + b }\n",
    );

    let out = run_cli(
        &[
            "ask",
            "Where is sum?",
            "--path",
            "src/calc.rs",
            "--role",
            "goblin",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);

    let doctor = run_cli(
        &["doctor", "--role", "goblin", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let checks = json_lines(&doctor.stdout).pop().unwrap()["data"]["checks"].clone();
    let tool_calling = checks
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "tool_calling")
        .unwrap()
        .clone();
    assert_eq!(tool_calling["ok"], true, "{checks}");
    assert!(
        a.requests().is_empty(),
        "nothing went to the grunt's server"
    );
    assert!(b.requests().len() >= 2);
}

#[tokio::test]
async fn an_ask_is_kept_for_the_token_totals() {
    let server = FakeModelServer::start(Script::new().text("Line 1.").text("Line 1.")).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    ws.write("a.txt", "x\n");

    let out = run_cli(
        &["ask", "Where?", "--path", "a.txt"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);

    let store = JobStore::new(&ws.repo);
    let asks = store.asks();
    assert_eq!(asks.len(), 1);
    assert_eq!(
        (
            asks[0].role.as_str(),
            asks[0].model.as_str(),
            asks[0].server.as_str()
        ),
        ("grunt", "fake-model", "box")
    );
    assert_eq!((asks[0].tokens_in, asks[0].tokens_out), (100, 20));
    let exclude = std::fs::read_to_string(ws.repo.join(".git/info/exclude")).unwrap();
    assert!(exclude.lines().any(|l| l == ".ork/"), "{exclude}");

    // A line cut short by a crash is skipped; the next ask still goes in.
    let mut text = std::fs::read_to_string(store.asks_path()).unwrap();
    text.push_str("{\"at\":");
    std::fs::write(store.asks_path(), text).unwrap();
    let out = run_cli(
        &["ask", "Where?", "--path", "a.txt"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert_eq!(
        store.asks().len(),
        2,
        "the cut line is skipped, the new one kept"
    );
}

// Routed asks (v0.5 T06).

/// A pool of the local grunt (down: nothing listens on port 9) and a spare that answers.
fn pool_with_grunt_down(spare: &FakeModelServer) -> Value {
    json!({
        "servers": {
            "box": { "url": "http://127.0.0.1:9/v1" },
            "spare": { "url": spare.base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "fake-model" },
            "twin": { "server": "spare", "model": "fake-model" },
        },
        "routing": { "pool": ["grunt", "twin"] },
        "allow_commands": [],
    })
}

async fn ask_json(ws: &Workspace, extra: &[&str]) -> (i32, Vec<Value>, String) {
    let mut args = vec!["ask", "Where?", "--path", "a.txt", "--json"];
    args.extend_from_slice(extra);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout), out.stderr)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ask_with_no_role_is_routed_when_the_local_one_is_down() {
    let spare = FakeModelServer::with_models(Script::new().text("Line 1."), &["fake-model"]).await;
    let ws = Workspace::with_config(pool_with_grunt_down(&spare));
    ws.write("a.txt", "x\n");

    let (code, lines, stderr) = ask_json(&ws, &[]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    let data = &lines.last().unwrap()["data"];
    assert_eq!(data["role"], "twin");
    assert!(
        data["routed"].as_str().is_some_and(|r| !r.is_empty()),
        "{data}"
    );
    let routed = lines
        .iter()
        .find(|l| l["event"] == "routed")
        .expect("a routed event");
    assert_eq!(routed["role"], "twin");
    assert!(
        routed["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["role"] == "grunt"),
        "{routed}"
    );
    assert_eq!(spare.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ask_with_a_role_is_not_routed() {
    let spare = FakeModelServer::with_models(Script::new().text("Line 1."), &["fake-model"]).await;
    let ws = Workspace::with_config(pool_with_grunt_down(&spare));
    ws.write("a.txt", "x\n");

    let (code, lines, stderr) = ask_json(&ws, &["--role", "twin"]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    let data = &lines.last().unwrap()["data"];
    assert_eq!(data["role"], "twin");
    assert!(data["routed"].is_null(), "{data}");
    assert!(!lines.iter().any(|l| l["event"] == "routed"));
}

/// A `finish` whose summary is a sentence and `answer` in a JSON block, as a places job hands in.
fn hands_in(answer: &Value) -> Script {
    let answer = serde_json::to_string_pretty(answer).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Here it is.\n\n```json\n{answer}\n```") }),
    )
}

/// A repo with `src/a.rs` (three lines) and a model that answers with `script`.
async fn finding(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/a.rs", "fn one() {}\nfn two() {}\nfn three() {}\n");
    ws.commit("a file");
    (ws, server)
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_without_a_path_prints_the_lines_from_the_file() {
    let answer = json!({
        "answer": "one is on line 1, two on line 2.",
        "places": [
            { "path": "src/a.rs", "from": 1, "to": 2, "why": "one and two", "text": "made up" },
            { "path": "src/a.rs", "from": 3, "to": 3, "why": "three" },
        ],
    });
    let (ws, _server) = finding(hands_in(&answer)).await;

    let out = run_cli(&["ask", "Where is one?"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert_eq!(
        out.stdout,
        "one is on line 1, two on line 2.\n\nsrc/a.rs:1-2 · one and two\n    1 │ fn one() {}\n    2 │ fn two() {}\n\nsrc/a.rs:3-3 · three\n    3 │ fn three() {}\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_without_a_path_shows_an_uncommitted_line() {
    let answer = json!({
        "answer": "four is on line 4.",
        "places": [{ "path": "src/a.rs", "from": 4, "to": 4, "why": "four" }],
    });
    let (ws, _server) = finding(hands_in(&answer)).await;
    ws.write(
        "src/a.rs",
        "fn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\n",
    );

    let out = run_cli(&["ask", "Where is four?"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert!(
        out.stdout.contains("    4 │ fn four() {}\n"),
        "{}",
        out.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_without_a_path_leaves_out_what_does_not_fit_in_lines() {
    let answer = json!({
        "answer": "one and two.",
        "places": [
            { "path": "src/a.rs", "from": 1, "to": 2, "why": "one and two" },
            { "path": "src/a.rs", "from": 3, "to": 3, "why": "three" },
        ],
    });
    let (ws, _server) = finding(hands_in(&answer)).await;

    let out = run_cli(
        &["ask", "Where is one?", "--lines", "2"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert!(
        out.stdout.contains("    2 │ fn two() {}\n"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("src/a.rs:3-3 · three\n(left out: over --lines 2)\n"),
        "{}",
        out.stdout
    );
    assert!(!out.stdout.contains("fn three()"), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_without_a_path_with_json_has_places_with_text() {
    let answer = json!({
        "answer": "one is on line 1.",
        "places": [{ "path": "src/a.rs", "from": 1, "to": 1, "why": "one" }],
    });
    let (ws, _server) = finding(hands_in(&answer)).await;

    let out = run_cli(
        &["ask", "Where is one?", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let events = json_lines(&out.stdout);
    let result = events.last().unwrap();
    assert!(
        result["report"].is_null(),
        "the lines are sent once: {result:#}"
    );
    let data = &result["data"];
    assert_eq!(data["answer"], "one is on line 1.");
    assert_eq!(
        data["places"],
        json!([{
            "path": "src/a.rs",
            "from": 1,
            "to": 1,
            "why": "one",
            "text": "    1 │ fn one() {}\n",
        }])
    );
    assert_eq!(data["role"], "grunt");
    assert_eq!(data["model"], "fake-model");
    assert!(data["job"].as_str().is_some_and(|job| !job.is_empty()));
    assert!(data["tokens_in"].is_number() && data["tokens_out"].is_number());
    assert!(data["seconds"].is_number());
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_without_a_path_gives_up_after_three_bad_answers() {
    let bad = hands_in(&json!({
        "answer": "Here.",
        "places": [{ "path": "src/gone.rs", "from": 1, "to": 1, "why": "x" }],
    }));
    let (ws, server) = finding(bad.clone().then(bad.clone()).then(bad)).await;

    let out = run_cli(&["ask", "Where is one?"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::CHECKS_FAILED, "{}", out.stderr);
    assert_eq!(server.requests().len(), 3);
    assert!(out.stdout.contains("gave_up"), "{}", out.stdout);
    assert!(
        out.stdout.contains("reason: no valid places in 3 tries"),
        "{}",
        out.stdout
    );
}

#[test]
fn within_keeps_what_fits_and_skips_what_does_not() {
    use orkestr8r::places::{Place, within};
    let place = |from: usize, to: usize| Place {
        path: "a.rs".into(),
        from,
        to,
        why: String::new(),
        text: "x\n".repeat(to - from + 1),
    };
    let places = [place(1, 2), place(3, 5), place(6, 6)];
    assert_eq!(
        within(&places, 3),
        vec![Some("x\nx\n"), None, Some("x\n")],
        "a later, shorter one still fits"
    );
    assert_eq!(within(&places, 0), vec![None, None, None]);
    assert_eq!(
        within(&places, 6),
        vec![Some("x\nx\n"), Some("x\nx\nx\n"), Some("x\n")]
    );
}

#[tokio::test]
async fn an_ask_without_a_pool_goes_to_grunt() {
    let server = FakeModelServer::start(Script::new().text("Line 1.")).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    ws.write("a.txt", "x\n");

    let (code, lines, stderr) = ask_json(&ws, &[]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    let data = &lines.last().unwrap()["data"];
    assert_eq!(data["role"], "grunt");
    assert!(data["routed"].is_null(), "{data}");
}
