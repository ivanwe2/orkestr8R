//! The grunt loop: the agent loop from docs/agent-loop.md, for real.
//!
//! ```text
//! messages = [system prompt, first message]
//! each turn:
//!     reply = model(messages, tools)          one HTTP request; the list is its whole memory
//!     append the assistant message            before the results it asked for
//!     for each tool call:
//!         finish → ask on_finish: accept → done; reject → its feedback is the result, go on
//!         other  → validate, run, append the result tied to the call's id
//! ```
//!
//! Everything slow (a model call, a tool) is raced against Ctrl+C and the minute deadline in a
//! `tokio::select!`; the loser is dropped, which cancels it (and kills a running command's tree).

pub mod context;
pub mod first_message;
pub mod guards;
pub mod prompts;
pub mod transcript;

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

pub use context::{ContextKeeper, Scale};
pub use guards::{Circle, LoopGuards, REPEAT_NOTE, Repeat};
pub use transcript::Transcript;

use crate::config::{OrkConfig, RoleConfig};
use crate::events::{EventSink, OrkEvent};
use crate::model::{BadToolCall, ChatRequest, ModelClient, ModelReply, WireMessage};
use crate::openrouter::TokenPrice;
use crate::orders::{Form, Order};
use crate::process::{HEAD_TAIL_MAX, head_tail};
use crate::tools::{Tool, ToolContext, ToolRegistry, args};

/// The user message after a reply with no tool call.
pub const NUDGE_NO_TOOLS: &str = "Use a tool to make progress, or call finish.";
/// The user message after a reply that hit `max_tokens`.
pub const NUDGE_CUT_OFF: &str =
    "Your reply was cut off. Keep messages short; one tool call at a time.";
/// The user message once a job has used 80% of its budget, in tokens or in dollars.
pub const NUDGE_BUDGET: &str = "You have used 80% of this job's budget. Finish now: call finish with what you have, or with the question that blocks you.";
/// The user message once the grunt has reread files whose output was trimmed from the history.
pub const NUDGE_REREAD: &str = "You have read these files before; their old output was trimmed from the history to fit the context. Don't read them again in full: write your change now, and read only the few lines you need.";
/// The user message once the grunt has read for many turns without writing a file (#152).
pub const NUDGE_WRITE: &str = "You have read for a while without changing a file. Write a first version now and let the checks tell you what's wrong; read only the few lines you still need.";
/// What a job is told when it goes round in circles (`guards::CIRCLE_NUDGE`).
pub const NUDGE_CIRCLING: &str = "You're going round in circles: you keep making calls you've made before, and you haven't changed a file since. Make the change now with what you know, or call finish and put what blocks you in open_questions.";
/// How many turns that hand nothing in don't count once only finish is left.
const MAX_LATE: u32 = 4;
/// What a read-only job is told when `finish` is the only tool left (`finish_only_after`).
pub const FINISH_ONLY: &str = "finish is the only tool left now: this job is nearly at its limit. Don't think long: call it with what you have.";
/// The user message once a read-only job has used 80% of its turns: one that never calls `finish`
/// leaves nothing at all. A write order gets [`NUDGE_TURNS_WRITE`].
pub const NUDGE_TURNS: &str = "You have used 80% of this job's turns, and only finish hands anything in. Stop reading and call finish now with what you know; put what you couldn't check in open_questions.";
/// The user message once a write order has used 80% of its turns: its changes are kept either way,
/// so the nudge is to finish if done, else to get the checks to pass with the smallest change.
pub const NUDGE_TURNS_WRITE: &str = "You have used 80% of this job's turns. Finish now if you are done; if not, make the smallest change that gets the checks to pass, then call finish.";
/// The same for its time: a model that thinks long gets there before its turns are used.
pub const NUDGE_TIME_WRITE: &str = "80% of this job's time is gone. Finish now if you are done; if not, make the smallest change that gets the checks to pass, then call finish.";
/// Turns without a write before NUDGE_WRITE, in an order that can write.
pub const WRITE_NUDGE_AFTER: u32 = 12;

/// The grunt called `finish`.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishCall {
    pub turn: u32,
    pub summary: String,
    pub open_questions: Vec<String>,
}

/// What `on_finish` decides.
#[derive(Debug, Clone, PartialEq)]
pub enum FinishVerdict {
    /// Done: the loop ends.
    Accept,
    /// Not yet: the text goes back as the finish call's result, and the loop goes on. This is how
    /// a repair turn happens (T12): the checks failed, here's their output, fix it.
    Reject(String),
    /// Not yet, and the loop's turn limit grows by `extra` first: a draft whose critic found
    /// something (v0.9 T06) needs room to fix it.
    RejectWithExtra(String, u32),
}

/// Decides whether a `finish` ends the job. Keeps the checks out of the loop: the loop only knows
/// "accepted" or "rejected, with this feedback".
///
/// Implementations write `async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict`.
/// (The `+ Send` on the returned future lets the loop run on any tokio worker thread.)
pub trait FinishHandler {
    fn on_finish(&mut self, call: FinishCall) -> impl Future<Output = FinishVerdict> + Send;
}

/// Accepts every `finish`.
pub struct AcceptAll;

impl FinishHandler for AcceptAll {
    async fn on_finish(&mut self, _call: FinishCall) -> FinishVerdict {
        FinishVerdict::Accept
    }
}

/// How long the judge of a `finish` may take to clean up once the job is cancelled. `ork cancel` waits for 30 seconds.
const CLEANS_UP: Duration = Duration::from_secs(20);

/// What a `finish` came to; `None`: the job was cancelled. The checks hear of that themselves and stop. They aren't dropped
/// where they are: they may run in a folder of their own, which has to go.
async fn judged<H: FinishHandler>(
    on_finish: &mut H,
    finish: &FinishCall,
    cancel: &tokio_util::sync::CancellationToken,
) -> Option<FinishVerdict> {
    let mut judging = std::pin::pin!(on_finish.on_finish(finish.clone()));
    tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = tokio::time::timeout(CLEANS_UP, judging).await;
            None
        }
        verdict = &mut judging => Some(verdict),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopEnd {
    Finished,
    GaveUp,
    Error,
    /// The grunt called `ask` (v0.6): its question is in `open_questions`, and the job waits for
    /// an answer; the conversation goes on from here when it comes ([`Resume`]).
    Waiting,
}

/// Where a conversation that stopped goes on from: its messages as the transcript kept them, the
/// text to say next, and the counts so far.
///
/// - **The same conversation, not a new job.** The model keeps everything it read and did; a new
///   job would start over, and pay for the reading again.
/// - **The text goes where the conversation stopped.** After `ask` it is the call's result: the
///   chat protocol wants a result for every call before the next request, so the answer goes back
///   as that call's tool message, and any other call of the same reply that didn't run gets a line
///   saying so. After an accepted `finish` the call has its result already, so the text goes in as
///   a user message (`ork plan draft --revise`).
#[derive(Debug, Clone, PartialEq)]
pub struct Resume {
    pub messages: Vec<WireMessage>,
    /// What to say next: the answer to `ask`, or what to change in a draft.
    pub text: String,
    /// The turn it stopped on: the next one is `turn + 1`, so `max_turns` counts both runs.
    pub turn: u32,
    /// The messages go into this job's transcript too: a new job going on in another's
    /// conversation, so that it can be revised again.
    pub carry: bool,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoopOutcome {
    pub end: LoopEnd,
    pub summary: Option<String>,
    pub open_questions: Vec<String>,
    /// Why it gave up (`max_turns`, `max_minutes`, …) or the error.
    pub reason: Option<String>,
    pub turns: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

/// A reply shorter than this, in tokens, is no use: not even a `finish` fits.
const LEAST_REPLY: f64 = 500.0;
/// How long a reply of a draft, and of its reader, may be until one is cut off; then as long as the role's may. Useful
/// ones had 9,000 tokens at most, and 5,200. One that goes round in a thought writes until it's stopped: 16,384, two
/// minutes in which the readers that were done waited for it.
const DRAFTS_REPLY: u32 = 10_240;
const READERS_REPLY: u32 = 6_144;
/// A draft and its readers look things up for so many turns at least, however small the window is.
const LEAST_LOOKS: u32 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct LoopSettings {
    pub max_turns: u32,
    pub max_time: Duration,
    pub temperature: f64,
    /// The cap on one reply's output (`RoleConfig::reply_tokens`).
    pub max_tokens: u32,
    /// The same until a reply was cut off by it: a draft's and its readers' are shorter at first.
    pub first_max_tokens: u32,
    pub context_tokens: u32,
    /// The whole job's budget, tokens in + out over every request; `None` = none.
    pub token_budget: Option<u64>,
    /// The whole job's budget in US dollars, from the cost the server reports; `None` = none.
    pub cost_budget: Option<f64>,
    /// What the model's tokens cost, when that's known: then no request is sent that could go over the budget
    /// (#256: a job with a budget of $0.60 spent $0.83, the last $0.25 on one request).
    pub price: Option<TokenPrice>,
    /// Turns without a write_file or edit_file call before the one NUDGE_WRITE; `None`: never, as
    /// in a read-only order.
    pub write_nudge_after: Option<u32>,
    /// Turns before the one NUDGE_TURNS (read-only) or NUDGE_TURNS_WRITE (write); `None`: never.
    pub turn_nudge_after: Option<u32>,
    /// Turns after which `finish` is the only tool, in a read-only order; `None`: never. Told to
    /// finish, some models read on until their turns were gone, and everything they had found out
    /// with them (2 of 7 reviews, v0.9). Any other call is refused then.
    pub finish_only_after: Option<u32>,
    /// Extra turns a handler may add once (a draft whose critic found something, v0.9 T06): the
    /// loop's limit grows by this, and the nudges move with it.
    pub extra_turns: u32,
    /// How much of `max_time` a read-only order keeps for its answer: with less left, `finish` is the only tool.
    pub answer_time: Duration,
    /// Ask the model to think less than it would (v0.9.7): for a draft and its check. Left to itself, a
    /// checker thought for 17,000 to 79,000 tokens, four to ten minutes, and found no more than with little.
    pub think_less: bool,
    /// With the window full, only `finish` is left, instead of taking the oldest out (a draft and its readers).
    pub finish_when_full: bool,
}

impl LoopSettings {
    /// The order's limits where it sets them, else the config's defaults; the role's model
    /// settings.
    pub fn new(order: &Order, config: &OrkConfig, role: &RoleConfig) -> Self {
        let max_turns = order.max_turns.unwrap_or(config.defaults.max_turns);
        let writes = order.mode == crate::orders::OrderMode::Write;
        let max_time = Duration::from_secs(
            60 * u64::from(order.max_minutes.unwrap_or(config.defaults.max_minutes)),
        );
        Self {
            max_turns,
            max_time,
            // A plan and its check are long answers, and one long look before them mustn't cost them: three
            // readers side by side on a graphics card had 10 to 50 seconds left, and handed in nothing.
            answer_time: if order.only_reads_code() {
                max_time / 2
            } else {
                max_time * 3 / 10
            },
            temperature: role.temperature,
            max_tokens: role.reply_tokens(),
            first_max_tokens: match order.answer {
                Some(Form::Criticism) => READERS_REPLY,
                Some(Form::Plan) => DRAFTS_REPLY,
                _ => role.reply_tokens(),
            },
            context_tokens: role.context_tokens,
            token_budget: order.max_total_tokens.or(config.defaults.max_total_tokens),
            cost_budget: order.max_cost.or(role.max_cost),
            price: None,
            write_nudge_after: writes.then_some(WRITE_NUDGE_AFTER),
            turn_nudge_after: Some(max_turns * 4 / 5),
            // Three turns: a first try, and two to put right what ork sends back.
            finish_only_after: (!writes && max_turns > 5).then(|| max_turns - 3),
            extra_turns: 0,
            think_less: order.only_reads_code(),
            finish_when_full: order.only_reads_code(),
        }
    }

    /// What sending `tokens` costs at the full price; `None` without a budget or a price.
    fn reading(&self, tokens: u64) -> Option<f64> {
        self.cost_budget?;
        Some(tokens as f64 * self.price?.read)
    }

    /// How long the next reply may be so that the job stays within its budget, whatever the request
    /// costs: `Ok` with the cap, `Err` with what reading alone would cost when nothing useful fits.
    fn affordable(&self, spent: f64, tokens: u64) -> Result<u32, f64> {
        let (Some(budget), Some(price)) = (self.cost_budget, self.price) else {
            return Ok(self.max_tokens);
        };
        let reading = tokens as f64 * price.read;
        let fits = (budget - spent - reading) / price.written.max(f64::MIN_POSITIVE);
        if fits < LEAST_REPLY {
            return Err(reading);
        }
        Ok(self.max_tokens.min(fits as u32)) // `as` stops at the largest u32
    }

    /// The turn limit as it stands now, with the extra turns a handler added.
    pub fn limit(&self) -> u32 {
        self.max_turns + self.extra_turns
    }
}

pub struct GruntLoop<'a> {
    model: &'a ModelClient,
    tools: ToolRegistry,
    events: &'a dyn EventSink,
    transcript: Transcript,
    settings: LoopSettings,
    resume: Option<Resume>,
}

impl<'a> GruntLoop<'a> {
    pub fn new(
        model: &'a ModelClient,
        tools: ToolRegistry,
        events: &'a dyn EventSink,
        transcript: Transcript,
        settings: LoopSettings,
    ) -> Self {
        Self {
            model,
            tools,
            events,
            transcript,
            settings,
            resume: None,
        }
    }

    /// Goes on with a conversation that stopped on `ask`, instead of starting one.
    pub fn with_resume(mut self, resume: Resume) -> Self {
        self.resume = Some(resume);
        self
    }

    /// Adds `n` turns to the limit, for a handler that sent work back (a draft whose critic found
    /// something): the nudges move with the limit, so the grunt isn't told to finish early.
    pub fn add_turns(&mut self, n: u32) {
        self.settings.extra_turns += n;
        let limit = self.settings.limit();
        self.settings.turn_nudge_after = self.settings.turn_nudge_after.map(|_| limit * 4 / 5);
        self.settings.finish_only_after = self
            .settings
            .finish_only_after
            .map(|_| limit.saturating_sub(3));
    }

    /// Runs the order to the end: finished, gave up, or an error. Never fails: every way it can
    /// end is a [`LoopOutcome`].
    pub async fn run(
        &mut self,
        order: &Order,
        ctx: &ToolContext,
        on_finish: &mut impl FinishHandler,
    ) -> LoopOutcome {
        let max_time = self.settings.max_time;
        let mut deadline = Instant::now() + max_time;
        let mut messages = Vec::new();
        let mut tally = Tally::default();
        let mut first_turn = 1;
        match self.resume.take() {
            Some(resume) => {
                // The conversation as it was, then the text where it stopped: as the `ask` call's
                // result (and a line for each call of that reply that never ran), or as a user
                // message when the last call already has its result (an accepted `finish`).
                messages = resume.messages;
                // A new job going on in another's conversation writes the messages it took over
                // into its own transcript, so that it can be revised again.
                if resume.carry {
                    let taken = std::mem::take(&mut messages);
                    for message in taken {
                        self.push(&mut messages, resume.turn, message);
                    }
                }
                let unanswered = unanswered_calls(&messages);
                let asked =
                    !resume.carry && unanswered.iter().any(|(_, name)| *name == Tool::Ask.name());
                for (id, name) in unanswered {
                    let content = if asked && name == Tool::Ask.name() {
                        format!("The answer: {}", resume.text)
                    } else {
                        "Not run. Call it again if you still need it.".to_string()
                    };
                    self.push(&mut messages, resume.turn, WireMessage::tool(&id, content));
                }
                if !asked {
                    self.push(&mut messages, resume.turn, WireMessage::user(resume.text));
                }
                tally = Tally {
                    turns: resume.turn,
                    tokens_in: resume.tokens_in,
                    tokens_out: resume.tokens_out,
                    cost: resume.cost,
                };
                first_turn = resume.turn + 1;
            }
            None => {
                let seed = first_message::seed(order, ctx).await;
                self.push(&mut messages, 0, WireMessage::system(prompts::GRUNT_SYSTEM));
                self.push(
                    &mut messages,
                    0,
                    WireMessage::user(first_message::render(
                        order,
                        &seed,
                        self.settings.context_tokens,
                    )),
                );
            }
        }
        let mut guards = LoopGuards::default();
        let keeper = ContextKeeper::new(self.settings.context_tokens);
        let mut scale = Scale::default();
        // The token budget's nudge goes out once, at the start of the turn after it's earned.
        let (mut budget_nudged, mut nudge_now) = (false, false);
        // The reread nudge works the same way: once per job, after the second reread of a file
        // whose output was stubbed.
        let mut stubbed_paths: HashSet<String> = HashSet::new();
        let mut rereads = 0u32;
        let (mut reread_nudged, mut reread_now) = (false, false);
        // The write nudge works the same way: once per job, after too many turns without a write.
        let (mut wrote, mut since_write, mut write_nudged) = (false, 0u32, false);
        // The circling nudge goes out as the next turn's first message, like the others.
        let mut circling_now = false;
        let mut told_finish_only = false;
        let mut time_nudged = false;
        // The last reply hit its limit, nearly always in the middle of a thought: the next one thinks less.
        let mut was_cut = false;
        let mut ever_cut = false;

        // Not a `for` over a range: that's fixed when the loop starts, and the limit may grow.
        let mut turn = first_turn.saturating_sub(1);
        let mut late = 0u32;
        while turn < self.settings.limit() {
            turn += 1;
            tally.turns = turn;
            if nudge_now {
                self.push(&mut messages, turn, WireMessage::user(NUDGE_BUDGET));
                nudge_now = false;
            }
            if reread_now {
                self.push(&mut messages, turn, WireMessage::user(NUDGE_REREAD));
                reread_now = false;
            }
            if circling_now {
                self.push(&mut messages, turn, WireMessage::user(NUDGE_CIRCLING));
                circling_now = false;
            }
            if self
                .settings
                .turn_nudge_after
                .is_some_and(|after| turn == after + 1)
            {
                self.events.emit(&OrkEvent::Warning {
                    code: "turn_budget".into(),
                    message: format!(
                        "{} of {} turns used: the grunt is told to bring it to an end",
                        turn - 1,
                        self.settings.limit()
                    ),
                });
                let nudge = if self.settings.write_nudge_after.is_some() {
                    NUDGE_TURNS_WRITE
                } else {
                    NUDGE_TURNS
                };
                self.push(&mut messages, turn, WireMessage::user(nudge));
            }
            // The last request it can pay for goes to the answer, not to more reading.
            let last_paid = self
                .settings
                .reading(scale.size(&messages))
                .zip(self.settings.cost_budget)
                .is_some_and(|(next, budget)| tally.cost > 0.0 && tally.cost + 2.0 * next > budget);
            // Nor may it run out of time with nothing handed in (#267: a draft's checker thought for its whole
            // 10 minutes, and the plan went on unchecked).
            let left = deadline.saturating_duration_since(Instant::now());
            let late_by_clock = left < self.settings.answer_time;
            // A plan and what's wrong with one are written from what was read. With the window full, the oldest of it
            // would go, to be read again: a drafter did, and wrote no better plan for it.
            let size = scale.size(&messages);
            let full = self.settings.finish_when_full
                && turn > first_turn + LEAST_LOOKS - 1
                && keeper.is_full(size);
            let finish_only = self
                .settings
                .finish_only_after
                .is_some_and(|n| turn > n || last_paid || late_by_clock || full);
            let writes = self.settings.write_nudge_after.is_some();
            if !time_nudged && (finish_only && late_by_clock || writes && left < max_time / 5) {
                time_nudged = true;
                self.events.emit(&OrkEvent::Warning {
                    code: "time_budget".into(),
                    message: format!(
                        "{:.0}% of its time is used: {}",
                        100.0 - 100.0 * left.as_secs_f64() / max_time.as_secs_f64().max(1.0),
                        if finish_only {
                            "only finish is left"
                        } else {
                            "the grunt is told to finish"
                        }
                    ),
                });
                if writes {
                    self.push(&mut messages, turn, WireMessage::user(NUDGE_TIME_WRITE));
                }
            }
            if !finish_only {
                told_finish_only = false; // extra turns moved the end: say it again then
            } else if !told_finish_only {
                told_finish_only = true;
                self.push(&mut messages, turn, WireMessage::user(FINISH_ONLY));
            }
            if turn > first_turn {
                if wrote {
                    since_write = 0;
                } else {
                    since_write += 1;
                }
                wrote = false;
                if let Some(after) = self.settings.write_nudge_after
                    && since_write >= after
                    && !write_nudged
                {
                    write_nudged = true;
                    self.events.emit(&OrkEvent::Warning {
                        code: "write_nudge".into(),
                        message: format!(
                            "the grunt has gone {since_write} turns without writing a file: it's told to write"
                        ),
                    });
                    self.push(&mut messages, turn, WireMessage::user(NUDGE_WRITE));
                }
            }
            // The last reply said how big its prompt was; make room before sending more.
            let size = scale.size(&messages);
            let shrunk = match full && !keeper.is_nearly_full(size) {
                true => context::Shrunk::default(), // only the answer comes, and it fits
                false => keeper.shrink(&mut messages, size),
            };
            stubbed_paths.extend(shrunk.stubbed_reads.iter().cloned());
            if shrunk.any() {
                self.events.emit(&OrkEvent::Warning {
                    code: "context_stubbed".into(),
                    message: format!(
                        "replaced {} old tool outputs and {} old arguments with stubs to stay in the context window",
                        shrunk.outputs, shrunk.arguments
                    ),
                });
            }
            let max_tokens = match self.settings.affordable(tally.cost, scale.size(&messages)) {
                Ok(max_tokens) => max_tokens,
                Err(reading) => {
                    self.events.emit(&OrkEvent::Warning {
                        code: "cost_budget".into(),
                        message: format!(
                            "${:.4} of ${} spent, and the next request could cost ${reading:.4} before the \
                             model writes a word: not sent",
                            tally.cost,
                            self.settings.cost_budget.unwrap_or_default()
                        ),
                    });
                    return tally.end(LoopEnd::GaveUp, "max_cost");
                }
            };
            let max_tokens = match ever_cut {
                true => max_tokens,
                false => max_tokens.min(self.settings.first_max_tokens),
            };
            let request = ChatRequest {
                messages: messages.clone(),
                tools: if finish_only {
                    vec![self.tools.schema(Tool::Finish)]
                } else {
                    self.tools.schemas()
                },
                temperature: self.settings.temperature,
                max_tokens,
                think_less: self.settings.think_less || was_cut,
            };
            // `biased`: check Ctrl+C first, then the deadline, then the work.
            let reply = tokio::select! {
                biased;
                _ = ctx.cancel.cancelled() => return tally.end(LoopEnd::Error, "cancelled"),
                _ = tokio::time::sleep_until(deadline) => return tally.end(LoopEnd::GaveUp, "max_minutes"),
                reply = self.model.chat(&request) => reply,
            };
            let reply = match reply {
                Ok(reply) => reply,
                // The server couldn't parse the model's own tool call (#121): the model's failure,
                // like a malformed call. Tell it, and count it toward the malformed streak.
                Err(err) if err.downcast_ref::<BadToolCall>().is_some() => {
                    let detail = err
                        .downcast_ref::<BadToolCall>()
                        .map(|bad| bad.detail.clone())
                        .unwrap_or_default();
                    self.events.emit(&OrkEvent::Warning {
                        code: "bad_tool_call".into(),
                        message: format!(
                            "the server couldn't parse the model's tool call: {detail}"
                        ),
                    });
                    self.push(
                        &mut messages,
                        turn,
                        WireMessage::user(format!(
                            "Your last tool call was cut off or wasn't valid JSON (the server said: \
                             {detail}). If it was long, make the change in smaller pieces."
                        )),
                    );
                    if let Some(reason) = guards.malformed_call() {
                        return tally.end(LoopEnd::GaveUp, reason);
                    }
                    continue;
                }
                Err(err) => return tally.end(LoopEnd::Error, format!("{err:#}")),
            };
            self.record_reply(turn, &reply, &mut tally);
            scale.learn(&request.messages, reply.tokens_in);
            // The token budget: every request resends the whole history, so the total grows faster
            // than it looks. At 80% the grunt is told to wrap up; at the budget the run stops before
            // this reply's calls run (the work so far is still committed and reported).
            if let Some(budget) = self.settings.token_budget {
                let used = tally.tokens_in + tally.tokens_out;
                if used >= budget {
                    self.push(&mut messages, turn, reply.to_message());
                    return tally.end(LoopEnd::GaveUp, "max_total_tokens");
                }
                if !budget_nudged && used.saturating_mul(5) >= budget.saturating_mul(4) {
                    (budget_nudged, nudge_now) = (true, true);
                    self.events.emit(&OrkEvent::Warning {
                        code: "token_budget".into(),
                        message: format!(
                            "{used} of {budget} tokens used: the grunt is told to finish"
                        ),
                    });
                }
            }
            // The cost budget, the same way: the server reports what each reply cost (OpenRouter
            // does; a local server reports nothing, so a local job never hits it).
            if let Some(budget) = self.settings.cost_budget {
                if tally.cost >= budget {
                    self.push(&mut messages, turn, reply.to_message());
                    return tally.end(LoopEnd::GaveUp, "max_cost");
                }
                // Or when three more requests like this one would be all of it.
                let next = self.settings.reading(reply.tokens_in + reply.tokens_out);
                let soon = next.is_some_and(|next| tally.cost + 3.0 * next >= budget);
                if !budget_nudged && (soon || tally.cost * 5.0 >= budget * 4.0) {
                    (budget_nudged, nudge_now) = (true, true);
                    self.events.emit(&OrkEvent::Warning {
                        code: "cost_budget".into(),
                        message: format!(
                            "${:.4} of ${budget} spent: the grunt is told to finish",
                            tally.cost
                        ),
                    });
                }
            }
            // Some servers say `tool_calls` when the limit cut the call itself, and hand over what's
            // left of it (`{}`): the tokens tell.
            let limit = max_tokens;
            let cut_off = reply.finish_reason.as_deref() == Some("length")
                || reply.tokens_out >= u64::from(limit);
            was_cut = cut_off;
            ever_cut |= cut_off;
            if cut_off {
                self.events.emit(&OrkEvent::Warning {
                    code: "reply_cut".into(),
                    message: format!("the reply hit max_tokens ({limit})"),
                });
            }

            // The assistant message goes in before the results: each result answers a call in it.
            self.push(&mut messages, turn, reply.to_message());

            // With only finish left, some models still call what their history is full of, or think
            // until the reply is cut off. A few such turns don't count: the work is done by now.
            let hands_in = reply
                .tool_calls
                .iter()
                .any(|c| c.name == Tool::Finish.name());
            if finish_only && !hands_in && late < MAX_LATE {
                late += 1;
                self.settings.extra_turns += 1;
            }

            if reply.tool_calls.is_empty() {
                // An answer in a set form, written out instead of handed in: it's the answer all
                // the same. A reviewer did that twice, was told to use a tool, and then called
                // finish without it (v0.9 T05).
                if order.answer.is_some()
                    && let Some(text) = reply.content.as_deref()
                    && crate::answer::holds_one(text)
                {
                    let finish = FinishCall {
                        turn,
                        summary: text.to_string(),
                        open_questions: Vec::new(),
                    };
                    self.events.emit(&OrkEvent::Finish {
                        turn,
                        summary: finish.summary.clone(),
                    });
                    let handed_in = Instant::now();
                    let Some(verdict) = judged(on_finish, &finish, &ctx.cancel).await else {
                        return tally.end(LoopEnd::Error, "cancelled");
                    };
                    match verdict {
                        FinishVerdict::Accept => return tally.finished(finish),
                        FinishVerdict::Reject(feedback) => {
                            self.push(&mut messages, turn, WireMessage::user(feedback));
                        }
                        FinishVerdict::RejectWithExtra(feedback, extra) => {
                            self.add_turns(extra);
                            // The time a second model took to read it isn't this one's.
                            deadline += handed_in.elapsed();
                            self.push(&mut messages, turn, WireMessage::user(feedback));
                        }
                    }
                    continue;
                }
                if cut_off {
                    // Not the model's fault in the same way: tell it why, don't count it.
                    self.push(&mut messages, turn, WireMessage::user(NUDGE_CUT_OFF));
                    continue;
                }
                if let Some(reason) = guards.text_reply() {
                    return tally.end(LoopEnd::GaveUp, reason);
                }
                self.push(&mut messages, turn, WireMessage::user(NUDGE_NO_TOOLS));
                continue;
            }
            guards.tool_reply();

            // Every call gets its own tool message, tied by id, before the next request.
            for call in &reply.tool_calls {
                if finish_only && call.name != Tool::Finish.name() {
                    self.emit_tool(turn, &call.name, &call.arguments, false, 0, FINISH_ONLY);
                    self.push(
                        &mut messages,
                        turn,
                        WireMessage::tool(&call.id, FINISH_ONLY),
                    );
                    continue;
                }
                if call.name == Tool::Finish.name() {
                    let finish = match args::validate(
                        &call.arguments,
                        &self.tools.finish_schema().parameters,
                    ) {
                        Ok(args) => finish_call(turn, &args),
                        Err(problem) => {
                            let problem = explain(problem, cut_off, limit);
                            self.emit_tool(turn, &call.name, &call.arguments, false, 0, &problem);
                            self.push(&mut messages, turn, WireMessage::tool(&call.id, problem));
                            if let Some(reason) = guards.malformed_call() {
                                return tally.end(LoopEnd::GaveUp, reason);
                            }
                            continue;
                        }
                    };
                    // The form's judge says what's missing from the answer, so a call without one
                    // isn't malformed here.
                    self.events.emit(&OrkEvent::Finish {
                        turn,
                        summary: finish.summary.clone(),
                    });
                    let handed_in = Instant::now();
                    let Some(verdict) = judged(on_finish, &finish, &ctx.cancel).await else {
                        return tally.end(LoopEnd::Error, "cancelled");
                    };
                    match verdict {
                        FinishVerdict::Accept => {
                            self.push(&mut messages, turn, WireMessage::tool(&call.id, "accepted"));
                            return tally.finished(finish);
                        }
                        FinishVerdict::Reject(feedback) => {
                            self.push(&mut messages, turn, WireMessage::tool(&call.id, feedback));
                        }
                        FinishVerdict::RejectWithExtra(feedback, extra) => {
                            self.add_turns(extra);
                            // The time a second model took to read it isn't this one's.
                            deadline += handed_in.elapsed();
                            self.push(&mut messages, turn, WireMessage::tool(&call.id, feedback));
                        }
                    }
                    continue;
                }

                // A question for the chief: the job stops here and waits. The call's result is the
                // answer, added when the conversation goes on (`Resume`).
                if call.name == Tool::Ask.name() && self.tools.get(&call.name).is_some() {
                    match args::validate(&call.arguments, &Tool::Ask.schema().parameters) {
                        Ok(args) => {
                            let question = args["question"].as_str().unwrap_or_default().trim();
                            self.emit_tool(turn, &call.name, &call.arguments, true, 0, "asked");
                            self.events.emit(&OrkEvent::Asked {
                                question: question.to_string(),
                            });
                            return tally.waiting(question);
                        }
                        Err(problem) => {
                            let problem = explain(problem, cut_off, limit);
                            self.emit_tool(turn, &call.name, &call.arguments, false, 0, &problem);
                            self.push(&mut messages, turn, WireMessage::tool(&call.id, problem));
                            if let Some(reason) = guards.malformed_call() {
                                return tally.end(LoopEnd::GaveUp, reason);
                            }
                            continue;
                        }
                    }
                }

                // Malformed (unknown tool, arguments that don't fit): the error, with the schema,
                // is the result. A streak of them ends the run.
                let (tool, args) = match self.tools.prepare(&call.name, &call.arguments) {
                    Ok(prepared) => prepared,
                    Err(problem) => {
                        let problem = explain(problem, cut_off, limit);
                        self.emit_tool(turn, &call.name, &call.arguments, false, 0, &problem);
                        self.push(&mut messages, turn, WireMessage::tool(&call.id, problem));
                        if let Some(reason) = guards.malformed_call() {
                            return tally.end(LoopEnd::GaveUp, reason);
                        }
                        continue;
                    }
                };
                // The tool by our name: the model may have used another harness's.
                let name = tool.name();
                let repeat = guards.good_call(name, &args);
                let circle = guards.circle(name, &args);
                if circle == Circle::Nudge {
                    circling_now = true;
                    self.events.emit(&OrkEvent::Warning {
                        code: "circling".into(),
                        message: format!(
                            "the grunt repeated {} calls since it last changed a file: it's told to write",
                            guards::CIRCLE_NUDGE
                        ),
                    });
                }
                if tool.changes_a_file() {
                    wrote = true;
                }
                // A read of a file whose output was stubbed: after the second one, nudge once.
                if name == "read_file"
                    && let Some(path) = args["path"].as_str()
                    && stubbed_paths.contains(path)
                {
                    rereads += 1;
                    if rereads >= 2 && !reread_nudged {
                        reread_nudged = true;
                        reread_now = true;
                        self.events.emit(&OrkEvent::Warning {
                            code: "reread_nudge".into(),
                            message: format!(
                                "the grunt read {path} again after its output was trimmed: it's told to write"
                            ),
                        });
                    }
                }

                let started = std::time::Instant::now();
                let result = tokio::select! {
                    biased;
                    _ = ctx.cancel.cancelled() => return tally.end(LoopEnd::Error, "cancelled"),
                    _ = tokio::time::sleep_until(deadline) => return tally.end(LoopEnd::GaveUp, "max_minutes"),
                    result = tool.run(&args, ctx) => result,
                };
                let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                self.emit_tool(turn, name, &args.to_string(), result.ok, ms, &result.output);
                // Long outputs (a test run) would flood the context: keep the head and the tail.
                let mut content = head_tail(&result.output, HEAD_TAIL_MAX);
                if let Some(note) = args::ignored(&args, &tool.schema().parameters) {
                    content = format!("{note}\n{content}");
                }
                if repeat != Repeat::New {
                    content = format!("{REPEAT_NOTE}\n{content}");
                }
                self.push(&mut messages, turn, WireMessage::tool(&call.id, content));
                if repeat == Repeat::GiveUp {
                    return tally.end(LoopEnd::GaveUp, "repeating");
                }
                if circle == Circle::GiveUp {
                    let ident = guards::circle_ident(name, &args);
                    return tally.end(LoopEnd::GaveUp, format!("circling: {ident}"));
                }
                if tool.changes_a_file() && result.ok {
                    guards.reset_circles();
                    circling_now = false;
                }
            }
            if cut_off {
                self.push(&mut messages, turn, WireMessage::user(NUDGE_CUT_OFF));
            }
        }
        tally.end(LoopEnd::GaveUp, "max_turns")
    }

    /// Appends a message to the conversation and the transcript.
    fn push(&self, messages: &mut Vec<WireMessage>, turn: u32, message: WireMessage) {
        self.transcript.message(turn, &message);
        messages.push(message);
    }

    fn record_reply(&self, turn: u32, reply: &ModelReply, tally: &mut Tally) {
        tally.tokens_in += reply.tokens_in;
        tally.tokens_out += reply.tokens_out;
        tally.cost += reply.cost.unwrap_or(0.0);
        self.events.emit(&OrkEvent::Call {
            turn,
            model: self.model.model().to_string(),
            server: self.model.server_name().to_string(),
            tokens_in: reply.tokens_in,
            tokens_out: reply.tokens_out,
            seconds: reply.seconds,
            tokens_per_second: reply.tokens_per_second,
            cost: reply.cost,
        });
        for code in &reply.warnings {
            self.events.emit(&OrkEvent::Warning {
                code: code.clone(),
                message: warning_message(code),
            });
        }
        self.transcript.meta(turn, reply);
    }

    fn emit_tool(&self, turn: u32, name: &str, arguments: &str, ok: bool, ms: u64, output: &str) {
        let error = (!ok).then(|| {
            output
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect()
        });
        self.events.emit(&OrkEvent::Tool {
            turn,
            name: name.to_string(),
            args: short_args(arguments),
            ok,
            ms,
            error,
        });
    }
}

/// What's wrong with a call's arguments. When its reply hit the limit, that's why: said first, or the
/// model sends the same long reply again.
fn explain(problem: String, cut_off: bool, limit: u32) -> String {
    if cut_off {
        format!(
            "Your reply hit its limit of {limit} tokens, thinking included, and this call was cut off. \
             Think less this time and write less: shorter texts, or several smaller calls.\n{problem}"
        )
    } else {
        problem
    }
}

/// The `finish` call as the judges read it: the `answer` object (or a string that parses as one)
/// goes into the summary as one ```json block, after the summary's words and an empty line. So
/// `answer::split`, the transcripts and every judge stay as they were, and an answer written into
/// `summary` still counts.
fn finish_call(turn: u32, args: &Value) -> FinishCall {
    let summary = args["summary"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    let open_questions = args["open_questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect();
    let answer = match &args["answer"] {
        Value::Object(_) => Some(args["answer"].to_string()),
        Value::String(text) if serde_json::from_str::<Value>(text).is_ok() => Some(text.clone()),
        _ => None,
    };
    let summary = match &answer {
        Some(answer) => {
            let block = format!("```json\n{answer}\n```");
            if summary.is_empty() {
                block
            } else {
                format!("{summary}\n\n{block}")
            }
        }
        None => summary,
    };
    FinishCall {
        turn,
        summary,
        open_questions,
    }
}

#[derive(Default)]
struct Tally {
    turns: u32,
    tokens_in: u64,
    tokens_out: u64,
    cost: f64,
}

impl Tally {
    fn end(&self, end: LoopEnd, reason: impl Into<String>) -> LoopOutcome {
        LoopOutcome {
            end,
            summary: None,
            open_questions: Vec::new(),
            reason: Some(reason.into()),
            turns: self.turns,
            tokens_in: self.tokens_in,
            tokens_out: self.tokens_out,
        }
    }

    fn waiting(&self, question: &str) -> LoopOutcome {
        LoopOutcome {
            end: LoopEnd::Waiting,
            summary: None,
            open_questions: vec![question.to_string()],
            reason: Some("asked".into()),
            turns: self.turns,
            tokens_in: self.tokens_in,
            tokens_out: self.tokens_out,
        }
    }

    fn finished(&self, call: FinishCall) -> LoopOutcome {
        LoopOutcome {
            end: LoopEnd::Finished,
            summary: Some(call.summary),
            open_questions: call.open_questions,
            reason: None,
            turns: self.turns,
            tokens_in: self.tokens_in,
            tokens_out: self.tokens_out,
        }
    }
}

/// The tool calls of the last assistant message that have no result yet: `(id, name)`.
fn unanswered_calls(messages: &[WireMessage]) -> Vec<(String, String)> {
    let Some(at) = messages.iter().rposition(|m| m.role == "assistant") else {
        return Vec::new();
    };
    let answered: HashSet<&str> = messages[at + 1..]
        .iter()
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    messages[at]
        .tool_calls
        .iter()
        .flatten()
        .filter(|call| !answered.contains(call.id.as_str()))
        .map(|call| (call.id.clone(), call.function.name.clone()))
        .collect()
}

fn warning_message(code: &str) -> String {
    match code {
        "think_stripped" => "removed a <think> block from the reply".into(),
        "tool_calls_in_content" => {
            "the reply wrote its tool calls into the text; recovered them".into()
        }
        other => other.into(),
    }
}

/// The arguments for a `tool` event: strings over 200 chars become `"<N chars>"`, so a written
/// file doesn't end up in the event stream.
pub fn short_args(arguments: &str) -> Option<Value> {
    let Ok(mut value) = serde_json::from_str::<Value>(arguments) else {
        let shown: String = arguments.chars().take(200).collect();
        return Some(json!(shown));
    };
    fn shorten(value: &mut Value) {
        match value {
            Value::String(text) if text.chars().count() > 200 => {
                *value = json!(format!("<{} chars>", text.chars().count()));
            }
            Value::Array(items) => items.iter_mut().for_each(shorten),
            Value::Object(fields) => fields.values_mut().for_each(shorten),
            _ => {}
        }
    }
    shorten(&mut value);
    Some(value)
}
