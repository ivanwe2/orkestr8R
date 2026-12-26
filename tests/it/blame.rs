//! A check that only fails in files the order may not write (v0.9.8 T06, #282): the job is told once, then ends and says
//! which files it needs.

use orkestr8r::blame::compile_errors;
use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use orkestr8r::secrets::Secrets;
use orkestr8r::tools::PathGuard;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::TempRepo;
use crate::support::workspace::{Workspace, json_lines};

const RUSTC_OTHER: &str = "error[E0063]: missing field `name` in initializer of `Thing`\n  --> src/other.rs:12:5\n  |\n12 |     Thing { id: 1 }\n  |     ^^^^^^^^^^^^^^^ missing `name`\n\nerror: could not compile `app` (bin \"app\") due to 1 previous error\n";
const RUSTC_CALC: &str = "error[E0063]: missing field `name` in initializer of `Thing`\n  --> src/calc.rs:12:5\n  |\n12 |     Thing { id: 1 }\n  |     ^^^^^^^^^^^^^^^ missing `name`\n\nerror: could not compile `app` (bin \"app\") due to 1 previous error\n";

#[test]
fn rustc_error_with_a_code_names_its_file() {
    assert_eq!(
        compile_errors(RUSTC_OTHER, true),
        ["src/other.rs".to_string()]
    );
}

#[test]
fn rustc_error_without_a_code_names_its_file() {
    let output = "error: mismatched types\n  --> src/a.rs:3:1\n  |\n3 | let x: i32 = \"s\";\n";
    assert_eq!(compile_errors(output, true), ["src/a.rs".to_string()]);
}

#[test]
fn a_warning_blocks_arrow_does_not_count() {
    let output = "warning: unused variable: `x`\n  --> src/warn.rs:1:9\n  |\n1 | let x = 1;\n\nerror: mismatched types\n  --> src/a.rs:3:1\n";
    assert_eq!(compile_errors(output, true), ["src/a.rs".to_string()]);
}

#[test]
fn only_the_first_arrow_after_an_error_counts() {
    let output = "error: mismatched types\n  --> src/a.rs:3:1\n  |\n  = note: also see\n  --> src/b.rs:9:2\n  ::: src/c.rs:4:1\n";
    assert_eq!(compile_errors(output, true), ["src/a.rs".to_string()]);
}

#[test]
fn files_are_once_in_the_order_they_come() {
    let output = "error: one\n  --> src/b.rs:1:1\nerror: two\n  --> src/a.rs:2:2\nerror: three\n  --> src/b.rs:3:3\n";
    assert_eq!(
        compile_errors(output, true),
        ["src/b.rs".to_string(), "src/a.rs".to_string()]
    );
}

#[test]
fn backslashes_become_slashes() {
    let output = "error: mismatched types\n  --> src\\deep\\a.rs:3:1\n";
    assert_eq!(compile_errors(output, true), ["src/deep/a.rs".to_string()]);
}

#[test]
fn tsc_parenthesised_and_colon_forms() {
    assert_eq!(
        compile_errors(
            "src/a.ts(12,5): error TS2741: Property 'x' is missing.\n",
            true
        ),
        ["src/a.ts".to_string()]
    );
    assert_eq!(
        compile_errors(
            "src/a.ts:12:5 - error TS2741: Property 'x' is missing.\n",
            true
        ),
        ["src/a.ts".to_string()]
    );
}

#[test]
fn go_forms() {
    assert_eq!(
        compile_errors("./a.go:12:3: undefined: x\n", true),
        ["./a.go".to_string()]
    );
    assert_eq!(
        compile_errors("a.go:12:3: undefined: x\n", true),
        ["a.go".to_string()]
    );
    assert_eq!(
        compile_errors("    a.go:12:3: undefined: x\n", true),
        Vec::<String>::new()
    );
}

#[test]
fn gcc_clang_and_javac_forms() {
    assert_eq!(
        compile_errors("src/a.c:12:5: error: expected ';'\n", true),
        ["src/a.c".to_string()]
    );
    assert_eq!(
        compile_errors("src/a.c:12:5: fatal error: 'x.h' file not found\n", true),
        ["src/a.c".to_string()]
    );
    assert_eq!(
        compile_errors("/abs/A.java:12: error: cannot find symbol\n", true),
        ["/abs/A.java".to_string()]
    );
}

#[test]
fn maven_form() {
    assert_eq!(
        compile_errors("[ERROR] /abs/A.java:[12,3] cannot find symbol\n", true),
        ["/abs/A.java".to_string()]
    );
}

#[test]
fn a_failing_test_is_not_a_compile_error() {
    assert_eq!(
        compile_errors(
            "thread 'x' panicked at tests/a.rs:12:5:\nassertion failed\n",
            true
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        compile_errors(
            "Traceback (most recent call last):\n  File \"a.py\", line 12, in <module>\n    boom()\nValueError: nope\n",
            true
        ),
        Vec::<String>::new()
    );
}

#[test]
fn cut_off_output_gives_nothing() {
    let output =
        "error: one\n  --> src/a.rs:1:1\nerror: could not compile `app` due to 3 previous errors\n";
    assert_eq!(compile_errors(output, true), Vec::<String>::new());
    let output = "error: could not compile `app` due to 1 previous error\n";
    assert_eq!(compile_errors(output, true), Vec::<String>::new());
    assert_eq!(
        compile_errors(RUSTC_OTHER, true),
        ["src/other.rs".to_string()]
    );
}

/// Several errors in one file are several: the count is of errors, not of files.
#[test]
fn errors_are_counted_not_files() {
    let output = "error: one\n  --> src/a.rs:1:1\nerror: two\n  --> src/a.rs:2:1\nerror: could not compile `app` due to 2 previous errors\n";
    assert_eq!(compile_errors(output, false), ["src/a.rs"]);
}

/// Without a count, a cut output may have lost the one error the job can do something about.
#[test]
fn what_may_be_missing_isnt_guessed() {
    let tsc = "src/a.ts(12,5): error TS2741: no.\n";
    assert_eq!(compile_errors(tsc, true), ["src/a.ts"]);
    assert!(compile_errors(tsc, false).is_empty());
    let go = "./a.go:12:3: undefined: x\n./a.go:13:3: too many errors\n";
    assert!(compile_errors(go, true).is_empty());
}

#[test]
fn a_folder_in_brackets_is_part_of_the_path() {
    let output = "app/(shop)/page.tsx(12,5): error TS2741: no.\n";
    assert_eq!(compile_errors(output, true), ["app/(shop)/page.tsx"]);
}

#[test]
fn only_a_file_thats_there_and_not_in_the_scope_is_off_limits() {
    let repo = TempRepo::with_files(&[("src/a.rs", "x\n"), ("src/other.rs", "x\n")]);
    let guard = PathGuard::new(&repo.path, &["src/a.rs".to_string()], Secrets::built_in()).unwrap();
    let other = Some("src/other.rs".to_string());
    assert_eq!(guard.off_limits("./src/other.rs"), other);
    let whole = guard.root().join("src/other.rs").display().to_string();
    assert_eq!(
        guard.off_limits(&whole),
        other,
        "by its whole path, as javac says it"
    );
    assert_eq!(guard.off_limits("src/a.rs"), None, "the order may write it");
    // As a container names it, or a compiler that runs in a folder below.
    assert_eq!(guard.off_limits("/work/repo/src/other.rs"), None);
    assert_eq!(guard.off_limits("other.rs"), None);
    assert!(guard.refused_writes().is_empty(), "asking isn't trying");
}

#[test]
fn needs_remembers_each_path_once() {
    let repo = TempRepo::with_files(&[("src/a.rs", "x\n")]);
    let guard = PathGuard::new(&repo.path, &["src/**".to_string()], Secrets::built_in()).unwrap();
    guard.needs(&["src/other.rs".to_string(), "src/a.rs".to_string()]);
    guard.needs(&["src/other.rs".to_string()]);
    assert_eq!(
        guard.refused_writes(),
        ["src/other.rs".to_string(), "src/a.rs".to_string()]
    );
}

fn check() -> String {
    format!("{} fail errors.txt", env!("CARGO_BIN_EXE_ork-testtool"))
}

fn workspace(server: &FakeModelServer, errors: &str) -> Workspace {
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": [env!("CARGO_BIN_EXE_ork-testtool")],
    }));
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.write("src/other.rs", "pub struct Thing {\n    pub id: i32,\n}\n");
    ws.write("errors.txt", errors);
    ws.commit("initial");
    ws
}

async fn run(ws: &Workspace, scope: &str, repairs: &str) -> (i32, Vec<Value>) {
    let out = run_cli(
        &[
            "run",
            "--goal",
            "Add a field",
            "--scope",
            scope,
            "--check",
            &check(),
            "--max-repairs",
            repairs,
            "--base",
            "head",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    (out.code, json_lines(&out.stdout))
}

fn job(events: &[Value]) -> String {
    events[0]["job"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn stuck_on_a_file_it_may_not_write_ends_after_one_more_try() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("finish", json!({ "summary": "Added the field" }))
            .tool_call("finish", json!({ "summary": "Added the field" })),
    )
    .await;
    let ws = workspace(&server, RUSTC_OTHER);

    let (code, events) = run(&ws, "src/calc.rs", "5").await;

    assert_eq!(code, exit::CHECKS_FAILED, "{events:?}");
    let report = JobStore::new(&ws.repo)
        .load_report(&job(&events))
        .unwrap()
        .unwrap();
    assert_eq!(report.status, JobStatus::FailedChecks);
    assert_eq!(
        report.reason,
        Some(format!(
            "{} exited 1: every error is in files the order may not write: src/other.rs",
            check()
        ))
    );
    assert_eq!(report.refused_writes, ["src/other.rs".to_string()]);
    assert_eq!(report.repairs_used, 1);
}

#[tokio::test]
async fn an_error_in_a_file_it_may_write_gets_all_its_repairs() {
    let mut script = Script::new();
    for _ in 0..6 {
        script = script.tool_call("finish", json!({ "summary": "Added the field" }));
    }
    let server = FakeModelServer::start(script).await;
    let ws = workspace(&server, RUSTC_CALC);

    let (code, events) = run(&ws, "src/**", "5").await;

    assert_eq!(code, exit::CHECKS_FAILED, "{events:?}");
    let report = JobStore::new(&ws.repo)
        .load_report(&job(&events))
        .unwrap()
        .unwrap();
    assert_eq!(report.status, JobStatus::FailedChecks);
    assert_eq!(report.reason, Some(format!("{} exited 1", check())));
    assert_eq!(report.refused_writes, Vec::<String>::new());
    assert_eq!(report.repairs_used, 5);
}

/// With no repair left it isn't told, but whoever gave the order is.
#[tokio::test]
async fn the_reason_names_the_files_when_there_was_no_other_try() {
    let script = Script::new().tool_call("finish", json!({ "summary": "Added the field" }));
    let server = FakeModelServer::start(script).await;
    let ws = workspace(&server, RUSTC_OTHER);

    let (code, events) = run(&ws, "src/calc.rs", "0").await;

    assert_eq!(code, exit::CHECKS_FAILED, "{events:?}");
    let report = JobStore::new(&ws.repo).load_report(&job(&events));
    let report = report.unwrap().unwrap();
    assert!(
        report
            .reason
            .unwrap()
            .ends_with("may not write: src/other.rs")
    );
    assert_eq!(report.refused_writes, ["src/other.rs"]);
}
