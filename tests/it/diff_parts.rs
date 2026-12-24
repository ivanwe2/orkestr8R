//! A long diff in parts an agent's shell shows whole (src/diff_parts.rs).

use orkestr8r::diff_parts::{Parts, split};

/// One file's diff: `hunks` hunks of `lines` added lines each.
fn file(path: &str, hunks: usize, lines: usize) -> String {
    let mut out = format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n"
    );
    for hunk in 0..hunks {
        out.push_str(&format!("@@ -{hunk},0 +{hunk},{lines} @@\n"));
        for line in 0..lines {
            out.push_str(&format!("+{path} {hunk}.{line}\n"));
        }
    }
    out
}

fn files(parts: &Parts) -> Vec<Vec<&str>> {
    parts
        .parts
        .iter()
        .map(|part| part.files.iter().map(String::as_str).collect())
        .collect()
}

/// Every added line, in order.
fn added(text: &str) -> Vec<&str> {
    let lines = text.lines();
    lines
        .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
        .collect()
}

#[test]
fn whole_files_go_together_while_they_fit() {
    let (a, b, c) = (
        file("a.rs", 1, 10),
        file("b.rs", 1, 10),
        file("c.rs", 1, 10),
    );
    let diff = format!("{a}{b}{c}");

    let parts = split(&diff, a.len() + b.len(), &[]);

    assert_eq!(files(&parts), [vec!["a.rs", "b.rs"], vec!["c.rs"]]);
    assert_eq!(parts.parts[0].text, format!("{a}{b}"));
    assert_eq!(parts.parts[1].text, c);
    assert!(parts.left_out.is_empty());
    let one = split(&diff, diff.len(), &[]);
    assert_eq!(one.parts.len(), 1);
    assert_eq!(one.parts[0].text, diff);
    assert_eq!(split("", 100, &[]), Parts::default());
}

#[test]
fn lock_files_and_generated_ones_are_named_not_shown() {
    let diff = [
        file("server/Cargo.lock", 1, 50),
        file("src/a.rs", 1, 2),
        file("assets/web/index.js", 1, 50),
        file("docs/Cargo.lock.md", 1, 2),
    ]
    .concat();

    let parts = split(&diff, 10_000, &["assets/web/index.js".to_string()]);

    assert_eq!(files(&parts), [vec!["src/a.rs", "docs/Cargo.lock.md"]]);
    assert_eq!(parts.left_out, ["server/Cargo.lock", "assets/web/index.js"]);
}

#[test]
fn a_long_file_is_cut_between_hunks_with_its_name_on_every_piece() {
    let long = file("src/long.rs", 6, 20);

    let parts = split(&long, long.len() / 2, &[]);

    assert!(parts.parts.len() >= 3, "{}", parts.parts.len());
    assert_eq!(parts.files(), 1, "one file, however many parts");
    for (i, part) in parts.parts.iter().enumerate() {
        assert!(part.text.len() <= long.len() / 2, "part {i}");
        assert!(
            part.text.starts_with("diff --git a/src/long.rs"),
            "part {i}"
        );
        assert_eq!(part.text.contains("further down"), i > 0, "part {i}");
        assert_eq!(part.files, ["src/long.rs"]);
        // Whole hunks: each piece's first changed line comes right after a hunk's line.
        let body = part.text.split_once("@@ -").map(|(_, body)| body);
        assert_eq!(added(body.unwrap()).len() % 20, 0, "part {i}");
    }
    let all: String = parts.parts.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(added(&all), added(&long), "nothing lost, nothing twice");
}

#[test]
fn a_hunk_that_fits_nowhere_is_cut_between_lines() {
    let new_file = file("src/new.rs", 1, 300);

    let parts = split(&new_file, 1_500, &[]);

    assert!(parts.parts.iter().all(|part| part.text.len() <= 1_500));
    let all: String = parts.parts.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(added(&all), added(&new_file));
}

/// A changed line that looks like the start of a file's diff isn't one: it has a `+` in front.
#[test]
fn a_diff_inside_a_diff_is_text() {
    let mut diff = file("notes.md", 1, 1);
    diff.push_str("+diff --git a/x b/x\n diff --git a/y b/y\n");

    let parts = split(&diff, 10_000, &[]);

    assert_eq!(files(&parts), [vec!["notes.md"]]);
    assert_eq!(parts.parts[0].text, diff);
}

/// A name that ends like a file that's left out is shown: only a sure name leaves one out.
#[test]
fn a_name_that_looks_like_a_generated_file_is_shown() {
    let generated = ["assets/web/index.js".to_string()];
    let odd = file("src/evil b/assets/web/index.js", 1, 2);
    let renamed = "diff --git a/old.js b/assets/web/index.js\nsimilarity index 90%\nrename from old.js\nrename to assets/web/index.js\n@@ -1 +1 @@\n+x\n";
    let unsure = "diff --git a/one b/two b/assets/web/index.js\n@@ -1 +1 @@\n+y\n";
    let quoted = file("caf\\303\\251.rs", 1, 1).replacen(
        "a/caf\\303\\251.rs b/caf\\303\\251.rs",
        "\"a/caf\\303\\251.rs\" \"b/caf\\303\\251.rs\"",
        1,
    );
    let diff = format!("{odd}{renamed}{unsure}{quoted}");

    let parts = split(&diff, 10_000, &generated);

    assert_eq!(
        parts.left_out,
        ["assets/web/index.js"],
        "the renamed one, by its new name"
    );
    let shown = &parts.parts[0];
    assert_eq!(shown.files[0], "src/evil b/assets/web/index.js");
    assert!(
        shown.files[1].starts_with("diff --git a/one b/two"),
        "{:?}",
        shown.files
    );
    assert_eq!(shown.files[2], "caf\\303\\251.rs");
    assert!(shown.text.contains("+y\n"));
}
