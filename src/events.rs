//! Events: everything `ork` does is an event. With `--json` they go to stdout as JSON Lines (the
//! last line is always `result`); otherwise as short human lines to stderr. Jobs also keep them in
//! `events.jsonl`. Contract: docs/cli.md.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::io::SharedWriter;
use crate::orders::Report;
use crate::text;

/// One event. Internally tagged: serde writes `"event": "<variant>"` as the first key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
// `result` carries the whole report, so it's the big one. Events are made a few times a second
// at most and serialized at once: boxing it would only make every match on it noisier.
#[allow(clippy::large_enum_variant)]
pub enum OrkEvent {
    /// The command started; for `run`: job, branch, worktree, role, model, server.
    Start {
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        /// Where the job starts: `head`, `worktree` (a snapshot of your uncommitted work), or the id
        /// of the job it builds on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    /// One model request.
    Call {
        turn: u32,
        model: String,
        server: String,
        tokens_in: u64,
        tokens_out: u64,
        seconds: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens_per_second: Option<f64>,
        /// What the request cost in US dollars, when the server says (OpenRouter does).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost: Option<f64>,
    },
    /// One tool call. `args` has strings over 200 chars replaced by `"<N chars>"`.
    Tool {
        turn: u32,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args: Option<Value>,
        ok: bool,
        ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The grunt called `finish`.
    Finish {
        turn: u32,
        summary: String,
    },
    /// One check command.
    Check {
        cmd: String,
        exit: i32,
        seconds: f64,
        tail: String,
    },
    /// A repair turn starts.
    Repair {
        attempt: u32,
    },
    /// Waiting for a slot on a server that's full; again whenever the number ahead changes.
    Queued {
        server: String,
        ahead: u32,
        max: u32,
    },
    /// Got a slot, after waiting.
    Slot {
        server: String,
        waited_s: f64,
    },
    /// A failed job was started again on the next role (the escalation ladder); in both jobs'
    /// events.
    Escalated {
        from: String,
        to: String,
        role: String,
        reason: String,
    },
    /// A job's role was on a drained server, so it went on with another role; in the job's events.
    Drained {
        server: String,
        role: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// A running job was moved to another role (`ork move`, `ork drain --now`); in both jobs'
    /// events.
    Moved {
        from: String,
        to: String,
        role: String,
    },
    /// An order with no role was routed (v0.4): the role ork picked, why, and what it passed over.
    Routed {
        role: String,
        reason: String,
        #[serde(default)]
        skipped: Vec<crate::routing::Skipped>,
    },
    /// The job's commands run in a sandbox (v0.5): which, how fully this machine enforces it,
    /// what it can't, and whether the network is on.
    Sandbox {
        mode: String,
        enforced: String,
        #[serde(default)]
        missing: Vec<String>,
        network: bool,
    },
    /// A `worktree.setup` command ran in the job's worktree, before the job started.
    Setup {
        cmd: String,
        exit: i32,
        seconds: f64,
        tail: String,
    },
    /// The warm build cache a job or plan starts on (v0.7): `waiting` for another job that builds it,
    /// `building` it, `built`, or `reused`; `seconds` since it asked.
    Warm {
        key: String,
        status: String,
        seconds: f64,
    },
    /// A verifier's verdict on a job (v0.6): `held_up`, `found` (`test`: the files it wrote), or
    /// `none` (it gave up or failed).
    Verify {
        job: String,
        verifier: String,
        verdict: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test: Option<String>,
    },
    /// A reviewer's findings on a job (v0.9): `findings` is how many, `no_answer` when it gave no
    /// answer at all (which is not the same as finding nothing).
    Review {
        job: String,
        review_job: String,
        findings: usize,
        no_answer: bool,
    },
    /// A proof of one finding (v0.9 T09): `job` is the finding's order's job, `proof_job` the
    /// prover's, `proved` whether a test showed it, `test` the test's name when one did.
    Proof {
        job: String,
        proof_job: String,
        proved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        test: Option<String>,
    },
    /// The grunt asked a question (`ask`, v0.6): the job waits for `ork answer`.
    Asked {
        question: String,
    },
    /// A draft job handed in a plan (`ork plan draft`, v0.7): accepted, or sent back with these
    /// problems.
    Draft {
        job: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        problems: Vec<String>,
    },
    /// A draft's second-model check (v0.9 T06): `job` (the draft's), `critic` (the critic's job),
    /// `findings` (how many).
    DraftCheck {
        job: String,
        critic: String,
        findings: usize,
    },
    /// A plan started (v0.6): its orders, the branch they're merged into, what it starts from.
    Plan {
        plan: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        orders: Vec<String>,
        branch: String,
        base: String,
    },
    /// One of a plan's orders moved: its status, its job, and why when it's held.
    Order {
        plan: String,
        order: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// An order's job was merged into the plan's branch and the plan's checks ran on the result
    /// (`ok`); a conflict or a failed check undid it.
    Merge {
        plan: String,
        order: String,
        job: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
        #[serde(default)]
        checks: Vec<crate::orders::CheckResult>,
        ok: bool,
    },
    /// A notification was sent (v0.7): the kind, and whether it went through. Never the URL.
    Notify {
        on: String,
        ok: bool,
    },
    Warning {
        code: String,
        message: String,
    },
    /// Always the last event of a command.
    Result {
        status: String,
        exit_code: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<Report>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

impl OrkEvent {
    /// The event as one line of JSON, stamped with the time now.
    pub fn to_line(&self) -> String {
        self.to_line_at(Utc::now())
    }

    /// The event as one line of JSON, with `ts` (RFC 3339, UTC, milliseconds) as its second key:
    /// `{"event":"call","ts":"2026-11-26T16:02:11.123Z",…}`.
    pub fn to_line_at(&self, ts: DateTime<Utc>) -> String {
        // These types always serialize: string keys only, and serde_json writes non-finite floats
        // as null.
        let json = serde_json::to_string(self).expect("an OrkEvent always serializes");
        // serde writes the tag first, `{"event":"call"`, so the time goes right after it. Event
        // names are snake_case: the tag's closing quote is the first quote after the prefix.
        const PREFIX: &str = r#"{"event":""#;
        debug_assert!(json.starts_with(PREFIX), "{json}");
        let tag_end = json[PREFIX.len()..]
            .find('"')
            .map_or(json.len() - 1, |i| PREFIX.len() + i + 1);
        let ts = ts.to_rfc3339_opts(SecondsFormat::Millis, true);
        format!(r#"{},"ts":"{ts}"{}"#, &json[..tag_end], &json[tag_end..])
    }
}

/// One line of an events log, with its time. Lines from before events had times (v0.1 dogfood
/// jobs) have no `ts`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EventLine {
    #[serde(default)]
    pub ts: Option<DateTime<Utc>>,
    #[serde(flatten)]
    pub event: OrkEvent,
}

impl EventLine {
    /// Parses one line; `None` for a line that isn't an event (a log cut mid-line, say).
    pub fn parse(line: &str) -> Option<Self> {
        serde_json::from_str(line).ok()
    }
}

/// One step of a job in words, for the last-five-steps list: the human line for the event,
/// without its leading spaces and without the held-back call stats a tool or finish line
/// carries. `None` for events that are not steps. HumanSink uses this too, so the two
/// wordings stay one.
pub fn step_words(event: &OrkEvent) -> Option<String> {
    match event {
        OrkEvent::Tool {
            turn,
            name,
            args,
            ok,
            ms,
            error,
        } => {
            let mut line = format!("t{turn}  {name}");
            if let Some(arg) = args.as_ref().and_then(primary_arg) {
                line += &format!(" {arg}");
            }
            if *ok {
                line += &format!("   ok  {ms}ms");
            } else {
                let error = error.as_deref().unwrap_or("failed");
                line += &format!("   error: {}", first_line(error, 100));
            }
            Some(line)
        }
        OrkEvent::Finish { turn, summary } => {
            Some(format!("t{turn}  finish  {}", first_line(summary, 100)))
        }
        OrkEvent::Check {
            cmd, exit, seconds, ..
        } => Some(if *exit == 0 {
            format!("✓ {cmd}  {seconds:.1}s")
        } else {
            format!("✗ {cmd}  exit {exit}  {seconds:.1}s")
        }),
        OrkEvent::Repair { attempt } => Some(format!("repair {attempt}")),
        OrkEvent::Queued { server, ahead, max } => {
            Some(format!("queued for {server} (max {max}): {ahead} ahead"))
        }
        OrkEvent::Slot { server, waited_s } => {
            Some(format!("slot on {server} after {waited_s:.1}s"))
        }
        OrkEvent::Escalated {
            to, role, reason, ..
        } => Some(format!("escalated to {role}: job {to} ({reason})")),
        OrkEvent::Drained { server, role, to } => Some(match to {
            Some(to) => format!("drained {server}: {role} -> {to}"),
            None => format!("drained {server}: {role} -> nothing in the pool"),
        }),
        OrkEvent::Moved { from, to, role } => Some(format!("moved {from} -> {to} ({role})")),
        OrkEvent::Routed {
            role,
            reason,
            skipped,
        } => {
            // What was passed over for a reason worth saying: down or busy.
            let passed: Vec<String> = skipped
                .iter()
                .filter(|s| s.why.starts_with("not up") || s.why.starts_with("busy"))
                .map(|s| format!("{} {}", s.role, s.why))
                .collect();
            Some(if passed.is_empty() {
                format!("routed to {role}: {reason}")
            } else {
                format!("routed to {role}: {reason}; {}", passed.join(", "))
            })
        }
        OrkEvent::Warning { code, message } => Some(format!("warning {code}: {message}")),
        _ => None,
    }
}

/// Anything that receives events. `Send + Sync` so one sink can be shared across tasks.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: &OrkEvent);
}

/// One JSON line per event, flushed at once (a reader may be waiting on the pipe).
pub struct JsonLinesSink {
    out: SharedWriter,
}

impl JsonLinesSink {
    pub fn new(out: SharedWriter) -> Self {
        Self { out }
    }
}

impl EventSink for JsonLinesSink {
    fn emit(&self, event: &OrkEvent) {
        self.out.write_line(&event.to_line());
    }
}

/// Appends one JSON line per event to a file (a job's `events.jsonl`).
pub struct FileSink {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileSink {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }
}

impl EventSink for FileSink {
    fn emit(&self, event: &OrkEvent) {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        // Open, append, close: nothing stays open, and a crash loses at most this line. A log
        // that can't be written must not stop the job, so errors are ignored.
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(file, "{}", event.to_line());
        }
    }
}

/// Sends every event to each of its sinks, in order.
pub struct CompositeSink(pub Vec<Arc<dyn EventSink>>);

impl EventSink for CompositeSink {
    fn emit(&self, event: &OrkEvent) {
        for sink in &self.0 {
            sink.emit(event);
        }
    }
}

/// Short lines for people, on stderr:
///
/// ```text
/// ork run k7f2 · grunt qwen-27b on box · .ork/worktrees/k7f2
///   t1  read_file src/calc.rs   ok  3ms   6.1k→212 tok  52 t/s
///   ✗ cargo test  exit 101  14.2s
/// passed · 11 turns · 1 repair · 61.2k in / 4.8k out · $0.0033 · 23 tool calls · 6m 40s
/// ```
///
/// A `call` is held back and printed on the line of the first tool (or finish) of its turn.
pub struct HumanSink {
    out: SharedWriter,
    pending_call: Mutex<Option<CallStats>>,
}

struct CallStats {
    turn: u32,
    text: String,
}

impl HumanSink {
    pub fn new(out: SharedWriter) -> Self {
        Self {
            out,
            pending_call: Mutex::new(None),
        }
    }

    /// The held-back call stats, if they belong to `turn`; otherwise they're printed on their own.
    fn take_call(&self, pending: &mut Option<CallStats>, turn: Option<u32>) -> Option<String> {
        match pending.take() {
            Some(call) if Some(call.turn) == turn => Some(call.text),
            Some(call) => {
                self.out
                    .write_line(&format!("  t{}  reply   {}", call.turn, call.text));
                None
            }
            None => None,
        }
    }
}

impl EventSink for HumanSink {
    fn emit(&self, event: &OrkEvent) {
        let mut pending = self
            .pending_call
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let line = match event {
            OrkEvent::Start {
                command,
                job,
                worktree,
                role,
                model,
                server,
                base,
                ..
            } => {
                let mut line = format!("ork {command}");
                if let Some(job) = job {
                    line += &format!(" {job}");
                }
                if let (Some(role), Some(model)) = (role, model) {
                    line += &format!(" · {role} {model}");
                    if let Some(server) = server {
                        line += &format!(" on {server}");
                    }
                }
                if let Some(worktree) = worktree {
                    line += &format!(" · {worktree}");
                }
                match base.as_deref() {
                    Some("worktree") => line += " · from your working tree",
                    Some("head") | None => {}
                    Some(job) => line += &format!(" · on {job}"),
                }
                Some(line)
            }
            OrkEvent::Call {
                turn,
                tokens_in,
                tokens_out,
                tokens_per_second,
                ..
            } => {
                self.take_call(&mut pending, None);
                let mut text = format!(
                    "{}→{} tok",
                    short_count(*tokens_in),
                    short_count(*tokens_out)
                );
                if let Some(tps) = tokens_per_second {
                    text += &format!("  {tps:.0} t/s");
                }
                *pending = Some(CallStats { turn: *turn, text });
                None
            }
            OrkEvent::Tool { turn, .. } => {
                let call = self.take_call(&mut pending, Some(*turn));
                let mut line = format!("  {}", step_words(event).unwrap_or_default());
                if let Some(call) = call {
                    line += &format!("   {call}");
                }
                Some(line)
            }
            OrkEvent::Finish { turn, .. } => {
                let call = self.take_call(&mut pending, Some(*turn));
                let mut line = format!("  {}", step_words(event).unwrap_or_default());
                if let Some(call) = call {
                    line += &format!("   {call}");
                }
                Some(line)
            }
            OrkEvent::Check { .. } => {
                self.take_call(&mut pending, None);
                step_words(event).map(|line| format!("  {line}"))
            }
            OrkEvent::Repair { .. }
            | OrkEvent::Queued { .. }
            | OrkEvent::Slot { .. }
            | OrkEvent::Escalated { .. }
            | OrkEvent::Drained { .. }
            | OrkEvent::Moved { .. } => step_words(event).map(|line| format!("  {line}")),
            OrkEvent::Sandbox {
                mode,
                enforced,
                missing,
                network,
            } => {
                let mut line = format!(
                    "  sandbox: {mode} · writes: the worktree, its temp dir and build cache · network: {}",
                    if *network { "on" } else { "off" }
                );
                if enforced != "full" && !missing.is_empty() {
                    line.push_str(&format!(" · not enforced here: {}", missing.join(", ")));
                }
                Some(line)
            }
            OrkEvent::Routed { .. } => step_words(event).map(|line| format!("  {line}")),
            OrkEvent::Setup {
                cmd, exit, seconds, ..
            } => Some(if *exit == 0 {
                format!("  setup ✓ {cmd}  {seconds:.1}s")
            } else {
                format!("  setup ✗ {cmd}  exit {exit}  {seconds:.1}s")
            }),
            OrkEvent::Warm {
                status, seconds, ..
            } => Some(match status.as_str() {
                "building" => "  building the warm build cache (once; jobs start from it)".into(),
                "waiting" => "  waiting for the warm build cache another job builds".into(),
                other => format!("  warm build cache: {other}  {seconds:.1}s"),
            }),
            OrkEvent::Asked { question } => Some(format!("  asks: {question}")),
            OrkEvent::Draft { ok, problems, .. } => Some(if *ok {
                "  draft ✓ the plan validates".to_string()
            } else {
                format!("  draft ✗ {}", problems.join("; "))
            }),
            OrkEvent::DraftCheck {
                job,
                critic,
                findings,
            } => Some(if *findings == 0 {
                format!("  critic {critic} on {job}: nothing found")
            } else {
                format!(
                    "  critic {critic} on {job}: {findings} finding{}",
                    if *findings == 1 { "" } else { "s" }
                )
            }),
            OrkEvent::Verify {
                job,
                verifier,
                verdict,
                test,
            } => Some(format!(
                "  verifier {verifier} on {job}: {verdict}{}",
                test.as_ref().map(|t| format!(" ({t})")).unwrap_or_default()
            )),
            OrkEvent::Review {
                job,
                review_job,
                findings,
                no_answer,
            } => Some(if *no_answer {
                format!("  reviewer {review_job} on {job}: no answer")
            } else if *findings == 0 {
                format!("  reviewer {review_job} on {job}: nothing found")
            } else {
                format!(
                    "  reviewer {review_job} on {job}: {findings} finding{}",
                    if *findings == 1 { "" } else { "s" }
                )
            }),
            OrkEvent::Proof {
                job,
                proof_job,
                proved,
                test,
            } => Some(if *proved {
                format!(
                    "  prover {proof_job} on {job}: proved{}",
                    test.as_ref()
                        .map(|t| format!(" by {t}"))
                        .unwrap_or_default()
                )
            } else {
                format!("  prover {proof_job} on {job}: not proved")
            }),
            OrkEvent::Plan {
                plan,
                name,
                orders,
                branch,
                ..
            } => Some(format!(
                "ork plan {plan}{}: {} orders, merged into {branch}",
                name.as_ref().map(|n| format!(" ({n})")).unwrap_or_default(),
                orders.len()
            )),
            OrkEvent::Order {
                order,
                status,
                job,
                reason,
                ..
            } => Some(format!(
                "  {order}: {status}{}{}",
                job.as_ref()
                    .map(|j| format!(" (job {j})"))
                    .unwrap_or_default(),
                reason
                    .as_ref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            )),
            OrkEvent::Merge {
                order,
                commit,
                checks,
                ok,
                ..
            } => Some(match (ok, commit) {
                (true, Some(commit)) => format!(
                    "  merged {order} as {}{}",
                    &commit[..commit.len().min(10)],
                    if checks.is_empty() {
                        String::new()
                    } else {
                        format!(", plan checks ✓ ({})", checks.len())
                    }
                ),
                _ => format!("  merge of {order} undone"),
            }),
            OrkEvent::Notify { on, ok } => Some(format!(
                "  notify {on}: {}",
                if *ok { "sent" } else { "failed" }
            )),
            OrkEvent::Warning { .. } => step_words(event).map(|line| format!("  {line}")),
            OrkEvent::Result {
                status,
                error,
                report,
                ..
            } => {
                self.take_call(&mut pending, None);
                if let Some(error) = error {
                    Some(format!("error: {error}"))
                } else if let Some(report) = report {
                    let repairs = match report.repairs_used {
                        1 => "1 repair".to_string(),
                        n => format!("{n} repairs"),
                    };
                    let mut line = format!(
                        "{status} · {} turns · {repairs} · {} in / {} out",
                        report.turns,
                        short_count(report.tokens.input),
                        short_count(report.tokens.output)
                    );
                    if let Some(cost) = report.cost {
                        line += &format!(" · {}", crate::stats::money(cost));
                    }
                    if report.tool_calls > 0 {
                        line += &match report.tool_calls {
                            1 => " · 1 tool call".to_string(),
                            n => format!(" · {n} tool calls"),
                        };
                        if report.failed_tool_calls > 0 {
                            line += &format!(" ({} failed)", report.failed_tool_calls);
                        }
                    }
                    if report.duration_s > 0.0 {
                        line += &format!(" · {}", minutes(report.duration_s));
                    }
                    Some(line)
                } else if status != "ok" {
                    Some(status.clone())
                } else {
                    None
                }
            }
        };
        if let Some(line) = line {
            self.out.write_line(&text::clean(&line));
        }
    }
}

/// 212 → "212", 6120 → "6.1k", 1_250_000 → "1.2M".
pub(crate) fn short_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// The argument worth showing on a tool line: the path, pattern or command.
fn primary_arg(args: &Value) -> Option<String> {
    let object = args.as_object()?;
    let value = ["path", "pattern", "cmd"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .or_else(|| object.values().find_map(Value::as_str))?;
    Some(first_line(value, 60))
}

/// The first line of `text`, cut to `max` chars.
fn first_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() > max {
        let cut: String = line.chars().take(max).collect();
        format!("{cut}…")
    } else {
        line.to_string()
    }
}

/// 42.4 → "42s", 400 → "6m 40s".
pub fn minutes(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s < 60 {
        format!("{s}s")
    } else {
        format!("{}m {:02}s", s / 60, s % 60)
    }
}
