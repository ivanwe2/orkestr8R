//! Names that changed before 1.0 (docs/decisions.md, 2026-12-27). What someone wrote with an old one goes on
//! working until 2.0: an order, a plan, an `ork.json`, a job's files from before.
//!
//! serde reads them by itself (`alias`), but not where two files are laid over each other as JSON: your `ork.json`
//! with the old name and a repo's with the new one would give the same field twice. So what's read from a file gets
//! today's names first.

use serde_json::{Map, Value};

/// An order's fields, which a plan's `defaults` and an `ork.json`'s `defaults` have too: (before, now).
pub const ORDER: &[(&str, &str)] = &[("max_tokens", "max_total_tokens")];

/// A plan's own.
pub const PLAN: &[(&str, &str)] = &[("recover", "auto_retries")];

/// The fields under today's names. With both there, today's counts.
pub fn renew(fields: &mut Map<String, Value>, renamed: &[(&str, &str)]) {
    if !renamed.iter().any(|(old, _)| fields.contains_key(*old)) {
        return;
    }
    let before = std::mem::take(fields);
    for (name, value) in before.clone() {
        let now = renamed.iter().find(|(old, _)| *old == name);
        match now {
            Some((_, now)) if before.contains_key(*now) => {}
            Some((_, now)) => {
                fields.insert(now.to_string(), value);
            }
            None => {
                fields.insert(name, value);
            }
        }
    }
}

/// The `defaults` of a plan or an `ork.json`, under today's names.
pub fn renew_defaults(file: &mut Map<String, Value>) {
    if let Some(Value::Object(defaults)) = file.get_mut("defaults") {
        renew(defaults, ORDER);
    }
}
