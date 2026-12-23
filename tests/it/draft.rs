//! `ork plan draft` (v0.7 T01): a read-only job whose `finish` is accepted when it hands in a plan
//! that validates.

use orkestr8r::draft::split;
use orkestr8r::orders::{Order, OrderMode, validate};
use orkestr8r::plans::unknown_fields;
use orkestr8r::process::CommandPolicy;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

/// A repo with `src/a.txt`, a model that answers with `script`, and `git grep` allowed.
async fn drafting(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/a.txt", "a\n");
    ws.commit("a file");
    (ws, server)
}

fn order(id: &str, scope: &str, needs: &[&str]) -> Value {
    json!({
        "id": id,
        "needs": needs,
        "goal": format!("Write {scope}"),
        "write_scope": [scope],
        "checks": ["git grep -q x"],
    })
}

fn good_plan() -> Value {
    json!({
        "name": "two files",
        "checks": ["git grep -q x"],
        "orders": [
            order("two", "src/two.txt", &["one"]),
            order("one", "src/one.txt", &[]),
        ],
    })
}

/// A `finish` whose summary is a sentence and `plan` in a JSON block.
fn hands_in(plan: &Value) -> Script {
    let plan = serde_json::to_string_pretty(plan).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Two small orders.\n\n```json\n{plan}\n```") }),
    )
}

/// `ork plan draft GOAL …` with `--json`: its exit code and its events.
async fn draft(ws: &Workspace, more: &[&str]) -> (i32, Vec<Value>, String) {
    let mut args = vec!["plan", "draft", "Add one and two", "--json"];
    args.extend(more);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout), out.stderr)
}

/// The `draft` events: whether each was accepted, and its problems.
fn drafts(events: &[Value]) -> Vec<(bool, String)> {
    events
        .iter()
        .filter(|e| e["event"] == "draft")
        .map(|e| (e["ok"].as_bool().unwrap(), e["problems"].to_string()))
        .collect()
}

#[tokio::test]
async fn a_valid_draft_is_a_file_that_plan_check_takes() {
    let (ws, server) = drafting(hands_in(&good_plan())).await;

    let (code, events, stderr) = draft(&ws, &["--context", "Plain text only"]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed");
    let data = &result["data"];
    let job = data["job"].as_str().unwrap();
    let file = data["file"].as_str().unwrap();
    assert_eq!(file, format!(".ork/drafts/{job}.toml"));
    assert_eq!(data["plan"], good_plan());
    assert_eq!(data["problems"], json!([]));
    assert_eq!(drafts(&events), [(true, "null".to_string())]);

    // The report keeps the words, and where the plan is; not the plan itself.
    assert_eq!(result["report"]["summary"], "Two small orders.");
    assert_eq!(result["report"]["draft"]["file"], file);

    let check = run_cli(&["plan", "check", file], &ws.repo, ws.env.clone()).await;
    assert_eq!(check.code, 0, "{}{}", check.stdout, check.stderr);

    // Nothing in the checkout changed, and the job left no branch.
    assert_eq!(git(&ws.repo, &["status", "--porcelain"]), "");
    assert_eq!(git(&ws.repo, &["branch", "--list", "ork/*"]), "");

    // The model could only read, and was told the format and the commands a check may use.
    let request = &server.requests()[0];
    let tools: Vec<&str> = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(tools, ["read_file", "list_dir", "grep", "finish"]);
    let told = request["messages"][1]["content"].as_str().unwrap();
    for part in [
        "Add one and two",
        "Plain text only",
        "`needs`",
        "`git grep`",
    ] {
        assert!(told.contains(part), "no {part:?} in:\n{told}");
    }
    assert!(!told.contains("## Files you may change"), "{told}");
}

#[tokio::test]
async fn for_people_it_shows_the_orders_in_their_order_and_the_next_command() {
    let (ws, _server) = drafting(hands_in(&good_plan())).await;

    let out = run_cli(
        &["plan", "draft", "Add one and two"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 0, "{}", out.stderr);
    let (one, two) = (
        out.stdout.find("\none\n").expect("order one"),
        out.stdout.find("\ntwo · needs one\n").expect("order two"),
    );
    assert!(one < two, "{}", out.stdout);
    assert!(out.stdout.contains("  changes src/one.txt"));
    assert!(out.stdout.contains("ork plan run .ork/drafts/"));
    assert!(!out.stdout.contains("write_scope"), "{}", out.stdout);
}

#[tokio::test]
async fn problems_go_back_all_at_once_and_the_fixed_plan_is_accepted() {
    let mut bad = good_plan();
    bad["orders"][0]["needs"] = json!(["zero"]);
    bad["orders"][1]["checks"] = json!(["rm -rf x"]);
    let (ws, server) = drafting(hands_in(&bad).then(hands_in(&good_plan()))).await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["plan"], good_plan());
    let drafts = drafts(&events);
    assert_eq!(drafts.len(), 2);
    assert!(!drafts[0].0 && drafts[1].0, "{drafts:?}");

    // One conversation: the second request carries the first draft and what was wrong with it.
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let feedback = requests[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(feedback.contains("draft 1 of 3"), "{feedback}");
    assert!(feedback.contains("\"zero\" isn't an order"), "{feedback}");
    assert!(feedback.contains("rm -rf x"), "{feedback}");
}

#[tokio::test]
async fn three_bad_drafts_give_up_and_keep_the_last_one() {
    let bad = |need: &str| {
        let mut plan = good_plan();
        plan["orders"][0]["needs"] = json!([need]);
        hands_in(&plan)
    };
    let (ws, server) = drafting(
        bad("first")
            .then(bad("second"))
            .then(bad("third"))
            .then(hands_in(&good_plan())),
    )
    .await;

    let (code, events, _) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 4, "{result:#}");
    assert_eq!(result["status"], "gave_up");
    assert_eq!(server.requests().len(), 3, "a fourth draft isn't asked for");
    assert_eq!(result["report"]["reason"], "no valid plan in 3 drafts");
    let data = &result["data"];
    assert!(data["problems"][0].as_str().unwrap().contains("third"));
    let kept = std::fs::read_to_string(ws.repo.join(data["file"].as_str().unwrap())).unwrap();
    assert!(kept.contains("third"), "{kept}");
}

#[tokio::test]
async fn a_summary_with_no_plan_is_sent_back() {
    let (ws, server) = drafting(
        Script::new()
            .tool_call("finish", json!({ "summary": "I'd split it in two." }))
            .then(hands_in(&good_plan())),
    )
    .await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    assert_eq!(code, 0, "{stderr}");
    assert!(drafts(&events)[0].1.contains("no plan"), "{events:?}");
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn out_puts_the_plan_where_you_say() {
    let (ws, _server) = drafting(hands_in(&good_plan())).await;
    let out = ws.dir().join("plan.json");

    let (code, events, stderr) = draft(&ws, &["--out", out.to_str().unwrap()]).await;

    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        events.last().unwrap()["data"]["file"],
        out.to_str().unwrap()
    );
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(written, good_plan());
}

#[tokio::test]
async fn a_draft_with_a_shared_context_and_defaults_is_written_as_toml() {
    let plan = json!({
        "name": "shared",
        "context": "Plain text only.\nNo new dependencies.",
        "defaults": { "role": "grunt", "checks": ["git grep -q x"] },
        "orders": [
            { "id": "one", "goal": "Write src/one.txt", "write_scope": ["src/one.txt"] },
            { "id": "two", "needs": ["one"], "goal": "Write src/two.txt",
              "write_scope": ["src/two.txt"], "checks": ["git grep -q y"] },
        ],
    });
    let (ws, _server) = drafting(hands_in(&plan)).await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["problems"], json!([]));
    // The plan as it was written, shared parts and all.
    assert_eq!(result["data"]["plan"], plan);
    let file = result["data"]["file"].as_str().unwrap();
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    assert!(written.contains("\"\"\""), "{written}");
    assert!(written.contains("[defaults]"), "{written}");
    assert!(written.contains("[[orders]]"), "{written}");

    let check = run_cli(&["plan", "check", file], &ws.repo, ws.env.clone()).await;
    assert_eq!(check.code, 0, "{}{}", check.stdout, check.stderr);
}

#[tokio::test]
async fn a_draft_that_isnt_json_is_kept_as_it_came() {
    let (ws, _server) = drafting(Script::new().tool_call(
        "finish",
        json!({ "summary": "Here it is.\n\n```json\n{ not json at all\n```" }),
    ))
    .await;

    let (code, events, _) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 1, "{result:#}");
    let data = &result["data"];
    let file = data["file"].as_str().unwrap();
    assert!(file.ends_with(".json"), "{file}");
    assert!(data["plan"].is_null(), "{data:#}");
    let kept = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    assert!(kept.contains("not json at all"), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_background_the_job_says_where_the_plan_is() {
    let (ws, _server) = drafting(hands_in(&good_plan())).await;

    let (code, events, stderr) = draft(&ws, &["--detach"]).await;
    let started = events.last().unwrap();
    assert_eq!(code, 0, "{started:#}\n{stderr}");
    assert_eq!(started["status"], "queued");
    let job = started["job"].as_str().unwrap();

    let args = ["wait", job, "--timeout", "60"];
    let waited = run_cli(&args, &ws.repo, ws.env.clone()).await;
    assert_eq!(waited.code, 0, "{}{}", waited.stdout, waited.stderr);
    let status = run_cli(&["status", job], &ws.repo, ws.env.clone()).await;
    let file = format!(".ork/drafts/{job}.toml");
    assert!(
        status.stdout.contains(&format!("draft: {file}")),
        "{}",
        status.stdout
    );
    assert!(ws.repo.join(file).is_file());
}

#[test]
fn the_plan_is_found_in_a_summary_with_or_without_its_fence() {
    let plan = "{\n  \"orders\": []\n}";
    for summary in [
        format!("Words.\n\n```json\n{plan}\n```"),
        format!("Words.\n```\n{plan}\n```\n"),
        // never closed, and closed on the plan's last line
        format!("Words.\n```json\n{plan}"),
        format!("Words.\n```json\n{plan}```"),
        format!("Words.\n{plan}"),
    ] {
        let (words, found) = split(&summary);
        assert_eq!(words, "Words.", "{summary}");
        assert_eq!(found.as_deref(), Some(plan), "{summary}");
    }

    // The last object wins; a block that isn't one doesn't count.
    let (_, found) =
        split("```json\n{\"a\": 1}\n```\nBetter:\n```json\n{\"b\": 2}\n```\n```sh\nls\n```");
    assert_eq!(found.as_deref(), Some("{\"b\": 2}"));
    assert_eq!(split("No plan here."), ("No plan here.".to_string(), None));
}

#[test]
fn a_field_nothing_reads_is_a_problem() {
    let mut plan = good_plan();
    assert_eq!(unknown_fields(&plan), Vec::<String>::new());

    // `depends_on` read as nothing would start the order too early.
    plan["orders"][0]["depends_on"] = json!(["one"]);
    plan["order"] = json!([]);
    let unknown = unknown_fields(&plan);
    assert_eq!(unknown.len(), 2, "{unknown:?}");
    assert!(unknown[0].starts_with("order: "), "{unknown:?}");
    assert!(unknown[1].starts_with("two: depends_on: "), "{unknown:?}");
}

#[test]
fn a_draft_order_only_reads() {
    let order = Order {
        goal: "Plan it".into(),
        answer: Some(orkestr8r::orders::Form::Plan),
        mode: OrderMode::Write,
        write_scope: vec!["src/**".into()],
        checks: vec!["git grep x".into()],
        ..Order::default()
    };
    let policy = CommandPolicy::new(&["git grep".to_string()]);
    let problems = validate(&order, std::path::Path::new("."), &policy);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("answer: "), "{problems:?}");
}

#[tokio::test]
async fn a_path_out_of_the_repository_is_refused_whether_or_not_it_exists() {
    let mut plan = good_plan();
    let (ws, server) = drafting(Script::new()).await;
    std::fs::write(ws.dir().join("outside.txt"), "x").unwrap();
    let outside = ws.dir().join("outside.txt").display().to_string();
    let mut paths = vec!["../outside.txt", "src/../../gone.txt", outside.as_str()];
    // Asking Windows whether it exists would already connect to the server.
    if cfg!(windows) {
        paths.extend(["\\\\server\\share\\x", "//server/share/x", "C:x"]);
    }
    plan["orders"][0]["paths"] = json!(paths);
    // Written by an order it needs: still not a path to look at.
    plan["orders"][1]["write_scope"] = json!(["**"]);
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan.to_string()).unwrap();

    let out = run_cli(
        &["plan", "check", file.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 1);
    let error = json_lines(&out.stdout).pop().unwrap()["error"].to_string();
    assert_eq!(
        error.matches("leads outside the repository").count(),
        paths.len(),
        "{error}"
    );
    assert!(server.requests().is_empty());
}
