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

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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

/// The JSON schema of `answer` for a draft job: `orders` is required, the rest is described in
/// words since ork checks it.
pub fn schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "The plan: a set of orders for coding agents. ork checks the rest of it.",
        "properties": {
            "name": { "type": "string", "description": "A short name" },
            "checks": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Commands to run after each merge"
            },
            "context": {
                "type": "string",
                "description": "What every order needs to know: names, signatures, conventions"
            },
            "defaults": {
                "type": "object",
                "description": "Fields that are the same for the orders: kind, paths, checks; and role, max_cost and review, only when what's decided names them"
            },
            "assumed": {
                "type": "array",
                "items": { "type": "string" },
                "description": "What you settled yourself: where the goal or what's decided could be read two ways, or the code contradicts it (with path:line). What you chose, one line each. Whoever asked reads them; nothing waits for them"
            },
            "orders": {
                "type": "array",
                "description": "The orders, each doing one thing",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Lower-case letters, digits and `-`" },
                        "kind": { "type": "string", "description": "feature, fix, test, refactor, docs or chore" },
                        "needs": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Ids of orders that must be merged first"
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
                        }
                    },
                    "additionalProperties": true,
                    "required": ["id", "goal", "write_scope", "checks"]
                }
            }
        },
        "required": ["orders"]
    })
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

    /// The reminder for a valid plan that left out a role its notes name; `None` when there's none, or
    /// it had one. The brief alone isn't enough: one draft in three left it out (2026-12-24).
    fn left_out(&mut self, text: &str) -> Option<String> {
        if self.reminder.is_some() {
            return None;
        }
        let roles: Vec<String> = (self.config.roles.keys())
            .filter(|role| names(&self.asked, role) && !text.contains(&format!("\"{role}\"")))
            .map(|role| format!("`{role}`"))
            .collect();
        if roles.is_empty() {
            return None;
        }
        self.reminder = Some(format!(
            "what's decided names {}, and the plan doesn't. If that's who does the work or reviews it, \
             put it into `defaults` (`role`, `review`), with the cost it may have (`max_cost`) if one is \
             given. If it's about something else, hand in the same plan again",
            roles.join(" and ")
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

impl AnswerForm for Drafter<'_> {
    fn problems(&mut self, given: Option<&str>) -> Vec<String> {
        let problems = match given {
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
                self.last = Some(Draft {
                    file,
                    problems: problems.clone(),
                    checked: self.checked.clone(),
                });
                // Not one of the plan's problems: it's valid, and stays so when it's handed in again.
                match problems.is_empty().then(|| self.left_out(text)).flatten() {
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
        format!(
            "The plan has problems (draft {tries} of {MAX_TRIES}):\n- {}\nFix all of them, then \
             call finish again with the whole plan.",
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
        });
    }
}

/// Whether `text` has `name` as a word of its own: `merc-qwen` isn't in `merc-qwen4`.
fn names(text: &str, name: &str) -> bool {
    let part_of_a_name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    !name.is_empty()
        && text.match_indices(name).any(|(at, _)| {
            !text[..at].ends_with(part_of_a_name)
                && !text[at + name.len()..].starts_with(part_of_a_name)
        })
}

/// A `finish` summary taken apart: the words around the plan, and the plan's text. The plan is the
/// last fenced block that starts with `{`; with no such block, whatever is between the first `{` and
/// the last `}`, since models forget the fence.
pub fn split(summary: &str) -> (String, Option<String>) {
    crate::answer::split(summary)
}
