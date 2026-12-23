//! Answers in a set form (v0.9): a `finish` that hands in something ork can check, not prose about
//! it. A plan (`ork plan draft`) and places in the code (`ork ask`) are the first two kinds.
//!
//! - **The loop only knows "accepted, or rejected with this feedback".** What's right is decided
//!   outside it, by an [`AnswerForm`]: it takes the JSON out of the summary and says what's wrong.
//! - **A form that's checked beats a prompt that asks nicely.** A model can point to the wrong
//!   place, but it can't misquote one: ork checks every place against the disk and prints the lines
//!   itself.
//! - **Problems go back into the conversation**, not into a new job: the model still has the files
//!   it read, so a fix costs one reply instead of a second exploration.

use crate::grunt::{FinishCall, FinishHandler, FinishVerdict};

/// How many tries a job gets: when the last one still has problems, it gave up.
pub const MAX_TRIES: u32 = 3;

/// What a job hands in through `finish`, in a set form ork checks.
pub trait AnswerForm {
    /// Every problem with what was handed in, at once. `given` is the JSON taken out of the
    /// summary, `None` when there's none.
    fn problems(&mut self, given: Option<&str>) -> Vec<String>;
    /// What the model is told when its answer has problems: what's wrong, and to try again.
    fn again(&self, problems: &[String], tries: u32) -> String;
    /// Why the job gave up, when its last try still had problems.
    fn gave_up(&self, tries: u32) -> String;
    /// The last try still has `problems`: whether what's right in it is worth having without the
    /// rest. No, unless the form says so (half a plan is no plan; eleven of twelve places are).
    fn settle(&mut self, _problems: &[String]) -> bool {
        false
    }
}

/// The `on_finish` of a job whose answer is in a set form: a `finish` is accepted when the form
/// finds no problems. The last try allowed is accepted too, its problems kept for the report (as
/// the checks do when no repairs are left).
pub struct FormJudge<F: AnswerForm> {
    pub form: F,
    /// How many `finish` calls it has judged.
    pub tries: u32,
    /// The problems of the last try; empty when it was accepted.
    pub problems: Vec<String>,
}

impl<F: AnswerForm> FormJudge<F> {
    pub fn new(form: F) -> Self {
        Self {
            form,
            tries: 0,
            problems: Vec::new(),
        }
    }

    /// Why the job gave up, when its last try had problems.
    pub fn failure(&self) -> Option<String> {
        (!self.problems.is_empty()).then(|| self.form.gave_up(self.tries))
    }
}

impl<F: AnswerForm + Send> FinishHandler for FormJudge<F> {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        self.tries += 1;
        let (_, given) = split(&call.summary);
        let problems = self.form.problems(given.as_deref());
        self.problems = problems.clone();
        if problems.is_empty() {
            return FinishVerdict::Accept;
        }
        if self.tries >= MAX_TRIES {
            if self.form.settle(&problems) {
                self.problems.clear();
            }
            return FinishVerdict::Accept;
        }
        FinishVerdict::Reject(self.form.again(&problems, self.tries))
    }
}

/// Whether `text` has a whole answer in it: an object that parses, not one that was cut off.
pub fn holds_one(text: &str) -> bool {
    split(text)
        .1
        .is_some_and(|given| serde_json::from_str::<serde_json::Value>(&given).is_ok())
}

/// What the model is told when its `finish` had no `answer`: the smallest valid one for its form,
/// on one line. For findings and criticism that's the empty one, since nothing wrong is an answer.
pub fn missing_answer(example: &str, empty_is_fine: bool) -> String {
    let example = if empty_is_fine {
        format!("{example} (when nothing's wrong)")
    } else {
        example.to_string()
    };
    format!("`answer` is missing: call finish with `answer`, an object in this form:\n{example}")
}

/// A `finish` summary taken apart: the words around the answer, and the answer's text. The answer
/// is the last fenced block that starts with `{`; with no such block, whatever is between the first
/// `{` and the last `}`, since models forget the fence.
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
                    // A closing fence on the answer's last line.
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
