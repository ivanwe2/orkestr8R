//! T11: the loop's guards and the context keeper.

use orkestr8r::config::{OrkConfig, RoleConfig};
use orkestr8r::events::OrkEvent;
use orkestr8r::grunt::guards::{CIRCLE_NUDGE, circle_ident};
use orkestr8r::grunt::{
    AcceptAll, Circle, FINISH_ONLY, FinishCall, FinishHandler, FinishVerdict, LoopEnd, LoopGuards,
    LoopSettings, NUDGE_CIRCLING, NUDGE_REREAD, NUDGE_TURNS, NUDGE_TURNS_WRITE, NUDGE_WRITE,
    REPEAT_NOTE, Repeat,
};
use orkestr8r::orders::{Order, OrderMode};
use serde_json::{Value, json};

use super::{Options, finish, order, run_loop};
use crate::support::fake_server::Script;

fn warning_codes(events: &[OrkEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            OrkEvent::Warning { code, .. } => Some(code.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn three_text_replies_in_a_row_give_up() {
    let script = Script::new()
        .text("Let me think.")
        .text("Still thinking.")
        .text("Almost there.")
        .text("never");

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("no_tool_calls"));
    assert_eq!(run.outcome.turns, 3);
    // the first two got a nudge
    let third = run.messages(2);
    let nudges = third
        .iter()
        .filter(|m| m["content"] == "Use a tool to make progress, or call finish.")
        .count();
    assert_eq!(nudges, 2);
}

#[tokio::test]
async fn a_tool_call_resets_the_text_counter() {
    let script = Script::new()
        .text("a")
        .text("b")
        .tool_call("read_file", json!({ "path": "README.md" }))
        .text("c")
        .text("d")
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    assert_eq!(run.outcome.turns, 6);
}

#[tokio::test]
async fn three_malformed_calls_in_a_row_give_up() {
    let script = Script::new()
        .malformed_args("read_file", r#"{"path": "src/calc.rs""#)
        .tool_call("read_file", json!({ "where": "src/calc.rs" }))
        .tool_call("delete_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("never"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("malformed_tool_calls"));
    assert_eq!(run.outcome.turns, 3);
    let third = run.messages(2);
    assert!(
        third[3]["content"]
            .as_str()
            .unwrap()
            .contains("not valid JSON")
    );
    assert!(
        third[5]["content"]
            .as_str()
            .unwrap()
            .contains("`path` is required")
    );
}

#[tokio::test]
async fn a_good_call_resets_the_malformed_counter() {
    let script = Script::new()
        .malformed_args("read_file", "{")
        .tool_call("nope", json!({}))
        .tool_call("read_file", json!({ "path": "missing.rs" }))
        .malformed_args("read_file", "{")
        .tool_call("nope", json!({}))
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(
        run.outcome.end,
        LoopEnd::Finished,
        "a failed tool isn't a malformed call"
    );
}

#[tokio::test]
async fn the_same_call_again_is_nudged_then_stopped() {
    // the same arguments, written differently: key order and spacing don't matter
    let mut script =
        Script::new().tool_call("read_file", json!({ "path": "src/calc.rs", "start": 1 }));
    for _ in 0..5 {
        script = script.malformed_args("read_file", r#"{ "start": 1,  "path": "src/calc.rs" }"#);
    }
    let script = script.tool_call("finish", finish("never"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("repeating"));
    assert_eq!(run.outcome.turns, 6);
    let third = run.messages(2);
    let first_result = third[3]["content"].as_str().unwrap();
    let second_result = third[5]["content"].as_str().unwrap();
    assert!(
        first_result.starts_with("src/calc.rs (lines"),
        "{first_result}"
    );
    assert!(second_result.starts_with(REPEAT_NOTE), "{second_result}");
}

/// `n` reads that go from one file to the other and back: all but the first two are repeats.
fn round_and_round(mut script: Script, n: usize) -> Script {
    for i in 0..n {
        let path = ["src/calc.rs", "README.md"][i % 2];
        script = script.tool_call("read_file", json!({ "path": path }));
    }
    script
}

fn up_to_20_turns() -> Options {
    Options {
        order: Order {
            max_turns: Some(20),
            ..order()
        },
        ..Default::default()
    }
}

/// No call comes twice in a row and none comes often, and still it goes nowhere.
#[tokio::test]
async fn a_job_that_goes_round_in_circles_is_told_then_stopped() {
    let script = round_and_round(Script::new(), 20);

    let run = run_loop(script, &mut AcceptAll, up_to_20_turns()).await;

    assert_eq!(run.outcome.end, LoopEnd::GaveUp);
    assert_eq!(run.outcome.reason.as_deref(), Some("circling: README.md"));
    assert_eq!(run.outcome.turns, 10, "2 reads, then 8 repeats");
    let codes = warning_codes(&run.events);
    assert_eq!(codes.iter().filter(|c| *c == "circling").count(), 1);
    // Told after the 4th repeat, on turn 6: in the next request, and once.
    let told = |request: usize| {
        let messages = run.messages(request);
        messages
            .iter()
            .filter(|m| m["content"] == NUDGE_CIRCLING)
            .count()
    };
    assert_eq!((told(5), told(6), told(9)), (0, 1, 1));
}

/// A change starts the count again; a write that was refused doesn't.
#[tokio::test]
async fn only_a_change_to_a_file_starts_the_circling_count_again() {
    let write = |path: &str| json!({ "path": path, "content": "// new\n" });
    let circles = |path: &'static str| async move {
        let script = round_and_round(Script::new(), 5).tool_call("write_file", write(path));
        let script = round_and_round(script, 5).tool_call("finish", finish("done"));
        let run = run_loop(script, &mut AcceptAll, up_to_20_turns()).await;
        (run.outcome, warning_codes(&run.events))
    };

    let (outcome, codes) = circles("src/new.rs").await;
    assert_eq!(outcome.end, LoopEnd::Finished, "{outcome:?}");
    assert!(
        !codes.contains(&"circling".to_string()),
        "3 and 3: {codes:?}"
    );

    let (outcome, _) = circles("outside.rs").await;
    assert_eq!(outcome.end, LoopEnd::GaveUp, "3 and 5: {outcome:?}");
}

#[test]
fn a_circling_reason_names_the_file_the_pattern_or_the_tool() {
    let named = |args: Value| circle_ident("grep", &args);
    assert_eq!(named(json!({ "path": "src", "pattern": "x" })), "src");
    assert_eq!(named(json!({ "pattern": "sum" })), "sum");
    assert_eq!(named(json!({})), "grep");
}

#[tokio::test]
async fn a_cut_off_reply_is_explained_and_the_loop_goes_on() {
    let cut = json!({
        "choices": [{
            "message": { "role": "assistant", "content": "I will start by writing a long plan" },
            "finish_reason": "length"
        }],
        "usage": { "prompt_tokens": 100, "completion_tokens": 512 }
    })
    .to_string();
    let script = Script::new()
        .raw(&cut)
        .raw(&cut)
        .raw(&cut)
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(
        run.outcome.end,
        LoopEnd::Finished,
        "cut-off replies don't count as text replies"
    );
    assert_eq!(
        warning_codes(&run.events),
        ["reply_cut", "reply_cut", "reply_cut"]
    );
    let second = run.messages(1);
    assert_eq!(
        second[3]["content"],
        "Your reply was cut off. Keep messages short; one tool call at a time."
    );
}

#[tokio::test]
async fn a_call_cut_off_by_the_limit_is_explained_even_when_the_server_doesnt_say_so() {
    // What OpenRouter sent for a model whose plan didn't fit: `tool_calls`, and no arguments.
    let limit = 512; // run_loop's
    let cut = json!({
        "choices": [{
            "message": { "role": "assistant", "content": null, "tool_calls": [{
                "id": "call_1", "type": "function",
                "function": { "name": "finish", "arguments": "{}" }
            }] },
            "finish_reason": "tool_calls"
        }],
        "usage": { "prompt_tokens": 100, "completion_tokens": limit }
    })
    .to_string();
    let script = Script::new().raw(&cut).tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    assert_eq!(warning_codes(&run.events), ["reply_cut"]);
    let second = run.messages(1);
    let answer = second[3]["content"].as_str().unwrap();
    assert!(
        answer.starts_with(&format!("Your reply hit its limit of {limit} tokens")),
        "{answer}"
    );
    assert!(answer.contains("`summary` is required"), "{answer}");
}

#[tokio::test]
async fn old_tool_outputs_are_stubbed_when_the_context_fills() {
    let reads = [
        json!({ "path": "src/calc.rs" }),
        json!({ "path": "README.md" }),
        json!({ "path": "src/calc.rs", "start": 2 }),
        json!({ "path": "README.md", "end": 1 }),
        json!({ "path": "src/calc.rs", "end": 2 }),
    ];
    let mut script = Script::new();
    for args in reads {
        script = script.tool_call("read_file", args);
    }
    let script = script.tool_call("finish", finish("done"));
    // every fake reply says the prompt was 100 tokens: past 90% of 105, where every bit counts
    let options = Options {
        context_tokens: 105,
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished);
    assert_eq!(warning_codes(&run.events), ["context_stubbed"]);
    let last = run.messages(5);
    assert_eq!(last[1]["role"], "user", "the order is never stubbed");
    assert!(last[1]["content"].as_str().unwrap().starts_with("## Goal"));
    assert_eq!(
        last[3]["content"],
        "[read_file output removed to save context; call it again if you need it]"
    );
    // the newest four outputs are kept
    let tool_messages: Vec<&Value> = last.iter().filter(|m| m["role"] == "tool").collect();
    assert_eq!(tool_messages.len(), 5);
    assert!(
        tool_messages[1..]
            .iter()
            .all(|m| m["content"].as_str().unwrap().contains(" │ "))
    );
}

#[tokio::test]
async fn rereading_stubbed_files_gets_one_nudge() {
    let reads = [
        json!({ "path": "src/calc.rs" }),
        json!({ "path": "README.md" }),
        json!({ "path": "README.md", "start": 1 }),
        json!({ "path": "README.md", "end": 1 }),
        json!({ "path": "README.md", "start": 1, "end": 1 }),
        json!({ "path": "src/calc.rs" }),
        json!({ "path": "src/calc.rs" }),
    ];
    let mut script = Script::new();
    for args in reads {
        script = script.tool_call("read_file", args);
    }
    let script = script.tool_call("finish", finish("done"));
    let options = Options {
        context_tokens: 105,
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let nudges = warning_codes(&run.events)
        .iter()
        .filter(|code| *code == "reread_nudge")
        .count();
    assert_eq!(nudges, 1, "one nudge per job");
    let requests = run.server.requests();
    let sent: usize = requests
        .iter()
        .map(|request| {
            request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "user" && m["content"] == NUDGE_REREAD)
                .count()
        })
        .sum();
    assert_eq!(sent, 1, "the nudge goes out once");
    assert!(
        run.messages(requests.len() - 1)
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == NUDGE_REREAD),
        "it went out before the finish turn"
    );
}

#[tokio::test]
async fn rereading_a_file_never_stubbed_gets_no_nudge() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("done"));

    let run = run_loop(script, &mut AcceptAll, Options::default()).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    assert!(
        !warning_codes(&run.events)
            .iter()
            .any(|code| code == "reread_nudge")
    );
    for request in run.server.requests() {
        assert!(
            !request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["content"] == NUDGE_REREAD)
        );
    }
}

#[tokio::test]
async fn reading_without_writing_gets_one_nudge() {
    // Six different reads: the same call twice would trip the repeat guard.
    let reads = [
        json!({ "path": "src/calc.rs" }),
        json!({ "path": "README.md" }),
        json!({ "path": "src/calc.rs", "start": 1 }),
        json!({ "path": "README.md", "start": 1 }),
        json!({ "path": "src/calc.rs", "end": 1 }),
        json!({ "path": "README.md", "end": 1 }),
    ];
    let mut script = Script::new();
    for args in reads {
        script = script.tool_call("read_file", args);
    }
    let script = script.tool_call("finish", finish("done"));
    let options = Options {
        write_nudge_after: Some(3),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let nudges = warning_codes(&run.events)
        .iter()
        .filter(|code| *code == "write_nudge")
        .count();
    assert_eq!(nudges, 1, "one nudge per job");
    let requests = run.server.requests();
    let last = run.messages(requests.len() - 1);
    assert_eq!(
        last.iter()
            .filter(|m| m["role"] == "user" && m["content"] == NUDGE_WRITE)
            .count(),
        1,
        "the nudge is in the history once"
    );
}

#[tokio::test]
async fn a_write_resets_the_count() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call(
            "write_file",
            json!({ "path": "src/new.rs", "content": "// new\n" }),
        )
        .tool_call("read_file", json!({ "path": "src/calc.rs", "start": 1 }))
        .tool_call("read_file", json!({ "path": "README.md", "start": 1 }))
        .tool_call("finish", finish("done"));
    let options = Options {
        write_nudge_after: Some(3),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    assert!(
        !warning_codes(&run.events)
            .iter()
            .any(|code| code == "write_nudge"),
        "the write reset the count before it reached 3"
    );
}

#[tokio::test]
async fn a_readonly_order_gets_no_write_nudge() {
    let role = RoleConfig::default();
    let readonly = Order {
        mode: OrderMode::Readonly,
        ..order()
    };
    assert_eq!(
        LoopSettings::new(&readonly, &OrkConfig::default(), &role).write_nudge_after,
        None
    );
    let write = Order {
        mode: OrderMode::Write,
        ..order()
    };
    assert_eq!(
        LoopSettings::new(&write, &OrkConfig::default(), &role).write_nudge_after,
        Some(12)
    );
}

mod context_keeper {
    use orkestr8r::grunt::{ContextKeeper, Scale};
    use orkestr8r::model::{WireFunctionCall, WireMessage, WireToolCall};

    fn conversation(outputs: &[usize]) -> Vec<WireMessage> {
        let mut messages = vec![
            WireMessage::system("system"),
            WireMessage::user("x".repeat(100)),
        ];
        for (i, len) in outputs.iter().enumerate() {
            let id = format!("call_{i}");
            messages.push(WireMessage {
                role: "assistant".into(),
                content: None,
                tool_calls: Some(vec![WireToolCall {
                    id: id.clone(),
                    kind: "function".into(),
                    function: WireFunctionCall {
                        name: "grep".into(),
                        arguments: "{}".into(),
                    },
                }]),
                tool_call_id: None,
            });
            messages.push(WireMessage::tool(id, "o".repeat(*len)));
        }
        messages
    }

    fn contents(messages: &[WireMessage]) -> Vec<String> {
        messages
            .iter()
            .filter(|m| m.role == "tool")
            .map(|m| m.content.clone().unwrap())
            .collect()
    }

    #[test]
    fn nothing_changes_below_75_percent() {
        let mut messages = conversation(&[1000; 6]);
        let before = messages.clone();

        assert!(!ContextKeeper::new(1000).shrink(&mut messages, 750).any());
        assert_eq!(messages, before);
    }

    #[test]
    fn the_oldest_go_first_and_the_newest_four_stay() {
        let mut messages = conversation(&[1000; 6]);

        let shrunk = ContextKeeper::new(1000).shrink(&mut messages, 900);

        assert_eq!(shrunk.outputs, 2, "only two are old enough");
        let tools = contents(&messages);
        assert_eq!(
            tools[0],
            "[grep output removed to save context; call it again if you need it]"
        );
        assert_eq!(tools[1], tools[0]);
        assert!(tools[2..].iter().all(|c| c.len() == 1000));
        assert_eq!(
            messages[1].content.as_deref(),
            Some("x".repeat(100).as_str())
        );
    }

    /// The server's count is what matters: here it's nearly three times our rough one (code with many short
    /// words, and the tools' schemas). Going by the rough one, a full window had looked half empty, and
    /// nothing went.
    #[test]
    fn the_servers_count_decides_not_ours() {
        let mut messages = conversation(&[1000; 12]);

        let shrunk = ContextKeeper::new(10_000).shrink(&mut messages, 9000);

        assert_eq!(shrunk.outputs, 6, "from 9,000 to under 5,000");
    }

    /// Each time the beginning changes, the whole request is paid in full: not for a little.
    #[test]
    fn a_little_isnt_worth_it_until_the_window_is_nearly_full() {
        // One small old output, and four big ones that stay.
        let mut messages = conversation(&[300, 3000, 3000, 3000, 3000]);
        let before = messages.clone();

        assert!(!ContextKeeper::new(10_000).shrink(&mut messages, 8000).any());
        assert_eq!(messages, before);

        assert_eq!(
            ContextKeeper::new(10_000)
                .shrink(&mut messages, 9100)
                .outputs,
            1
        );
    }

    /// After one trim there's room for many turns: over 40 turns of a file each, a handful of trims.
    #[test]
    fn it_trims_rarely() {
        let mut messages = conversation(&[]);
        let more = conversation(&[3500; 40]);
        let mut scale = Scale::default();
        let mut trims = 0;
        for turn in more[2..].chunks(2) {
            messages.extend_from_slice(turn);
            let size = scale.size(&messages);
            let shrunk = ContextKeeper::new(40_000).shrink(&mut messages, size);
            trims += usize::from(shrunk.any());
            let chars: usize = messages
                .iter()
                .map(|m| m.content.as_ref().map_or(0, String::len))
                .sum();
            assert!(chars < 2 * 40_000, "never over the window: {chars}");
            scale.learn(&messages, chars as u64 / 2);
        }
        assert!((2..=5).contains(&trims), "{trims}");
    }

    #[test]
    fn it_stops_once_its_under_half() {
        // one huge old output and small ones: stubbing the huge one is enough
        let mut messages = conversation(&[10_000, 100, 100, 100, 100, 100]);

        let shrunk = ContextKeeper::new(4000).shrink(&mut messages, 3500);

        assert_eq!(shrunk.outputs, 1);
        assert_eq!(contents(&messages)[1].len(), 100);
    }

    #[test]
    fn stubbed_read_outputs_report_their_paths() {
        let mut messages = conversation(&[1000; 6]);
        for message in messages.iter_mut() {
            for call in message.tool_calls.iter_mut().flatten() {
                call.function.name = "read_file".into();
                call.function.arguments = serde_json::json!({ "path": "src/a.rs" }).to_string();
            }
        }

        let shrunk = ContextKeeper::new(1000).shrink(&mut messages, 900);

        assert_eq!(shrunk.outputs, 2);
        assert_eq!(shrunk.stubbed_reads, ["src/a.rs", "src/a.rs"]);
    }

    /// `n` turns that each wrote a file of `len` characters, with a short result.
    fn writes(n: usize, len: usize) -> Vec<WireMessage> {
        let mut messages = vec![
            WireMessage::system("system"),
            WireMessage::user("x".repeat(100)),
        ];
        for i in 0..n {
            let id = format!("call_{i}");
            let arguments =
                serde_json::json!({ "path": format!("src/f{i}.rs"), "content": "c".repeat(len) });
            messages.push(WireMessage {
                role: "assistant".into(),
                content: None,
                tool_calls: Some(vec![WireToolCall {
                    id: id.clone(),
                    kind: "function".into(),
                    function: WireFunctionCall {
                        name: "write_file".into(),
                        arguments: arguments.to_string(),
                    },
                }]),
                tool_call_id: None,
            });
            messages.push(WireMessage::tool(id, "wrote 40 lines"));
        }
        messages
    }

    fn arguments(messages: &[WireMessage]) -> Vec<String> {
        messages
            .iter()
            .flat_map(|m| m.tool_calls.iter().flatten())
            .map(|c| c.function.arguments.clone())
            .collect()
    }

    #[test]
    fn old_long_arguments_are_stubbed_and_stay_valid_json() {
        let mut messages = writes(6, 3000);
        let ids_before: Vec<String> = messages
            .iter()
            .filter_map(|m| m.tool_call_id.clone())
            .collect();

        let shrunk = ContextKeeper::new(5000).shrink(&mut messages, 4500);

        assert_eq!(
            shrunk.arguments, 2,
            "only the two older than the newest four"
        );
        let args = arguments(&messages);
        for (i, arguments) in args.iter().enumerate() {
            let value: serde_json::Value =
                serde_json::from_str(arguments).unwrap_or_else(|e| panic!("call {i}: {e}"));
            assert_eq!(
                value["path"],
                format!("src/f{i}.rs"),
                "short arguments stay"
            );
        }
        let first: serde_json::Value = serde_json::from_str(&args[0]).unwrap();
        assert_eq!(
            first["content"],
            "[3000 chars removed from the history to save context]"
        );
        let newest: serde_json::Value = serde_json::from_str(&args[5]).unwrap();
        assert_eq!(newest["content"].as_str().unwrap().len(), 3000);
        // nothing removed: every result still answers its call, by the same id
        let ids_after: Vec<String> = messages
            .iter()
            .filter_map(|m| m.tool_call_id.clone())
            .collect();
        assert_eq!(ids_before, ids_after);
        for message in messages.iter().filter(|m| m.role == "tool") {
            let id = message.tool_call_id.as_ref().unwrap();
            assert!(
                messages
                    .iter()
                    .flat_map(|m| m.tool_calls.iter().flatten())
                    .any(|c| &c.id == id)
            );
        }
        assert_eq!(messages[0].content.as_deref(), Some("system"));
        assert_eq!(
            messages[1].content.as_deref(),
            Some("x".repeat(100).as_str())
        );
    }

    #[test]
    fn broken_long_arguments_become_a_small_valid_object() {
        let mut messages = writes(6, 3000);
        if let Some(calls) = messages[2].tool_calls.as_mut() {
            calls[0].function.arguments =
                format!("{{\"path\": \"x\", \"content\": \"{}", "c".repeat(500));
        }

        ContextKeeper::new(5000).shrink(&mut messages, 4500);

        let value: serde_json::Value = serde_json::from_str(&arguments(&messages)[0]).unwrap();
        assert_eq!(
            value["removed"], "526 chars",
            "26 characters of broken JSON before the 500"
        );
    }
}

#[tokio::test]
async fn in_its_last_turns_a_readonly_job_has_only_finish() {
    let read = |path: &str| Script::new().tool_call("read_file", json!({ "path": path }));
    // It reads on, whatever it's told: the call is refused, and then it hands in.
    let script = read("src/calc.rs")
        .then(read("README.md"))
        .then(read("src/calc.rs"))
        .then(Script::new().tool_call("finish", finish("what I know")));
    let options = Options {
        finish_only_after: Some(2),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let offered = |request: usize| {
        let tools = run.server.requests()[request]["tools"].clone();
        tools.as_array().unwrap().len()
    };
    assert!(offered(1) > 1);
    assert_eq!((offered(2), offered(3)), (1, 1));
    let last = run.messages(3).last().unwrap().clone();
    assert_eq!(last["role"], "tool");
    assert_eq!(last["content"], FINISH_ONLY);

    // The last three turns of an order that leaves nothing behind; a short one has none to spare.
    let after = |mode, max_turns| {
        let order = Order {
            mode,
            max_turns: Some(max_turns),
            ..order()
        };
        LoopSettings::new(&order, &OrkConfig::default(), &RoleConfig::default()).finish_only_after
    };
    assert_eq!(after(OrderMode::Readonly, 40), Some(37));
    assert_eq!(after(OrderMode::Readonly, 5), None);
    assert_eq!(after(OrderMode::Write, 40), None);
}

/// A model that reads on when only finish is left has done its work by then: a few such turns don't
/// count, and then they do.
#[tokio::test]
async fn turns_that_hand_nothing_in_at_the_end_dont_count_for_a_while() {
    let read = || Script::new().tool_call("read_file", json!({ "path": "README.md" }));
    let run = |late: usize| async move {
        let mut script = read();
        for _ in 0..late {
            script = script.then(read());
        }
        let script = script.then(Script::new().tool_call("finish", finish("what I know")));
        let options = Options {
            order: Order {
                max_turns: Some(2),
                ..order()
            },
            finish_only_after: Some(1),
            ..Default::default()
        };
        run_loop(script, &mut AcceptAll, options).await.outcome
    };
    assert_eq!(run(4).await.end, LoopEnd::Finished);
    let never = run(12).await;
    assert_eq!(never.end, LoopEnd::GaveUp);
    assert_eq!(never.turns, 6, "2, and 4 that didn't count");
}

/// A handler that sends the first finish back with more turns.
struct MoreTurns(bool);

impl FinishHandler for MoreTurns {
    async fn on_finish(&mut self, _: FinishCall) -> FinishVerdict {
        if std::mem::replace(&mut self.0, true) {
            return FinishVerdict::Accept;
        }
        FinishVerdict::RejectWithExtra("look again".into(), 3)
    }
}

/// The turns a handler adds are there: the loop goes past the limit it started with.
#[tokio::test]
async fn extra_turns_really_are_extra() {
    let script = Script::new()
        .tool_call("finish", finish("first"))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("finish", finish("second"));
    let options = Options {
        order: Order {
            max_turns: Some(1),
            ..order()
        },
        ..Default::default()
    };

    let run = run_loop(script, &mut MoreTurns(false), options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    assert_eq!(run.outcome.turns, 4);
}

#[tokio::test]
async fn near_its_last_turn_a_readonly_job_is_told_to_finish() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs", "start": 1 }))
        .tool_call("finish", finish("what I know"));
    let options = Options {
        turn_nudge_after: Some(2),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let told = |request: usize| {
        run.messages(request)
            .iter()
            .filter(|m| m["role"] == "user" && m["content"] == NUDGE_TURNS)
            .count()
    };
    // From the third request on, and only once.
    assert_eq!((told(1), told(2), told(3)), (0, 1, 1));
    assert!(warning_codes(&run.events).contains(&"turn_budget".to_string()));

    // At 80% of its turns, for a write order as well as a read-only one.
    let after = |mode| {
        let order = Order {
            mode,
            max_turns: Some(40),
            ..order()
        };
        let settings = LoopSettings::new(&order, &OrkConfig::default(), &RoleConfig::default());
        settings.turn_nudge_after
    };
    assert_eq!(after(OrderMode::Readonly), Some(32));
    assert_eq!(after(OrderMode::Write), Some(32));
}

#[tokio::test]
async fn near_its_last_turn_a_write_order_is_told_to_finish_or_fix_the_checks() {
    let script = Script::new()
        .tool_call("read_file", json!({ "path": "src/calc.rs" }))
        .tool_call("read_file", json!({ "path": "README.md" }))
        .tool_call("read_file", json!({ "path": "src/calc.rs", "start": 1 }))
        .tool_call("finish", finish("what I know"));
    let options = Options {
        order: Order {
            mode: OrderMode::Write,
            ..order()
        },
        turn_nudge_after: Some(2),
        // As LoopSettings::new sets for a write order: the write nudge marks it as one.
        write_nudge_after: Some(12),
        ..Default::default()
    };

    let run = run_loop(script, &mut AcceptAll, options).await;

    assert_eq!(run.outcome.end, LoopEnd::Finished, "{:?}", run.outcome);
    let told = |request: usize| {
        run.messages(request)
            .iter()
            .filter(|m| m["role"] == "user" && m["content"] == NUDGE_TURNS_WRITE)
            .count()
    };
    // From the third request on, and only once.
    assert_eq!((told(1), told(2), told(3)), (0, 1, 1));
    assert!(
        !run.messages(3)
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == NUDGE_TURNS),
        "a write order never gets the read-only nudge"
    );
    assert!(warning_codes(&run.events).contains(&"turn_budget".to_string()));
}

/// The keys of a parsed object keep their order, and that's no difference between two calls.
#[test]
fn a_call_with_its_fields_the_other_way_round_is_the_same_call() {
    let one: Value = serde_json::from_str(r#"{"path": "src", "pattern": "x"}"#).unwrap();
    let other: Value = serde_json::from_str(r#"{"pattern": "x", "path": "src"}"#).unwrap();
    let mut guards = LoopGuards::default();

    assert_eq!(guards.good_call("grep", &one), Repeat::New);
    assert_eq!(guards.good_call("grep", &other), Repeat::Again);
    let mut last = guards.circle("grep", &one);
    for _ in 0..CIRCLE_NUDGE {
        last = guards.circle("grep", &other);
    }
    assert_eq!(last, Circle::Nudge);
}
