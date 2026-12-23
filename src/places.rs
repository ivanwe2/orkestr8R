//! Places (v0.9 T04): a read-only job hands in where the answer is in the code, not prose about it.
//! ork checks every place against the disk and prints the lines itself: a model can point to the
//! wrong place, but it can't misquote one.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::answer::{AnswerForm, MAX_TRIES};
use crate::tools::PathGuard;

/// At most this many places in one answer.
pub const MAX_PLACES: usize = 12;
/// The most lines of one place that are kept and shown: a longer one (a big enum, say) points to the
/// right code all the same, so it's cut and not sent back.
pub const MAX_LINES: usize = 80;

/// The smallest valid answer, on one line: what the model is shown when it called `finish`
/// without one.
pub const EXAMPLE: &str = r#"{"answer": "the answer in a few sentences", "places": [{"path": "src/a.rs", "from": 1, "to": 20, "why": "one short line"}]}"#;

/// What the model is told when its `finish` had no `answer`.
fn no_answer() -> String {
    crate::answer::missing_answer(EXAMPLE, false)
}

/// The JSON schema of `answer` for a places job: the shape only, since [`Finder`] says what's
/// missing.
pub fn schema() -> Value {
    serde_json::json!({
        "type": "object",
        "description": "The answer in a few sentences, and where to read it in the code",
        "properties": {
            "answer": {
                "type": "string",
                "description": "The answer in a few sentences, or what you couldn't find"
            },
            "places": {
                "type": "array",
                "description": "In the order someone should read them, at most 12",
                "items": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Relative to the repository's root" },
                        "from": { "type": "integer", "description": "The first line to read, as read_file shows it" },
                        "to": { "type": "integer", "description": "The last line to read, inclusive" },
                        "why": { "type": "string", "description": "One short line: what's there and why it matters" }
                    },
                    "required": ["path", "from", "to", "why"]
                }
            }
        },
        "required": ["answer", "places"]
    })
}

/// One place in the code: a file and the lines to read there, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// Relative to the worktree, with `/`.
    pub path: String,
    /// The first line to read, from 1.
    pub from: usize,
    /// The last line to read, inclusive.
    pub to: usize,
    /// One short line: what's there and why it matters.
    pub why: String,
    /// The place's lines, numbered: read from the disk by `check`, never taken from the model.
    #[serde(default)]
    pub text: String,
}

/// The `on_finish` of a places order: a `finish` is accepted when every place checks out.
pub struct Finder<'a> {
    /// The job's worktree: the places are looked up in what the model read.
    pub worktree: &'a Path,
    /// The guard the tools go through: a place it refuses to read is a problem.
    pub guard: PathGuard,
    /// The places of the last try that checked out; in the report.
    pub places: Vec<Place>,
    /// The answer of the last try; the report's summary.
    pub answer: String,
}

impl Finder<'_> {
    /// Every problem with the answer in `text`, at once, each naming its place.
    fn check(&mut self, text: &str) -> Vec<String> {
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => return vec![format!("the answer isn't JSON: {err}")],
        };
        let Some(object) = value.as_object() else {
            return vec![
                "the answer isn't an object: { \"answer\": \"…\", \"places\": [ … ] }".to_string(),
            ];
        };
        let mut problems = Vec::new();
        let answer = object
            .get("answer")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if answer.is_empty() {
            problems.push("answer: required: a sentence or two, or what you couldn't find".into());
        }
        self.answer = answer;
        let empty = Vec::new();
        let raw = match object.get("places") {
            Some(Value::Array(items)) => items,
            Some(_) => {
                problems.push("places: must be a list".to_string());
                &empty
            }
            None => {
                problems
                    .push("places: required: a list, empty when there's nothing to find".into());
                &empty
            }
        };
        if raw.len() > MAX_PLACES {
            problems.push(format!(
                "places: {} places, at most {MAX_PLACES}",
                raw.len()
            ));
        }
        for (i, item) in raw.iter().enumerate() {
            let place: Place = match serde_json::from_value(item.clone()) {
                Ok(place) => place,
                Err(err) => {
                    problems.push(format!("places[{i}]: not a place: {err}"));
                    continue;
                }
            };
            let label = format!("places[{i}] {}:{}-{}", place.path, place.from, place.to);
            let mut bad = |problem: String| problems.push(format!("{label}: {problem}"));
            let full = match self.guard.resolve(&place.path, false) {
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
            if place.from < 1 {
                bad("from must be 1 or more".to_string());
                ok = false;
            }
            if place.to < place.from {
                bad("to is before from".to_string());
                ok = false;
            }
            if place.to > lines {
                bad(format!("the file has {lines} lines"));
                ok = false;
            }
            if ok {
                // The lines come from the file just read, not from the model: a made-up `text`
                // in its answer is overwritten here.
                let content = String::from_utf8_lossy(&bytes);
                let count = place.to - place.from + 1;
                let slice: String = content
                    .lines()
                    .skip(place.from - 1)
                    .take(count.min(MAX_LINES))
                    .collect::<Vec<_>>()
                    .join("\n");
                let (mut text, _) = crate::text::numbered(&slice, place.from, MAX_LINES);
                if count > MAX_LINES {
                    text.push_str(&format!("… {} more lines\n", count - MAX_LINES));
                }
                self.places.push(Place {
                    path: self.guard.display(&full),
                    text,
                    ..place
                });
            }
        }
        problems
    }
}

/// Each place's text, in order, while it fits in what's left of `max_lines` (a place counts
/// the lines it shows). One that doesn't fit is `None`; a later, shorter one may still fit.
pub fn within(places: &[Place], max_lines: usize) -> Vec<Option<&str>> {
    let mut left = max_lines;
    places
        .iter()
        .map(|place| {
            let count = place.text.lines().count();
            if count <= left {
                left -= count;
                Some(place.text.as_str())
            } else {
                None
            }
        })
        .collect()
}

impl AnswerForm for Finder<'_> {
    fn problems(&mut self, given: Option<&str>) -> Vec<String> {
        self.places.clear();
        self.answer.clear();
        match given {
            Some(text) => self.check(text),
            None => vec![no_answer()],
        }
    }

    fn again(&self, problems: &[String], tries: u32) -> String {
        format!(
            "The places have problems (try {tries} of {MAX_TRIES}):\n- {}\nFix all of them, then \
             call finish again with the whole answer.",
            problems.join("\n- ")
        )
    }

    fn gave_up(&self, tries: u32) -> String {
        format!("no valid places in {tries} tries")
    }

    fn settle(&mut self, problems: &[String]) -> bool {
        if self.places.is_empty() || self.answer.is_empty() {
            return false;
        }
        self.places.truncate(MAX_PLACES);
        self.answer
            .push_str(&format!("\n(left out: {})", problems.join("; ")));
        true
    }
}
