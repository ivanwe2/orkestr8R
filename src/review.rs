//! Reviews (v0.9 T05): a second model reads a change before the chief does.
//!
//! - **A finding is an opinion.** It holds nothing up and changes nothing: the report keeps it,
//!   and the chief decides. A verifier's failing test is proof and holds an order (src/verify.rs).
//! - **No findings and no answer are two different things.** An answered review says what it
//!   checked, with or without findings; one that gave up says why there's none.
//! - **Another model than the author's**, picked as a verifier's is (`verify::pick_role`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::answer::{AnswerForm, MAX_TRIES};
use crate::jobs::{JobState, JobStore};
use crate::orders::{Form, JobStatus, Order, OrderMode, Report};
use crate::tools::PathGuard;

/// At most this many findings in one answer: the most serious ones.
pub const MAX_FINDINGS: usize = 6;

/// The smallest valid answer, on one line: what the model is shown when it called `finish`
/// without one.
pub const EXAMPLE: &str = r#"{"findings": [], "checked": "what you looked at"}"#;

/// What the model is told when its `finish` had no `answer`.
fn no_answer() -> String {
    crate::answer::missing_answer(EXAMPLE, true)
}

/// The JSON schema of `answer` for a findings job: the shape only, since [`Reviewer`] says what's
/// missing.
pub fn schema() -> Value {
    serde_json::json!({
        "type": "object",
        "description": "What's wrong with the change, and what you looked at",
        "properties": {
            "findings": {
                "type": "array",
                "description": "At most six, the most serious first; empty when nothing's wrong",
                "items": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Relative to the repository's root" },
                        "line": { "type": "integer", "description": "The line it's on, as read_file shows it" },
                        "what": { "type": "string", "description": "What's wrong" },
                        "case": { "type": "string", "description": "What someone does, what happens, what should happen" }
                    },
                    "required": ["path", "line", "what", "case"]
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

/// One thing wrong with the change: where it is, what's wrong, and the case in which it shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// Relative to the worktree, with `/`.
    pub path: String,
    /// The line it's on, from 1.
    pub line: usize,
    /// What's wrong.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
    /// The exact case in which it shows: what someone does, what happens, what should happen.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub case: String,
}

/// A review of one job: what it found, or why it gave no answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Review {
    /// The review job.
    pub job: String,
    /// What it found wrong; empty when it found nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    /// Why there's no answer (`gave_up: max_turns`, say); `None` when it answered, with or without
    /// findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_answer: Option<String>,
}

/// The `on_finish` of a review: a `finish` is accepted when every finding checks out.
pub struct Reviewer {
    /// The guard the tools go through: a finding it refuses to read is a problem.
    pub guard: PathGuard,
    /// The findings of the last try that checked out; in the report.
    pub findings: Vec<Finding>,
    /// What the model looked at, and what it couldn't check; the report's summary.
    pub checked: String,
}

impl Reviewer {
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
            let finding: Finding = match serde_json::from_value(item.clone()) {
                Ok(finding) => finding,
                Err(err) => {
                    problems.push(format!("findings[{i}]: not a finding: {err}"));
                    continue;
                }
            };
            let label = format!("findings[{i}] {}:{}", finding.path, finding.line);
            let mut bad = |problem: String| problems.push(format!("{label}: {problem}"));
            let full = match self.guard.resolve(&finding.path, false) {
                Ok(full) => full,
                Err(refused) => {
                    bad(refused);
                    continue;
                }
            };
            if !full.is_file() {
                bad("not a file".to_string());
                continue;
            }
            let bytes = match std::fs::read(&full) {
                Ok(bytes) => bytes,
                Err(err) => {
                    bad(format!("couldn't be read: {err}"));
                    continue;
                }
            };
            let lines = String::from_utf8_lossy(&bytes).lines().count();
            let mut ok = true;
            if finding.line < 1 {
                bad("line must be 1 or more".to_string());
                ok = false;
            }
            if finding.line > lines {
                bad(format!("the file has {lines} lines"));
                ok = false;
            }
            if finding.what.trim().is_empty() {
                bad("what: required: what's wrong".to_string());
                ok = false;
            }
            if finding.case.trim().is_empty() {
                bad("case: required: the exact case in which it shows".to_string());
                ok = false;
            }
            if ok {
                self.findings.push(Finding {
                    path: self.guard.display(&full),
                    ..finding
                });
            }
        }
        problems
    }
}

impl AnswerForm for Reviewer {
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

/// The reviewer's role: `wanted`, else the cheapest free role in the pool whose model isn't the
/// author's (`verify::pick_role`), else the author's own role. With no author (`--since`), any
/// role in the pool will do.
pub async fn pick_role(
    config: &crate::config::OrkConfig,
    env: &crate::env::Env,
    wanted: Option<&str>,
    author: Option<&JobState>,
    root: &std::path::Path,
) -> String {
    if let Some(role) = wanted {
        return role.to_string();
    }
    if let Some(author) = author {
        return crate::verify::pick_role(config, env, None, author, root).await;
    }
    if config.routing.pool.is_empty() {
        return crate::orders::DEFAULT_ROLE.to_string();
    }
    let records = crate::routing::known_records(env, Some(root)).await;
    let decision = crate::routing::decide(config, env, Some("investigate"), &records).await;
    decision
        .pick
        .map(|pick| pick.role)
        .unwrap_or_else(|| crate::orders::DEFAULT_ROLE.to_string())
}

/// What the reviewer made of the change, from its job once it has ended, and what it checked (its
/// report's summary; empty when it gave no answer).
pub fn outcome(store: &JobStore, reviewer: &JobState) -> (Review, String) {
    let report: Option<Report> = store.load_report(&reviewer.id).ok().flatten();
    let mut review = Review {
        job: reviewer.id.clone(),
        findings: Vec::new(),
        no_answer: None,
    };
    let mut checked = String::new();
    match reviewer.status {
        JobStatus::Passed => match report {
            Some(report) => {
                review.findings = report.findings;
                checked = report.summary;
            }
            None => review.no_answer = Some("the reviewer's report can't be read".into()),
        },
        other => {
            review.no_answer = Some(format!(
                "the reviewer {}{}",
                other.as_str(),
                reviewer
                    .reason
                    .as_ref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ));
        }
    }
    (review, checked)
}

/// Puts the review in the reviewed job's report.
pub fn record(store: &JobStore, reviewed: &str, review: &Review) -> anyhow::Result<()> {
    if let Some(mut report) = store.load_report(reviewed)? {
        report.review = Some(review.clone());
        store.write_report(reviewed, &report)?;
    }
    Ok(())
}

/// The reviewer's order: read-only, its answer in the findings form, told the order the change was
/// made for, the change itself, and what the plan's other orders will add. `window` is the role's
/// `context_tokens`: the diff gets as many characters, about a quarter of it, so that most of it is
/// left for the code around the change.
pub fn review_order(
    order_text: &str,
    diff: &str,
    role: &str,
    window: u32,
    not_in_yet: &[(String, String)],
) -> Order {
    let room = window as usize;
    let (shown, cut) = crate::text::cut(diff, room);
    let mut context =
        format!("The order it was made for:\n{order_text}\n\nThe change:\n```diff\n{shown}\n```\n");
    if cut {
        context.push_str(&format!(
            "(the diff was cut at {room} characters: read the files for the rest)\n"
        ));
    }
    if !not_in_yet.is_empty() {
        context.push_str(
            "\nOrders of the same plan that aren't in yet. What they'll add isn't missing from \
             this change:\n",
        );
        for (id, goal) in not_in_yet {
            let first = goal.lines().next().unwrap_or_default().trim();
            context.push_str(&format!("- {id}: {first}\n"));
        }
    }
    Order {
        goal: "Review a change another model made. The code you see has the change in it, and it \
               passed its checks."
            .into(),
        context: Some(context),
        mode: OrderMode::Readonly,
        answer: Some(Form::Findings),
        kind: Some("investigate".into()),
        role: Some(role.to_string()),
        ask: Some(false),
        // Reviewers that found the most had handed in at turn 33 or 34 (docs/dogfood/v0.9.md).
        max_turns: Some(40),
        max_minutes: Some(20),
        ..Order::default()
    }
}
