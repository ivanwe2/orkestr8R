//! Drafts (v0.7 T01): a model writes the plan. `ork plan draft` runs a read-only order with
//! `draft: true` through the same loop as any other job. Two things differ: the first message says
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
use serde_json::Value;

use crate::config::OrkConfig;
use crate::env::Env;
use crate::events::{EventSink, OrkEvent};
use crate::grunt::{FinishCall, FinishHandler, FinishVerdict};
use crate::jobs::write_atomic;
use crate::plans::{self, Plan};
use crate::process::CommandPolicy;

/// How many drafts a job may hand in: when the last one still has problems, it gave up.
pub const MAX_DRAFTS: u32 = 3;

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
    format!(".ork/drafts/{id}.json")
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
    pub tries: u32,
    /// The last plan it handed in. A later `finish` with no plan at all doesn't replace it.
    pub last: Option<Draft>,
}

impl Drafter<'_> {
    /// Why the job gave up, when its last draft has problems.
    pub fn failure(&self) -> Option<String> {
        self.last
            .as_ref()
            .filter(|draft| !draft.problems.is_empty())
            .map(|_| format!("no valid plan in {} drafts", self.tries))
    }

    /// Every problem with the plan in `text`, at once.
    fn problems(&self, text: &str) -> Vec<String> {
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => return vec![format!("the plan isn't valid JSON: {err}")],
        };
        let mut problems = plans::unknown_fields(&value);
        match serde_json::from_value::<Plan>(value) {
            Ok(plan) => problems.extend(plans::validate(
                &plan,
                self.worktree,
                &self.policy,
                self.config,
                self.env,
            )),
            Err(err) => problems.push(format!("the plan doesn't fit the format: {err}")),
        }
        problems
    }

    /// Writes the draft, valid or not: a bad one may be a small edit away from a good one.
    fn write(&self, text: &str) -> anyhow::Result<String> {
        let file = file_for(self.job);
        let path: PathBuf = self.repo.join(&file);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_atomic(&path, readable(text).as_bytes())?;
        Ok(file)
    }
}

impl FinishHandler for Drafter<'_> {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        self.tries += 1;
        let (_, plan) = split(&call.summary);
        let problems = match &plan {
            Some(text) => {
                let problems = self.problems(text);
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
        if problems.is_empty() || self.tries >= MAX_DRAFTS {
            return FinishVerdict::Accept;
        }
        FinishVerdict::Reject(format!(
            "The plan has problems (draft {} of {MAX_DRAFTS}):\n- {}\nFix all of them, then call \
             finish again with the whole plan.",
            self.tries,
            problems.join("\n- ")
        ))
    }
}

/// A `finish` summary taken apart: the words around the plan, and the plan's text. The plan is the
/// last fenced block that starts with `{`; with no such block, whatever is between the first `{` and
/// the last `}`, since models forget the fence.
pub fn split(summary: &str) -> (String, Option<String>) {
    let lines: Vec<&str> = summary.lines().collect();
    let is_fence = |line: &str| line.trim_start().starts_with("```");
    let is_object = |block: &[&str]| block.join("\n").trim_start().starts_with('{');
    let mut found: Option<(usize, usize)> = None;
    let mut open: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if !is_fence(line) {
            continue;
        }
        match open.take() {
            None => open = Some(i),
            Some(start) if is_object(&lines[start + 1..i]) => found = Some((start, i)),
            Some(_) => {}
        }
    }
    // The last fence never closed.
    if let Some(start) = open
        && is_object(&lines[start + 1..])
    {
        found = Some((start, lines.len()));
    }
    if let Some((start, end)) = found {
        let after = lines.get(end + 1..).unwrap_or_default();
        let words = [&lines[..start], after].concat().join("\n");
        return (
            words.trim().to_string(),
            Some(
                lines[start + 1..end]
                    .join("\n")
                    .trim_end()
                    // A closing fence on the plan's last line.
                    .trim_end_matches('`')
                    .to_string(),
            ),
        );
    }
    match (summary.find('{'), summary.rfind('}')) {
        (Some(from), Some(to)) if from < to => (
            format!("{}{}", &summary[..from], &summary[to + 1..])
                .trim()
                .to_string(),
            Some(summary[from..=to].to_string()),
        ),
        _ => (summary.trim().to_string(), None),
    }
}

/// The plan as it was written, since someone reads and edits it next; one written on a single line
/// is laid out first.
fn readable(text: &str) -> String {
    let text = text.trim();
    let laid_out = (!text.contains('\n'))
        .then(|| serde_json::from_str::<Value>(text).ok())
        .flatten()
        .and_then(|value| serde_json::to_string_pretty(&value).ok());
    format!("{}\n", laid_out.as_deref().unwrap_or(text))
}
