//! Criticisms (v0.9 T06): a second model reads a plan before coding agents work from it.
//!
//! - **A finding is an opinion.** It holds nothing up and changes nothing: the report keeps it,
//!   and whoever reads the plan decides. A verifier's failing test is proof and holds an order
//!   (src/verify.rs).
//! - **No findings and no answer are two different things.** An answered criticism says what it
//!   checked, with or without findings; one that gave up says why there's none.
//! - **The plan is the only thing it reads.** A finding names an order of the plan, or `plan`
//!   itself, so a finding about an order that isn't there goes back to the model.
//! - **Several read it side by side** (v0.9.7), as many as the model's server takes at once: one looks at
//!   how the orders fit together, the others at an order or a few each, with the files it names in front of
//!   them. One reader of everything took four to ten minutes; this takes about one, and finds more, since
//!   each has less to keep in mind.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::answer::{AnswerForm, MAX_TRIES};
use crate::orders::{Form, Order, OrderMode};

/// At most this many findings in one answer: the most serious ones.
pub const MAX_FINDINGS: usize = 6;

/// The smallest valid answer, on one line: what the model is shown when it called `finish`
/// without one.
pub const EXAMPLE: &str = r#"{"findings": [], "checked": "what you looked at"}"#;

/// What the model is told when its `finish` had no `answer`.
fn no_answer() -> String {
    crate::answer::missing_answer(EXAMPLE, true)
}

/// The JSON schema of `answer` for a criticism job: the shape only, since [`Critic`] says what's
/// missing.
pub fn schema() -> Value {
    serde_json::json!({
        "type": "object",
        "description": "What's wrong with the plan, and what you looked at",
        "properties": {
            "findings": {
                "type": "array",
                "description": "At most six, the most serious first; empty when nothing's wrong",
                "items": {
                    "type": "object",
                    "properties": {
                        "order": { "type": "string", "description": "An order's id, or `plan` for the plan itself" },
                        "what": { "type": "string", "description": "What's wrong" },
                        "fix": { "type": "string", "description": "What to change in the plan" }
                    },
                    "required": ["order", "what", "fix"]
                }
            },
            "checked": {
                "type": "string",
                "description": "What you looked at, and what you couldn't check"
            }
        },
        "required": ["findings", "checked"]
    })
}

/// One thing wrong with a plan: the order it's in, what's wrong, and what to change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftFinding {
    /// An order's id, or `plan` for the plan itself.
    pub order: String,
    /// What's wrong.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
    /// What to change in the plan.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fix: String,
}

/// The `on_finish` of a criticism: a `finish` is accepted when every finding checks out.
pub struct Critic {
    /// The plan's order ids: what a finding may name, besides `plan`. Empty: any id will do.
    pub ids: Vec<String>,
    /// The findings of the last try that checked out; in the report.
    pub findings: Vec<DraftFinding>,
    /// What the model looked at, and what it couldn't check; the report's summary.
    pub checked: String,
}

impl Critic {
    /// Every problem with the answer in `text`, at once, each naming its finding.
    fn check(&mut self, text: &str) -> Vec<String> {
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => return vec![format!("the answer isn't JSON: {err}")],
        };
        let Some(object) = value.as_object() else {
            return vec![
                "the answer isn't an object: { \"findings\": [ … ], \"checked\": \"…\" }"
                    .to_string(),
            ];
        };
        let mut problems = Vec::new();
        let checked = object
            .get("checked")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if checked.is_empty() {
            problems.push(
                "checked: required: a sentence or two on what you looked at, and what you couldn't \
                 check"
                    .into(),
            );
        }
        self.checked = checked;
        let empty = Vec::new();
        let raw = match object.get("findings") {
            Some(Value::Array(items)) => items,
            Some(_) => {
                problems.push("findings: must be a list".to_string());
                &empty
            }
            None => {
                problems.push("findings: required: a list, empty when nothing's wrong".to_string());
                &empty
            }
        };
        if raw.len() > MAX_FINDINGS {
            problems.push(format!(
                "findings: {} findings, at most {MAX_FINDINGS}: keep the six that matter most",
                raw.len()
            ));
        }
        for (i, item) in raw.iter().enumerate() {
            let finding: DraftFinding = match serde_json::from_value(item.clone()) {
                Ok(finding) => finding,
                Err(err) => {
                    problems.push(format!("findings[{i}]: not a finding: {err}"));
                    continue;
                }
            };
            let label = format!("findings[{i}] {}", finding.order);
            let mut bad = |problem: String| problems.push(format!("{label}: {problem}"));
            let mut ok = true;
            let order = finding.order.trim();
            if order.is_empty() {
                bad("order: required: an order's id, or `plan`".to_string());
                ok = false;
            } else if !self.ids.is_empty()
                && order != "plan"
                && !self.ids.iter().any(|id| id == order)
            {
                bad(format!(
                    "order: not an order of the plan: {}",
                    self.ids.join(", ")
                ));
                ok = false;
            }
            if finding.what.trim().is_empty() {
                bad("what: required: what's wrong".to_string());
                ok = false;
            }
            if finding.fix.trim().is_empty() {
                bad("fix: required: what to change in the plan".to_string());
                ok = false;
            }
            if ok {
                self.findings.push(DraftFinding {
                    order: order.to_string(),
                    ..finding
                });
            }
        }
        problems
    }
}

impl AnswerForm for Critic {
    fn problems(&mut self, given: Option<&str>) -> Vec<String> {
        self.findings.clear();
        self.checked.clear();
        match given {
            Some(text) => self.check(text),
            None => vec![no_answer()],
        }
    }

    fn again(&self, problems: &[String], tries: u32) -> String {
        format!(
            "The findings have problems (try {tries} of {MAX_TRIES}):\n- {}\nFix all of them, then \
             call finish again with the whole answer.",
            problems.join("\n- ")
        )
    }

    fn gave_up(&self, tries: u32) -> String {
        format!("no valid findings in {tries} tries")
    }

    /// A finding that checks out is worth having without the one that doesn't.
    fn settle(&mut self, problems: &[String]) -> bool {
        if self.findings.is_empty() || self.checked.is_empty() {
            return false;
        }
        self.findings.truncate(MAX_FINDINGS);
        self.checked
            .push_str(&format!("\n(left out: {})", problems.join("; ")));
        true
    }
}

/// The ids of the plan in `context` (the ```toml block [`critic_order`] put there), or none when
/// there's no plan to read.
pub fn ids_in(context: &str) -> Vec<String> {
    let Some(text) = toml_block(context) else {
        return Vec::new();
    };
    let Ok(file) = crate::plan_file::PlanFile::parse(text, crate::plan_file::Format::Toml) else {
        return Vec::new();
    };
    file.to_json()
        .get("orders")
        .and_then(Value::as_array)
        .map(|orders| {
            orders
                .iter()
                .filter_map(|order| order.get("id")?.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The text of the first ```toml block in `context`.
fn toml_block(context: &str) -> Option<&str> {
    let start = context.find("```toml\n")? + "```toml\n".len();
    let rest = &context[start..];
    let end = rest.find("\n```")?;
    Some(&rest[..end])
}

/// What the drafter is told of the findings. They're opinions: it has read the code too.
pub fn sent_back(findings: &[DraftFinding]) -> String {
    let mut text =
        "The plan is valid. A second model read it against the code and says:\n".to_string();
    for (i, finding) in findings.iter().enumerate() {
        let DraftFinding { order, what, fix } = finding;
        text += &format!("{}. order {order}: {what}\n   fix: {fix}\n", i + 1);
    }
    text + "Fix the ones that are right. Leave the ones that aren't, and say in the summary which and \
            why. Then "
        + crate::draft::HOW_TO_CHANGE
        + "."
}

/// How long the critic's job may wait for a slot on its server: the drafter holds one while it waits,
/// so on a server with a single slot the critic would never get it.
const MAX_QUEUED: std::time::Duration = std::time::Duration::from_secs(120);

/// Waits for the critic's job to end, looking every second. When `cancel` fires, or no slot comes
/// free, the job is cancelled too. Its own `max_minutes` bounds the rest.
pub async fn wait_for(
    store: &crate::jobs::JobStore,
    id: &str,
    cancel: &tokio_util::sync::CancellationToken,
) -> anyhow::Result<crate::jobs::JobState> {
    let mut queued_since: Option<std::time::Instant> = None;
    let mut id = id.to_string();
    loop {
        let state = store.load(&id)?;
        if !state.status.is_live() {
            // Moved to another model: that one's answer counts.
            let (last, _) = store.last_rung(&id)?;
            if last != id {
                id = last;
                continue;
            }
            return Ok(state);
        }
        // Only the wait for a slot counts, not the setup of its worktree before it.
        match queued_since {
            _ if !waits_for_a_slot(store, &id) => queued_since = None,
            None => queued_since = Some(std::time::Instant::now()),
            Some(since) if since.elapsed() >= MAX_QUEUED => {
                let _ = store.request_cancel(&id);
                anyhow::bail!("no free slot for a second model");
            }
            Some(_) => {}
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = store.request_cancel(&id);
                anyhow::bail!("cancelled");
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
        }
    }
}

/// Whether the last thing the job said is that it's queued for its server.
fn waits_for_a_slot(store: &crate::jobs::JobStore, id: &str) -> bool {
    let log = std::fs::read_to_string(store.paths(id).events).unwrap_or_default();
    log.lines()
        .last()
        .and_then(crate::events::EventLine::parse)
        .is_some_and(|line| matches!(line.event, crate::events::OrkEvent::Queued { .. }))
}

/// At most so many readers of one draft at once.
pub const MAX_READERS: usize = 8;
/// What a reader has to be allowed to spend, in dollars, to get anywhere: with less, there are fewer.
pub const LEAST_COST: f64 = 0.02;
/// What's put in front of a reader at most: so many files, up to this many bytes each, and together. A local model
/// takes them in at a thousand or two tokens a second, for all its readers together: 160,000 bytes each cost it a
/// minute before the first word. It reads the part of a longer file that it needs.
const MAX_FILES: usize = 12;
const FILE_BYTES: u64 = 30_000;
const FILES_BYTES: u64 = 60_000;

/// What one reader of a draft looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// All of it: the only reader.
    Whole,
    /// How the orders fit together: others have the orders.
    Together,
    /// These orders, each by itself.
    Orders(Vec<String>),
}

impl Part {
    /// What it looks at, for people.
    pub fn name(&self) -> String {
        match self {
            Part::Whole => "the plan".into(),
            Part::Together => "how the orders fit together".into(),
            Part::Orders(ids) => ids.join(", "),
        }
    }

    fn goal(&self) -> String {
        match self {
            Part::Whole => "Find what's wrong with a plan before coding agents work from it.".into(),
            Part::Together => "Find what's wrong with a plan before coding agents work from it. Each order is \
                 checked by someone else: look at how they fit together. Is there by then what one needs from \
                 another, under the same name and in the same form? Do two contradict each other? Is everything \
                 in `notes` done by some order, and does the whole do what was asked for?"
                .into(),
            Part::Orders(ids) => {
                let named: Vec<String> = ids.iter().map(|id| format!("`{id}`")).collect();
                format!(
                    "Find what's wrong with part of a plan before coding agents work from it: {} {}. The others \
                     are checked by someone else; read them for what they share with yours. The files yours \
                     names are below: read others only to settle something. Only what would make an order fail \
                     or build the wrong thing: at most {} findings.",
                    if ids.len() == 1 { "the order" } else { "the orders" },
                    named.join(", "),
                    // Never more than the form takes ([`MAX_FINDINGS`]).
                    if ids.len() == 1 { "four" } else { "six" },
                )
            }
        }
    }
}

/// The plan shared out to at most `readers`: one for the whole of it, the others an order or a few each. With
/// one reader, or one order, there's nothing to share out.
pub fn parts(ids: &[String], readers: usize) -> Vec<Part> {
    if readers < 2 || ids.len() < 2 {
        return vec![Part::Whole];
    }
    let shares = (readers.min(MAX_READERS) - 1).min(ids.len());
    let mut orders = vec![Vec::new(); shares];
    for (i, id) in ids.iter().enumerate() {
        orders[i % shares].push(id.clone());
    }
    std::iter::once(Part::Together)
        .chain(orders.into_iter().map(Part::Orders))
        .collect()
}

/// The ids of a plan's orders.
pub fn ids_of(plan_toml: &str) -> Vec<String> {
    let orders = orders_of(plan_toml);
    let ids = orders.iter().filter_map(|order| order.get("id")?.as_str());
    ids.map(str::to_string).collect()
}

/// The files `part` names, for its first message: what its orders may change, then what they're shown.
/// `size` says how long those are that are there: the others are globs, or not written yet.
pub fn files_of(plan_toml: &str, part: &Part, size: impl Fn(&str) -> Option<u64>) -> Vec<String> {
    let Part::Orders(ids) = part else {
        return Vec::new();
    };
    let mut files: Vec<String> = Vec::new();
    let mut left = FILES_BYTES;
    for key in ["write_scope", "paths"] {
        for order in orders_of(plan_toml) {
            let ours = (order.get("id").and_then(Value::as_str))
                .is_some_and(|id| ids.iter().any(|ours| ours == id));
            let named = order.get(key).and_then(Value::as_array).filter(|_| ours);
            for path in named.into_iter().flatten().filter_map(Value::as_str) {
                // A model wrote these: one that leads elsewhere isn't even looked up.
                let known = files.iter().any(|f| f == path);
                if files.len() == MAX_FILES || known || !crate::orders::stays_inside(path) {
                    continue;
                }
                if let Some(bytes) = size(path).filter(|bytes| *bytes <= FILE_BYTES.min(left)) {
                    left -= bytes;
                    files.push(path.to_string());
                }
            }
        }
    }
    files
}

/// A plan's orders with what they share folded in, or none when it can't be read.
fn orders_of(plan_toml: &str) -> Vec<Value> {
    let file = crate::plan_file::PlanFile::parse(plan_toml, crate::plan_file::Format::Toml);
    match file.map(|file| file.resolved()) {
        Ok(Value::Object(mut plan)) => match plan.remove("orders") {
            Some(Value::Array(orders)) => orders,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// A reader's order: read-only, its answer in the criticism form, the plan in its context as TOML, and its
/// part of it in the goal. `role` is the model that reads it, `paths` the files put in front of it.
pub fn critic_order(plan_toml: &str, role: &str, part: &Part, paths: Vec<String>) -> Order {
    let context = format!("The plan:\n```toml\n{}\n```\n", plan_toml.trim_end());
    // Half of the minutes are for looking things up, the others for the answer (`LoopSettings::answer_time`).
    let (turns, minutes) = match part {
        Part::Whole => (16, 5),
        Part::Together => (12, 4),
        Part::Orders(_) => (10, 4),
    };
    Order {
        goal: part.goal(),
        context: Some(context),
        paths,
        mode: OrderMode::Readonly,
        answer: Some(Form::Criticism),
        kind: Some("investigate".into()),
        role: Some(role.to_string()),
        ask: Some(false),
        max_turns: Some(turns),
        max_minutes: Some(minutes),
        ..Order::default()
    }
}
