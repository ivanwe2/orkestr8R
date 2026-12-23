//! Reviews (v0.9 T05): a read-only job hands in findings about a change, checked by ork and kept
//! in the job's report.

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::{Form, JobStatus, OrderMode};
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_openrouter::FakeOpenRouter;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

/// A `finish` with `summary` and `answer` as a field, as the tool now offers it.
fn hands_in_field(answer: &Value) -> Script {
    Script::new().tool_call(
        "finish",
        json!({ "summary": "Here it is.", "answer": answer }),
    )
}

/// A `finish` whose summary is a sentence and the answer in a JSON block.
fn hands_in(answer: &Value) -> Script {
    let answer = serde_json::to_string_pretty(answer).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Here it is.\n\n```json\n{answer}\n```") }),
    )
}

/// A repo with `src/a.rs` (three lines) and a secret `.env`, and a model that answers with `script`.
async fn reviewing(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/a.rs", "fn one() {}\nfn two() {}\nfn three() {}\n");
    ws.write(".env", "TOKEN=secret\n");
    ws.commit("a file");
    (ws, server)
}

/// `ork run ORDER --json` for an order whose answer is findings.
async fn findings_order(ws: &Workspace, order: &Value) -> (i32, Value) {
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

fn findings_order_json() -> Value {
    json!({
        "goal": "Review a change another model made.",
        "mode": "readonly",
        "answer": "findings",
        "max_repairs": 0,
    })
}

fn finding(path: &str, line: usize) -> Value {
    json!({ "path": path, "line": line, "what": "it's wrong", "case": "someone does it" })
}

#[tokio::test(flavor = "multi_thread")]
async fn findings_are_in_the_report_with_checked_as_its_summary() {
    let answer = json!({
        "findings": [finding("src/a.rs", 2)],
        "checked": "Read src/a.rs; couldn't run the tests.",
    });
    let (ws, server) = reviewing(hands_in(&answer)).await;

    let (code, result) = findings_order(&ws, &findings_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let report = &result["report"];
    assert_eq!(report["summary"], "Read src/a.rs; couldn't run the tests.");
    assert_eq!(
        report["findings"],
        json!([{
            "path": "src/a.rs",
            "line": 2,
            "what": "it's wrong",
            "case": "someone does it",
        }])
    );
    // The model was told the form, and could only read.
    let request = &server.requests()[0];
    let names: Vec<String> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["read_file", "list_dir", "grep", "finish"]);
    let told = request["messages"][1]["content"].as_str().unwrap();
    assert!(told.contains("\"findings\""), "{told}");
    assert!(told.contains("\"checked\""), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finish_with_answer_as_a_field_is_accepted() {
    let answer = json!({
        "findings": [finding("src/a.rs", 2)],
        "checked": "Read src/a.rs; couldn't run the tests.",
    });
    let (ws, server) = reviewing(hands_in_field(&answer)).await;

    let (code, result) = findings_order(&ws, &findings_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(server.requests().len(), 1);
    let report = &result["report"];
    assert_eq!(report["summary"], "Read src/a.rs; couldn't run the tests.");
    assert_eq!(
        report["findings"],
        json!([{
            "path": "src/a.rs",
            "line": 2,
            "what": "it's wrong",
            "case": "someone does it",
        }])
    );
    // The first request offered `answer` as required, in the findings shape.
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
        json!(["findings", "checked"])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finish_without_answer_gets_the_empty_example_back() {
    let good = hands_in_field(&json!({
        "findings": [],
        "checked": "Read the change; it holds.",
    }));
    let (ws, server) = reviewing(
        Script::new()
            .tool_call("finish", json!({ "summary": "No defects found." }))
            .then(good),
    )
    .await;

    let (code, result) = findings_order(&ws, &findings_order_json()).await;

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
        feedback.contains(
            r#"{"findings": [], "checked": "what you looked at"} (when nothing's wrong)"#
        ),
        "{feedback}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_past_the_end_a_missing_case_and_seven_findings_go_back() {
    let seven: Vec<Value> = (0..7).map(|_| finding("src/a.rs", 1)).collect();
    let cases = [
        (json!([finding("src/a.rs", 9)]), "3 lines"),
        (
            json!([{ "path": "src/a.rs", "line": 1, "what": "x", "case": "" }]),
            "case",
        ),
        (json!(seven), "7 findings"),
    ];
    for (findings, expected) in cases {
        let bad = hands_in(&json!({ "findings": findings, "checked": "Read it." }));
        let good = hands_in(&json!({
            "findings": [finding("src/a.rs", 1)],
            "checked": "Read it.",
        }));
        let (ws, server) = reviewing(bad.then(good)).await;

        let (code, result) = findings_order(&ws, &findings_order_json()).await;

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
async fn no_findings_is_fine() {
    let answer = json!({ "findings": [], "checked": "Read the change; it holds." });
    let (ws, server) = reviewing(hands_in(&answer)).await;

    let (code, result) = findings_order(&ws, &findings_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(server.requests().len(), 1);
    let report = &result["report"];
    assert_eq!(report["summary"], "Read the change; it holds.");
    assert!(report.get("findings").is_none(), "{report:#}");
}

/// Some models write the answer out as text instead of calling finish with it.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_written_as_text_counts() {
    let text = |checked: &str| {
        let answer = json!({ "findings": [], "checked": checked });
        Script::new().text(&format!("My review:\n\n```json\n{answer:#}\n```"))
    };
    // The first isn't right: it goes back like any other, and the second is taken.
    let server = FakeModelServer::start(text("").then(text("Read it; it holds."))).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/a.rs", "fn one() {}\n");
    ws.commit("a file");
    let order = ws.dir().join("order.json");
    let review = json!({ "goal": "Review it", "mode": "readonly", "answer": "findings" });
    std::fs::write(&order, review.to_string()).unwrap();

    let out = run_cli(
        &["run", order.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(result["report"]["summary"], "Read it; it holds.");
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let told = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"].clone();
    assert!(
        told.as_str().unwrap().contains("checked: required"),
        "{told}"
    );
}

#[test]
fn review_order_has_the_order_the_diff_the_orders_not_in_yet_and_says_when_it_cut() {
    let diff = "diff --git a/src/a.rs b/src/a.rs\n+fn one() {}\n";
    let order = orkestr8r::review::review_order(
        "Add one to src/a.rs",
        diff,
        "max",
        32_768,
        &[("two".to_string(), "Add two\nand its test".to_string())],
    );

    assert_eq!(order.mode, OrderMode::Readonly);
    assert_eq!(order.answer, Some(Form::Findings));
    assert_eq!(order.kind.as_deref(), Some("investigate"));
    assert_eq!(order.ask, Some(false));
    assert_eq!(order.max_turns, Some(40));
    assert_eq!(order.max_minutes, Some(20));
    assert_eq!(order.role.as_deref(), Some("max"));
    assert_eq!(
        order.goal,
        "Review a change another model made. The code you see has the change in it, and it passed \
         its checks."
    );
    let context = order.context.unwrap();
    assert!(context.contains("Add one to src/a.rs"), "{context}");
    assert!(
        context.contains(&format!("```diff\n{diff}\n```")),
        "{context}"
    );
    assert!(
        context.contains("Orders of the same plan that aren't in yet"),
        "{context}"
    );
    assert!(context.contains("- two: Add two"), "{context}");
    assert!(!context.contains("and its test"), "{context}");
    assert!(!context.contains("cut"), "{context}");

    // A diff past the cut says so, and a bigger window shows more of it.
    let long = "x".repeat(40_000);
    let shown = |window| {
        let order = orkestr8r::review::review_order("Add one", &long, "max", window, &[]);
        order.context.unwrap()
    };
    let small = shown(32_768);
    assert!(small.contains("cut at 32768 characters"), "{small}");
    assert!(!small.contains("aren't in yet"), "{small}");
    let big = shown(131_072);
    assert!(big.contains(&long) && !big.contains("cut at"), "all of it");
}

// The command: `ork review JOB` and `ork review --since REF`.

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

/// The author adds `Sum` (and a secret `.env` change) to `src/calc.rs`.
fn adds_sum() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call(
            "edit_file",
            json!({ "path": ".env", "old": "TOKEN=secret\n", "new": "TOKEN=secret\nNEW=leak\n" }),
        )
        .tool_call("finish", json!({ "summary": "added Sum" }))
}

/// A reviewer that hands in one finding on the new line.
fn finds_one() -> Script {
    hands_in(&json!({
        "findings": [{ "path": "src/calc.rs", "line": 5, "what": "no overflow check", "case": "a + b overflows" }],
        "checked": "Read src/calc.rs; the diff is small.",
    }))
}

/// A reviewer that hands in no findings.
fn finds_nothing() -> Script {
    hands_in(&json!({ "findings": [], "checked": "Read the change; it holds." }))
}

/// A reviewer that never hands in a valid answer: three bad tries, then it gave up.
fn gives_up() -> Script {
    let bad = hands_in(&json!({ "findings": [], "checked": "" }));
    bad.clone().then(bad.clone()).then(bad)
}

/// `grunt` (model small) does the job; `merc` (model big) reviews it.
async fn workspace(author: Script, reviewer: Script) -> (Workspace, Vec<FakeModelServer>) {
    let servers = vec![
        FakeModelServer::start(author).await,
        FakeModelServer::start(reviewer).await,
    ];
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": servers[0].base_url() },
            "cloud": { "url": servers[1].base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "small" },
            "merc": { "server": "cloud", "model": "big" },
        },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.write(".env", "TOKEN=secret\n");
    ws.commit("initial");
    (ws, servers)
}

async fn ork(ws: &Workspace, args: &[&str]) -> (i32, Value) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap_or(Value::Null);
    assert!(result != Value::Null, "{}{}", out.stdout, out.stderr);
    (out.code, result)
}

async fn passed_job(ws: &Workspace) -> String {
    let (code, result) = ork(
        ws,
        &[
            "run", "--goal", "Add Sum", "--scope", "src/**", "--check", CHECK, "--role", "grunt",
        ],
    )
    .await;
    assert_eq!(code, exit::OK, "{result:#}");
    result["job"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn findings_come_back_numbered_and_are_in_the_report() {
    let (ws, servers) = workspace(adds_sum(), finds_one()).await;
    let job = passed_job(&ws).await;

    let (code, result) = ork(&ws, &["review", &job, "--role", "merc"]).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "ok", "{result:#}");
    let review = &result["data"]["review"];
    assert_eq!(
        review["findings"],
        json!([{ "path": "src/calc.rs", "line": 5, "what": "no overflow check", "case": "a + b overflows" }])
    );
    assert!(review.get("no_answer").is_none(), "{review:#}");
    assert_eq!(
        result["data"]["checked"],
        "Read src/calc.rs; the diff is small."
    );
    // The reviewer was told the order and the change, and the secret file was left out.
    let first = servers[1].requests()[0]["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(first.contains("Add Sum"), "{first}");
    assert!(first.contains("pub fn Sum"), "the diff: {first}");
    assert!(!first.contains("NEW=leak"), "the secret: {first}");
    assert!(first.contains(".env"), "named, not shown: {first}");
    // The review is in the reviewed job's report, and its event is in its events.
    let store = JobStore::new(&ws.repo);
    let recorded = store.load_report(&job).unwrap().unwrap().review.unwrap();
    assert_eq!(recorded.findings.len(), 1);
    assert_eq!(recorded.findings[0].line, 5);
    let events = std::fs::read_to_string(store.paths(&job).events).unwrap();
    assert!(events.contains("\"event\":\"review\""), "{events}");
    assert!(events.contains("\"findings\":1"), "{events}");
    // The reviewer's job was discarded once it answered.
    assert_eq!(
        store.load(&recorded.job).unwrap().status,
        JobStatus::Discarded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_findings_says_so_and_exits_zero() {
    let (ws, _servers) = workspace(adds_sum(), finds_nothing()).await;
    let job = passed_job(&ws).await;

    let (code, result) = ork(&ws, &["review", &job, "--role", "merc"]).await;

    assert_eq!(code, exit::OK, "{result:#}");
    let review = &result["data"]["review"];
    assert!(review.get("findings").is_none(), "{review:#}");
    assert!(review.get("no_answer").is_none(), "{review:#}");
    let store = JobStore::new(&ws.repo);
    let recorded = store.load_report(&job).unwrap().unwrap().review.unwrap();
    assert!(recorded.findings.is_empty());
    assert!(recorded.no_answer.is_none());
    assert_eq!(
        store.load(&recorded.job).unwrap().status,
        JobStatus::Discarded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_that_gives_up_says_so_exits_one_and_keeps_its_job() {
    let (ws, _servers) = workspace(adds_sum(), gives_up()).await;
    let job = passed_job(&ws).await;

    let (code, result) = ork(&ws, &["review", &job, "--role", "merc"]).await;

    assert_eq!(code, exit::ERROR, "{result:#}");
    assert_eq!(result["status"], "no_answer", "{result:#}");
    let review = &result["data"]["review"];
    assert!(
        review["no_answer"].as_str().unwrap().contains("gave_up"),
        "{review:#}"
    );
    let store = JobStore::new(&ws.repo);
    let recorded = store.load_report(&job).unwrap().unwrap().review.unwrap();
    assert!(recorded.no_answer.is_some());
    assert_eq!(
        store.load(&recorded.job).unwrap().status,
        JobStatus::GaveUp,
        "its job stays"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_pool_the_reviewer_is_another_model() {
    let servers = [
        FakeModelServer::with_models(adds_sum(), &["small"]).await,
        FakeModelServer::with_models(finds_nothing(), &["big"]).await,
    ];
    let prices = FakeOpenRouter::start(false).await;
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": servers[0].base_url() },
            "box2": { "url": servers[1].base_url() },
        },
        "roles": {
            "grunt": { "server": "box", "model": "small", "benchmark": "qwen/qwen4-35b-a3b" },
            "max": { "server": "box2", "model": "big", "benchmark": "qwen/qwen4-max" },
        },
        "routing": { "pool": ["grunt", "max"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.write(".env", "TOKEN=secret\n");
    ws.commit("initial");
    let env = ws
        .env
        .clone()
        .with("ORK_OPENROUTER_URL", prices.url.clone())
        .with("OPENROUTER_API_KEY", "k");
    let out = run_cli(
        &[
            "run", "--goal", "Add Sum", "--scope", "src/**", "--check", CHECK, "--role", "grunt",
            "--json",
        ],
        &ws.repo,
        env.clone(),
    )
    .await;
    let job = json_lines(&out.stdout).pop().unwrap()["job"]
        .as_str()
        .unwrap()
        .to_string();

    let out = run_cli(&["review", &job, "--json"], &ws.repo, env).await;

    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(out.code, exit::OK, "{result:#}\n{}", out.stderr);
    let reviewer = result["data"]["review"]["job"].as_str().unwrap();
    let state = JobStore::new(&ws.repo).load(reviewer).unwrap();
    assert_eq!(state.role.as_deref(), Some("max"));
    assert_eq!(state.base_job.as_deref(), Some(job.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
async fn since_reviews_the_branch_with_the_commit_messages() {
    let server = FakeModelServer::start(finds_one()).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws.write(
        "src/calc.rs",
        "pub fn one() -> i32 {\n    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }\n",
    );
    ws.commit("Add Sum");

    let (code, result) = ork(&ws, &["review", "--since", "HEAD~1"]).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "ok", "{result:#}");
    assert_eq!(result["data"]["review"]["findings"][0]["line"], 5);
    let first = server.requests()[0]["messages"][1]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(first.contains("Add Sum"), "the commit message: {first}");
    assert!(first.contains("pub fn Sum"), "the diff: {first}");
    // Based on head, and discarded once it answered.
    let reviewer = result["data"]["review"]["job"].as_str().unwrap();
    let state = JobStore::new(&ws.repo).load(reviewer).unwrap();
    assert_eq!(state.base, Some(orkestr8r::jobs::Base::Head));
    assert_eq!(state.status, JobStatus::Discarded);
}

#[tokio::test(flavor = "multi_thread")]
async fn exactly_one_of_job_and_since() {
    let server = FakeModelServer::start(finds_nothing()).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");

    let (code, result) = ork(&ws, &["review", "--since", "HEAD"]).await;
    assert_eq!(code, exit::OK, "{result:#}");

    let (code, result) = ork(&ws, &["review", "nope", "--since", "HEAD"]).await;
    assert_eq!(code, exit::ERROR, "{result:#}");
    assert!(
        result["error"].as_str().unwrap().contains("not both"),
        "{result:#}"
    );
}

/// A repo could bring files of its own under `.ork/`, a link among them: nothing is written there.
#[tokio::test(flavor = "multi_thread")]
async fn a_repo_with_files_of_its_own_in_ork_is_refused_before_anything_is_written() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws.write(".ork/theirs.txt", "from the repo\n");
    git(&ws.repo, &["add", "-f", ".ork/theirs.txt"]);
    git(&ws.repo, &["commit", "-qm", "a file under .ork"]);

    let out = run_cli(
        &["review", "--since", "HEAD~1", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    assert!(out.stdout.contains(".ork"), "{}", out.stdout);
    let there: Vec<_> = std::fs::read_dir(ws.repo.join(".ork")).unwrap().collect();
    assert_eq!(there.len(), 1, "only the repo's own file: {there:?}");
    assert!(server.requests().is_empty());
}
