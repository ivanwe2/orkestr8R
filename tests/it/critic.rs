//! Criticisms (v0.9 T06): a read-only job hands in findings about a plan, checked by ork and kept
//! in the job's report. And the draft check: `ork plan draft` has a second model read a valid
//! draft, hands its findings back once, and never loses the draft that was valid.

use orkestr8r::cli::exit;
use orkestr8r::critic::{Part, critic_order, files_of, parts};
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::{Form, JobStatus, OrderMode};
use serde_json::{Value, json};

use crate::support::cli::run_cli;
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

/// A repo with `src/a.rs`, and a model that answers with `script`.
async fn criticising(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/a.rs", "fn one() {}\nfn two() {}\nfn three() {}\n");
    ws.commit("a file");
    (ws, server)
}

/// `ork run ORDER --json` for an order whose answer is criticism.
async fn criticism_order(ws: &Workspace, order: &Value) -> (i32, Value) {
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

const PLAN: &str = "name = \"two\"\n\n[[orders]]\nid = \"one\"\ngoal = \"Add one\"\n";

fn criticism_order_json() -> Value {
    json!({
        "goal": "Find what's wrong with a plan before coding agents work from it.",
        "context": format!("The plan:\n```toml\n{PLAN}```\n"),
        "mode": "readonly",
        "answer": "criticism",
        "max_repairs": 0,
    })
}

fn finding(order: &str) -> Value {
    json!({ "order": order, "what": "it's wrong", "fix": "change it" })
}

#[tokio::test(flavor = "multi_thread")]
async fn findings_are_in_the_report_with_checked_as_its_summary() {
    let answer = json!({
        "findings": [finding("one")],
        "checked": "Read src/a.rs; couldn't run the tests.",
    });
    let (ws, server) = criticising(hands_in(&answer)).await;

    let (code, result) = criticism_order(&ws, &criticism_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let report = &result["report"];
    assert_eq!(report["summary"], "Read src/a.rs; couldn't run the tests.");
    assert_eq!(
        report["criticism"],
        json!([{ "order": "one", "what": "it's wrong", "fix": "change it" }])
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
    assert!(told.contains("\"fix\""), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finish_with_answer_as_a_field_is_accepted() {
    let answer = json!({
        "findings": [finding("one")],
        "checked": "Read src/a.rs; couldn't run the tests.",
    });
    let (ws, server) = criticising(hands_in_field(&answer)).await;

    let (code, result) = criticism_order(&ws, &criticism_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(server.requests().len(), 1);
    let report = &result["report"];
    assert_eq!(report["summary"], "Read src/a.rs; couldn't run the tests.");
    assert_eq!(
        report["criticism"],
        json!([{ "order": "one", "what": "it's wrong", "fix": "change it" }])
    );
    // The first request offered `answer` as required, in the criticism shape.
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
        "checked": "Read the plan; it holds.",
    }));
    let (ws, server) = criticising(
        Script::new()
            .tool_call("finish", json!({ "summary": "No defects found." }))
            .then(good),
    )
    .await;

    let (code, result) = criticism_order(&ws, &criticism_order_json()).await;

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
async fn a_finding_about_an_order_not_in_the_plan_goes_back() {
    let bad = hands_in(&json!({
        "findings": [finding("nope")],
        "checked": "Read it.",
    }));
    let good = hands_in(&json!({
        "findings": [finding("plan")],
        "checked": "Read it.",
    }));
    let (ws, server) = criticising(bad.then(good)).await;

    let (code, result) = criticism_order(&ws, &criticism_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let feedback = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(feedback.contains("not an order of the plan"), "{feedback}");
    assert_eq!(
        result["report"]["criticism"],
        json!([{ "order": "plan", "what": "it's wrong", "fix": "change it" }])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_list_with_checked_passes() {
    let answer = json!({ "findings": [], "checked": "Read the plan; it holds." });
    let (ws, server) = criticising(hands_in(&answer)).await;

    let (code, result) = criticism_order(&ws, &criticism_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(server.requests().len(), 1);
    let report = &result["report"];
    assert_eq!(report["summary"], "Read the plan; it holds.");
    assert!(report.get("criticism").is_none(), "{report:#}");
}

/// A draft job's plan: two orders, `one` and `two`.
fn draft_plan() -> Value {
    json!({
        "name": "two files",
        "checks": ["git grep -q x"],
        "orders": [
            { "id": "two", "needs": ["one"], "goal": "Write src/two.txt",
              "write_scope": ["src/two.txt"], "checks": ["git grep -q x"] },
            { "id": "one", "needs": [], "goal": "Write src/one.txt",
              "write_scope": ["src/one.txt"], "checks": ["git grep -q x"] },
        ],
    })
}

/// The same plan, fixed: `two` also writes `src/extra.txt`.
fn fixed_plan() -> Value {
    let mut plan = draft_plan();
    plan["orders"][0]["write_scope"] = json!(["src/two.txt", "src/extra.txt"]);
    plan
}

/// A `finish` whose summary is a sentence and `plan` in a JSON block.
fn drafts_in(plan: &Value) -> Script {
    let plan = serde_json::to_string_pretty(plan).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Two small orders.\n\n```json\n{plan}\n```") }),
    )
}

/// A `finish` whose summary is a sentence and a criticism in a JSON block.
fn criticises(answer: &Value) -> Script {
    hands_in(answer)
}

fn criticism(findings: Value) -> Value {
    json!({ "findings": findings, "checked": "Read the plan and src/a.txt." })
}

/// Two servers: `grunt` (model small) drafts, `merc` (model big) criticises. The pool is both,
/// so `verify::pick_role` picks `merc` for the draft's job.
async fn drafting_with_critic(
    drafter: Script,
    critic: Script,
) -> (Workspace, Vec<FakeModelServer>) {
    let servers = vec![
        FakeModelServer::with_models(drafter, &["small"]).await,
        FakeModelServer::with_models(critic, &["big"]).await,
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
        "routing": { "pool": ["grunt", "merc"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/a.txt", "a\n");
    ws.commit("a file");
    (ws, servers)
}

/// `ork plan draft GOAL …` with `--json`: its exit code and its events.
async fn draft(ws: &Workspace, more: &[&str]) -> (i32, Vec<Value>, String) {
    let mut args = vec!["plan", "draft", "Add one and two", "--json"];
    args.extend(more);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout), out.stderr)
}

/// `ork plan draft GOAL …` without `--json`: its exit code, stdout and stderr.
async fn draft_plain(ws: &Workspace, more: &[&str]) -> (i32, String, String) {
    let mut args = vec!["plan", "draft", "Add one and two"];
    args.extend(more);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, out.stdout, out.stderr)
}

/// A `finish` handing in `plan` with `open_questions`.
fn drafts_in_with_questions(plan: &Value, questions: &[&str]) -> Script {
    let plan = serde_json::to_string_pretty(plan).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Two small orders.\n\n```json\n{plan}\n```"),
                "open_questions": questions }),
    )
}

/// `draft_plan` with checks that see the new files: `git grep` skips untracked ones, so a job
/// that writes a new file would fail its own check and retry past the script.
fn runnable_plan() -> Value {
    json!({
        "name": "two files",
        "checks": ["git grep -q --untracked x -- src/one.txt"],
        "orders": [
            { "id": "two", "needs": ["one"], "goal": "Write src/two.txt",
              "write_scope": ["src/two.txt"], "checks": ["git grep -q --untracked x -- src/two.txt"] },
            { "id": "one", "needs": [], "goal": "Write src/one.txt",
              "write_scope": ["src/one.txt"], "checks": ["git grep -q --untracked x -- src/one.txt"] },
        ],
    })
}

/// One order's job: write `path` with `content`, then finish.
fn writes(path: &str, content: &str) -> Script {
    Script::new()
        .tool_call("write_file", json!({ "path": path, "content": content }))
        .tool_call("finish", json!({ "summary": "wrote it" }))
}

#[tokio::test(flavor = "multi_thread")]
async fn findings_go_back_and_the_second_plan_is_the_one_kept() {
    let (ws, servers) = drafting_with_critic(
        drafts_in(&draft_plan()).then(drafts_in(&fixed_plan())),
        criticises(&criticism(json!([finding("two")]))),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let data = &result["data"];
    assert_eq!(
        data["plan"]["orders"][0]["write_scope"],
        json!(["src/two.txt", "src/extra.txt"])
    );
    let checked = &data["checked"];
    assert_eq!(checked["model"], "big");
    assert_eq!(checked["findings"], json!([finding("two")]));
    assert!(checked.get("unchecked").is_none(), "{checked:#}");
    // The critic ran as its own job, and the draft_check event says how many it found.
    let check = events
        .iter()
        .find(|e| e["event"] == "draft_check")
        .expect("draft_check event");
    assert_eq!(check["findings"], 1);
    assert_eq!(check["critic"], checked["job"]);
    // The findings went back in the same conversation: the drafter's second request carries them.
    let requests = servers[0].requests();
    assert_eq!(requests.len(), 2);
    let feedback = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(feedback.contains("A second model read it"), "{feedback}");
    assert!(feedback.contains("order two: it's wrong"), "{feedback}");
    assert!(feedback.contains("fix: change it"), "{feedback}");
    assert_eq!(servers[1].requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_findings_accepts_at_once() {
    let (ws, servers) =
        drafting_with_critic(drafts_in(&draft_plan()), criticises(&criticism(json!([])))).await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(servers[0].requests().len(), 1, "no revision was asked for");
    let checked = &result["data"]["checked"];
    assert_eq!(checked["model"], "big");
    assert!(checked.get("findings").is_none(), "{checked:#}");
    assert!(checked.get("unchecked").is_none(), "{checked:#}");
    // Its job has nothing to keep.
    let critic = JobStore::new(&ws.repo)
        .load(checked["job"].as_str().unwrap())
        .unwrap();
    assert_eq!(critic.status, JobStatus::Discarded);
    let branches = git(&ws.repo, &["branch", "--list", "ork/*"]);
    assert!(!branches.contains(&critic.id), "{branches}");
    let check = events
        .iter()
        .find(|e| e["event"] == "draft_check")
        .expect("draft_check event");
    assert_eq!(check["findings"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn run_starts_a_clean_checked_draft_and_gives_the_plan_id() {
    // The drafter hands in the plan, the critic finds nothing, then the plan's orders run.
    let (ws, servers) = drafting_with_critic(
        drafts_in(&runnable_plan())
            .then(writes("src/one.txt", "x\n"))
            .then(writes("src/two.txt", "x\n")),
        criticises(&criticism(json!([]))),
    )
    .await;

    // From a folder below the root, where the draft's path isn't.
    let out = run_cli(
        &["plan", "draft", "Add one and two", "--run", "--json"],
        &ws.repo.join("src"),
        ws.env.clone(),
    )
    .await;
    let (code, events, stderr) = (out.code, json_lines(&out.stdout), out.stderr);

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    // The draft's own result, and the plan that runs now.
    assert_eq!(result["data"]["plan"]["orders"][0]["id"], "two");
    let id = result["data"]["started"].as_str().unwrap().to_string();
    assert!(id.starts_with("p-"), "{id}");
    assert_eq!(result["data"]["job"].as_str().unwrap().len(), 4);
    // The plan runs in its own process: wait for its orders to reach the server, then for it to finish.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while servers[0].requests().len() < 3 {
        assert!(
            std::time::Instant::now() < deadline,
            "draft, then both orders: {} requests",
            servers[0].requests().len()
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let path = ws.repo.join(format!(".ork/plans/{id}/state.json"));
    loop {
        let state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if state["status"] == "done" {
            break;
        }
        assert!(
            state["status"] == "running" && std::time::Instant::now() < deadline,
            "{state:#}\n{}",
            std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/worker.log")))
                .unwrap_or_default()
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// What the drafter settled itself is said, kept with the plan, and stops nothing: 18 of 20 real drafts had
/// such lines among their questions, and none of them could be started at once.
#[tokio::test(flavor = "multi_thread")]
async fn run_starts_a_draft_that_only_assumed_something() {
    let mut plan = runnable_plan();
    plan["assumed"] = json!(["the files end with a newline, as the others do"]);
    let (ws, _servers) = drafting_with_critic(
        drafts_in(&plan)
            .then(writes("src/one.txt", "x\n"))
            .then(writes("src/two.txt", "x\n")),
        criticises(&criticism(json!([]))),
    )
    .await;

    let (code, stdout, stderr) = draft_plain(&ws, &["--run"]).await;

    assert_eq!(code, exit::OK, "{stdout}\n{stderr}");
    let said = "~ assumed: the files end with a newline, as the others do";
    assert!(stdout.contains(said), "{stdout}");
    assert!(!stdout.contains("not started"), "{stdout}");
    let plans = std::fs::read_dir(ws.repo.join(".ork/plans")).unwrap();
    let id = plans.flatten().next().unwrap().file_name();
    let id = id.to_str().unwrap();
    let run = async |args: &[&str]| run_cli(args, &ws.repo, ws.env.clone()).await;
    let waited = run(&["plan", "wait", id, "--timeout", "90"]).await;
    assert_eq!(waited.code, exit::OK, "{}{}", waited.stdout, waited.stderr);
    for args in [["plan", "show", id], ["plan", "report", id]] {
        let out = run(&args).await;
        assert!(
            out.stdout.contains("the files end with a newline"),
            "{args:?}: {}{}",
            out.stdout,
            out.stderr
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn run_does_not_start_a_draft_with_open_questions() {
    let (ws, servers) = drafting_with_critic(
        drafts_in_with_questions(&draft_plan(), &["which format for the files?"]),
        criticises(&criticism(json!([]))),
    )
    .await;

    let (code, stdout, stderr) = draft_plain(&ws, &["--run"]).await;

    assert_eq!(code, exit::OK, "{stdout}\n{stderr}");
    assert!(stdout.contains("? which format for the files?"), "{stdout}");
    assert!(stdout.contains("not started: open questions"), "{stdout}");
    assert!(stdout.contains("ork plan run .ork/drafts/"), "{stdout}");
    assert!(!ws.repo.join(".ork/plans").exists(), "nothing started");
    assert_eq!(servers[0].requests().len(), 1, "no order ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn run_does_not_start_a_draft_nobody_checked() {
    let (ws, servers) =
        drafting_with_critic(drafts_in(&draft_plan()), criticises(&criticism(json!([])))).await;

    let (code, stdout, stderr) = draft_plain(&ws, &["--run", "--no-check"]).await;

    assert_eq!(code, exit::OK, "{stdout}\n{stderr}");
    assert!(
        stdout.contains("not started: nobody checked it"),
        "{stdout}"
    );
    assert!(stdout.contains("ork plan run .ork/drafts/"), "{stdout}");
    assert!(!ws.repo.join(".ork/plans").exists(), "nothing started");
    assert_eq!(servers[0].requests().len(), 1, "no order ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_critic_that_gives_up_leaves_the_draft_and_says_so() {
    // The critic hands in nothing valid three times: its job gives up.
    let bad = criticises(&json!({ "findings": [], "checked": "" }));
    let (ws, servers) = drafting_with_critic(
        drafts_in(&draft_plan()),
        bad.clone().then(bad.clone()).then(bad),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(result["data"]["plan"]["orders"][0]["needs"], json!(["one"]));
    assert_eq!(servers[0].requests().len(), 1, "no revision was asked for");
    let checked = &result["data"]["checked"];
    assert_eq!(checked["model"], "big");
    assert!(checked.get("findings").is_none(), "{checked:#}");
    let why = checked["unchecked"].as_str().unwrap();
    assert!(why.contains("gave_up"), "{why}");
    assert!(why.contains("no valid findings in 3 tries"), "{why}");
    let warning = events
        .iter()
        .find(|e| e["event"] == "warning" && e["code"] == "draft_unchecked")
        .expect("draft_unchecked warning");
    assert!(
        warning["message"].as_str().unwrap().contains("gave_up"),
        "{warning:#}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn three_invalid_revisions_keep_the_first_draft() {
    let bad = |need: &str| {
        let mut plan = draft_plan();
        plan["orders"][0]["needs"] = json!([need]);
        drafts_in(&plan)
    };
    let (ws, servers) = drafting_with_critic(
        drafts_in(&draft_plan())
            .then(bad("first"))
            .then(bad("second"))
            .then(bad("third")),
        criticises(&criticism(json!([finding("two")]))),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(
        servers[0].requests().len(),
        4,
        "one check, then three revisions"
    );
    let data = &result["data"];
    // The first draft, not the last invalid one.
    assert_eq!(data["plan"]["orders"][0]["needs"], json!(["one"]));
    assert!(data["problems"].as_array().unwrap().is_empty(), "{data:#}");
    assert!(
        result["report"]["open_questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q
                .as_str()
                .unwrap()
                .contains("wasn't changed after the second model")),
        "{result:#}"
    );
    let kept = std::fs::read_to_string(ws.repo.join(data["file"].as_str().unwrap())).unwrap();
    assert!(!kept.contains("third"), "{kept}");
    assert_eq!(data["checked"]["findings"], json!([finding("two")]));
}

/// The findings go back, and the drafter never hands in again: the valid draft isn't lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_drafter_that_stops_after_the_findings_keeps_its_draft() {
    let silent = Script::new().text("Hm.").text("Hm.").text("Hm.");
    let (ws, _servers) = drafting_with_critic(
        drafts_in(&draft_plan()).then(silent),
        criticises(&criticism(json!([finding("two")]))),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(result["data"]["plan"]["orders"][0]["needs"], json!(["one"]));
    let questions = result["report"]["open_questions"].to_string();
    assert!(questions.contains("wasn't changed after"), "{questions}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_check_starts_no_second_job() {
    let (ws, servers) = drafting_with_critic(
        drafts_in(&draft_plan()),
        criticises(&criticism(json!([finding("two")]))),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &["--no-check"]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(servers[1].requests().len(), 0, "the critic never ran");
    assert!(
        events.iter().all(|e| e["event"] != "draft_check"),
        "{events:?}"
    );
    let checked = &result["data"]["checked"];
    assert_eq!(checked["unchecked"], "--no-check");
    assert!(checked.get("findings").is_none(), "{checked:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_model_in_the_pool_starts_none_and_says_why() {
    let server = FakeModelServer::with_models(drafts_in(&draft_plan()), &["small"]).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "small" } },
        "routing": { "pool": ["grunt"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/a.txt", "a\n");
    ws.commit("a file");

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(server.requests().len(), 1, "no second job");
    assert!(
        events.iter().all(|e| e["event"] != "draft_check"),
        "{events:?}"
    );
    let checked = &result["data"]["checked"];
    assert_eq!(checked["unchecked"], "no other model in the pool");
    assert_eq!(checked["model"], "small");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_about_an_order_that_isnt_there_is_sent_back_to_the_critic() {
    let (ws, servers) = drafting_with_critic(
        drafts_in(&draft_plan()),
        criticises(&criticism(json!([finding("nope")]))).then(criticises(&criticism(json!([])))),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let requests = servers[1].requests();
    assert_eq!(requests.len(), 2, "the critic was asked again");
    let feedback = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(feedback.contains("not an order of the plan"), "{feedback}");
    let checked = &result["data"]["checked"];
    assert!(checked.get("findings").is_none(), "{checked:#}");
    assert!(checked.get("unchecked").is_none(), "{checked:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_check_is_in_the_report_of_the_draft_job() {
    let (ws, _servers) =
        drafting_with_critic(drafts_in(&draft_plan()), criticises(&criticism(json!([])))).await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    let job = result["data"]["job"].as_str().unwrap();
    let report = JobStore::new(&ws.repo).load_report(job).unwrap().unwrap();
    let checked = report.draft.as_ref().unwrap().checked.as_ref().unwrap();
    assert_eq!(checked.model, "big");
    assert!(checked.findings.is_empty());
    assert!(checked.unchecked.is_none());
}

#[test]
fn critic_order_has_the_plan_and_is_readonly() {
    let order = critic_order(PLAN, "max", &Part::Whole, Vec::new());

    assert_eq!(order.mode, OrderMode::Readonly);
    assert_eq!(order.answer, Some(Form::Criticism));
    assert_eq!(order.kind.as_deref(), Some("investigate"));
    assert_eq!(order.ask, Some(false));
    assert_eq!(order.max_turns, Some(16));
    assert_eq!(order.max_minutes, Some(5));
    assert_eq!(order.role.as_deref(), Some("max"));
    assert_eq!(
        order.goal,
        "Find what's wrong with a plan before coding agents work from it."
    );
    let context = order.context.unwrap();
    assert!(
        context.contains(&format!("```toml\n{PLAN}```")),
        "{context}"
    );
    assert_eq!(orkestr8r::critic::ids_in(&context), ["one"]);
}

/// The role that reads the draft can be named: also one that isn't in the pool, and never too late.
#[tokio::test(flavor = "multi_thread")]
async fn the_role_that_checks_a_draft_can_be_named() {
    let (ws, servers) =
        drafting_with_critic(drafts_in(&draft_plan()), criticises(&criticism(json!([])))).await;
    let mut config: Value =
        serde_json::from_str(&std::fs::read_to_string(&ws.config_path).unwrap()).unwrap();
    config["routing"] = json!({ "pool": ["grunt"] });
    std::fs::write(&ws.config_path, config.to_string()).unwrap();

    let (code, _, stderr) = draft_plain(&ws, &["--role", "grunt", "--check-role", "nobody"]).await;
    assert_eq!(code, exit::ERROR);
    assert!(stderr.contains("--check-role nobody"), "{stderr}");
    assert!(servers[0].requests().is_empty(), "nothing was written yet");

    let (code, events, stderr) = draft(&ws, &["--role", "grunt", "--check-role", "merc"]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    let checked = &result["report"]["draft"]["checked"];
    assert_eq!(checked["model"], "big", "{result:#}");
    assert!(checked.get("unchecked").is_none(), "{result:#}");
    assert_eq!(servers[1].requests().len(), 1);
}

#[test]
fn a_plan_is_shared_out_to_as_many_as_can_read_it_at_once() {
    let ids: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
    let orders = |ids: &[&str]| Part::Orders(ids.iter().map(|id| id.to_string()).collect());

    assert_eq!(parts(&ids, 1), [Part::Whole]);
    assert_eq!(parts(&ids[..1], 8), [Part::Whole]);
    assert_eq!(
        parts(&ids, 3),
        [Part::Together, orders(&["a", "c"]), orders(&["b"])]
    );
    assert_eq!(
        parts(&ids, 8),
        [
            Part::Together,
            orders(&["a"]),
            orders(&["b"]),
            orders(&["c"])
        ]
    );
    // Never more than eight, whatever the server takes.
    let many: Vec<String> = (0..20).map(|n| format!("o{n}")).collect();
    assert_eq!(parts(&many, 50).len(), 8);
}

#[test]
fn a_reader_gets_the_files_its_orders_name() {
    let plan = r#"
name = "x"
[defaults]
paths = ["AGENTS.md"]
[[orders]]
id = "one"
goal = "g"
write_scope = ["src/a.rs", "src/**", "src/new.rs"]
paths = ["src/b.rs", "src/a.rs"]
[[orders]]
id = "two"
goal = "g"
write_scope = ["src/c.rs"]
"#;
    let there = |path: &str| {
        let files = ["AGENTS.md", "src/a.rs", "src/b.rs", "src/c.rs"];
        files.contains(&path).then_some(100)
    };
    let of = |ids: &[&str]| {
        let part = Part::Orders(ids.iter().map(|id| id.to_string()).collect());
        files_of(plan, &part, there)
    };

    // What it may change first, then what it's shown; no globs and nothing that isn't written yet.
    assert_eq!(of(&["one"]), ["src/a.rs", "src/b.rs"]);
    // The shared `paths`, when an order has none of its own.
    assert_eq!(of(&["two"]), ["src/c.rs", "AGENTS.md"]);
    assert!(files_of(plan, &Part::Together, there).is_empty());
    // A path that leads elsewhere isn't looked up at all: on Windows, asking for one on a share connects to it.
    let elsewhere = plan.replace("src/c.rs", "//server/share/x");
    let asked = std::cell::RefCell::new(Vec::new());
    let ask = |path: &str| {
        asked.borrow_mut().push(path.to_string());
        Some(1)
    };
    let two = Part::Orders(vec!["two".into()]);
    assert_eq!(files_of(&elsewhere, &two, ask), ["AGENTS.md"]);
    assert_eq!(asked.into_inner(), ["AGENTS.md"]);
    // A long file is read in parts, by whoever needs it.
    let long = |path: &str| there(path).map(|_| if path == "src/a.rs" { 90_000 } else { 100 });
    let one = Part::Orders(vec!["one".into()]);
    assert_eq!(files_of(plan, &one, long), ["src/b.rs"]);
    let order = critic_order(plan, "max", &Part::Orders(vec!["two".into()]), of(&["two"]));
    assert!(order.goal.contains("the order `two`"), "{}", order.goal);
    assert_eq!(order.paths, ["src/c.rs", "AGENTS.md"]);
}

/// The workspace of [`drafting_with_critic`], where the second model's server takes three at once.
async fn drafting_with_three_readers(
    drafter: Script,
    critic: Script,
) -> (Workspace, Vec<FakeModelServer>) {
    let (ws, servers) = drafting_with_critic(drafter, critic).await;
    let mut config: Value =
        serde_json::from_str(&std::fs::read_to_string(&ws.config_path).unwrap()).unwrap();
    config["servers"]["cloud"]["max_concurrent"] = json!(3);
    std::fs::write(&ws.config_path, config.to_string()).unwrap();
    (ws, servers)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_is_read_by_several_side_by_side() {
    let finds = criticises(&criticism(json!([finding("two")])));
    let (ws, servers) = drafting_with_three_readers(
        drafts_in(&draft_plan()).then(drafts_in(&fixed_plan())),
        finds.clone().then(finds.clone()).then(finds),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    let checked = &result["data"]["checked"];
    assert_eq!(checked["jobs"].as_array().unwrap().len(), 3, "{checked:#}");
    assert_eq!(
        checked["findings"].as_array().unwrap().len(),
        3,
        "{checked:#}"
    );
    assert!(checked.get("missed").is_none(), "{checked:#}");
    let told = events
        .iter()
        .filter(|e| e["event"] == "draft_check")
        .count();
    assert_eq!(told, 3, "each says when it's done");
    // One looked at how the orders fit together, the others at an order each.
    let asked: Vec<String> = (servers[1].requests().iter())
        .map(|r| r["messages"][1]["content"].as_str().unwrap().to_string())
        .collect();
    for goal in [
        "how they fit together",
        "the order `one`",
        "the order `two`",
    ] {
        assert_eq!(
            asked.iter().filter(|a| a.contains(goal)).count(),
            1,
            "{goal}: {asked:#?}"
        );
    }
    // All the findings go back at once.
    let requests = servers[0].requests();
    assert_eq!(requests.len(), 2);
    let feedback =
        requests[1]["messages"].as_array().unwrap().last().unwrap()["content"].to_string();
    assert!(feedback.contains("3. order two: it's wrong"), "{feedback}");
    assert!(feedback.contains("only what changes"), "{feedback}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_gives_up_leaves_what_the_others_found() {
    // Whichever comes to the server first is refused for good: its job ends in an error.
    let finds = criticises(&criticism(json!([finding("two")])));
    let (ws, _servers) = drafting_with_three_readers(
        drafts_in(&draft_plan()).then(drafts_in(&fixed_plan())),
        Script::new()
            .error(400, "no")
            .then(finds.clone())
            .then(finds),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    let checked = &result["data"]["checked"];
    assert_eq!(
        checked["findings"].as_array().unwrap().len(),
        2,
        "{checked:#}"
    );
    assert!(checked.get("unchecked").is_none(), "{checked:#}");
    let missed = checked["missed"].as_array().unwrap();
    assert_eq!(missed.len(), 1, "{checked:#}");
    assert!(
        missed[0]
            .as_str()
            .unwrap()
            .contains("the second model error"),
        "{missed:?}"
    );
    let warned = events.iter().any(|e| e["code"] == "draft_unchecked");
    assert!(warned, "{events:#?}");
}

/// The findings were wrong: the drafter says so and changes nothing. The plan stands, with no question left behind.
#[tokio::test(flavor = "multi_thread")]
async fn a_drafter_may_leave_the_plan_as_it_is() {
    let stands = Script::new().tool_call(
        "finish",
        json!({ "summary": "None of it is so.", "answer": { "changes": {} } }),
    );
    let (ws, _servers) = drafting_with_critic(
        drafts_in(&draft_plan()).then(stands),
        criticises(&criticism(json!([finding("two")]))),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::OK, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["plan"]["orders"], draft_plan()["orders"]);
    assert_eq!(result["report"]["summary"], "None of it is so.");
    let questions = result["report"]["open_questions"].as_array();
    assert!(questions.is_none_or(|q| q.is_empty()), "{result:#}");
}
