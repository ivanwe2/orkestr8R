//! `edit_file(path, old, new)`: replaces one exact, unique occurrence of `old`.
//!
//! Exact and unique keeps each edit small and checkable: the model must quote the code it means,
//! and a failure says precisely what to fix (re-read the region, or quote more lines). Shows the
//! changed lines afterwards, numbered, so the model can see what it did.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{ToolContext, ToolResult, arg_str};
use crate::text;

pub const DESCRIPTION: &str = "Change an existing file: replace one exact occurrence of old with new. \
     old must match the file exactly (whitespace and indentation too) and occur once; include \
     enough surrounding lines to make it unique. Read the file first.";
const CONTEXT_LINES: usize = 3;
const MAX_SHOWN: usize = 40;
/// Places to show when `old` isn't found, and the file size past which looking is skipped.
const MAX_PLACES: usize = 3;
const MAX_LINES_TO_SEARCH: usize = 20000;

pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Relative to the repository root" },
            "old": { "type": "string", "description": "The exact text to replace" },
            "new": { "type": "string", "description": "What to put in its place" }
        },
        "required": ["path", "old", "new"]
    })
}

pub fn run(args: &Value, ctx: &ToolContext) -> ToolResult {
    let rel = arg_str(args, "path", "");
    if arg_str(args, "new", "").contains(crate::grunt::context::ARGUMENT_STUB_MARK) {
        return ToolResult::error(super::write_file::PLACEHOLDER);
    }
    let path = match ctx.guard.resolve(rel, true) {
        Ok(path) => path,
        Err(refused) => return ToolResult::error(refused),
    };
    let content = match std::fs::read(&path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                return ToolResult::error(format!("{rel} is not UTF-8 text; it can't be edited"));
            }
        },
        Err(_) => {
            return ToolResult::error(format!("not found: {rel}; use write_file for new files"));
        }
    };

    let (mut old, mut new) = (
        arg_str(args, "old", "").to_string(),
        arg_str(args, "new", "").to_string(),
    );
    if old.is_empty() {
        return ToolResult::error("old is empty; to add text, put a nearby line in old and in new");
    }
    // The model writes `\n`; a Windows file has `\r\n`. Match the file's line endings.
    if content.contains("\r\n") {
        old = to_crlf(&old);
        new = to_crlf(&new);
    }

    let found = content.matches(old.as_str()).count();
    match found {
        0 => {
            let mut message = format!(
                "old not found in {rel}; read_file the region again, whitespace must match"
            );
            let places = closest(&content, &old);
            if !places.is_empty() {
                message.push_str("\nthe closest lines in the file:\n");
                for (i, (at, place, same)) in places.iter().enumerate() {
                    if i > 0 {
                        message.push_str("  …\n");
                    }
                    let (numbered, _) = text::numbered(place, *at, place.lines().count());
                    message.push_str(&numbered);
                    if *same {
                        message.push_str("(only the whitespace differs)\n");
                    }
                }
            }
            return ToolResult::error(message);
        }
        1 => {}
        n => {
            return ToolResult::error(format!(
                "old found {n} times in {rel}; include more surrounding lines"
            ));
        }
    }

    let at = content.find(old.as_str()).unwrap_or(0);
    let edited = content.replacen(old.as_str(), &new, 1);
    if let Err(err) = std::fs::write(&path, &edited) {
        return ToolResult::error(format!("can't write {rel}: {err}"));
    }

    let first_line = content[..at].matches('\n').count() + 1;
    let (removed, added) = (old.lines().count(), new.lines().count());
    let from = first_line.saturating_sub(CONTEXT_LINES).max(1);
    let to = first_line + added.max(1) - 1 + CONTEXT_LINES;
    let shown: String = edited
        .lines()
        .skip(from - 1)
        .take((to - from + 1).min(MAX_SHOWN))
        .collect::<Vec<_>>()
        .join("\n");
    let (numbered, _) = text::numbered(&shown, from, MAX_SHOWN);
    ToolResult::ok(format!(
        "edited {rel} (-{removed} +{added} lines)\n{numbered}"
    ))
}

fn to_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// The runs of lines in `content` most like `old`: each is `(the first line's number, the place's
/// text, whether it differs from `old` only in whitespace)`, at most `MAX_PLACES` of them.
///
/// A place is a run of as many lines as `old` has, starting at any line. Its score is how many of
/// `old`'s words it shares (a word counted only as often as the place has it), so the hint points
/// at the region the model meant even when its spacing or wrapping is off. Empty when `old`'s words
/// appear nowhere, or the file is too big to search.
fn closest(content: &str, old: &str) -> Vec<(usize, String, bool)> {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() > MAX_LINES_TO_SEARCH {
        return Vec::new();
    }
    let n = old.lines().count().max(1);
    let wanted = norm(old);
    let wanted_words: Vec<&str> = wanted.split(' ').filter(|w| !w.is_empty()).collect();
    if wanted_words.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(usize, String, bool, usize)> = Vec::new();
    for start in 0..lines.len() {
        let end = (start + n).min(lines.len());
        let place = lines[start..end].join("\n");
        let words = norm(&place);
        let mut have: HashMap<&str, usize> = HashMap::new();
        for word in words.split(' ').filter(|w| !w.is_empty()) {
            *have.entry(word).or_insert(0) += 1;
        }
        let score = wanted_words
            .iter()
            .filter(|word| {
                let count = have.get(*word).copied().unwrap_or(0);
                if count > 0 {
                    have.insert(*word, count - 1);
                    true
                } else {
                    false
                }
            })
            .count();
        if score > 0 {
            scored.push((start + 1, place, words == wanted, score));
        }
    }

    // Same-words places first, then the most words shared, then the earlier line.
    scored.sort_by(|a, b| b.2.cmp(&a.2).then(b.3.cmp(&a.3)).then(a.0.cmp(&b.0)));
    let mut kept: Vec<(usize, String, bool)> = Vec::new();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for (first, place, same, _) in scored {
        let last = first + place.lines().count() - 1;
        if taken.iter().any(|(a, b)| first <= *b && *a <= last) {
            continue;
        }
        taken.push((first, last));
        kept.push((first, place, same));
        if kept.len() == MAX_PLACES {
            break;
        }
    }
    kept
}

/// `s` with its runs of whitespace cut to one space, so line endings and indentation don't matter.
fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
