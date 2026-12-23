use chrono::{DateTime, Utc};
use orkestr8r::events::EventLine;
use orkestr8r::progress::{ProgressLimits, progress};
use orkestr8r::stats::JobStats;

fn now() -> DateTime<Utc> {
    "2026-01-01T00:00:00.000Z".parse().unwrap()
}

fn lines(text: &str) -> Vec<EventLine> {
    text.lines().filter_map(EventLine::parse).collect()
}

fn limits(context_tokens: Option<u32>) -> ProgressLimits {
    ProgressLimits {
        max_turns: 60,
        max_minutes: 40,
        context_tokens,
        started_at: now(),
    }
}

const EVENTS: &str = concat!(
    r#"{"event":"call","ts":"2026-01-01T00:00:00.000Z","turn":1,"model":"m","server":"s","tokens_in":1000,"tokens_out":10,"seconds":1.0,"tokens_per_second":78.0}"#,
    "\n",
    r#"{"event":"tool","ts":"2026-01-01T00:00:00.000Z","turn":1,"name":"write_file","args":{"path":"src/a.rs"},"ok":true,"ms":5}"#,
    "\n",
    r#"{"event":"call","ts":"2026-01-01T00:00:00.000Z","turn":2,"model":"m","server":"s","tokens_in":3100,"tokens_out":10,"seconds":1.0,"tokens_per_second":78.0}"#,
    "\n",
    r#"{"event":"tool","ts":"2026-01-01T00:00:00.000Z","turn":2,"name":"edit_file","args":{"path":"src/b.rs"},"ok":false,"ms":5,"error":"no such file"}"#,
    "\n",
    r#"{"event":"check","ts":"2026-01-01T00:00:00.000Z","cmd":"cargo test","exit":0,"seconds":1.0,"tail":""}"#,
    "\n",
    r#"{"event":"repair","ts":"2026-01-01T00:00:00.000Z","attempt":1}"#,
    "\n",
);

#[test]
fn progress_from_a_jobs_events() {
    let parsed = lines(EVENTS);
    let stats = JobStats::from_log(EVENTS);
    let progress = progress(&parsed, &stats, &limits(Some(10_000)), now());

    assert_eq!(progress.turn, 2);
    assert_eq!(progress.context_pct, Some(31));
    assert_eq!(progress.files_changed, ["src/a.rs"]);
    assert_eq!(
        progress.steps,
        [
            "t1  write_file src/a.rs   ok  5ms",
            "t2  edit_file src/b.rs   error: no such file",
            "✓ cargo test  1.0s",
            "repair 1",
        ]
    );
    assert_eq!(
        progress.line(),
        "turn 2 of 60 · 0 min of 40 · context 31% · 78 t/s"
    );
}

#[test]
fn progress_line_omits_unknown_context_and_speed() {
    // No context window, and a call with no speed figure and no output tokens, so
    // neither the last call nor the total has a speed to show.
    let text = r#"{"event":"call","ts":"2026-01-01T00:00:00.000Z","turn":1,"model":"m","server":"s","tokens_in":1000,"tokens_out":0,"seconds":1.0}"#;
    let parsed = lines(text);
    let stats = JobStats::from_log(text);
    let progress = progress(&parsed, &stats, &limits(None), now());

    assert_eq!(progress.context_pct, None);
    assert_eq!(progress.tokens_per_second, None);
    assert_eq!(progress.line(), "turn 1 of 60 · 0 min of 40");
}

/// The last five steps, in order: what's before them is in the log.
#[test]
fn only_the_last_five_steps_are_kept() {
    let step = |attempt: u32| {
        format!(r#"{{"event":"repair","ts":"2026-01-01T00:00:00.000Z","attempt":{attempt}}}"#)
    };
    let text = (1..=7).map(step).collect::<Vec<_>>().join("\n");
    let progress = progress(
        &lines(&text),
        &JobStats::from_log(&text),
        &limits(None),
        now(),
    );
    assert_eq!(
        progress.steps,
        ["repair 3", "repair 4", "repair 5", "repair 6", "repair 7"]
    );
}
