use std::time::Duration;

use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::events::OrkEvent;
use orkestr8r::grunt::first_message::{self, Seed};
use orkestr8r::grunt::{
    self as grunt, AcceptAll, FinishCall, FinishHandler, FinishVerdict, GruntLoop, LoopEnd,
    LoopOutcome, LoopSettings, Transcript, prompts,
};
use orkestr8r::openrouter::TokenPrice;
use orkestr8r::orders::{Form, Order, OrderMode};
use orkestr8r::tools::{ToolContext, ToolRegistry};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::support::events::CollectSink;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::TempRepo;

mod guards;

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";

fn order() -> Order {
    Order {
        goal: "Add sum(a, b) to src/calc.rs".into(),
        write_scope: vec!["src/**".into()],
        checks: vec!["git grep -q sum".into()],
        max_turns: Some(10),
        ..Default::default()
    }
}

struct LoopRun {
    outcome: LoopOutcome,
    server: FakeModelServer,
    repo: TempRepo,
    events: Vec<OrkEvent>,
}

impl LoopRun {
    /// The messages of the n-th request (0-based).
    fn messages(&self, request: usize) -> Vec<Value> {
        self.server.requests()[request]["messages"]
            .as_array()
            .unwrap()
            .clone()
    }
}

struct Options {
    order: Order,
    cancel: CancellationToken,
    transcript: Transcript,
    context_tokens: u32,
    write_nudge_after: Option<u32>,
    turn_nudge_after: Option<u32>,
    finish_only_after: Option<u32>,
    max_tokens: u32,
    first_max_tokens: Option<u32>,
    price: Option<TokenPrice>,
    max_time: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            order: order(),
            cancel: CancellationToken::new(),
            transcript: Transcript::discard(),
            context_tokens: 32_768,
            write_nudge_after: None,
            turn_nudge_after: None,
            finish_only_after: None,
            max_tokens: 512,
            first_max_tokens: None,
            price: None,
            max_time: Duration::from_secs(300),
        }
    }
}

async fn run_loop(script: Script, handler: &mut impl FinishHandler, options: Options) -> LoopRun {
    let server = FakeModelServer::start(script).await;
    let repo = TempRepo::with_files(&[("src/calc.rs", CALC), ("README.md", "# calc\n")]);
    let config = OrkConfig {
        allow_commands: vec!["git status".into()],
        ..Default::default()
    };
    let ctx = ToolContext::new(
        &repo.path,
        &options.order,
        &config,
        &Env::from_process(),
        options.cancel,
    )
    .unwrap();
    let client = server.client();
    let sink = CollectSink::default();
    let settings = LoopSettings {
        max_turns: options.order.max_turns.unwrap_or(10),
        max_time: options.max_time,
        temperature: 0.2,
        max_tokens: options.max_tokens,
        first_max_tokens: options.first_max_tokens.unwrap_or(options.max_tokens),
        context_tokens: options.context_tokens,
        token_budget: options.order.max_total_tokens,
        cost_budget: options.order.max_cost,
        price: options.price,
        write_nudge_after: options.write_nudge_after,
        turn_nudge_after: options.turn_nudge_after,
        finish_only_after: options.finish_only_after,
        extra_turns: 0,
        answer_time: options.max_time * 3 / 10,
        think_less: false,
        finish_when_full: options.order.only_reads_code(),
    };
    let mut tools = ToolRegistry::for_mode(options.order.mode);
    if let Some(form) = options.order.answer {
        tools = tools.with_answer(form);
    }
    let mut grunt = GruntLoop::new(&client, tools, &sink, options.transcript, settings);
    let outcome = grunt.run(&options.order, &ctx, handler).await;
    LoopRun {
        outcome,
        server,
        repo,
        events: sink.events(),
    }
}

fn finish(summary: &str) -> Value {
    json!({ "summary": summary })
}

#[tokio::test]
async fn read_then_write_then_finish() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("write_file", json!({ "path": "src/sum.rs", "content": "pub fn sum(a: i32, b: i32) -> i32 { a + b }\n" }))
        .tool_call("finish", finish("Added sum in src/sum.rs"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    assert_eq!(
        run.outcome.summary.as_deref(),
        Some("Added sum in src/sum.rs")
    );
    assert_eq!(run.outcome.turns, 3);
    assert_eq!((run.outcome.tokens_in, run.outcome.tokens_out), (300, 60));
    assert_eq!(
        run.repo.read("src/sum.rs"),
        "pub fn sum(a: i32, b: i32) -> i32 { a + b }\n"
    );

    // request 1: the system prompt, then the first message
    let first = run.messages(0);
    assert_eq!(
        first[0],
        json!({ "role": "system", "content": prompts::GRUNT_SYSTEM })
    );
    assert!(
        first[1]["content"]
            .as_str()
            .unwrap()
            .starts_with("## Goal\nAdd sum(a, b) to src/calc.rs\n")
    );
    // request 2: the assistant's call, then its result, tied by id
    let second = run.messages(1);
    assert_eq!(second.len(), 4);
    assert_eq!(second[2]["role"], "assistant");
    assert_eq!(second[2]["tool_calls"][0]["id"], "call_1");
    assert_eq!(second[3]["role"], "tool");
    assert_eq!(second[3]["tool_call_id"], "call_1");
    assert_eq!(
        second[3]["content"],
        "src/calc.rs (lines 1-3 of 3)\n    1 │ pub fn one() -> i32 {\n    2 │     1\n    3 │ }\n"
    );
    // and the tools were offered every time
    assert_eq!(
        run.server.requests()[2]["tools"].as_array().unwrap().len(),
        8
    );
}

#[tokio::test]
async fn the_events_tell_the_story() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    let kinds: Vec<&str> = run
        .events
        .iter()
        .map(|e| match e {
            OrkEvent::Call { .. } => "call",
            OrkEvent::Tool { .. } => "tool",
            OrkEvent::Finish { .. } => "finish",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["call", "tool", "call", "finish"]);
    let OrkEvent::Tool {
        turn,
        name,
        args,
        ok,
        ..
    } = &run.events[1]
    else {
        panic!()
    };
    assert_eq!((*turn, name.as_str(), *ok), (1, "read_file", true));
    assert_eq!(args, &Some(json!({ "path": "src/calc.rs" })));
}

#[tokio::test]
async fn a_tool_error_goes_back_as_text() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "nope.rs" }))
        .tool_call("finish", finish("gave it a go"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    let result = &run.messages(1)[3];
    assert_eq!(result["tool_call_id"], "call_1");
    assert!(
        result["content"]
            .as_str()
            .unwrap()
            .starts_with("not found: nope.rs"),
        "{result}"
    );
    let OrkEvent::Tool { ok, error, .. } = &run.events[1] else {
        panic!("{:?}", run.events[1])
    };
    assert!(!ok);
    assert!(error.as_deref().unwrap().starts_with("not found: nope.rs"));
}

#[tokio::test]
async fn two_calls_in_one_reply_each_get_a_tool_message() {
    let script = Script::new()
        .tool_calls(vec![
            ("read_file", json!({ "path": "src/calc.rs" })),
            ("read_file", json!({ "path": "README.md" })),
        ])
        .tool_call("finish", finish("read both"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    let second = run.messages(1);
    let roles: Vec<&str> = second.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "tool"]);
    assert_eq!(second[3]["tool_call_id"], "call_1");
    assert_eq!(second[4]["tool_call_id"], "call_2");
    assert!(
        second[4]["content"]
            .as_str()
            .unwrap()
            .starts_with("README.md (lines 1-1 of 1)")
    );
}

#[tokio::test]
async fn max_turns_gives_up() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("finish", finish("never reached"));
    let options = Options {
        order: Order {
            max_turns: Some(2),
            ..order()
        },
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("max_turns"));
    assert_eq!(run.outcome.turns, 2);
    assert_eq!(run.server.requests().len(), 2);
}

/// Accepts every finish, keeping the calls it judged.
#[derive(Default)]
struct Recording {
    calls: Vec<FinishCall>,
}

impl FinishHandler for Recording {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        self.calls.push(call);
        FinishVerdict::Accept
    }
}

/// Rejects the first finish (as failing checks would), accepts the next.
#[derive(Default)]
struct RejectOnce {
    calls: Vec<FinishCall>,
}

impl FinishHandler for RejectOnce {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        self.calls.push(call);
        if self.calls.len() == 1 {
            FinishVerdict::Reject("Checks failed. git grep -q sum exited 1:\n\nFix the problem, then call finish again.".into())
        } else {
            FinishVerdict::Accept
        }
    }
}

#[tokio::test]
async fn a_rejected_finish_reaches_the_model_which_can_finish_again() {
    let script = Script::new()
        .tool_call("finish", json!({ "summary": "done, I think", "open_questions": [] }))
        .tool_call("edit_file", json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn sum() {}" }))
        .tool_call("finish", json!({ "summary": "Added sum", "open_questions": ["Should sum be generic?"] }));
    let mut handler = RejectOnce::default();

    let run = run_loop(script, &mut handler, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    assert_eq!(run.outcome.summary.as_deref(), Some("Added sum"));
    assert_eq!(run.outcome.open_questions, ["Should sum be generic?"]);
    assert_eq!(run.outcome.turns, 3);
    assert_eq!(handler.calls.len(), 2);
    assert_eq!(
        (handler.calls[0].turn, handler.calls[0].summary.as_str()),
        (1, "done, I think")
    );
    // the rejection is the first finish's result
    let second = run.messages(1);
    assert_eq!(second[3]["tool_call_id"], "call_1");
    assert!(
        second[3]["content"]
            .as_str()
            .unwrap()
            .starts_with("Checks failed.")
    );
}

#[tokio::test]
async fn a_text_reply_is_nudged_to_use_a_tool() {
    let script = Script::new()
        .text("I will now read the file.")
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    let second = run.messages(1);
    assert_eq!(
        second[2],
        json!({ "role": "assistant", "content": "I will now read the file." })
    );
    assert_eq!(
        second[3],
        json!({ "role": "user", "content": "Use a tool to make progress, or call finish." })
    );
}

/// A readonly order whose answer is in `form`, with the given turn limit.
fn answer_order(form: Form, max_turns: u32) -> Order {
    Order {
        goal: "Hand in the answer".into(),
        mode: OrderMode::Readonly,
        answer: Some(form),
        max_turns: Some(max_turns),
        ..Default::default()
    }
}

/// The `finish` tool of a recorded request, as the model saw it.
fn offered_finish(request: &Value) -> Value {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["function"]["name"] == "finish")
        .unwrap()
        .clone()
}

#[tokio::test]
async fn a_finish_with_an_answer_field_becomes_a_json_block() {
    let answer = json!({ "findings": [], "checked": "Read it." });
    let script = Script::new().tool_call(
        "finish",
        json!({ "summary": "No defects.", "answer": answer }),
    );
    let options = Options {
        order: answer_order(Form::Findings, 10),
        ..Default::default()
    };
    let mut handler = Recording::default();

    let run = run_loop(script, &mut handler, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    // The judge reads the summary's words, an empty line, and one ```json block.
    assert_eq!(
        handler.calls[0].summary,
        "No defects.\n\n```json\n{\"findings\":[],\"checked\":\"Read it.\"}\n```"
    );
    // And the first request offered `answer` as required.
    let finish = offered_finish(&run.server.requests()[0]);
    assert_eq!(
        finish["function"]["parameters"]["required"],
        json!(["summary", "answer"])
    );
    assert_eq!(
        finish["function"]["parameters"]["properties"]["answer"]["required"],
        json!(["findings", "checked"])
    );
}

#[tokio::test]
async fn a_finish_with_an_answer_as_text_becomes_a_json_block() {
    let script = Script::new().tool_call(
        "finish",
        json!({ "summary": "No defects.", "answer": "{\"findings\": [], \"checked\": \"Read it.\"}" }),
    );
    let options = Options {
        order: answer_order(Form::Findings, 10),
        ..Default::default()
    };
    let mut handler = Recording::default();

    let run = run_loop(script, &mut handler, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    assert_eq!(
        handler.calls[0].summary,
        "No defects.\n\n```json\n{\"findings\": [], \"checked\": \"Read it.\"}\n```"
    );
}

#[tokio::test]
async fn the_last_turns_offer_the_finish_with_answer() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call(
            "finish",
            json!({ "summary": "No defects.", "answer": { "findings": [], "checked": "Read it." } }),
        );
    let options = Options {
        order: answer_order(Form::Findings, 10),
        finish_only_after: Some(2),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let requests = run.server.requests();
    assert_eq!(requests.len(), 4);
    // Only finish is offered from turn 3 on, and it's the one with `answer`.
    for request in &requests[2..] {
        assert_eq!(request["tools"].as_array().unwrap().len(), 1);
        let finish = offered_finish(request);
        assert_eq!(
            finish["function"]["parameters"]["required"],
            json!(["summary", "answer"])
        );
        assert!(
            finish["function"]["description"]
                .as_str()
                .unwrap()
                .contains("all of it in `answer`")
        );
    }
}

#[tokio::test]
async fn a_bad_finish_call_comes_back_with_the_schema() {
    let script = Script::new()
        .tool_call("finish", json!({ "note": "done" }))
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    assert_eq!(run.outcome.turns, 2);
    let result = run.messages(1)[3]["content"].as_str().unwrap().to_string();
    assert!(result.contains("`summary` is required"), "{result}");
}

#[tokio::test]
async fn ctrl_c_ends_the_loop_as_an_error() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let options = Options {
        cancel,
        ..Default::default()
    };

    let run = run_loop(Script::new().text("never asked"), &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Error);
    assert_eq!(run.outcome.reason.as_deref(), Some("cancelled"));
    assert!(run.server.requests().is_empty());
}

#[tokio::test]
async fn a_model_error_ends_the_loop_as_an_error() {
    let run = run_loop(
        Script::new().status(400),
        &mut AcceptAll,
        Options::default(),
    )
    .await;

    assert_eq!(run.outcome.end, LoopEnd::Error);
    assert!(run.outcome.reason.as_deref().unwrap().contains("400"));
}

#[tokio::test]
async fn the_transcript_keeps_every_message_and_a_meta_line_per_reply() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let script = Script::new()
        .text("<think>hmm</think>Reading.")
        .tool_call("finish", finish("done"));
    let options = Options {
        transcript: Transcript::new(&path),
        ..Default::default()
    };

    run_loop(script, &mut AcceptAll, options).await;

    let lines: Vec<Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let roles: Vec<&str> = lines.iter().map(|l| l["role"].as_str().unwrap()).collect();
    assert_eq!(
        roles,
        [
            "system",
            "user",
            "meta",
            "assistant",
            "user",
            "meta",
            "assistant",
            "tool"
        ]
    );
    assert_eq!(lines[2]["warnings"], json!(["think_stripped"]));
    assert!(
        lines[2]["raw"]["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .contains("<think>")
    );
    assert_eq!(lines[3]["content"], "Reading.");
    assert_eq!(lines[7]["tool_call_id"], "call_1");
}

#[test]
fn the_first_message_has_every_section() {
    let order = Order {
        goal: "Add sum".into(),
        context: Some("Keep it simple.".into()),
        paths: vec!["src/calc.rs".into(), "src/gone.rs".into()],
        write_scope: vec!["src/**".into(), "tests/**".into()],
        checks: vec!["cargo test".into()],
        ..Default::default()
    };
    let seed = Seed {
        files: vec![
            "src/calc.rs".into(),
            "src/lib.rs".into(),
            "Cargo.toml".into(),
        ],
        contents: vec![
            ("src/calc.rs".into(), Some("fn one() {}\n".into())),
            ("src/gone.rs".into(), None),
        ],
        sandbox: None,
        brief: None,
    };

    let message = first_message::render(&order, &seed, 32_768);

    assert_eq!(
        message,
        "## Goal\nAdd sum\n\n## Context\nKeep it simple.\n\n## Files you may change\n- src/**\n- tests/**\n\n\
         ## Checks\norkestr8R runs these when you call finish:\n- `cargo test`\n\n\
         ## Repository\n```\nCargo.toml\nsrc/\n  calc.rs\n  lib.rs\n```\n\n\
         ## Files\n\n### src/calc.rs\n```\n    1 │ fn one() {}\n```\n\n### src/gone.rs\n(not found)\n"
    );
}

#[test]
fn a_readonly_first_message_says_so() {
    let order = Order {
        goal: "Where is sum used?".into(),
        mode: OrderMode::Readonly,
        ..Default::default()
    };

    let message = first_message::render(&order, &Seed::default(), 32_768);

    assert!(
        message.contains("## Files you may change\nNone: this is a read-only order."),
        "{message}"
    );
    assert!(message.contains("## Checks\nNone.\n"));
}

/// A bigger window shows more: at 65,536 the caps double, so a 900-line file reaches line 800.
#[test]
fn a_bigger_window_shows_more_of_each_file() {
    let order = Order {
        paths: vec!["src/calc.rs".into()],
        ..order()
    };
    let seed = Seed {
        contents: vec![(
            "src/calc.rs".into(),
            Some((1..=900).map(|i| format!("line {i}\n")).collect::<String>()),
        )],
        ..Default::default()
    };

    let message = first_message::render(&order, &seed, 65_536);

    assert!(message.contains("  800 │ line 800\n"), "{message}");
    assert!(!message.contains("line 801"), "{message}");
    assert!(message.contains("(truncated; use read_file)"), "{message}");
    // The whole message stays inside the section's 80,000 chars (40,000 doubled).
    assert!(
        message.chars().count() < 80_000,
        "{} chars",
        message.chars().count()
    );
}

/// Each fake reply reports 100 tokens in and 20 out: 120 a turn.
#[tokio::test]
async fn the_token_budget_nudges_at_80_percent_then_stops() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("never reached"));
    let options = Options {
        order: Order {
            max_total_tokens: Some(300),
            ..order()
        },
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    // 120, 240 (80%: the nudge), 360 (over: stop before the third call runs)
    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("max_total_tokens"));
    assert_eq!(run.server.requests().len(), 3);
    let nudges = |request: usize| {
        run.messages(request)
            .iter()
            .filter(|m| m["role"] == "user" && m["content"] == grunt::NUDGE_BUDGET)
            .count()
    };
    assert_eq!(
        (nudges(1), nudges(2)),
        (0, 1),
        "once, after the turn that crossed 80%"
    );
    let warnings = run
        .events
        .iter()
        .filter(|e| matches!(e, OrkEvent::Warning { code, .. } if code == "token_budget"))
        .count();
    assert_eq!(warnings, 1);
    let tools_run = run
        .events
        .iter()
        .filter(|e| matches!(e, OrkEvent::Tool { .. }))
        .count();
    assert_eq!(tools_run, 2, "the third reply's call didn't run");
}

#[test]
fn the_orders_budget_wins_over_the_configs() {
    let mut config = OrkConfig::default();
    config.defaults.max_total_tokens = Some(1000);
    let role = orkestr8r::config::RoleConfig::default();
    let budget =
        |order: &Order, config: &OrkConfig| LoopSettings::new(order, config, &role).token_budget;

    assert_eq!(
        budget(
            &Order {
                max_total_tokens: Some(300),
                ..order()
            },
            &config
        ),
        Some(300)
    );
    assert_eq!(budget(&order(), &config), Some(1000));
    assert_eq!(
        budget(&order(), &OrkConfig::default()),
        None,
        "no budget, no limit"
    );
}

/// Each fake reply reports a cost of $0.01: 0.01, 0.02 (80% of 0.025), 0.03 (over).
#[tokio::test]
async fn the_cost_budget_nudges_at_80_percent_then_stops() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("never reached"))
        .cost(0.01);
    let options = Options {
        order: Order {
            max_cost: Some(0.025),
            ..order()
        },
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("max_cost"));
    assert_eq!(run.server.requests().len(), 3);
    let nudges = |request: usize| {
        run.messages(request)
            .iter()
            .filter(|m| m["role"] == "user" && m["content"] == grunt::NUDGE_BUDGET)
            .count()
    };
    assert_eq!(
        (nudges(1), nudges(2)),
        (0, 1),
        "once, after the turn that crossed 80%"
    );
    let warnings = run
        .events
        .iter()
        .filter(|e| matches!(e, OrkEvent::Warning { code, .. } if code == "cost_budget"))
        .count();
    assert_eq!(warnings, 1);
    let tools_run = run
        .events
        .iter()
        .filter(|e| matches!(e, OrkEvent::Tool { .. }))
        .count();
    assert_eq!(tools_run, 2, "the third reply's call didn't run");
}

fn price(read: f64, written: f64) -> Option<TokenPrice> {
    Some(TokenPrice { read, written })
}

/// #256: at $0.58 of $0.60 a review was told to finish, and that request cost $0.25. With the price known, a
/// request that could go over isn't sent, and a reply can't be longer than what's left pays for.
#[tokio::test]
async fn no_request_is_sent_that_could_go_over_the_budget() {
    // 100,000 tokens to read are $0.10; each reply says it cost that.
    let script = |last: Script| {
        Script::new()
            .tool_call("read_file", json!({ "path": "src/calc.rs" }))
            .tool_call("read_file", json!({ "path": "README.md" }))
            .then(last)
            .cost(0.10)
            .prompt_tokens(100_000)
    };
    let options = |budget: f64| Options {
        order: Order {
            max_cost: Some(budget),
            ..order()
        },
        price: price(0.000_001, 0.000_1),
        context_tokens: 1_000_000,
        max_tokens: 10_000,
        ..Default::default()
    };
    let done = || Script::new().tool_call("finish", finish("done"));

    let run = run_loop(script(done()), &mut AcceptAll, options(0.29)).await;

    assert_eq!(run.outcome.reason.as_deref(), Some("max_cost"));
    assert_eq!(
        run.server.requests().len(),
        2,
        "the third could cost $0.30 in all"
    );
    let said = run.events.iter().any(|e| {
        matches!(e, OrkEvent::Warning { code, message }
            if code == "cost_budget" && message.contains("not sent"))
    });
    assert!(said);

    // With more, it's sent, and each reply may only be as long as what's left pays for.
    let run = run_loop(script(done()), &mut AcceptAll, options(0.40)).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    let caps: Vec<u64> = run
        .server
        .requests()
        .iter()
        .map(|r| r["max_tokens"].as_u64().unwrap())
        .collect();
    assert!((3_900..4_000).contains(&caps[0]), "{caps:?}");
    assert!((500..=1_000).contains(&caps[2]), "{caps:?}");
}

/// What a review found out isn't lost with its budget: the last request it can pay for is for the answer.
#[tokio::test]
async fn the_last_request_that_fits_is_for_the_answer() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("finish", finish("what I know"))
        .cost(0.10)
        .prompt_tokens(100_000);
    let options = Options {
        order: Order {
            max_cost: Some(0.38),
            ..order()
        },
        price: price(0.000_001, 0.000_001),
        context_tokens: 1_000_000,
        finish_only_after: Some(9),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    let tools = |request: usize| {
        run.server.requests()[request]["tools"]
            .as_array()
            .unwrap()
            .len()
    };
    assert!(tools(1) > 1);
    assert_eq!(tools(2), 1, "only finish is left");
}

/// #267: a draft's checker thought for its whole ten minutes and handed in nothing. In the last third of its
/// time a read-only job has only `finish`, as in its last turns.
#[tokio::test]
async fn a_readonly_jobs_last_minutes_are_for_the_answer() {
    let script = Script::new()
        .delay(7_500)
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("what I know"));
    let options = Options {
        max_time: Duration::from_secs(10),
        finish_only_after: Some(9),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let requests = run.server.requests();
    let tools = |request: usize| requests[request]["tools"].as_array().unwrap().len();
    assert!(tools(0) > 1);
    assert_eq!(tools(1), 1, "only finish is left");
    let last = run.messages(1).last().unwrap().clone();
    assert_eq!(last["content"], grunt::FINISH_ONLY);
}

/// A job that writes keeps its tools, and is told once.
#[tokio::test]
async fn a_job_that_writes_is_told_when_its_time_is_nearly_gone() {
    let read = |path: &str| Script::new().tool_call("read_file", json!({ "path": path }));
    let script = Script::new()
        .delay(8_200)
        .then(read("src/calc.rs"))
        .then(read("README.md"))
        .tool_call("finish", finish("done"));
    let options = Options {
        max_time: Duration::from_secs(10),
        write_nudge_after: Some(12),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let told = run.messages(2);
    let told = told
        .iter()
        .filter(|m| m["content"] == grunt::NUDGE_TIME_WRITE);
    assert_eq!(told.count(), 1);
    assert!(run.server.requests()[2]["tools"].as_array().unwrap().len() > 1);
}

#[tokio::test]
async fn a_job_whose_time_is_up_gives_up_in_the_middle_of_a_reply() {
    let script = Script::new()
        .delay(60_000)
        .tool_call("finish", finish("too late"));
    let options = Options {
        max_time: Duration::from_millis(300),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("max_minutes"));
}

#[test]
fn the_orders_cost_budget_wins_over_the_roles() {
    let role = orkestr8r::config::RoleConfig {
        max_cost: Some(1.0),
        ..Default::default()
    };
    let budget = |order: &Order| LoopSettings::new(order, &OrkConfig::default(), &role).cost_budget;

    assert_eq!(
        budget(&Order {
            max_cost: Some(0.5),
            ..order()
        }),
        Some(0.5)
    );
    assert_eq!(budget(&order()), Some(1.0));
}

/// A local server reports no cost, so the budget never stops the job.
#[tokio::test]
async fn a_server_without_costs_never_hits_the_cost_budget() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("done"));
    let options = Options {
        order: Order {
            max_cost: Some(0.001),
            ..order()
        },
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
}

/// #121: the server refused the model's tool call (cut off mid-JSON): the model is told, and the
/// run goes on, as after a malformed call.
#[tokio::test]
async fn a_tool_call_the_server_could_not_parse_is_repaired_like_a_malformed_one() {
    let script = Script::new()
        .error(500, crate::model::BROKEN_TOOL_CALL)
        .tool_call(
            "write_file",
            json!({ "path": "src/sum.rs", "content": "pub fn sum() {}\n" }),
        )
        .tool_call("finish", finish("Added sum"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    assert_eq!(
        run.server.requests().len(),
        3,
        "no retry of the refused request"
    );
    let second = run.messages(1);
    let last = second.last().unwrap();
    assert_eq!(last["role"], "user");
    assert!(
        last["content"]
            .as_str()
            .unwrap()
            .contains("cut off or wasn't valid JSON"),
        "{last}"
    );
    assert!(
        run.events
            .iter()
            .any(|e| matches!(e, OrkEvent::Warning { code, .. } if code == "bad_tool_call")),
        "{:?}",
        run.events
    );
}

/// A reply that hits its token limit inside a call: the call goes back as JSON, or a server that
/// parses the history's calls (llama-server) refuses every request after it (the v0.7 dogfood).
#[tokio::test]
async fn a_call_cut_off_mid_json_goes_back_to_the_server_as_json() {
    let cut = r#"{"path": "src/sum.rs", "content": "pub fn su"#;
    let script = Script::new()
        .raw(
            &json!({
                "choices": [{ "finish_reason": "length", "message": { "role": "assistant",
                    "tool_calls": [{ "id": "c1", "type": "function",
                        "function": { "name": "write_file", "arguments": cut } }] } }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 8192 }
            })
            .to_string(),
        )
        .tool_call("finish", finish("Added sum"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let second = run.messages(1);
    let call = second.iter().find(|m| m["role"] == "assistant").unwrap();
    let sent = call["tool_calls"][0]["function"]["arguments"]
        .as_str()
        .unwrap();
    let sent: serde_json::Value = serde_json::from_str(sent).expect("arguments that parse");
    assert_eq!(sent["cut_off"], cut);
    // And the grunt is told what happened to it.
    let last = second.last().unwrap();
    assert!(
        last["content"].as_str().unwrap().contains("cut off"),
        "{last}"
    );
}

#[tokio::test]
async fn three_refused_tool_calls_in_a_row_give_up() {
    let script = Script::new()
        .error(500, crate::model::BROKEN_TOOL_CALL)
        .error(500, crate::model::BROKEN_TOOL_CALL)
        .error(500, crate::model::BROKEN_TOOL_CALL)
        .text("never");

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp, "{:?}", run.outcome);
    assert_eq!(run.outcome.reason.as_deref(), Some("malformed_tool_calls"));
    assert_eq!(run.server.requests().len(), 3);
}

/// A write under another harness's name is a write, and what was ignored is said with the result.
#[tokio::test]
async fn another_harnesss_names_work_in_the_loop() {
    let script = Script::new()
        .tool_call("search", json!({ "query": "one", "max_results": 20 }))
        .tool_call(
            "create_file",
            json!({ "file_path": "new.txt", "text": "hello\n" }),
        )
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let found = run.messages(1).last().unwrap()["content"].to_string();
    assert!(
        found.contains("no max_results") && found.contains("calc.rs"),
        "{found}"
    );
    let wrote = run.messages(2).last().unwrap()["content"].to_string();
    assert!(
        wrote.contains("new.txt") && !wrote.contains("ignored"),
        "{wrote}"
    );
}

/// A reply that hits its limit is nearly always a thought that didn't end. The next one goes out asking for less, the
/// one after it as always: eleven such replies in nine drafts and checks had cost up to two minutes each.
#[tokio::test]
async fn after_a_reply_that_was_cut_off_the_next_one_thinks_less() {
    let cut = json!({
        "choices": [{ "finish_reason": "length", "message": { "role": "assistant", "content": "Hm, so" } }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 8192 }
    });
    let script = Script::new()
        .raw(&cut.to_string())
        .tool_call("list_dir", json!({ "path": "." }))
        .tool_call("finish", finish("Done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let less: Vec<bool> = (run.server.requests().iter())
        .map(|body| body["reasoning_effort"] == "low")
        .collect();
    assert_eq!(less, [false, true, false]);
}

/// A drafter had read its window full. The oldest of it was taken out, it read that again, and the plan came two minutes
/// later. A plan is written from what was read, so now it's written then.
#[tokio::test]
async fn with_its_window_full_a_draft_is_written_instead_of_reading_on() {
    let look = || Script::new().tool_call("read_file", json!({ "path": "src/calc.rs" }));
    let script = || {
        look()
            .then(look())
            .then(look())
            .then(Script::new().tool_call("finish", finish("the plan")))
            .prompt_tokens(8_000) // of 10,000
    };
    let drafts = Order {
        answer: Some(orkestr8r::orders::Form::Plan),
        mode: OrderMode::Readonly,
        ..order()
    };
    let options = |order: Order| Options {
        order,
        context_tokens: 10_000,
        finish_only_after: Some(9),
        ..Default::default()
    };
    let offered = |run: &LoopRun| -> Vec<usize> {
        let requests = run.server.requests();
        requests
            .iter()
            .map(|r| r["tools"].as_array().unwrap().len())
            .collect()
    };

    let run = run_loop(script(), &mut AcceptAll, options(drafts)).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    // Three looks at least, however full it is. Then only `finish`.
    let tools = offered(&run);
    assert!(tools[2] > 1 && tools[3] == 1, "{tools:?}");

    // Any other job goes on, as ever.
    let run = run_loop(script(), &mut AcceptAll, options(order())).await;
    assert!(offered(&run)[3] > 1);
}

/// One reader of eight thought until its reply was cut off at 16,384 tokens, and the others waited two minutes for it.
#[test]
fn a_draft_and_its_readers_have_shorter_replies_than_their_role() {
    use orkestr8r::orders::Form;
    let role = orkestr8r::config::RoleConfig {
        context_tokens: 131_072,
        ..Default::default()
    };
    let longest = |answer| {
        let order = Order {
            answer,
            mode: OrderMode::Readonly,
            ..order()
        };
        let settings = LoopSettings::new(&order, &OrkConfig::default(), &role);
        (settings.first_max_tokens, settings.max_tokens)
    };
    assert_eq!(longest(Some(Form::Criticism)), (6_144, 16_384));
    assert_eq!(longest(Some(Form::Plan)), (10_240, 16_384));
    assert_eq!(longest(None), (16_384, 16_384));
}

/// A plan of many orders may need more than the first length: once cut off, it gets the role's.
#[tokio::test]
async fn after_a_reply_was_cut_off_the_next_may_be_longer() {
    let script = Script::new()
        .raw(
            &json!({ "choices": [{ "index": 0, "finish_reason": "length",
                "message": { "role": "assistant", "content": "a long thought" } }] })
            .to_string(),
        )
        .tool_call("finish", finish("the plan"));
    let options = Options {
        first_max_tokens: Some(100),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    let requests = run.server.requests();
    let caps: Vec<_> = requests.iter().map(|r| r["max_tokens"].clone()).collect();
    assert_eq!(caps, [100, 512]);
}
