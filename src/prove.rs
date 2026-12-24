//! Proofs (v0.9 T09): one review finding, one test that fails because of exactly that.
//!
//! - **A failing test is the verdict.** The prover is told only the one finding: write the test
//!   that fails because of it, or say why no test can show it. Its checks failing is proof, with
//!   the test to show for it; its checks passing is nothing.
//! - **The form is checked against the worktree.** The test's name, the message it fails with,
//!   and the sentence that asks for what the test expects, with where that stands: a file in the
//!   worktree, or the order. The sentence must be there word for word, so a test can't "prove" a
//!   finding by asking for something nobody asked for.
//! - **A test that doesn't compile proves nothing.** The judge in `runs.rs` only accepts a
//!   failing check whose output has both the test's name and its message, and no compile error.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::answer::{AnswerForm, MAX_TRIES};
use crate::orders::{Form, Order, OrderMode};
use crate::review::Finding;
use crate::tools::PathGuard;

/// The smallest valid answer, on one line: what the model is shown when it called `finish`
/// without one.
pub const EXAMPLE: &str = r#"{"proved": true, "test": "test_name", "message": "the message it fails with", "sentence": "the sentence, word for word", "source": "src/a.rs"}"#;

/// What the model is told when its `finish` had no `answer`.
fn no_answer() -> String {
    crate::answer::missing_answer(EXAMPLE, false)
}

/// The JSON schema of `answer` for a proof job: the shape only, since [`Prover`] says what's
/// missing.
pub fn schema() -> Value {
    serde_json::json!({
        "type": "object",
        "description": "One test that fails because of the finding, or why no test can show it",
        "properties": {
            "proved": { "type": "boolean", "description": "Whether a test fails because of the finding" },
            "test": { "type": "string", "description": "The test's name, as it appears in the check's output" },
            "message": { "type": "string", "description": "The message the test fails with, as it appears in the check's output" },
            "sentence": { "type": "string", "description": "The sentence that asks for what the test expects, word for word" },
            "source": { "type": "string", "description": "Where the sentence stands: a path in the worktree, or \"order\"" },
            "reason": { "type": "string", "description": "Why no test can show the finding (proved: false)" }
        },
        "required": ["proved"]
    })
}

/// What a proof job hands in: the test, its message, and the sentence it asks for, or why not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proof {
    pub proved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The prover's order: the source order's scope, paths and checks, told of the one finding and
/// of the source order.
pub fn prove_order(finding: &Finding, order: &Order, role: &str) -> Order {
    let mut paths = order.paths.clone();
    if !paths.contains(&finding.path) {
        paths.push(finding.path.clone());
    }
    let mut context = format!("The order it was made for:\n{}", order.goal);
    if let Some(given) = order.context.as_deref().filter(|c| !c.trim().is_empty()) {
        context.push_str(&format!("\n\nThe order's context:\n{given}"));
    }
    Order {
        goal: format!(
            "Prove one review finding with a test.\n\
             Finding: {}:{}\n\
             What: {}\n\
             Case: {}\n\
             Write ONE test that fails because of exactly that, in the project's usual place \
             for tests, run by the checks. Don't change the code under test: only add or extend \
             tests.\n\
             Then call finish with `answer` in the proof form: the test's name, the message it \
             fails with, and the sentence that asks for what the test expects, with where that \
             stands: a file as it was before you started, or the order in the context (source: \
             order). The finding itself doesn't count.\n\
             If no test can show it, change nothing and call finish with proved: false and why \
             not.",
            finding.path, finding.line, finding.what, finding.case
        ),
        context: Some(context),
        paths,
        write_scope: order.write_scope.clone(),
        checks: order.checks.clone(),
        mode: OrderMode::Write,
        kind: Some("test".into()),
        role: Some(role.to_string()),
        ask: Some(false),
        max_repairs: None,
        answer: Some(Form::Proof),
        ..Order::default()
    }
}

/// The order that fixes a proved finding (v0.9 T09): `number` is the finding's, `files` what the proof
/// job wrote. It starts from that job's work, so the test is there and fails; it's merged like any
/// other, with the test.
pub fn fix_order(
    plan: &crate::plans::Plan,
    found: &crate::plans::PlanFinding,
    number: usize,
    proof: &Proof,
    files: &[String],
) -> crate::plans::PlanOrder {
    let made_for = plan.orders.iter().find(|o| o.id == found.order);
    let made_for = made_for.map(|o| o.order.clone()).unwrap_or_default();
    let Finding {
        path,
        line,
        what,
        case,
    } = &found.finding;
    let told = |field: &Option<String>| field.clone().unwrap_or_default();
    let mut paths = made_for.paths.clone();
    for file in std::iter::once(path).chain(files) {
        if !paths.contains(file) {
            paths.push(file.clone());
        }
    }
    let mut order = Order {
        goal: format!(
            "Fix what a review found, at its cause.\nFinding: {path}:{line}: {what}\nCase: {case}\n\
             A test in your worktree fails because of it: {}. Make it pass. Don't weaken, skip or \
             delete it.",
            told(&proof.test)
        ),
        context: Some(format!(
            "The test fails with: {}\nIt asks for what this sentence says ({}): \"{}\"\n\n\
             The order the code was made for:\n{}\n\n{}",
            told(&proof.message),
            told(&proof.source),
            told(&proof.sentence),
            made_for.goal,
            told(&made_for.context)
        )),
        paths,
        write_scope: made_for.write_scope.clone(),
        checks: made_for.checks.clone(),
        // The model you named for the order, if you did: routing may pick a weaker one.
        role: made_for.role.clone(),
        kind: Some("fix".into()),
        // Nobody asked for this order, so nobody waits for its questions.
        ask: Some(false),
        max_cost: made_for.max_cost,
        max_turns: made_for.max_turns,
        max_minutes: made_for.max_minutes,
        ..Order::default()
    };
    let files: Vec<String> = files.iter().map(|file| globset::escape(file)).collect();
    order.write_scope.extend(files);
    crate::plans::PlanOrder {
        id: crate::plans::next_fix_id(plan),
        needs: vec![found.order.clone()],
        fixes: vec![number],
        order,
        ..Default::default()
    }
}

/// The `on_finish` of a proof job: a `finish` is accepted when the form checks out (the checks
/// themselves are judged in `runs.rs`, where a failing check can prove it).
pub struct Prover {
    /// The guard the tools go through: a source it refuses to read is a problem.
    pub guard: PathGuard,
    /// The order the code was made for, its goal and context: where a sentence may stand as `order`.
    /// Never the finding itself.
    pub order_text: String,
    /// The last try that checked out; in the report.
    last: Option<Proof>,
}

impl Prover {
    pub fn new(guard: PathGuard, order_text: String) -> Self {
        Self {
            guard,
            order_text,
            last: None,
        }
    }

    /// The last try that checked out, if any.
    pub fn proof(&self) -> Option<Proof> {
        self.last.clone()
    }

    /// Records a proof the judge made (a form that was valid but whose checks didn't prove it,
    /// accepted with `proved: false`).
    pub fn set_proof(&mut self, proof: Proof) {
        self.last = Some(proof);
    }

    /// The checks didn't bear the last try out: if the job ends before the next one, it proved
    /// nothing.
    pub fn withdraw(&mut self) {
        self.last = None;
    }

    fn check(&mut self, text: &str) -> Vec<String> {
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => return vec![format!("the answer isn't JSON: {err}")],
        };
        let Some(object) = value.as_object() else {
            return vec![
                "the answer isn't an object: { \"proved\": true, \"test\": \"…\", \"message\": \"…\", \
                 \"sentence\": \"…\", \"source\": \"…\" }"
                    .to_string(),
            ];
        };
        let Some(proved) = object.get("proved").and_then(Value::as_bool) else {
            return vec![
                "proved: required: true when a test fails because of the finding, false \
                         when no test can show it"
                    .to_string(),
            ];
        };
        let field = |name: &str| {
            object
                .get(name)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        if !proved {
            let mut problems = Vec::new();
            for name in ["test", "message", "sentence"] {
                if field(name).is_some() {
                    problems.push(format!(
                        "{name}: leave it out when proved is false: only `reason` says why"
                    ));
                }
            }
            let Some(reason) = field("reason") else {
                problems.push(
                    "reason: required when proved is false: why no test can show the finding"
                        .into(),
                );
                return problems;
            };
            if problems.is_empty() {
                self.last = Some(Proof {
                    proved: false,
                    test: None,
                    message: None,
                    sentence: None,
                    source: None,
                    reason: Some(reason),
                });
            }
            return problems;
        }
        let mut problems = Vec::new();
        let test = field("test");
        if test.is_none() {
            problems.push("test: required when proved is true: the test's name".into());
        }
        let message = field("message");
        if message.is_none() {
            problems.push(
                "message: required when proved is true: the message the test fails with".into(),
            );
        }
        let sentence = field("sentence");
        if sentence.is_none() {
            problems.push(
                "sentence: required when proved is true: the sentence that asks for what the \
                 test expects, word for word"
                    .into(),
            );
        }
        let source = field("source");
        if source.is_none() {
            problems.push(
                "source: required when proved is true: where the sentence stands, a path in the \
                 worktree or \"order\""
                    .into(),
            );
        }
        if let (Some(sentence), Some(source)) = (&sentence, &source) {
            if source == "order" {
                if !contains_word_for_word(&self.order_text, sentence) {
                    problems.push(format!(
                        "sentence: not in the order, word for word: {sentence}"
                    ));
                }
            } else {
                match self.guard.resolve(source, false) {
                    Ok(full) => {
                        if !full.is_file() {
                            problems.push(format!("source: {source} is not a file"));
                        } else {
                            match std::fs::read(&full) {
                                Ok(bytes) => {
                                    let text = String::from_utf8_lossy(&bytes);
                                    if !contains_word_for_word(&text, sentence) {
                                        problems.push(format!(
                                            "sentence: not in {source}, word for word: {sentence}"
                                        ));
                                    }
                                }
                                Err(err) => {
                                    problems
                                        .push(format!("source: {source} couldn't be read: {err}"));
                                }
                            }
                        }
                    }
                    Err(refused) => problems.push(format!("source: {refused}")),
                }
            }
        }
        if problems.is_empty() {
            self.last = Some(Proof {
                proved: true,
                test,
                message,
                sentence,
                source,
                reason: None,
            });
        }
        problems
    }
}

/// Whether `sentence` is in `text`, word for word: whitespace runs count as one space.
pub fn contains_word_for_word(text: &str, sentence: &str) -> bool {
    crate::text::squash(text).contains(&crate::text::squash(sentence))
}

impl AnswerForm for Prover {
    fn problems(&mut self, given: Option<&str>) -> Vec<String> {
        self.last = None;
        match given {
            Some(text) => self.check(text),
            None => vec![no_answer()],
        }
    }

    fn again(&self, problems: &[String], tries: u32) -> String {
        format!(
            "The proof has problems (try {tries} of {MAX_TRIES}):\n- {}\nFix all of them, then \
             call finish again with the whole answer.",
            problems.join("\n- ")
        )
    }

    fn gave_up(&self, tries: u32) -> String {
        format!("no valid proof in {tries} tries")
    }
}
