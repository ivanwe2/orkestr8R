//! `unbacked` (src/claims.rs): the scoped plain files a summary names that did not change, and
//! what a run says about them.

use orkestr8r::cli::exit;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn add_sum() -> Value {
    json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" })
}

/// A workspace whose repo has one commit holding src/calc.rs.
fn workspace(server: &FakeModelServer) -> Workspace {
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    ws
}

fn run_args<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/calc.rs",
        "--scope",
        "tests/test_guide.py",
        "--check",
        CHECK,
    ];
    args.extend_from_slice(extra);
    args
}

fn scope(entries: &[&str]) -> Vec<String> {
    entries.iter().map(|entry| entry.to_string()).collect()
}

#[test]
fn names_a_full_path_and_a_bare_file_name() {
    let scope = scope(&["src/a.rs", "src/b.rs", "docs/guide.md"]);
    assert_eq!(
        orkestr8r::claims::unbacked("I changed src/a.rs.", &scope, &[]),
        ["src/a.rs"]
    );
    // The file name alone, as a whole word, names it too.
    assert_eq!(
        orkestr8r::claims::unbacked("b.rs is untouched", &scope, &[]),
        ["src/b.rs"]
    );
    // Neither named: nothing comes back.
    assert!(orkestr8r::claims::unbacked("Done.", &scope, &[]).is_empty());
}

#[test]
fn skips_globs_and_directories() {
    let scope = scope(&[
        "src/**",
        "src/*.rs",
        "src/[a].rs",
        "src/{a,b}.rs",
        "src/",
        "",
        "src/a.rs",
    ]);
    // Only the plain file counts; globs, directories and empty entries are skipped.
    assert_eq!(
        orkestr8r::claims::unbacked("src/a.rs src/b.rs src/c.rs", &scope, &[]),
        ["src/a.rs"]
    );
}

#[test]
fn skips_files_that_changed() {
    let scope = scope(&["src/a.rs", "src/b.rs"]);
    let changed = vec!["src/a.rs".to_string()];
    assert_eq!(
        orkestr8r::claims::unbacked("src/a.rs and src/b.rs", &scope, &changed),
        ["src/b.rs"]
    );
}

#[test]
fn whole_word_boundaries() {
    let scope = scope(&["a.rs"]);
    // Not named by a longer word, nor by a file of that name in another folder.
    for text in ["src/x/a.rs", "test-a.rs", "x\\a.rs"] {
        assert!(
            orkestr8r::claims::unbacked(text, &scope, &[]).is_empty(),
            "{text}"
        );
    }
    assert!(orkestr8r::claims::unbacked("data.rs", &scope, &[]).is_empty());
    assert!(orkestr8r::claims::unbacked("a.rs.bak", &scope, &[]).is_empty());
    assert!(orkestr8r::claims::unbacked("a_rsx", &scope, &[]).is_empty());
    // Named by sentence-final `.`, `,`, `:`, backticks and brackets.
    for text in ["a.rs.", "a.rs,", "a.rs:", "`a.rs`", "[a.rs]", "a.rs "] {
        assert_eq!(
            orkestr8r::claims::unbacked(text, &scope, &[]),
            ["a.rs"],
            "{text:?} should name a.rs"
        );
    }
}

#[test]
fn scope_order_and_each_once() {
    let scope = scope(&["src/b.rs", "src/a.rs", "src/b.rs"]);
    assert_eq!(
        orkestr8r::claims::unbacked("src/b.rs then src/a.rs", &scope, &[]),
        ["src/b.rs", "src/a.rs"]
    );
}

#[test]
fn backslashes_count_as_slashes() {
    let scope = scope(&["tests\\test_guide.py"]);
    assert_eq!(
        orkestr8r::claims::unbacked("added tests/test_guide.py", &scope, &[]),
        ["tests\\test_guide.py"]
    );
    // A changed entry with backslashes matches the scope entry's normalized form.
    let changed = vec!["tests\\test_guide.py".to_string()];
    assert!(orkestr8r::claims::unbacked("tests/test_guide.py", &scope, &changed).is_empty());
}

#[tokio::test]
async fn summary_names_a_scoped_file_that_didnt_change() {
    let server = FakeModelServer::start(Script::new().tool_call("edit_file", add_sum()).tool_call(
        "finish",
        json!({ "summary": "Added Sum and a test to tests/test_guide.py" }),
    ))
    .await;
    let ws = workspace(&server);

    let out = run_cli(&run_args(&["--json"]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "passed");
    assert_eq!(
        result["report"]["summary_unbacked"],
        json!(["tests/test_guide.py"])
    );

    // The line for people: a second, fresh server and workspace (the first script is consumed).
    let server = FakeModelServer::start(Script::new().tool_call("edit_file", add_sum()).tool_call(
        "finish",
        json!({ "summary": "Added Sum and a test to tests/test_guide.py" }),
    ))
    .await;
    let ws = workspace(&server);

    let out = run_cli(&run_args(&[]), &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}\n{}", out.stdout, out.stderr);
    assert!(
        out.stdout
            .contains("the summary names tests/test_guide.py, which didn't change"),
        "{}",
        out.stdout
    );
}
