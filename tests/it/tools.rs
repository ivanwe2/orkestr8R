use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::orders::{Form, Order, OrderMode};
use orkestr8r::tools::{Tool, ToolContext, ToolRegistry, ToolResult, answer_schema, args};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::support::temp_repo::TempRepo;

struct Setup {
    repo: TempRepo,
    ctx: ToolContext,
    tools: ToolRegistry,
}

impl Setup {
    fn new(files: &[(&str, &str)], scope: &[&str]) -> Self {
        Self::with(files, scope, &["git status", "git grep"], OrderMode::Write)
    }

    fn with(files: &[(&str, &str)], scope: &[&str], allow: &[&str], mode: OrderMode) -> Self {
        let repo = TempRepo::with_files(files);
        let order = Order {
            goal: "test".into(),
            write_scope: scope.iter().map(|s| s.to_string()).collect(),
            mode,
            ..Default::default()
        };
        let config = OrkConfig {
            allow_commands: allow.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let ctx = ToolContext::new(
            &repo.path,
            &order,
            &config,
            &Env::from_process(),
            CancellationToken::new(),
        )
        .unwrap();
        Self {
            repo,
            ctx,
            tools: ToolRegistry::for_mode(mode),
        }
    }

    async fn call(&self, name: &str, args: Value) -> ToolResult {
        self.tools.call(name, &args.to_string(), &self.ctx).await
    }
}

fn assert_refused(result: &ToolResult, needle: &str) {
    assert!(!result.ok, "expected a refusal, got: {}", result.output);
    assert!(
        result.output.contains(needle),
        "{:?} doesn't mention {needle:?}",
        result.output
    );
}

// read_file

#[tokio::test]
async fn read_file_numbers_the_lines_under_a_header() {
    let s = Setup::new(&[("src/calc.rs", "a\nb\nc\n")], &[]);

    let result = s.call("read_file", json!({ "path": "src/calc.rs" })).await;

    assert!(result.ok);
    assert_eq!(
        result.output,
        "src/calc.rs (lines 1-3 of 3)\n    1 │ a\n    2 │ b\n    3 │ c\n"
    );
}

#[tokio::test]
async fn read_file_reads_a_range() {
    let s = Setup::new(&[("a.txt", "1\n2\n3\n4\n5\n")], &[]);

    let result = s
        .call(
            "read_file",
            json!({ "path": "a.txt", "start": 2, "end": "3" }),
        )
        .await;

    assert_eq!(
        result.output,
        "a.txt (lines 2-3 of 5)\n    2 │ 2\n    3 │ 3\n"
    );
}

#[tokio::test]
async fn read_file_stops_at_400_lines_and_says_how_to_go_on() {
    let long: String = (1..=450).map(|i| format!("line {i}\n")).collect();
    let s = Setup::new(&[("long.txt", &long)], &[]);

    let result = s.call("read_file", json!({ "path": "long.txt" })).await;

    assert!(result.output.starts_with("long.txt (lines 1-400 of 450)\n"));
    assert!(result.output.contains("  400 │ line 400\n"));
    assert!(!result.output.contains("line 401"));
    assert!(
        result
            .output
            .ends_with("… 50 more lines; read_file with start=401 to read on\n")
    );
}

#[tokio::test]
async fn read_file_errors_are_results() {
    let s = Setup::new(&[("src/calc.rs", "x\n"), ("blob.bin", "\0\x01\x02")], &[]);

    assert_refused(
        &s.call("read_file", json!({ "path": "nope.rs" })).await,
        "not found: nope.rs",
    );
    assert_refused(
        &s.call("read_file", json!({ "path": "src" })).await,
        "is a directory; use list_dir",
    );
    assert_refused(
        &s.call("read_file", json!({ "path": "blob.bin" })).await,
        "looks binary",
    );
    assert_refused(
        &s.call("read_file", json!({ "path": "src/calc.rs", "start": 9 }))
            .await,
        "past the end",
    );
}

#[tokio::test]
async fn paths_outside_the_repository_are_refused() {
    let s = Setup::new(&[("a.txt", "a\n")], &["**"]);
    let outside = s.repo.dir.path().join("outside.txt");
    std::fs::write(&outside, "secret\n").unwrap();

    assert_refused(
        &s.call("read_file", json!({ "path": "../outside.txt" }))
            .await,
        "outside the repository",
    );
    assert_refused(
        &s.call("read_file", json!({ "path": "src/../../outside.txt" }))
            .await,
        "outside the repository",
    );
    let absolute = outside.display().to_string();
    assert_refused(
        &s.call("read_file", json!({ "path": absolute })).await,
        "outside the repository",
    );
    assert_refused(
        &s.call("read_file", json!({ "path": ".git/config" })).await,
        "inside .git",
    );
    assert_refused(
        &s.call(
            "write_file",
            json!({ "path": ".git/hooks/pre-commit", "content": "x" }),
        )
        .await,
        "inside .git",
    );
    // macOS doesn't tell upper case from lower, nor does Linux on a Windows drive.
    for path in [".GIT/config", "src/.Git"] {
        let write = json!({ "path": path, "content": "x" });
        assert_refused(&s.call("write_file", write).await, "inside .git");
    }
    // `..` that stays inside is fine
    assert!(
        s.call("read_file", json!({ "path": "src/../a.txt" }))
            .await
            .ok
    );
}

#[tokio::test]
async fn a_symlink_out_of_the_repository_is_refused() {
    let s = Setup::new(&[("a.txt", "a\n")], &["**"]);
    let outside = s.repo.dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret\n").unwrap();
    let link = s.repo.path.join("link");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&outside, &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&outside, &link).is_ok();
    if !made {
        eprintln!("skipped: can't create a symlink here (Windows without the privilege)");
        return;
    }

    assert_refused(
        &s.call("read_file", json!({ "path": "link/secret.txt" }))
            .await,
        "through a link",
    );
    assert_refused(
        &s.call(
            "write_file",
            json!({ "path": "link/new.txt", "content": "x" }),
        )
        .await,
        "through a link",
    );
    assert!(!outside.join("new.txt").exists());
}

// list_dir

#[tokio::test]
async fn list_dir_shows_a_tree_without_ignored_files() {
    let s = Setup::new(
        &[
            ("src/lib.rs", ""),
            ("src/tools/grep.rs", ""),
            ("src/tools/deep/x.rs", ""),
            ("README.md", ""),
            (".gitignore", "target/\n"),
        ],
        &[],
    );
    s.repo.write("notes.txt", "untracked\n");
    s.repo.write("target/debug/ork", "ignored");

    let result = s.call("list_dir", json!({})).await;

    assert!(result.ok);
    assert_eq!(
        result.output,
        ".gitignore\nREADME.md\nnotes.txt\nsrc/\n  lib.rs\n  tools/  (2 files)"
    );

    let deeper = s
        .call("list_dir", json!({ "path": "src", "depth": 3 }))
        .await;
    assert_eq!(
        deeper.output,
        "lib.rs\ntools/\n  deep/\n    x.rs\n  grep.rs"
    );

    let two_levels = s.call("list_dir", json!({ "path": "src" })).await;
    assert_eq!(
        two_levels.output,
        "lib.rs\ntools/\n  deep/  (1 files)\n  grep.rs"
    );
}

#[tokio::test]
async fn list_dir_of_a_file_is_an_error() {
    let s = Setup::new(&[("a.txt", "a\n")], &[]);

    assert_refused(
        &s.call("list_dir", json!({ "path": "a.txt" })).await,
        "not a directory",
    );
}

// grep

#[tokio::test]
async fn grep_finds_lines_as_path_line_text() {
    let s = Setup::new(
        &[
            ("src/calc.rs", "pub fn one() {}\npub fn sum() {}\n"),
            ("README.md", "sum things\n"),
        ],
        &[],
    );

    let result = s.call("grep", json!({ "pattern": "fn sum" })).await;

    assert!(result.ok, "{}", result.output);
    assert_eq!(result.output, "src/calc.rs:2:pub fn sum() {}");
}

#[tokio::test]
async fn grep_without_matches_is_ok() {
    let s = Setup::new(&[("a.txt", "a\n")], &[]);

    let result = s
        .call("grep", json!({ "pattern": "nothing_here_x9" }))
        .await;

    assert_eq!(result, ToolResult::ok("no matches"));
}

#[tokio::test]
async fn grep_takes_extended_regexes() {
    let s = Setup::new(&[("src/calc.rs", "pub fn sum() {}\n")], &[]);

    let escaped = s.call("grep", json!({ "pattern": "fn sum\\(\\)" })).await;
    assert!(escaped.ok, "{}", escaped.output);
    assert_eq!(escaped.output, "src/calc.rs:1:pub fn sum() {}");

    let alternated = s.call("grep", json!({ "pattern": "nope|sum\\(" })).await;
    assert!(alternated.ok, "{}", alternated.output);
    assert_eq!(alternated.output, "src/calc.rs:1:pub fn sum() {}");
}

#[tokio::test]
async fn grep_narrows_by_glob_and_path() {
    let s = Setup::new(
        &[
            ("src/calc.rs", "sum\n"),
            ("src/deep/more.rs", "sum\n"),
            ("README.md", "sum\n"),
            ("tests/t.rs", "sum\n"),
        ],
        &[],
    );

    let by_glob = s
        .call("grep", json!({ "pattern": "sum", "glob": "*.rs" }))
        .await;
    let mut lines: Vec<&str> = by_glob.output.lines().collect();
    lines.sort();
    assert_eq!(
        lines,
        [
            "src/calc.rs:1:sum",
            "src/deep/more.rs:1:sum",
            "tests/t.rs:1:sum"
        ]
    );

    let by_path = s
        .call("grep", json!({ "pattern": "sum", "path": "tests" }))
        .await;
    assert_eq!(by_path.output, "tests/t.rs:1:sum");
}

// write_file

#[tokio::test]
async fn write_file_creates_a_new_file_and_its_directories() {
    let s = Setup::new(&[("a.txt", "a\n")], &["src/**"]);

    let result = s
        .call(
            "write_file",
            json!({ "path": "src/new/sum.rs", "content": "pub fn sum() {}\n// end\n" }),
        )
        .await;

    assert_eq!(result, ToolResult::ok("wrote 2 lines to src/new/sum.rs"));
    assert_eq!(s.repo.read("src/new/sum.rs"), "pub fn sum() {}\n// end\n");
}

#[tokio::test]
async fn write_file_never_overwrites() {
    let s = Setup::new(&[("src/calc.rs", "keep me\n")], &["src/**"]);

    let result = s
        .call(
            "write_file",
            json!({ "path": "src/calc.rs", "content": "gone" }),
        )
        .await;

    assert_refused(&result, "exists; use edit_file");
    assert_eq!(s.repo.read("src/calc.rs"), "keep me\n");
}

#[tokio::test]
async fn writes_outside_the_scope_are_refused() {
    let s = Setup::new(
        &[("src/calc.rs", "x\n"), ("Cargo.toml", "[package]\n")],
        &["src/*.rs"],
    );

    let result = s
        .call(
            "write_file",
            json!({ "path": "src/deep/x.rs", "content": "x" }),
        )
        .await;
    assert_refused(&result, "outside the files you may change (src/*.rs)");
    let result = s
        .call(
            "edit_file",
            json!({ "path": "Cargo.toml", "old": "[package]", "new": "[lib]" }),
        )
        .await;
    assert_refused(&result, "outside the files you may change");
    assert!(
        s.call(
            "write_file",
            json!({ "path": "src/new.rs", "content": "x" })
        )
        .await
        .ok
    );

    let none = Setup::new(&[("a.txt", "a\n")], &[]);
    assert_refused(
        &none
            .call("write_file", json!({ "path": "b.txt", "content": "x" }))
            .await,
        "may not change any files",
    );
}

#[tokio::test]
async fn refused_writes_are_remembered_once_in_order() {
    let s = Setup::new(
        &[("src/calc.rs", "x\n"), ("Cargo.toml", "[package]\n")],
        &["src/*.rs"],
    );

    // A refusal outside the scope is remembered, once, in the order first tried.
    for path in ["docs/stats.md", "Cargo.toml", "docs/stats.md"] {
        let result = s
            .call("write_file", json!({ "path": path, "content": "x" }))
            .await;
        assert_refused(
            &result,
            &format!("refused: {path} is outside the files you may change (src/*.rs)"),
        );
        assert!(
            result.output.contains("call ask, or finish"),
            "{}",
            result.output
        );
    }
    // Other refusals aren't: a secret, .git, outside the repo, a read.
    for (tool, args) in [
        (
            "write_file",
            json!({ "path": ".git/config", "content": "x" }),
        ),
        ("write_file", json!({ "path": "../out.rs", "content": "x" })),
        ("read_file", json!({ "path": "nope.rs" })),
    ] {
        assert!(!s.call(tool, args).await.ok);
    }
    assert_eq!(
        s.ctx.guard.refused_writes(),
        vec!["docs/stats.md".to_string(), "Cargo.toml".to_string()]
    );

    // A read-only order (an empty scope) remembers nothing.
    let none = Setup::new(&[("a.txt", "a\n")], &[]);
    assert!(
        !none
            .call("write_file", json!({ "path": "b.txt", "content": "x" }))
            .await
            .ok
    );
    assert!(none.ctx.guard.refused_writes().is_empty());
}

#[tokio::test]
async fn refused_writes_stop_at_ten() {
    let s = Setup::new(&[("src/calc.rs", "x\n")], &["src/*.rs"]);

    for i in 0..12 {
        let path = format!("docs/{i}.md");
        assert!(
            !s.call("write_file", json!({ "path": path, "content": "x" }))
                .await
                .ok
        );
    }

    let refused = s.ctx.guard.refused_writes();
    assert_eq!(refused.len(), 10);
    assert_eq!(refused[0], "docs/0.md");
    assert_eq!(refused[9], "docs/9.md");
}

// edit_file

#[tokio::test]
async fn edit_file_replaces_the_one_match_and_shows_the_lines() {
    let s = Setup::new(
        &[("src/calc.rs", "a\nb\nc\nfn one() {\n    1\n}\nd\ne\nf\ng\n")],
        &["src/**"],
    );

    let result = s
        .call("edit_file", json!({ "path": "src/calc.rs", "old": "fn one() {\n    1\n}", "new": "fn one() {\n    1 + 0\n}" }))
        .await;

    assert!(result.ok, "{}", result.output);
    assert_eq!(
        s.repo.read("src/calc.rs"),
        "a\nb\nc\nfn one() {\n    1 + 0\n}\nd\ne\nf\ng\n"
    );
    assert_eq!(
        result.output,
        "edited src/calc.rs (-3 +3 lines)\n    1 │ a\n    2 │ b\n    3 │ c\n    4 │ fn one() {\n    5 │     1 + 0\n    6 │ }\n    7 │ d\n    8 │ e\n    9 │ f\n"
    );
}

#[tokio::test]
async fn edit_file_needs_an_exact_unique_match() {
    let s = Setup::new(&[("src/calc.rs", "let x = 1;\nlet y = 1;\n")], &["src/**"]);

    let missing = s
        .call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "let  x = 1;", "new": "z" }),
        )
        .await;
    assert_refused(
        &missing,
        "not found in src/calc.rs; read_file the region again, whitespace must match",
    );
    let twice = s
        .call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "= 1;", "new": "= 2;" }),
        )
        .await;
    assert_refused(&twice, "found 2 times");
    let empty = s
        .call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "", "new": "z" }),
        )
        .await;
    assert_refused(&empty, "old is empty");
    let new_file = s
        .call(
            "edit_file",
            json!({ "path": "src/new.rs", "old": "a", "new": "b" }),
        )
        .await;
    assert_refused(&new_file, "use write_file for new files");
    assert_eq!(
        s.repo.read("src/calc.rs"),
        "let x = 1;\nlet y = 1;\n",
        "unchanged"
    );
}

#[tokio::test]
async fn edit_file_shows_the_closest_lines_when_old_isnt_found() {
    let content = "intro\nork stats [--by model|role]\n                                           the scoreboard: per model and kind, how often its jobs pass and land;\nmore\n";
    let s = Setup::new(&[("docs/cli.md", content)], &["docs/**"]);

    let result = s
        .call(
            "edit_file",
            json!({
                "path": "docs/cli.md",
                "old": "the  scoreboard:  per model and kind, how often its jobs pass and land;",
                "new": "x"
            }),
        )
        .await;

    assert!(!result.ok, "{}", result.output);
    assert!(
        result.output.contains("not found in docs/cli.md"),
        "{}",
        result.output
    );
    assert!(
        result.output.contains("the closest lines in the file:"),
        "{}",
        result.output
    );
    assert!(result.output.contains("3 │"), "{}", result.output);
    assert!(
        result.output.contains("(only the whitespace differs)"),
        "{}",
        result.output
    );
    assert_eq!(s.repo.read("docs/cli.md"), content, "unchanged");

    let nowhere = s
        .call(
            "edit_file",
            json!({ "path": "docs/cli.md", "old": "zzz qqq", "new": "x" }),
        )
        .await;
    assert_refused(&nowhere, "not found in docs/cli.md");
    assert!(
        !nowhere.output.contains("the closest lines in the file:"),
        "{}",
        nowhere.output
    );
}

#[tokio::test]
async fn edit_file_keeps_crlf_line_endings() {
    let s = Setup::new(&[("win.txt", "a\r\nb\r\nc\r\n")], &["*.txt"]);

    let result = s
        .call(
            "edit_file",
            json!({ "path": "win.txt", "old": "a\nb", "new": "a\nB\nb2" }),
        )
        .await;

    assert!(result.ok, "{}", result.output);
    assert_eq!(s.repo.read("win.txt"), "a\r\nB\r\nb2\r\nc\r\n");
}

// run

#[tokio::test]
async fn run_runs_an_allowed_command() {
    let s = Setup::new(&[("a.txt", "a\n")], &[]);
    s.repo.write("b.txt", "new\n");

    let result = s.call("run", json!({ "cmd": "git status --short" })).await;

    assert!(result.ok, "{}", result.output);
    assert!(result.output.starts_with("exit 0 in "), "{}", result.output);
    assert!(result.output.contains("?? b.txt"), "{}", result.output);
}

#[tokio::test]
async fn a_failing_command_is_still_ok_with_its_exit_code() {
    let s = Setup::new(&[("a.txt", "a\n")], &[]);

    let result = s
        .call("run", json!({ "cmd": "git grep -q nothing_matches_x9" }))
        .await;

    assert!(result.ok, "the command ran; the model reads the exit code");
    assert!(result.output.starts_with("exit 1 in "), "{}", result.output);
}

#[tokio::test]
async fn run_refuses_what_isnt_allowed() {
    let s = Setup::new(&[("a.txt", "a\n")], &[]);

    assert_refused(
        &s.call("run", json!({ "cmd": "git push" })).await,
        "allowed: git status, git grep",
    );
    assert_refused(
        &s.call("run", json!({ "cmd": "git status && rm -rf ." }))
            .await,
        "metacharacter",
    );
}

// the registry and the arguments

#[tokio::test]
async fn readonly_orders_get_no_writing_tools() {
    let s = Setup::with(
        &[("a.txt", "a\n")],
        &["**"],
        &["git status"],
        OrderMode::Readonly,
    );

    let names: Vec<&str> = s.tools.tools().iter().map(|tool| tool.name()).collect();
    assert_eq!(names, ["read_file", "list_dir", "grep", "finish"]);
    let schema_names: Vec<String> = s
        .tools
        .schemas()
        .into_iter()
        .map(|schema| schema.name)
        .collect();
    assert_eq!(schema_names, names);
    assert_refused(
        &s.call("write_file", json!({ "path": "b.txt", "content": "x" }))
            .await,
        "unknown tool `write_file`",
    );

    let all = ToolRegistry::for_mode(OrderMode::Write);
    assert_eq!(all.tools().len(), 8);
}

#[tokio::test]
async fn bad_calls_come_back_with_the_expected_schema() {
    let s = Setup::new(&[("a.txt", "a\n")], &[]);

    let unknown = s.call("format_disk", json!({ "path": "a.txt" })).await;
    assert_refused(
        &unknown,
        "unknown tool `format_disk`; the tools are: read_file, list_dir, grep",
    );
    let broken = s
        .tools
        .call("read_file", r#"{"path": "a.txt""#, &s.ctx)
        .await;
    assert_refused(&broken, "not valid JSON");
    assert_refused(
        &broken,
        r#"Expected arguments: {"type":"object","properties":{"path":{"type":"string"}"#,
    );
    let missing = s.call("read_file", json!({ "where": "a.txt" })).await;
    assert_refused(&missing, "`path` is required");
}

#[test]
fn argument_validation_cases() {
    let schema = json!({
        "type": "object",
        "properties": {
            "path": { "type": "string" },
            "start": { "type": "integer" },
            "all": { "type": "boolean" },
            "tags": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["path"]
    });

    assert_eq!(
        args::validate(r#"{"path": "a"}"#, &schema).unwrap(),
        json!({ "path": "a" })
    );
    assert_eq!(
        args::validate(
            r#"{"path": "a", "start": "10", "all": "true", "extra": 1}"#,
            &schema
        )
        .unwrap(),
        json!({ "path": "a", "start": 10, "all": true, "extra": 1 }),
        "plain conversions, unknown keys kept and ignored"
    );
    assert_eq!(
        args::validate("", &json!({ "type": "object" })).unwrap(),
        json!({})
    );

    let err = |raw: &str| args::validate(raw, &schema).unwrap_err();
    assert!(err("[1, 2]").contains("must be a JSON object"));
    assert!(err("{}").contains("`path` is required"));
    assert!(err(r#"{"path": 3}"#).contains("`path` must be a string"));
    assert!(err(r#"{"path": "a", "start": "ten"}"#).contains("`start` must be an integer"));
    assert!(err(r#"{"path": "a", "start": 1.5}"#).contains("`start` must be an integer"));
    assert!(
        err(r#"{"path": "a", "tags": ["x", 2]}"#).contains("`tags` must be an array of strings")
    );
    assert!(err(r#"{"path": "a", "all": "yes"}"#).contains("`all` must be true or false"));
}

/// A directory symlink, or false where that isn't allowed (Windows without the privilege).
fn symlink_dir(target: &std::path::Path, link: &std::path::Path) -> bool {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link).is_ok();
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(target, link).is_ok();
}

#[tokio::test]
async fn a_link_into_dot_git_is_refused_though_it_looks_fine() {
    let s = Setup::new(&[("src/lib.rs", "x\n")], &["src/**"]);
    if !symlink_dir(
        &s.repo.path.join(".git/hooks"),
        &s.repo.path.join("src/hooks"),
    ) {
        eprintln!("skipped: can't create a symlink here");
        return;
    }

    let write = s
        .call(
            "write_file",
            json!({ "path": "src/hooks/pre-commit", "content": "#!/bin/sh\n" }),
        )
        .await;
    assert_refused(&write, "leads into .git through a link");
    assert!(!s.repo.path.join(".git/hooks/pre-commit").exists());
    let read = s
        .call(
            "read_file",
            json!({ "path": "src/hooks/pre-commit.sample" }),
        )
        .await;
    assert_refused(&read, "leads into .git through a link");
}

#[tokio::test]
async fn the_scope_is_judged_on_where_a_link_really_leads() {
    let s = Setup::new(
        &[("src/lib.rs", "x\n"), ("docs/readme.md", "y\n")],
        &["docs/**"],
    );
    if !symlink_dir(&s.repo.path.join("src"), &s.repo.path.join("docs/code")) {
        eprintln!("skipped: can't create a symlink here");
        return;
    }

    // docs/code/new.rs looks in scope, but it's really src/new.rs
    let write = s
        .call(
            "write_file",
            json!({ "path": "docs/code/new.rs", "content": "x" }),
        )
        .await;
    assert_refused(
        &write,
        "src/new.rs is outside the files you may change (docs/**)",
    );
    // reading through a link that stays inside is fine
    assert!(
        s.call("read_file", json!({ "path": "docs/code/lib.rs" }))
            .await
            .ok
    );
}

#[tokio::test]
async fn grep_globs_cannot_lead_outside() {
    let s = Setup::new(&[("src/calc.rs", "sum\n")], &[]);

    for glob in ["../*", ".git/**", "src/../../x", "/etc/*"] {
        let result = s
            .call("grep", json!({ "pattern": "sum", "glob": glob }))
            .await;
        assert_refused(&result, "no `..`, `.git` or absolute paths");
    }
    assert!(
        s.call("grep", json!({ "pattern": "sum", "glob": "src/*.rs" }))
            .await
            .ok
    );
}

#[cfg(windows)]
#[tokio::test]
async fn windows_names_that_alias_other_files_are_refused() {
    let s = Setup::new(&[("a.txt", "a\n")], &["**"]);

    for path in ["a.txt:hidden", r".git.\config", r"src. \x.rs"] {
        let result = s
            .call("write_file", json!({ "path": path, "content": "x" }))
            .await;
        assert!(!result.ok, "{path}: {}", result.output);
    }
}

#[test]
fn normalize_line_rewrites_windows_paths_to_slashes() {
    assert_eq!(
        orkestr8r::tools::grep::normalize_line("src\\calc.rs:12:fn sum() {}"),
        "src/calc.rs:12:fn sum() {}"
    );
}

#[test]
fn normalize_line_leaves_backslashes_in_the_matched_text() {
    assert_eq!(
        orkestr8r::tools::grep::normalize_line(r#"src\calc.rs:12:let p = r"C:\temp\";"#),
        r#"src/calc.rs:12:let p = r"C:\temp\";"#
    );
}

#[test]
fn normalize_line_keeps_lines_that_already_use_slashes() {
    assert_eq!(
        orkestr8r::tools::grep::normalize_line("src/calc.rs:12:fn sum() {}"),
        "src/calc.rs:12:fn sum() {}"
    );
}

#[test]
fn normalize_line_strips_a_leading_dot_backslash() {
    assert_eq!(
        orkestr8r::tools::grep::normalize_line(r".\src\calc.rs:12:fn sum() {}"),
        "src/calc.rs:12:fn sum() {}"
    );
}

#[test]
fn normalize_line_handles_one_digit_line_numbers() {
    assert_eq!(
        orkestr8r::tools::grep::normalize_line(r"a\b.rs:5:x\y"),
        "a/b.rs:5:x\\y"
    );
}

#[test]
fn normalize_line_ignores_colons_and_digits_in_the_matched_text() {
    assert_eq!(
        orkestr8r::tools::grep::normalize_line(r#"src\a.rs:7:let t = "10:30";"#),
        r#"src/a.rs:7:let t = "10:30";"#
    );
}

#[test]
fn the_first_messages_tree_goes_as_deep_as_fits() {
    use orkestr8r::tools::list_dir::render_fit;

    // A small repo: every level, so `Pages/index.ts` isn't guessed as `Pages.ts`.
    let small: Vec<String> = [
        "README.md",
        "src/collections/Pages/index.ts",
        "src/collections/Users/index.ts",
        "src/payload.config.ts",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let tree = render_fit(&small, 200);
    assert!(tree.contains("      index.ts"), "{tree}");
    assert!(!tree.contains("files)"), "nothing cut:\n{tree}");

    // A big one: as many levels as fit, deeper ones counted, never over the budget.
    let big: Vec<String> = (0..40)
        .flat_map(|d| (0..10).map(move |f| format!("src/mod{d}/deep/file{f}.rs")))
        .collect();
    let tree = render_fit(&big, 50);
    assert!(tree.lines().count() <= 51, "{tree}");
    assert!(tree.contains("mod0/"), "{tree}");
    assert!(
        tree.contains("files)"),
        "deeper levels show a count:\n{tree}"
    );
}

#[tokio::test]
async fn a_stub_from_the_history_isnt_written_as_a_files_content() {
    let s = Setup::new(&[("src/a.rs", "fn a() {}\n")], &["src/**"]);
    let stub = "[3000 chars removed from the history to save context]";

    let written = s
        .call("write_file", json!({ "path": "src/b.rs", "content": stub }))
        .await;
    let edited = s
        .call(
            "edit_file",
            json!({ "path": "src/a.rs", "old": "fn a() {}", "new": stub }),
        )
        .await;

    for result in [written, edited] {
        assert!(!result.ok);
        assert!(
            result.output.contains("placeholder from your history"),
            "{}",
            result.output
        );
    }
    assert!(!s.repo.path.join("src/b.rs").exists());
    assert_eq!(s.repo.read("src/a.rs"), "fn a() {}\n");
}

// secret files

#[tokio::test]
async fn secret_files_are_never_read_or_written() {
    let s = Setup::new(
        &[
            (".env", "TOKEN=abc\n"),
            (".env.example", "TOKEN=\n"),
            ("config/.env.local", "TOKEN=def\n"),
            ("certs/server.key", "KEY\n"),
            ("src/a.rs", "fn a() {}\n"),
        ],
        &["**"],
    );

    for path in [".env", "config/.env.local", "certs/server.key"] {
        let read = s.call("read_file", json!({ "path": path })).await;
        assert!(!read.ok, "{path}: {}", read.output);
        assert!(read.output.contains("is a secret file"), "{}", read.output);
    }
    let example = s.call("read_file", json!({ "path": ".env.example" })).await;
    assert!(example.ok, "templates are fine: {}", example.output);

    let write = s
        .call(
            "write_file",
            json!({ "path": "deploy/.env", "content": "X=1\n" }),
        )
        .await;
    assert!(
        write.output.contains("is a secret file"),
        "{}",
        write.output
    );
    // list_dir still shows the names: knowing a .env exists isn't the secret
    let listed = s.call("list_dir", json!({})).await;
    assert!(listed.output.contains(".env"), "{}", listed.output);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_secret_file_is_refused_too() {
    let s = Setup::new(
        &[(".env", "TOKEN=abc\n"), ("src/a.rs", "fn a() {}\n")],
        &["src/**"],
    );
    std::os::unix::fs::symlink(s.repo.path.join(".env"), s.repo.path.join("src/notes.txt"))
        .unwrap();

    let read = s
        .call("read_file", json!({ "path": "src/notes.txt" }))
        .await;

    assert!(read.output.contains("is a secret file"), "{}", read.output);
}

#[tokio::test]
async fn grep_leaves_secret_files_out() {
    let s = Setup::new(
        &[
            (".env", "TOKEN=abc\n"),
            ("src/a.rs", "// TOKEN goes here\n"),
        ],
        &["src/**"],
    );

    let found = s.call("grep", json!({ "pattern": "TOKEN" })).await;

    assert!(found.ok, "{}", found.output);
    assert!(found.output.contains("src/a.rs"), "{}", found.output);
    assert!(!found.output.contains("abc"), "{}", found.output);
}

/// The `finish` schema a registry offers, as the model sees it.
fn finish_schema(tools: &ToolRegistry) -> Value {
    tools
        .schemas()
        .into_iter()
        .find(|schema| schema.name == "finish")
        .unwrap()
        .parameters
}

#[test]
fn a_plain_job_offers_no_answer_field() {
    let tools = ToolRegistry::for_mode(OrderMode::Write);

    let schema = finish_schema(&tools);

    assert_eq!(schema["required"], json!(["summary"]));
    assert!(schema["properties"].get("answer").is_none(), "{schema:#}");
    assert!(
        !tools
            .schema(orkestr8r::tools::Tool::Finish)
            .description
            .contains("`answer`"),
        "{}",
        tools.schema(orkestr8r::tools::Tool::Finish).description
    );
}

#[test]
fn a_review_job_offers_answer_as_required() {
    let tools = ToolRegistry::for_mode(OrderMode::Readonly).with_answer(Form::Findings);

    let schema = finish_schema(&tools);

    assert_eq!(schema["required"], json!(["summary", "answer"]));
    assert_eq!(
        schema["properties"]["summary"]["description"],
        "A sentence or two"
    );
    let answer = &schema["properties"]["answer"];
    assert_eq!(answer["type"], "object");
    assert_eq!(answer["required"], json!(["findings", "checked"]));
    assert_eq!(
        answer["properties"]["findings"]["items"]["required"],
        json!(["path", "line", "what", "case"])
    );
    assert!(
        tools
            .schema(orkestr8r::tools::Tool::Finish)
            .description
            .contains("all of it in `answer`"),
        "{}",
        tools.schema(orkestr8r::tools::Tool::Finish).description
    );
    // The loop validates leniently: a call without `answer` isn't malformed.
    assert_eq!(
        tools.finish_schema().parameters["required"],
        json!(["summary"])
    );
}

#[test]
fn each_form_offers_its_own_answer_shape() {
    let cases = [
        (
            Form::Criticism,
            json!(["findings", "checked"]),
            json!(["order", "what", "fix"]),
        ),
        (
            Form::Places,
            json!(["answer", "places"]),
            json!(["path", "from", "to", "why"]),
        ),
        (
            Form::Plan,
            // None: once there's a plan, its `changes` are enough.
            Value::Null,
            json!(["id", "needs", "goal", "write_scope", "checks"]),
        ),
    ];
    for (form, required, item_required) in cases {
        let tools = ToolRegistry::for_mode(OrderMode::Readonly).with_answer(form);
        let schema = finish_schema(&tools);
        assert_eq!(schema["required"], json!(["summary", "answer"]), "{form:?}");
        let answer = &schema["properties"]["answer"];
        assert_eq!(answer["required"], required, "{form:?}");
        let items = match form {
            Form::Criticism => &answer["properties"]["findings"]["items"],
            Form::Places => &answer["properties"]["places"]["items"],
            Form::Plan => &answer["properties"]["orders"]["items"],
            Form::Findings | Form::Proof => unreachable!(),
        };
        assert_eq!(items["required"], item_required, "{form:?}");
    }

    // Proof is a flat object, not a list: its own shape, no items.
    let tools = ToolRegistry::for_mode(OrderMode::Write).with_answer(Form::Proof);
    let schema = finish_schema(&tools);
    assert_eq!(schema["required"], json!(["summary", "answer"]));
    let answer = &schema["properties"]["answer"];
    assert_eq!(answer["required"], json!(["proved"]));
    for field in ["proved", "test", "message", "sentence", "source", "reason"] {
        assert!(answer["properties"].get(field).is_some(), "{field}");
    }
}

#[test]
fn secret_patterns_ignore_case_everywhere() {
    let secrets = orkestr8r::secrets::Secrets::built_in();
    assert!(secrets.is_secret(".ENV"));
    assert!(secrets.is_secret("Config/Server.KEY"));
    assert!(!secrets.is_secret(".env.EXAMPLE"));
}

#[test]
fn logins_of_everyday_tools_are_secret() {
    let secrets = orkestr8r::secrets::Secrets::built_in();
    for path in [
        ".envrc",
        "infra/prod.tfstate",
        "infra/terraform.tfstate.backup",
        "app/release.keystore",
        "dotfiles/.aws/credentials",
        ".docker/config.json",
        "dotfiles/.kube/config",
        ".cargo/credentials.toml",
        "www/.htpasswd",
    ] {
        assert!(secrets.is_secret(path), "{path}");
    }
    for path in [
        "config.json",
        "docs/credentials.md",
        "src/credentials.rs",
        ".cargo/config.toml",
        "locales/en/auth.json",
    ] {
        assert!(!secrets.is_secret(path), "{path}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn grep_isnt_fooled_by_a_colon_in_a_directory_name() {
    // `dir:1:x/.env:2:…` could be read as the file `dir`: every reading is checked.
    let s = Setup::new(
        &[
            ("dir:1:x/.env", "TOKEN=abc\nTOKEN=def\n"),
            ("src/a.rs", "// TOKEN\n"),
        ],
        &["src/**"],
    );

    let found = s.call("grep", json!({ "pattern": "TOKEN" })).await;

    assert!(found.output.contains("src/a.rs"), "{}", found.output);
    assert!(
        !found.output.contains("abc") && !found.output.contains("def"),
        "{}",
        found.output
    );
}

/// What gpt-oss-20b sent on a real order: other harnesses' names. It got the file's first 400 lines instead of the
/// ones it asked for, and "unknown tool" until the job gave up.
#[test]
fn another_harnesss_names_are_taken_for_ours() {
    let tools = ToolRegistry::for_mode(OrderMode::Write);
    let cases = [
        (
            "read_file",
            json!({ "file_path": "a.rs", "line_start": 560, "end_line": "620" }),
            "read_file",
            json!({ "path": "a.rs", "start": 560, "end": 620 }),
        ),
        (
            "search",
            json!({ "path": "src", "query": "sendJson" }),
            "grep",
            json!({ "path": "src", "pattern": "sendJson" }),
        ),
        (
            "str_replace",
            json!({ "path": "a.rs", "old_str": "x", "new_str": "y" }),
            "edit_file",
            json!({ "path": "a.rs", "old": "x", "new": "y" }),
        ),
        // Ours wins when both are there; the other one is said to be ignored.
        (
            "read_file",
            json!({ "path": "a.rs", "start": 5, "from": 9 }),
            "read_file",
            json!({ "path": "a.rs", "start": 5, "from": 9 }),
        ),
    ];
    for (name, sent, tool, args) in cases {
        let (found, taken) = tools.prepare(name, &sent.to_string()).unwrap();
        assert_eq!((found.name(), &taken), (tool, &args), "{name} {sent}");
    }
}

/// Another name opens no door: a read-only job has no write_file under any of them.
#[test]
fn another_name_gives_no_tool_the_job_does_not_have() {
    let tools = ToolRegistry::for_mode(OrderMode::Readonly);
    for name in ["write", "create_file", "edit", "str_replace", "bash"] {
        let args = json!({ "path": "a.rs", "content": "x", "old": "x", "new": "y", "cmd": "ls" });
        let said = tools.prepare(name, &args.to_string()).unwrap_err();
        assert!(said.contains("unknown tool"), "{name}: {said}");
    }
}

#[test]
fn an_argument_nobody_reads_is_said() {
    let schema = json!({ "properties": { "path": {}, "pattern": {} } });
    let sent = json!({ "path": "src", "pattern": "x", "max_results": 20 });
    let said = args::ignored(&sent, &schema).unwrap();
    assert!(
        said.contains("max_results") && said.contains("path, pattern"),
        "{said}"
    );
    assert_eq!(args::ignored(&json!({ "path": "src" }), &schema), None);
}

/// Models fill in the fields in the order the schema has them, many because their server makes them: DeepSeek, Qwen
/// and GLM wrote every edit's new text before the old one, since the keys went out sorted by name.
#[test]
fn a_tools_fields_go_out_in_the_order_they_are_written() {
    let sent = |tool: Tool| serde_json::to_string(&tool.schema()).unwrap();
    let in_order = |text: &str, names: &[&str]| {
        let places: Vec<_> = (names.iter())
            .map(|name| text.find(&format!("\"{name}\":{{")).expect(name))
            .collect();
        assert!(places.is_sorted(), "{names:?}: {text}");
    };
    in_order(&sent(Tool::EditFile), &["path", "old", "new"]);
    in_order(&sent(Tool::WriteFile), &["path", "content"]);
    in_order(&sent(Tool::Grep), &["pattern", "path", "glob"]);
    // An answer in a set form too: a plan's orders before what goes with them, a finding's place before its words.
    let findings = serde_json::to_string(&answer_schema(Form::Findings)).unwrap();
    in_order(&findings, &["path", "line", "what", "case"]);
}

// delete_file

/// What the order may change, and what wasn't there when the job began: a command's leftovers (#298). Nothing else.
#[tokio::test]
async fn delete_file_takes_what_is_in_scope_or_new() {
    let there = [
        ("src/a.rs", "a"),
        ("docs/x.md", "x"),
        ("docs/[a].md", "x"),
        ("-y.txt", "y"),
    ];
    let s = Setup::new(&there, &["src/**"]);
    for new in ["cover.out", "-x.txt", "docs/[b].md", "server.pem"] {
        std::fs::write(s.repo.path.join(new), "new").unwrap();
    }
    let delete = async |path: &str| s.call("delete_file", json!({ "path": path })).await;

    for path in ["src/a.rs", "cover.out", "-x.txt", "docs/[b].md"] {
        let result = delete(path).await;
        assert!(result.ok, "{}", result.output);
        assert_eq!(result.output, format!("deleted {path}"));
        assert!(!s.repo.path.join(path).exists(), "{path}");
    }

    for path in ["docs/x.md", "docs/[a].md", "-y.txt"] {
        assert_refused(
            &delete(path).await,
            "outside the files you may change (src/**)",
        );
        assert!(s.repo.path.join(path).exists(), "{path}");
    }
    assert_eq!(
        s.ctx.guard.refused_writes(),
        ["docs/x.md", "docs/[a].md", "-y.txt"]
    );
    assert_refused(&delete("server.pem").await, "secret file");
    assert_refused(&delete(".git/HEAD").await, ".git");
    assert_refused(&delete("../x").await, "outside the repository");
    assert_refused(&delete("docs").await, "is a folder");
    assert_refused(&delete("src/a.rs").await, "doesn't exist");
}

/// The commit the job started from counts, not what the model's branch has by now.
#[tokio::test]
async fn delete_file_goes_by_where_the_job_began() {
    let mut s = Setup::new(&[("docs/x.md", "x")], &["src/**"]);
    let git = |args: &[&str]| crate::support::temp_repo::git(&s.repo.path, args);
    let base = git(&["rev-parse", "HEAD"]).trim().to_string();
    std::fs::write(s.repo.path.join("cover.out"), "an earlier try left it").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "more"]);

    assert_refused(
        &s.call("delete_file", json!({ "path": "cover.out" })).await,
        "outside",
    );
    s.ctx.base = base;
    assert!(
        s.call("delete_file", json!({ "path": "cover.out" }))
            .await
            .ok
    );
    assert_refused(
        &s.call("delete_file", json!({ "path": "docs/x.md" })).await,
        "outside",
    );
    // Nobody can say what was there: it stays.
    std::fs::write(s.repo.path.join("new.txt"), "new").unwrap();
    s.ctx.base = "nothing".into();
    assert_refused(
        &s.call("delete_file", json!({ "path": "new.txt" })).await,
        "outside",
    );
}

#[cfg(unix)]
#[tokio::test]
async fn delete_file_leaves_links_alone() {
    let s = Setup::new(&[("src/a.rs", "a")], &["src/**"]);
    let link =
        |to: &str, name: &str| std::os::unix::fs::symlink(to, s.repo.path.join(name)).unwrap();
    link("src/a.rs", "latest");
    link("src", "folder");

    assert_refused(
        &s.call("delete_file", json!({ "path": "latest" })).await,
        "is a link",
    );
    assert!(s.repo.path.join("src/a.rs").exists());
    // Through a link it's the real file that counts, and that one is in scope.
    assert!(
        s.call("delete_file", json!({ "path": "folder/a.rs" }))
            .await
            .ok
    );
}

/// The disk doesn't tell the two names apart, git does.
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn delete_file_knows_a_file_by_its_real_name() {
    let s = Setup::new(&[("docs/x.md", "x")], &["src/**"]);
    assert_refused(
        &s.call("delete_file", json!({ "path": "DOCS/X.md" })).await,
        "outside",
    );
    assert!(s.repo.path.join("docs/x.md").exists());
}
