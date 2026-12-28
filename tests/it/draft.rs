//! `ork plan draft` (v0.7 T01): a read-only job whose `finish` is accepted when it hands in a plan
//! that validates.

use orkestr8r::draft::{context_of, notes_in, split};
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::{Order, OrderMode, validate};
use orkestr8r::plan_file::{Format, PlanFile};
use orkestr8r::plans::unknown_fields;
use orkestr8r::process::CommandPolicy;
use serde_json::{Value, json};

use crate::support::cli::{run_cli, run_cli_stdin};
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

/// `good_plan` as the draft writes it: with `notes` for what it was asked.
fn good_plan_asked() -> Value {
    let mut plan = good_plan();
    plan["notes"] = json!("Add one and two");
    plan
}

/// A `finish` with `summary` and `answer` as a field, as the tool now offers it.
fn hands_in_field(plan: &Value) -> Script {
    Script::new().tool_call(
        "finish",
        json!({ "summary": "Two small orders.", "answer": plan }),
    )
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

/// `ork plan draft --revise DRAFT "what to change" …` with `--json`.
async fn revise(
    ws: &Workspace,
    draft: &str,
    change: &str,
    more: &[&str],
) -> (i32, Vec<Value>, String) {
    let mut args = vec!["plan", "draft", "--revise", draft, change, "--json"];
    args.extend(more);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout), out.stderr)
}

/// The first draft of a revise test: runs `draft`, returns its job id and file.
async fn first_draft(ws: &Workspace, server: &FakeModelServer) -> (String, String) {
    let (code, events, stderr) = draft(ws, &[]).await;
    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let data = &events.last().unwrap()["data"];
    let job = data["job"].as_str().unwrap().to_string();
    let file = data["file"].as_str().unwrap().to_string();
    assert_eq!(server.requests().len(), 1);
    (job, file)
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
    let mut asked = good_plan_asked();
    asked["notes"] = json!("Add one and two\n\nPlain text only");
    assert_eq!(data["plan"], asked);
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

const NOTES: &str = "Pieces:\n- one: src/one.txt, plain text\n- two: src/two.txt, needs one\nDecided: keep the ids one and two.";

#[tokio::test]
async fn from_notes_tell_the_model_what_stands_and_the_file_keeps_them() {
    let (ws, server) = drafting(hands_in(&good_plan())).await;
    let notes_file = ws.dir().join("notes.txt");
    std::fs::write(&notes_file, NOTES).unwrap();

    let out = run_cli(
        &[
            "plan",
            "draft",
            "--from",
            notes_file.to_str().unwrap(),
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines = json_lines(&out.stdout);
    let result = lines.last().unwrap();
    assert_eq!(result["status"], "passed");
    let file = result["data"]["file"].as_str().unwrap();
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    // For people only: no order's agent is told them twice.
    let plan = PlanFile::parse(&written, Format::Toml).unwrap();
    assert!(plan.notes().unwrap().ends_with(NOTES), "{written}");
    let resolved = plan.resolved();
    for order in resolved["orders"].as_array().unwrap() {
        assert!(!order.to_string().contains("Decided:"), "{order:#}");
    }
    assert!(
        written.contains("Write the plan for what's decided in the context."),
        "{written}"
    );
    assert!(
        written.contains("Decided: keep the ids one and two."),
        "{written}"
    );
    assert!(written.contains("src/one.txt"), "{written}");
    // The plan as it was written, notes and all.
    assert!(
        result["data"]["plan"]["notes"]
            .as_str()
            .unwrap()
            .contains("Decided: keep the ids one and two.")
    );

    let check = run_cli(&["plan", "check", file], &ws.repo, ws.env.clone()).await;
    assert_eq!(check.code, 0, "{}{}", check.stdout, check.stderr);

    // The model's first message has the notes and what stands.
    let request = &server.requests()[0];
    let told = request["messages"][1]["content"].as_str().unwrap();
    assert!(
        told.contains("Write the plan for what's decided in the context."),
        "{told}"
    );
    assert!(told.contains(NOTES), "{told}");
    assert!(told.contains("This stands."), "{told}");
    assert!(
        told.contains("Don't add pieces nobody asked for."),
        "{told}"
    );
    // A role or a budget the notes name isn't a field the drafter knows of otherwise.
    assert!(told.contains("who does the work"), "{told}");
}

/// `ork plan draft --from -` with `notes`: what it wrote, and the requests the model got.
async fn draft_from(notes: &str, script: Script) -> (String, Vec<Value>) {
    let (ws, server) = drafting(script).await;
    let out = run_cli_stdin(
        &["plan", "draft", "--from", "-", "--json"],
        &ws.repo,
        ws.env.clone(),
        notes,
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines = json_lines(&out.stdout);
    let file = lines.last().unwrap()["data"]["file"].as_str().unwrap();
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    (written, server.requests())
}

const WHO: &str = "Use the role grunt, at most $0.50 an order, reviewed by grunt.";

/// A model leaves the role out now and then, though its brief says to keep it: ork reminds it.
#[tokio::test]
async fn a_draft_that_leaves_out_the_role_is_reminded() {
    let mut plan = good_plan();
    plan["defaults"] =
        json!({ "role": "grunt", "max_cost": 0.5, "review": { "role": "grunt", "prove": false } });
    let answer = json!({ "summary": "Two small orders.", "answer": plan });
    let script = hands_in(&good_plan()).tool_call("finish", answer);

    let (written, requests) = draft_from(WHO, script).await;

    for kept in ["role = \"grunt\"", "max_cost = 0.5", "prove = false"] {
        assert!(written.contains(kept), "{kept}: {written}");
    }
    assert_eq!(requests.len(), 2);
    let told = requests[1]["messages"].to_string();
    assert!(told.contains("what's decided names `grunt`"), "{told}");
}

/// A role in the plan's `name` only is not in a field: the reminder fires, and `left_out` names it.
#[tokio::test]
async fn left_out_role_in_name_does_not_count() {
    let mut plan = good_plan();
    plan["name"] = json!("grunt work");
    let answer = json!({ "summary": "Two small orders.", "answer": plan.clone() });
    let script = hands_in(&plan).tool_call("finish", answer);

    let (ws, server) = drafting(script).await;
    let out = run_cli_stdin(
        &["plan", "draft", "--from", "-", "--json"],
        &ws.repo,
        ws.env.clone(),
        WHO,
    )
    .await;

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let result = json_lines(&out.stdout).last().unwrap().clone();
    assert_eq!(result["data"]["left_out"], json!(["grunt"]), "{result:#}");
    assert_eq!(server.requests().len(), 2);
    let told = server.requests()[1]["messages"].to_string();
    assert!(told.contains("what's decided names `grunt`"), "{told}");
}

/// A drafter that puts it in when it's reminded left nothing out, and its plan may start.
#[tokio::test]
async fn a_role_thats_put_in_after_the_reminder_isnt_left_out() {
    let mut better = good_plan();
    better["defaults"] = json!({ "role": "grunt" });
    let answer = json!({ "summary": "Two small orders.", "answer": better });
    let script = hands_in(&good_plan()).tool_call("finish", answer);
    let (ws, server) = drafting(script).await;

    let args = ["plan", "draft", "--from", "-", "--json"];
    let out = run_cli_stdin(&args, &ws.repo, ws.env.clone(), WHO).await;

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(server.requests().len(), 2);
    let result = json_lines(&out.stdout).last().unwrap().clone();
    assert_eq!(result["data"]["left_out"], json!([]), "{result:#}");
}

/// Wherever a role can stand it counts: no reminder.
#[tokio::test]
async fn a_role_in_any_of_its_places_isnt_left_out() {
    let places = [
        json!({ "role": "grunt" }),
        json!({ "review": { "role": "grunt", "prove": false } }),
        json!({ "verify": { "role": "grunt" } }),
    ];
    for defaults in places {
        let mut plan = good_plan();
        // Not by its name in some text: that alone was enough once.
        plan["name"] = json!("small orders");
        plan["defaults"] = defaults.clone();
        let (ws, server) = drafting(hands_in(&plan)).await;

        let args = ["plan", "draft", "--from", "-", "--json"];
        let out = run_cli_stdin(&args, &ws.repo, ws.env.clone(), WHO).await;

        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        assert_eq!(server.requests().len(), 1, "{defaults}");
        let result = json_lines(&out.stdout).last().unwrap().clone();
        assert_eq!(result["data"]["left_out"], json!([]), "{defaults}");
    }
}

/// The plan's own number of orders at once (v0.9.7) has a place in what the drafter fills in.
#[test]
fn the_drafters_form_has_max_parallel() {
    let schema = orkestr8r::draft::schema();
    let field = &schema["properties"]["max_parallel"];
    assert_eq!(field["type"], "integer", "{schema:#}");
    assert_eq!(field["minimum"], 1);
}

/// Many servers hold a model to the form word by word: a field it's told about but can't write is worse than none.
#[test]
fn every_field_the_drafter_is_told_about_is_in_its_form() {
    let schema = orkestr8r::draft::schema();
    let order = &schema["properties"]["orders"]["items"]["properties"];
    let changed = &schema["properties"]["changes"]["properties"]["orders"]["items"]["properties"];
    let brief = orkestr8r::grunt::prompts::DRAFT_BRIEF;
    let told = brief.lines().filter_map(|line| line.strip_prefix("- `"));
    let told: Vec<&str> = told.filter_map(|line| line.split('`').next()).collect();
    assert!(
        told.contains(&"each") && told.contains(&"covers"),
        "{told:?}"
    );
    for field in told {
        let in_plan = schema["properties"].get(field).is_some();
        assert!(in_plan || order.get(field).is_some(), "{field}");
        assert!(in_plan || changed.get(field).is_some(), "{field}, changed");
    }
}

/// Checked by a second model and without questions, but still without the role: `--run` doesn't start it, and says why.
#[tokio::test(flavor = "multi_thread")]
async fn left_out_reported_and_run_refused() {
    let plan = good_plan();
    let hand_in = |plan: &Value| json!({ "summary": "Two small orders.", "answer": plan });
    let drafter = hands_in(&plan).tool_call("finish", hand_in(&plan));
    let critic = Script::new().tool_call(
        "finish",
        json!({ "summary": "Read the plan.",
                "answer": { "findings": [], "checked": "Read the plan." } }),
    );
    let servers = [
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

    // `--run`: checked, no open questions, but the role is still left out, so it does not start.
    let out = run_cli_stdin(
        &["plan", "draft", "--from", "-", "--run"],
        &ws.repo,
        ws.env.clone(),
        WHO,
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout
            .contains("the notes name `grunt`, and the plan has it in no field"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("not started: the notes name `grunt`, and the plan has it in no field"),
        "{}",
        out.stdout
    );
    assert!(!ws.repo.join(".ork/plans").exists(), "nothing started");
}

/// Once: the name may have been about something else, and the plan is valid as it is.
#[tokio::test]
async fn a_draft_is_reminded_once() {
    let answer = json!({ "summary": "Two small orders.", "answer": good_plan() });
    let script = hands_in(&good_plan()).tool_call("finish", answer);

    let (written, requests) = draft_from("Rename the grunt's log.", script).await;

    assert!(!written.contains("role"), "{written}");
    assert_eq!(requests.len(), 2);
}

/// A valid plan on the last try is taken, reminder or not.
#[tokio::test]
async fn a_reminder_never_costs_a_valid_plan() {
    let mut bad = good_plan();
    bad["orders"][0]["needs"] = json!(["nobody"]);
    let hand_in = |plan: &Value| json!({ "summary": "Two small orders.", "answer": plan });
    let script = hands_in(&bad)
        .tool_call("finish", hand_in(&bad))
        .tool_call("finish", hand_in(&good_plan()));

    let (written, requests) = draft_from(WHO, script).await;

    assert!(written.contains("src/one.txt"), "{written}");
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn a_longer_name_is_no_reminder() {
    let (_, requests) = draft_from("Rename grunt-log.", hands_in(&good_plan())).await;

    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn from_stdin_and_a_goal_together() {
    let (ws, server) = drafting(hands_in(&good_plan())).await;

    let out = run_cli_stdin(
        &["plan", "draft", "Add one and two", "--from", "-", "--json"],
        &ws.repo,
        ws.env.clone(),
        NOTES,
    )
    .await;

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines = json_lines(&out.stdout);
    let result = lines.last().unwrap();
    let file = result["data"]["file"].as_str().unwrap();
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    assert!(written.contains("Add one and two"), "{written}");
    assert!(
        written.contains("Decided: keep the ids one and two."),
        "{written}"
    );
    let requests = server.requests();
    let told = requests[0]["messages"][1]["content"].as_str().unwrap();
    assert!(told.contains("Add one and two"), "{told}");
    assert!(told.contains(NOTES), "{told}");
}

/// Someone's own context may have the same words in it: only what `--from` wrote is taken for notes.
#[test]
fn notes_are_found_only_where_from_put_them() {
    let context = context_of("- one\n- two\n", Some("Plain text only"));
    assert!(context.starts_with("Plain text only\n\nWhat's decided:\n- one"));
    assert_eq!(notes_in(&context), Some("- one\n- two"));
    let own = "What's decided:\nkeep the ids\n\nThis stands. For now.";
    assert_eq!(notes_in(own), None);
}

#[tokio::test]
async fn empty_notes_are_an_error() {
    let (ws, server) = drafting(hands_in(&good_plan())).await;
    let notes_file = ws.dir().join("empty.txt");
    std::fs::write(&notes_file, "  \n").unwrap();

    let out = run_cli(
        &["plan", "draft", "--from", notes_file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_ne!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_plain_draft_keeps_its_goal_and_context_in_notes() {
    let (ws, _server) = drafting(hands_in(&good_plan())).await;

    let (code, events, stderr) = draft(&ws, &["--context", "Plain text only"]).await;

    assert_eq!(code, 0, "{stderr}");
    let result = events.last().unwrap();
    let file = result["data"]["file"].as_str().unwrap();
    let written = std::fs::read_to_string(ws.repo.join(file)).unwrap();
    assert!(written.contains("Add one and two"), "{written}");
    assert!(written.contains("Plain text only"), "{written}");
    assert!(!written.contains("What's decided"), "{written}");
}

#[tokio::test]
async fn show_prints_the_notes_after_the_name() {
    let (ws, _server) = drafting(hands_in(&good_plan())).await;
    let notes_file = ws.dir().join("notes.txt");
    std::fs::write(&notes_file, NOTES).unwrap();
    let out = run_cli(
        &["plan", "draft", "--from", notes_file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let file = out
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("next: read "))
        .and_then(|rest| rest.split(" against").next())
        .unwrap()
        .to_string();

    let shown = run_cli(&["plan", "show", &file], &ws.repo, ws.env.clone()).await;

    assert_eq!(shown.code, 0, "{}{}", shown.stdout, shown.stderr);
    let (name, notes) = (
        shown.stdout.find("two files").expect("name"),
        shown.stdout.find("notes:").expect("notes"),
    );
    assert!(name < notes, "{}", shown.stdout);
    assert!(
        shown.stdout.contains("Decided: keep the ids one and two."),
        "{}",
        shown.stdout
    );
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
    assert_eq!(result["data"]["plan"], good_plan_asked());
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
async fn a_finish_with_answer_as_a_field_is_a_valid_draft() {
    let (ws, server) = drafting(hands_in_field(&good_plan())).await;

    let (code, events, stderr) = draft(&ws, &["--no-check"]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "passed");
    assert_eq!(server.requests().len(), 1);
    assert_eq!(result["data"]["plan"], good_plan_asked());
    // The first request offered `answer` as required, and says what an order has to have.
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
    let answer = &finish["function"]["parameters"]["properties"]["answer"];
    let order = |of: &Value| of["properties"]["orders"]["items"]["required"].clone();
    assert_eq!(
        order(answer),
        json!(["id", "needs", "goal", "write_scope", "checks"])
    );
    // Its changes only have to say which order they're about.
    assert_eq!(order(&answer["properties"]["changes"]), json!(["id"]));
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
    let problem = &drafts(&events)[0].1;
    assert!(problem.contains("`answer` is missing"), "{events:?}");
    assert!(problem.contains("orders"), "{events:?}");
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
    assert_eq!(written, good_plan_asked());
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
    // The plan as it was written, shared parts and all, plus `notes` for what it was asked.
    let mut asked = plan.clone();
    asked["notes"] = json!("Add one and two");
    assert_eq!(result["data"]["plan"], asked);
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

#[tokio::test]
async fn revise_goes_on_in_the_old_conversation_with_the_plan_as_it_is_now() {
    let mut revised = good_plan();
    revised["name"] = json!("two files, renamed");
    let (ws, server) = drafting(hands_in(&good_plan()).then(hands_in(&revised))).await;
    let (old_job, old_file) = first_draft(&ws, &server).await;
    let old_text = std::fs::read_to_string(ws.repo.join(&old_file)).unwrap();
    // A hand edit since: the model must see the file as it is now, not as it was written.
    let edited = old_text.replace("two files", "two files, hand-edited");
    assert_ne!(edited, old_text);
    std::fs::write(ws.repo.join(&old_file), &edited).unwrap();

    let (code, events, stderr) = revise(&ws, &old_job, "Rename the plan", &[]).await;

    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let result = events.last().unwrap();
    assert_eq!(result["status"], "passed");
    let data = &result["data"];
    let new_job = data["job"].as_str().unwrap();
    assert_ne!(new_job, old_job);
    assert_eq!(data["file"], format!(".ork/drafts/{new_job}.toml"));
    let mut asked = revised.clone();
    asked["notes"] = json!("Add one and two\nThen: Rename the plan");
    assert_eq!(data["plan"], asked);
    // The old file is untouched by the revision.
    assert_eq!(
        std::fs::read_to_string(ws.repo.join(&old_file)).unwrap(),
        edited
    );

    // One request for the revision: the old conversation, then the change and the edited file.
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 5, "{messages:#?}");
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[1]["role"], "user");
    assert!(
        messages[1]["content"]
            .as_str()
            .unwrap()
            .contains("Add one and two")
    );
    assert_eq!(messages[2]["role"], "assistant");
    assert!(
        messages[2]["tool_calls"].as_array().unwrap()[0]["function"]["name"]
            .as_str()
            .unwrap()
            == "finish"
    );
    // The accepted finish's result is already there, so the change goes in as a user message.
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["content"], "accepted");
    assert_eq!(messages[4]["role"], "user");
    let last = messages[4]["content"].as_str().unwrap();
    assert!(
        last.starts_with("Change the plan. What to change: Rename the plan"),
        "{last}"
    );
    assert!(last.contains("two files, hand-edited"), "{last}");
    assert!(last.contains("only what changes"), "{last}");
    // The new job's transcript starts with the messages it took over.
    let transcript = std::fs::read_to_string(
        ws.repo
            .join(format!(".ork/jobs/{new_job}/transcript.jsonl")),
    )
    .unwrap();
    assert!(transcript.contains("Add one and two"), "{transcript}");
    assert!(transcript.contains("Rename the plan"), "{transcript}");
}

#[tokio::test]
async fn a_revised_draft_can_be_revised_again() {
    let mut second = good_plan();
    second["name"] = json!("second");
    let mut third = good_plan();
    third["name"] = json!("third");
    let (ws, server) = drafting(
        hands_in(&good_plan())
            .then(hands_in(&second))
            .then(hands_in(&third)),
    )
    .await;
    let (first_job, _) = first_draft(&ws, &server).await;
    let (code, events, stderr) = revise(&ws, &first_job, "Make it second", &[]).await;
    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let second_job = events.last().unwrap()["data"]["job"]
        .as_str()
        .unwrap()
        .to_string();

    let (code, events, stderr) = revise(&ws, &second_job, "Make it third", &[]).await;

    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let data = &events.last().unwrap()["data"];
    let mut asked = third.clone();
    asked["notes"] = json!("Add one and two\nThen: Make it second\nThen: Make it third");
    assert_eq!(data["plan"], asked);
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    let messages = requests[2]["messages"].as_array().unwrap();
    let last = messages.last().unwrap()["content"].as_str().unwrap();
    assert!(last.contains("What to change: Make it third"), "{last}");
    assert!(last.contains("second"), "{last}");
}

#[tokio::test]
async fn revise_by_file_name_works_too() {
    let (ws, server) = drafting(hands_in(&good_plan()).then(hands_in(&good_plan()))).await;
    let (old_job, old_file) = first_draft(&ws, &server).await;

    let (code, events, stderr) = revise(&ws, &old_file, "Tidy it", &[]).await;

    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let data = &events.last().unwrap()["data"];
    assert_ne!(data["job"].as_str().unwrap(), old_job);
    assert_eq!(
        data["plan"]["notes"],
        json!("Add one and two\nThen: Tidy it")
    );
}

#[tokio::test]
async fn revise_of_a_job_that_isnt_a_draft_is_an_error() {
    let server =
        FakeModelServer::start(Script::new().tool_call("finish", json!({ "summary": "nothing" })))
            .await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/a.txt", "a\n");
    ws.commit("a file");
    let out = run_cli(
        &[
            "run",
            "--goal",
            "Do nothing",
            "--scope",
            "src/**",
            "--check",
            "git grep -q a",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let job = json_lines(&out.stdout).last().unwrap()["job"]
        .as_str()
        .unwrap()
        .to_string();

    let (code, events, stderr) = revise(&ws, &job, "Change it", &[]).await;

    assert_eq!(code, 1, "{events:#?}\n{stderr}");
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("isn't a draft"), "{error}");
    assert_eq!(server.requests().len(), 1, "no second run was started");
}

#[tokio::test]
async fn revise_of_a_draft_whose_transcript_is_gone_is_an_error() {
    let (ws, server) = drafting(hands_in(&good_plan())).await;
    let (old_job, _) = first_draft(&ws, &server).await;
    std::fs::remove_file(
        ws.repo
            .join(format!(".ork/jobs/{old_job}/transcript.jsonl")),
    )
    .unwrap();

    let (code, events, stderr) = revise(&ws, &old_job, "Change it", &[]).await;

    assert_eq!(code, 1, "{events:#?}\n{stderr}");
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("transcript is gone"), "{error}");
    assert_eq!(server.requests().len(), 1, "no second run was started");
}

/// What to change can be a file too: a correction is often longer than a line (T06's was 90).
#[tokio::test]
async fn revise_takes_what_to_change_from_a_file() {
    let (ws, server) = drafting(hands_in(&good_plan()).then(hands_in(&good_plan()))).await;
    let (old_job, _) = first_draft(&ws, &server).await;
    let notes = ws.dir().join("notes.txt");
    std::fs::write(&notes, "Two pieces are enough.\nDrop the third.\n").unwrap();
    let from = ["--from", notes.to_str().unwrap()];

    let (code, events, stderr) = revise(&ws, &old_job, "Change it:", &from).await;

    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let requests = server.requests();
    let told = requests.last().unwrap()["messages"].to_string();
    assert!(
        told.contains("Change it:\\n\\nTwo pieces are enough.\\nDrop the third."),
        "{told}"
    );
}

/// A draft that never had a file is refused before a job is made for it.
#[tokio::test]
async fn revise_of_a_draft_without_a_file_is_an_error() {
    let (ws, server) = drafting(hands_in(&good_plan())).await;
    let (job, file) = first_draft(&ws, &server).await;
    std::fs::remove_file(ws.repo.join(file)).unwrap();
    let jobs = JobStore::new(&ws.repo).list().unwrap().len();

    let (code, events, _) = revise(&ws, &job, "Rename it", &[]).await;

    assert_eq!(code, 1, "{events:#?}");
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("no plan to change"), "{error}");
    assert_eq!(JobStore::new(&ws.repo).list().unwrap().len(), jobs);
    assert_eq!(server.requests().len(), 1);
}

/// It becomes a path under `.ork/jobs`.
#[test]
fn continues_has_to_be_a_job_id() {
    let order: Order = serde_json::from_value(json!({
        "goal": "g", "mode": "readonly", "answer": "plan", "continues": "../../elsewhere",
    }))
    .unwrap();
    let policy = CommandPolicy::new(&[]);
    let problems = validate(&order, &std::env::temp_dir(), &policy);
    assert!(
        problems.iter().any(|p| p.contains("is not a job id")),
        "{problems:?}"
    );
}

/// A `finish` with `answer` as a field.
fn answers(answer: Value) -> Script {
    Script::new().tool_call("finish", json!({ "summary": "Changed.", "answer": answer }))
}

/// One wrong word doesn't cost a whole plan: what changes is laid over what was handed in.
#[tokio::test]
async fn a_draft_is_put_right_with_only_what_changes() {
    let mut bad = good_plan();
    bad["orders"][0]["needs"] = json!(["zero"]);
    let id = bad["orders"][0]["id"].clone();
    let fix = json!({ "changes": { "orders": [{ "id": id, "needs": good_plan()["orders"][0]["needs"] }] } });
    let (ws, server) = drafting(hands_in(&bad).then(answers(fix))).await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["plan"], good_plan_asked());
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let feedback =
        requests[1]["messages"].as_array().unwrap().last().unwrap()["content"].to_string();
    assert!(feedback.contains("only what changes"), "{feedback}");
    // A draft is asked for with less thinking.
    assert!(requests.iter().all(|r| r["reasoning_effort"] == "low"));
}

#[tokio::test]
async fn changes_to_a_plan_that_isnt_there_or_beside_a_whole_one_go_back() {
    let early = answers(json!({ "changes": { "name": "x" } }));
    let mut both = good_plan();
    both["changes"] = json!({ "name": "y" });
    let (ws, server) = drafting(early.then(answers(both)).then(hands_in(&good_plan()))).await;

    let (code, events, stderr) = draft(&ws, &[]).await;

    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let requests = server.requests();
    let said = |n: usize| {
        requests[n]["messages"].as_array().unwrap().last().unwrap()["content"].to_string()
    };
    assert!(said(1).contains("no plan to change yet"), "{}", said(1));
    assert!(said(1).contains("with the whole plan"), "{}", said(1));
    assert!(said(2).contains("not both"), "{}", said(2));
}

#[tokio::test]
async fn a_revised_draft_can_hand_in_only_what_changes() {
    let renamed = answers(json!({ "changes": { "name": "renamed" } }));
    let (ws, server) = drafting(hands_in(&good_plan()).then(renamed)).await;
    let (job, _) = first_draft(&ws, &server).await;

    let (code, events, stderr) = revise(&ws, &job, "Rename the plan", &[]).await;

    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    let plan = &events.last().unwrap()["data"]["plan"];
    assert_eq!(plan["name"], "renamed");
    assert_eq!(plan["orders"], good_plan()["orders"]);
    assert_eq!(plan["notes"], "Add one and two\nThen: Rename the plan");
}

#[test]
fn changes_are_laid_over_a_plan() {
    let plan = json!({
        "name": "a", "context": "shared", "defaults": { "kind": "feature", "role": "x" },
        "orders": [
            { "id": "one", "needs": [], "goal": "first", "needs_": ["two"] },
            { "id": "two", "needs": ["one"], "goal": "second" },
        ],
    });
    let changes = json!({
        "context": null, "defaults": { "role": "y" }, "drop": ["two"],
        "orders": [
            { "id": "one", "goal": "better", "needs_": null },
            { "id": "three", "needs": [], "goal": "new", "context": null },
        ],
    });

    let changed = orkestr8r::draft::change(&plan, &changes).unwrap();

    assert_eq!(
        changed,
        json!({
            "name": "a", "defaults": { "kind": "feature", "role": "y" },
            "orders": [
                { "id": "one", "needs": [], "goal": "better" },
                { "id": "three", "needs": [], "goal": "new" },
            ],
        })
    );
    // Nothing to change is an answer too; one in the wrong shape isn't passed over.
    assert_eq!(orkestr8r::draft::change(&plan, &json!({})).unwrap(), plan);
    let shape = orkestr8r::draft::change(&plan, &json!({ "orders": { "id": "one" } }));
    assert_eq!(shape.unwrap_err(), ["changes.orders: must be a list"]);
    let wrong = json!({ "drop": ["nine"], "orders": [{ "goal": "whose?" }] });
    let problems = orkestr8r::draft::change(&plan, &wrong).unwrap_err();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems[0].contains("there's no order \"nine\""),
        "{problems:?}"
    );
    assert!(problems[1].contains("needs its `id`"), "{problems:?}");
}

#[test]
fn a_misspelt_field_says_what_it_was_meant_to_be() {
    let mut plan = good_plan();
    plan["orders"][0]["needs_"] = json!([]);
    plan["orders"][0]["flavour"] = json!("mint");

    let problems = orkestr8r::plans::unknown_fields(&plan).join("\n");

    assert!(
        problems.contains("needs_: not a field of an order (did you mean `needs`?)"),
        "{problems}"
    );
    assert!(
        problems.contains("flavour: not a field of an order\n")
            || problems.ends_with("of an order"),
        "{problems}"
    );
}

#[test]
fn the_files_the_notes_name_are_found_by_path_or_by_a_name_only_one_has() {
    let files: Vec<String> = [
        "AGENTS.md",
        "README.md",
        "docs/README.md",
        "server/src/lib.rs",
        "server/src/runner.rs",
        "src/notify.py",
        "web/src/lib.rs",
        "web/huge.css",
    ]
    .map(String::from)
    .to_vec();
    let size = |path: &str| Some(if path.contains("huge") { 90_000 } else { 100 });
    let named = |asked: &str| orkestr8r::draft::named_files(asked, &files, size);

    // The rules first, then as the notes name them: by path, or by a name that's enough.
    assert_eq!(
        named(
            "As runner.rs does it, see src/notify.py. Not my_notify.py or huge.css; README.md is fine."
        ),
        [
            "AGENTS.md",
            "server/src/runner.rs",
            "src/notify.py",
            "README.md"
        ]
    );
    // Two files are called lib.rs: which one isn't said.
    assert_eq!(named("look at lib.rs"), ["AGENTS.md"]);
    // Together they stay under the limit.
    let big = orkestr8r::draft::named_files(
        "server/src/lib.rs server/src/runner.rs src/notify.py README.md web/src/lib.rs",
        &files,
        |_| Some(29_000),
    );
    assert_eq!(big.len(), 4, "{big:?}");
}

#[tokio::test]
async fn the_drafter_sees_the_files_its_goal_names() {
    let (ws, server) = drafting(hands_in(&good_plan())).await;
    ws.write("src/greeting.txt", "good morning\n");
    ws.write(".env", "KEY=abc\n");
    ws.commit("a greeting");

    let args = [
        "plan",
        "draft",
        "Say it like greeting.txt does, not like .env",
        "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    let first = server.requests()[0]["messages"][1]["content"].to_string();
    assert!(first.contains("### src/greeting.txt"), "{first}");
    assert!(first.contains("good morning"), "{first}");
    assert!(!first.contains("KEY=abc"), "{first}");
}

/// A draft runs none of the model's commands: it doesn't wait for a setup it has no use for.
#[tokio::test]
async fn a_draft_needs_no_setup() {
    let (ws, _server) = drafting(hands_in(&good_plan())).await;
    let mut config: Value =
        serde_json::from_str(&std::fs::read_to_string(&ws.config_path).unwrap()).unwrap();
    config["worktree"] = json!({ "setup": ["git grep nothing-has-this"] });
    std::fs::write(&ws.config_path, config.to_string()).unwrap();

    let (code, events, stderr) = draft(&ws, &[]).await;

    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    assert!(events.iter().all(|e| e["event"] != "setup"), "{events:#?}");
}
