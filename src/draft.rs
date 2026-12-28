//! Drafts (v0.7 T01): a model writes the plan. `ork plan draft` runs a read-only order with
//! `answer: "plan"` through the same loop as any other job. Two things differ: the first message says
//! what a plan is (`prompts::draft_brief`), and `finish` is judged by a [`Drafter`] instead of the
//! checks.
//!
//! - **The same loop, another judge.** The loop asks its [`FinishHandler`] "accepted, or rejected
//!   with what feedback?" and knows nothing more. A code order's handler runs commands; this one
//!   validates a plan. Tools, budgets, nudges, routing and the transcript come for free.
//! - **Problems go back into the conversation**, not into a new job: the model still has the files
//!   it read and the draft it wrote, so a fix costs one reply instead of a second exploration.
//! - **A draft never runs itself.** Validation proves the plan's form (its ids, needs, commands and
//!   paths), not that the split is right or that a test asks for the right thing. Someone reads it
//!   first; `ork plan run FILE` is a second command on purpose.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::answer::{AnswerForm, MAX_TRIES};
use crate::config::OrkConfig;
use crate::env::Env;
use crate::events::{EventSink, OrkEvent};
use crate::jobs::write_atomic;
use crate::plan_file::{Format, PlanFile};
use crate::plans;
use crate::process::CommandPolicy;

/// The smallest valid plan, on one line: what the model is shown when it called `finish` without
/// an `answer`.
pub const EXAMPLE: &str = r#"{"orders": [{"id": "one", "goal": "what to do, and what done looks like", "write_scope": ["src/a.rs"], "checks": ["an allowed command that proves it"]}]}"#;

/// What the model is told when its `finish` had no `answer`.
fn no_plan() -> String {
    crate::answer::missing_answer(EXAMPLE, false)
}

/// An order's fields as the schema has them.
///
/// Many servers hold a model to the schema word by word: the required fields first, then the others, each
/// at its place in the order given here. So the order is the one to think in, every field a draft may use is
/// in it, and there are no others. With `needs` optional and others allowed, a model that came to it late
/// could only write `needs_`, three times out of three (v0.9.7).
fn order_schema(required: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "maxLength": 32, "description": "Lower-case letters, digits and `-`" },
            "kind": { "type": "string", "maxLength": 12, "description": "feature, fix, test, refactor, docs or chore" },
            "needs": {
                "type": "array",
                "items": { "type": "string", "maxLength": 32 },
                "description": "Ids of orders that must be merged first; empty when it needs none"
            },
            "each": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Only for the same work on many files: those files, and {each.file} or {each.name} in the other fields"
            },
            "goal": { "type": "string", "description": "What to do, and what done looks like" },
            "context": { "type": "string", "description": "What only this order needs to know" },
            "paths": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Files to show the agent at the start"
            },
            "write_scope": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Globs from the repository's root: the only files the agent may change"
            },
            "checks": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Commands that prove it"
            },
            "covers": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Only for tests of code that's there: the files they're for"
            },
            "role": { "type": "string", "description": "Who does it, only when you were told" },
            "max_cost": { "type": "number", "description": "What it may cost in dollars, only when you were told" },
            "review": review_schema()
        },
        "additionalProperties": false,
        "required": required
    })
}

fn review_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "Who reviews it, only when you were told",
        "properties": {
            "role": { "type": "string" },
            "prove": { "type": "boolean", "description": "Only when it's mentioned" }
        },
        "additionalProperties": false
    })
}

/// The JSON schema of `answer` for a draft job: the shape, since ork checks the rest. Either a whole plan or,
/// once there is one, its `changes`.
pub fn schema() -> serde_json::Value {
    let mut whole = plan_schema(&["id", "needs", "goal", "write_scope", "checks"]);
    let mut changes = plan_schema(&["id"]);
    changes["description"] =
        "Only once you've handed in a plan: what's different now, instead of the whole \
                              plan again. What you leave out stays as it is"
            .into();
    changes["properties"]["orders"]["description"] =
        "The orders that change, each with its `id` and the fields that change, and new ones in full".into();
    changes["properties"]["drop"] = serde_json::json!({
        "type": "array",
        "items": { "type": "string", "maxLength": 32 },
        "description": "Ids of orders to take out"
    });
    whole["properties"]["changes"] = changes;
    whole
}

/// A plan's fields; its orders have to have `required`.
fn plan_schema(required: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "The plan: a set of orders for coding agents. ork checks the rest of it.",
        "properties": {
            // Short: a model that had nothing else left to write once wrote on in here until it was cut off.
            "name": { "type": "string", "maxLength": 60, "description": "A short name" },
            "checks": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Commands to run after each merge"
            },
            "max_parallel": {
                "type": "integer",
                "minimum": 1,
                "description": "How many orders may run at once; leave out for no limit"
            },
            "context": {
                "type": "string",
                "description": "What every order needs to know: names, signatures, conventions"
            },
            "defaults": {
                "type": "object",
                "description": "Fields that are the same for the orders: kind, paths, checks; and role, max_cost and review, only when what's decided names them",
                "properties": {
                    "kind": { "type": "string", "maxLength": 12 },
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "checks": { "type": "array", "items": { "type": "string" } },
                    "role": { "type": "string" },
                    "max_cost": { "type": "number" },
                    "review": review_schema()
                },
                "additionalProperties": false
            },
            "orders": {
                "type": "array",
                "description": "The orders, each doing one thing",
                "items": order_schema(required)
            },
            "assumed": {
                "type": "array",
                "items": { "type": "string" },
                "description": "What you settled yourself: where the goal or what's decided could be read two ways, or the code contradicts it (with path:line). What you chose, one line each. Whoever asked reads them; nothing waits for them"
            }
        }
    })
}

/// How a plan that was handed in once is changed: said whenever ork sends one back. Writing a whole plan
/// again for one wrong word took a minute or two, and was done up to three times a draft (v0.9.7).
pub const HOW_TO_CHANGE: &str = "call finish again with only what changes: `answer` = {\"changes\": {\"orders\": \
     [{\"id\": \"an-order\", \"write_scope\": [\"its new value\"]}]}}. A field you give replaces the old one whole, one \
     you leave out stays, `null` takes it away; an order with a new id is added, and `drop` has the ids of \
     orders to take out. With nothing to change it's empty. When most of it changes, hand in the whole plan";

/// `plan` with `changes` laid over it: the plan's own fields, then the orders by their id. An error is what's
/// wrong with the changes themselves; whether the plan still holds is checked afterwards.
pub fn change(plan: &Value, changes: &Value) -> Result<Value, Vec<String>> {
    let mut problems = Vec::new();
    let (mut plan, Some(fields)) = (plan.clone(), changes.as_object()) else {
        return Err(vec!["changes: must be an object".into()]);
    };
    for (key, value) in fields {
        match key.as_str() {
            // Not dropped without a word.
            "orders" | "drop" if !value.is_array() && !value.is_null() => {
                problems.push(format!("changes.{key}: must be a list"));
            }
            "orders" | "drop" => {}
            _ => lay_over(&mut plan[key.as_str()], value),
        }
    }
    let mut orders = plan["orders"].as_array().cloned().unwrap_or_default();
    let has = |order: &Value, id: &Value| order.get("id") == Some(id);
    for id in changes["drop"].as_array().into_iter().flatten() {
        let before = orders.len();
        orders.retain(|order| !has(order, id));
        if orders.len() == before {
            problems.push(format!("changes.drop: there's no order {id}"));
        }
    }
    for (i, order) in (changes["orders"].as_array().into_iter().flatten()).enumerate() {
        let Some(id) = order.get("id").filter(|id| id.is_string()) else {
            problems.push(format!(
                "changes.orders[{i}]: which order? It needs its `id`"
            ));
            continue;
        };
        match orders.iter_mut().find(|old| has(old, id)) {
            Some(old) => lay_over(old, order),
            None => {
                let mut new = Value::Null;
                lay_over(&mut new, order);
                orders.push(new);
            }
        }
    }
    plan["orders"] = Value::Array(orders);
    // A field that was `null` in the changes and isn't in the plan either.
    if let Some(fields) = plan.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    if problems.is_empty() {
        Ok(plan)
    } else {
        Err(problems)
    }
}

/// `new` over `old`: an object field by field, where `null` takes one away; anything else replaces it.
fn lay_over(old: &mut Value, new: &Value) {
    let Some(fields) = new.as_object() else {
        *old = new.clone();
        return;
    };
    if !old.is_object() {
        *old = Value::Object(Default::default());
    }
    if let Some(old) = old.as_object_mut() {
        for (key, value) in fields {
            if value.is_null() {
                old.remove(key);
            } else {
                old.insert(key.clone(), value.clone());
            }
        }
    }
}

/// How often a drafter may look something up, ten files at a time if it likes. With 40 turns one had read all it needed
/// after 27 seconds, and went round for two minutes more before it wrote the plan (v0.9.7).
pub const MAX_TURNS: u32 = 16;
/// And how many more it gets once the plan was read by a second model.
pub const TURNS_AFTER_FINDINGS: u32 = 6;

/// Files a model has to read first anyway, when the project has them.
const RULES: [&str; 3] = ["AGENTS.md", "CLAUDE.md", "CONTRIBUTING.md"];
/// What's put in front of a drafter at most: files up to this many bytes each, and together. It reads the
/// part of a longer one that it needs.
const FILE_BYTES: u64 = 30_000;
const FILES_BYTES: u64 = 120_000;

/// The files to put in front of the drafter: the project's rules, and what `asked` names, by path or by a
/// name that only one file has. Each saves a turn of asking for it; a draft read for 10 to 30 turns.
pub fn named_files(
    asked: &str,
    files: &[String],
    size: impl Fn(&str) -> Option<u64>,
) -> Vec<String> {
    let name_of = |path: &'_ String| path.rsplit('/').next().unwrap_or(path).to_string();
    let mut called: HashMap<String, usize> = HashMap::new();
    for path in files {
        *called.entry(name_of(path)).or_default() += 1;
    }
    let mut found: Vec<(usize, &String)> = Vec::new();
    for path in files {
        let name = name_of(path);
        let enough = name.contains('.') && called[&name] == 1;
        let at = place_of(asked, path).or_else(|| enough.then(|| place_of(asked, &name)).flatten());
        found.extend(at.map(|at| (at, path)));
    }
    found.sort();
    let rules = RULES
        .iter()
        .filter_map(|rule| files.iter().find(|path| path == rule));
    let mut out: Vec<String> = Vec::new();
    let mut left = FILES_BYTES;
    for path in rules.chain(found.into_iter().map(|(_, path)| path)) {
        let Some(bytes) = size(path).filter(|bytes| *bytes <= FILE_BYTES.min(left)) else {
            continue;
        };
        if !out.contains(path) {
            left -= bytes;
            out.push(path.clone());
        }
    }
    out
}

/// What a draft job handed in last; in its report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// The plan's file, relative to the repo root; `None` when it never handed one in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// What's wrong with it; empty: `ork plan run` takes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// The second model's check (v0.9 T06); `None` when it never ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
    /// Roles the notes name that no field of the plan has (v0.9.7); empty when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// The second model's check of a draft (v0.9 T06).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    /// The critic's job.
    pub job: String,
    /// The model that checked it.
    pub model: String,
    /// What it found; empty when it found nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<crate::critic::DraftFinding>,
    /// Why there was no check (`--no-check`, or no other model in the pool); `None` when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<String>,
    /// All of its jobs, when several read the plan side by side (v0.9.7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<String>,
    /// The parts nobody read to the end, and why: `page: gave_up: max_minutes`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missed: Vec<String>,
}

/// Where job `id`'s draft goes, relative to the repo root.
pub fn file_for(id: &str) -> String {
    format!(".ork/drafts/{id}.toml")
}

/// What the drafter is told after someone's notes (`ork plan draft --from`).
const THIS_STANDS: &str = "This stands. Keep the pieces, their ids when they have one, and every \
     decision, also where you'd choose differently. Your part is what can be looked up: names and \
     signatures, line numbers, every file a change touches, the tests to add and what they expect, \
     the checks. Where the code contradicts a decision, keep the decision and say in `assumed` what \
     contradicts it, with path:line. Don't add pieces nobody asked for.";

const DECIDED: &str = "What's decided:\n";

/// A draft order's context when it's made from someone's notes.
pub fn context_of(notes: &str, context: Option<&str>) -> String {
    let before = match context.map(str::trim).filter(|c| !c.is_empty()) {
        Some(context) => format!("{context}\n\n"),
        None => String::new(),
    };
    format!("{before}{DECIDED}{}\n\n{THIS_STANDS}", notes.trim_end())
}

/// The notes in a context [`context_of`] made; `None` for any other.
pub fn notes_in(context: &str) -> Option<&str> {
    let before = context.trim_end().strip_suffix(THIS_STANDS)?;
    let at = before.find(DECIDED)?;
    Some(before[at + DECIDED.len()..].trim_end())
}

/// The file job `id`'s draft went to, relative to the repo root: its report's, else the default.
pub fn file_of(store: &crate::jobs::JobStore, id: &str) -> String {
    store
        .load_report(id)
        .ok()
        .flatten()
        .and_then(|report| report.draft)
        .and_then(|draft| draft.file)
        .unwrap_or_else(|| file_for(id))
}

/// The `on_finish` of a draft order: a `finish` is accepted when the plan in its summary validates.
/// The last draft allowed is accepted too, its problems kept for the report (as the checks do when
/// no repairs are left).
pub struct Drafter<'a> {
    pub job: &'a str,
    /// The repo root: the draft is written under its `.ork/`.
    pub repo: &'a Path,
    /// The job's worktree: the plan's `paths` are looked up in what the model read.
    pub worktree: &'a Path,
    pub policy: CommandPolicy,
    pub config: &'a OrkConfig,
    /// The environment the checks will run with.
    pub env: &'a Env,
    pub events: &'a dyn EventSink,
    /// What the draft was asked for: the order's goal, and after an empty line its notes.
    pub asked: String,
    /// The last plan it handed in. A later `finish` with no plan at all doesn't replace it.
    pub last: Option<Draft>,
    /// The critic's check, once it ran: the next draft keeps it, so the report says what was
    /// checked even when the plan was revised after the findings.
    pub checked: Option<Checked>,
    /// The draft's text as it was when the critic ran, kept so a revision that never hands in a
    /// valid plan again can fall back to it.
    pub kept: Option<String>,
    /// The draft's summary as it was when the critic ran, kept with it.
    pub kept_summary: Option<String>,
    /// The draft's open questions as they were when the critic ran, kept with it.
    pub kept_questions: Vec<String>,
    /// What it was told about a role it left out: once is enough, it may have a reason.
    pub reminder: Option<String>,
    /// The whole plan as it stands after what it handed in last: what `changes` are laid over.
    pub whole: Option<Value>,
}

/// Every role named in `plan`: the value of each `role`, wherever it stands.
fn roles_in(plan: &Value, found: &mut Vec<String>) {
    match plan {
        Value::Object(fields) => {
            for (name, value) in fields {
                match value {
                    Value::String(role) if name == "role" => found.push(role.clone()),
                    value => roles_in(value, found),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| roles_in(item, found)),
        _ => {}
    }
}

/// `a` and `b`, for a sentence.
pub fn in_words(roles: &[String]) -> String {
    let quoted: Vec<String> = roles.iter().map(|role| format!("`{role}`")).collect();
    quoted.join(" and ")
}

impl Drafter<'_> {
    /// Every problem with the plan in `text`, at once.
    fn check(&self, text: &str) -> Vec<String> {
        let file = match PlanFile::parse(text, Format::Json) {
            Ok(file) => file,
            Err(err) => return vec![format!("the plan {err}")],
        };
        match file.plan() {
            Ok(plan) => plans::validate(&plan, self.worktree, &self.policy, self.config, self.env),
            Err(problems) => problems,
        }
    }

    /// The roles its notes name that the valid plan `text` has in no field.
    fn left_out(&self, text: &str) -> Vec<String> {
        // Every key `role` of a valid plan is a place for one: an order's, a review's, a verifier's, in `defaults`
        // too. A name in some text (the plan's `name`) isn't.
        let mut given = Vec::new();
        roles_in(&serde_json::from_str(text).unwrap_or_default(), &mut given);
        let left_out = (self.config.roles.keys())
            .filter(|role| names(&self.asked, role) && !given.contains(*role));
        left_out.cloned().collect()
    }

    /// The reminder about `left_out`; `None` when there's nothing, or it had one. The brief alone isn't enough: one
    /// draft in three left a role out (2026-12-24).
    fn remind(&mut self, left_out: &[String]) -> Option<String> {
        if self.reminder.is_some() || left_out.is_empty() {
            return None;
        }
        self.reminder = Some(format!(
            "what's decided names {}, and the plan doesn't. If that's who does the work or reviews it, \
             put it into `defaults` (`role`, `review`), with the cost it may have (`max_cost`) if one is \
             given. If it's about something else, hand in the same plan again",
            in_words(left_out)
        ));
        self.reminder.clone()
    }

    /// Writes the draft, valid or not: a bad one may be a small edit away from a good one. A draft
    /// that isn't a plan file is kept as the model gave it, so the work isn't lost.
    fn write(&self, text: &str) -> anyhow::Result<String> {
        let (file, body) = match PlanFile::parse(text, Format::Json) {
            Ok(mut file) => {
                if !self.asked.is_empty() {
                    file.set_notes(&self.asked);
                }
                (file_for(self.job), file.to_toml())
            }
            Err(_) => (
                format!(".ork/drafts/{}.json", self.job),
                format!("{}\n", text.trim()),
            ),
        };
        let path: PathBuf = self.repo.join(&file);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_atomic(&path, body.as_bytes())?;
        Ok(file)
    }
}

impl Drafter<'_> {
    /// The whole plan that `given` stands for: itself, or the last one with its `changes`. An answer that
    /// isn't JSON is passed on as it is, for [`Self::check`] to say so.
    fn whole_of(&mut self, given: &str) -> Result<String, Vec<String>> {
        let Ok(value) = serde_json::from_str::<Value>(given) else {
            return Ok(given.to_string());
        };
        let changes = value.get("changes").filter(|changes| !changes.is_null());
        let whole = match (changes, value.get("orders"), &self.whole) {
            // Beside a whole plan it may be empty: some models fill in every field they're shown.
            (Some(changes), Some(_), _) if changes.as_object().is_none_or(|c| !c.is_empty()) => {
                return Err(vec![
                    "either the whole plan or its `changes`, not both".into(),
                ]);
            }
            (Some(_), None, None) => {
                return Err(vec![
                    "changes: there's no plan to change yet: hand in the whole plan".into(),
                ]);
            }
            // An empty one leaves the plan as it is: none of the findings was right.
            (Some(changes), None, Some(plan)) => change(plan, changes)?,
            _ => {
                let mut whole = value;
                if let Some(fields) = whole.as_object_mut() {
                    fields.remove("changes");
                }
                whole
            }
        };
        let text = whole.to_string();
        if whole.is_object() {
            self.whole = Some(whole);
        }
        Ok(text)
    }

    /// The last plan it handed in, whole, with the changes that came after it.
    pub fn handed_in(&self) -> Option<String> {
        self.whole.as_ref().map(Value::to_string)
    }
}

impl AnswerForm for Drafter<'_> {
    fn problems(&mut self, given: Option<&str>) -> Vec<String> {
        let given = match given.map(|text| self.whole_of(text)).transpose() {
            Ok(given) => given,
            // The plan is as it was, and the changes come back.
            Err(problems) => {
                if let Some(last) = &mut self.last {
                    last.problems = problems.clone();
                }
                self.events.emit(&OrkEvent::Draft {
                    job: self.job.to_string(),
                    ok: false,
                    problems: problems.clone(),
                });
                return problems;
            }
        };
        let problems = match given.as_deref() {
            Some(text) => {
                let problems = self.check(text);
                let file = match self.write(text) {
                    Ok(file) => Some(file),
                    Err(err) => {
                        self.events.emit(&OrkEvent::Warning {
                            code: "draft_not_written".into(),
                            message: format!("the draft couldn't be written: {err:#}"),
                        });
                        None
                    }
                };
                // Not one of the plan's problems: it's valid, and stays so when it's handed in again.
                let left_out = match problems.is_empty() {
                    true => self.left_out(text),
                    false => vec![],
                };
                let reminder = self.remind(&left_out);
                self.last = Some(Draft {
                    file,
                    problems: problems.clone(),
                    checked: self.checked.clone(),
                    left_out,
                });
                match reminder {
                    Some(reminder) => vec![reminder],
                    None => problems,
                }
            }
            None => {
                let problems = vec![no_plan()];
                self.last.get_or_insert_with(|| Draft {
                    file: None,
                    problems: problems.clone(),
                    checked: self.checked.clone(),
                    left_out: vec![],
                });
                problems
            }
        };
        self.events.emit(&OrkEvent::Draft {
            job: self.job.to_string(),
            ok: problems.is_empty(),
            problems: problems.clone(),
        });
        problems
    }

    fn again(&self, problems: &[String], tries: u32) -> String {
        let how = match &self.whole {
            Some(_) => HOW_TO_CHANGE,
            None => "call finish again with the whole plan",
        };
        format!(
            "The plan has problems (draft {tries} of {MAX_TRIES}):\n- {}\nFix all of them, then {how}.",
            problems.join("\n- ")
        )
    }

    fn gave_up(&self, tries: u32) -> String {
        format!("no valid plan in {tries} drafts")
    }

    /// With no try left, a plan that only got the reminder is taken: it's valid.
    fn settle(&mut self, problems: &[String]) -> bool {
        self.reminder.as_slice() == problems
    }
}

impl Drafter<'_> {
    /// The draft that was valid when the critic ran, written back when the revision after its
    /// findings never came: a check never loses a draft.
    pub fn restore_kept(&mut self) {
        let Some(text) = self.kept.take() else {
            return;
        };
        self.whole = serde_json::from_str(&text).ok();
        let (file, problems) = match self.write(&text) {
            Ok(file) => (Some(file), Vec::new()),
            Err(err) => (
                None,
                vec![format!("the draft couldn't be written: {err:#}")],
            ),
        };
        self.last = Some(Draft {
            file,
            problems,
            checked: self.checked.clone(),
            left_out: self.left_out(&text),
        });
    }
}

/// Whether `text` has `name` as a word of its own: `merc-qwen` isn't in `merc-qwen4`.
fn names(text: &str, name: &str) -> bool {
    place_of(text, name).is_some()
}

/// Where `text` first has `name` as a word of its own, or as the end of a longer path.
fn place_of(text: &str, name: &str) -> Option<usize> {
    let part_of_a_name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let mut places = text.match_indices(name).map(|(at, _)| at);
    places.find(|&at| {
        !name.is_empty()
            && !text[..at].ends_with(part_of_a_name)
            && !text[at + name.len()..].starts_with(part_of_a_name)
    })
}

/// A `finish` summary taken apart: the words around the plan, and the plan's text. The plan is the
/// last fenced block that starts with `{`; with no such block, whatever is between the first `{` and
/// the last `}`, since models forget the fence.
pub fn split(summary: &str) -> (String, Option<String>) {
    crate::answer::split(summary)
}
