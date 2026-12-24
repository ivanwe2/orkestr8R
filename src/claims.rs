//! Whether the summary's claims about files are backed by changes. A small model once wrote "Added a test to
//! tests/test_guide.py", its checks passed, and that file hadn't changed (#270).

fn normalize(path: &str) -> String {
    path.replace('\\', "/")
}

/// Whether `needle` occurs in `text` as a whole name. Before it there's no letter, digit, `_`, `.` or `-`
/// (`data.rs` isn't `a.rs`), and no `/`: `src/x/mod.rs` says nothing about another `mod.rs`. After it there's no
/// letter, digit or `_`, nor a `.` that goes on (`a.rs.bak`); one that ends the sentence is fine.
fn names(text: &[char], needle: &[char]) -> bool {
    if needle.is_empty() || needle.len() > text.len() {
        return false;
    }
    for start in 0..=text.len() - needle.len() {
        if text[start..start + needle.len()] != *needle {
            continue;
        }
        let before_ok = start == 0
            || !(text[start - 1].is_alphanumeric()
                || matches!(text[start - 1], '_' | '.' | '-' | '/'));
        if !before_ok {
            continue;
        }
        let end = start + needle.len();
        let after_ok = match text.get(end) {
            None => true,
            Some(&next) if next.is_alphanumeric() || next == '_' => false,
            Some(&'.') => match text.get(end + 1) {
                None => true,
                Some(&after_dot) => !(after_dot.is_alphanumeric() || after_dot == '_'),
            },
            Some(_) => true,
        };
        if after_ok {
            return true;
        }
    }
    false
}

/// The `write_scope` entries that are plain files, that the summary names, and
/// that are not in `changed`, in scope order, each once. A scope entry is a
/// plain file when it contains none of `*`, `?`, `[`, `{` and does not end in
/// `/`; empty entries are skipped. Backslashes count as slashes in the scope
/// entry, in each `changed` entry and in the summary before matching; the
/// entry is returned as written in `write_scope`.
pub fn unbacked(summary: &str, write_scope: &[String], changed: &[String]) -> Vec<String> {
    let summary: Vec<char> = normalize(summary).chars().collect();
    let changed: Vec<String> = changed.iter().map(|path| normalize(path)).collect();
    let mut out = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for entry in write_scope {
        if entry.is_empty() || seen.contains(&entry.as_str()) {
            continue;
        }
        seen.push(entry.as_str());
        let normalized = normalize(entry);
        if normalized.ends_with('/') || entry.contains(['*', '?', '[', '{']) {
            continue;
        }
        if changed.contains(&normalized) {
            continue;
        }
        let path: Vec<char> = normalized.chars().collect();
        let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
        let file_name: Vec<char> = file_name.chars().collect();
        if names(&summary, &path) || names(&summary, &file_name) {
            out.push(entry.clone());
        }
    }
    out
}
