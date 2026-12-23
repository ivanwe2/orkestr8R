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

const NO_PLAN: &str =
    "the summary has no plan: put the whole plan at its end, as one ```json block";

/// What a draft job handed in last; in its report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// The plan's file, relative to the repo root; `None` when it never handed one in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// What's wrong with it; empty: `ork plan run` takes it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

/// Where job `id`'s draft goes, relative to the repo root.
pub fn file_for(id: &str) -> String {
    format!(".ork/drafts/{id}.toml")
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
    /// The last plan it handed in. A later `finish` with no plan at all doesn't replace it.
    pub last: Option<Draft>,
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

    /// Writes the draft, valid or not: a bad one may be a small edit away from a good one. A draft
    /// that isn't a plan file is kept as the model gave it, so the work isn't lost.
    fn write(&self, text: &str) -> anyhow::Result<String> {
        let (file, body) = match PlanFile::parse(text, Format::Json) {
            Ok(file) => (file_for(self.job), file.to_toml()),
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
                });
                problems
            }
            None => {
                let problems = vec![NO_PLAN.to_string()];
                self.last.get_or_insert_with(|| Draft {
                    file: None,
                    problems: problems.clone(),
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
}

/// A `finish` summary taken apart: the words around the plan, and the plan's text. The plan is the
/// last fenced block that starts with `{`; with no such block, whatever is between the first `{` and
/// the last `}`, since models forget the fence.
pub fn split(summary: &str) -> (String, Option<String>) {
    crate::answer::split(summary)
}
