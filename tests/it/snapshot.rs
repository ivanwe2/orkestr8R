//! T10: a job starts from your working tree when it has uncommitted changes, and lands the way it
//! started (as uncommitted changes, or as a commit).

use orkestr8r::cli::exit;
use orkestr8r::env::Env;
use orkestr8r::git::Git;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::JobStatus;
use orkestr8r::process::ProcessRunner;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::{TempRepo, git};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn new_git() -> Git {
    Git::new(ProcessRunner::new(Env::from_process()))
}

fn add_sum() -> Value {
    json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" })
}

fn adds_sum() -> Script {
    Script::new()
        .tool_call("edit_file", add_sum())
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

/// A repo with src/calc.rs and README.md committed.
async fn workspace(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.write("README.md", "# calc\n");
    ws.commit("initial");
    (ws, server)
}

async fn ork(ws: &Workspace, args: &[&str]) -> (i32, Vec<Value>, String) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout), out.stderr)
}

/// `ork run` adding Sum to src/calc.rs; returns the job id and its events.
async fn run(ws: &Workspace, extra: &[&str]) -> (String, Vec<Value>) {
    let mut args = vec![
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/**",
        "--check",
        CHECK,
    ];
    args.extend_from_slice(extra);
    let (code, events, stderr) = ork(ws, &args).await;
    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    let job = events[0]["job"].as_str().unwrap().to_string();
    (job, events)
}

fn read(ws: &Workspace, rel: &str) -> String {
    std::fs::read_to_string(ws.repo.join(rel)).unwrap()
}

fn status(ws: &Workspace) -> String {
    git(
        &ws.repo,
        &["status", "--porcelain=v2", "--untracked-files=all"],
    )
}

#[tokio::test]
async fn the_snapshot_has_your_uncommitted_work_but_not_ignored_files() {
    let repo = TempRepo::with_files(&[
        ("kept.txt", "a\n"),
        ("gone.txt", "b\n"),
        ("staged.txt", "c\n"),
        (".gitignore", "target/\n"),
    ]);
    repo.write("kept.txt", "a changed\n");
    std::fs::remove_file(repo.path.join("gone.txt")).unwrap();
    repo.write("staged.txt", "c staged\n");
    repo.git(&["add", "staged.txt"]);
    repo.write("new/file.rs", "new\n");
    repo.write("target/debug/big.bin", "ignored\n");
    repo.write(".ork/jobs/x/state.json", "{}\n");
    let index_before = std::fs::read(repo.path.join(".git/index")).unwrap();
    let status_before = repo.git(&["status", "--porcelain=v2", "--untracked-files=all"]);

    let snapshot = new_git().snapshot(&repo.path).await.unwrap().unwrap();

    let files = repo.git(&["ls-tree", "-r", "--name-only", &snapshot]);
    let files: Vec<&str> = files.lines().collect();
    assert_eq!(
        files,
        [".gitignore", "kept.txt", "new/file.rs", "staged.txt"],
        "deleted, ignored and .ork/ files are left out"
    );
    assert_eq!(
        repo.git(&["show", &format!("{snapshot}:kept.txt")]),
        "a changed\n"
    );
    assert_eq!(
        repo.git(&["show", &format!("{snapshot}:staged.txt")]),
        "c staged\n"
    );
    assert_eq!(
        repo.git(&["rev-parse", &format!("{snapshot}^")]),
        repo.git(&["rev-parse", "HEAD"]),
        "on top of HEAD"
    );
    // Yours is untouched: the index byte for byte, and what git status says.
    assert_eq!(
        std::fs::read(repo.path.join(".git/index")).unwrap(),
        index_before
    );
    assert_eq!(
        repo.git(&["status", "--porcelain=v2", "--untracked-files=all"]),
        status_before
    );
    let leftovers: Vec<_> = std::fs::read_dir(repo.path.join(".git"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("ork-snapshot-"))
        .collect();
    assert!(leftovers.is_empty(), "the temporary index is removed");
}

/// Two that write the same new object at once fail on Windows: they take turns.
#[tokio::test(flavor = "multi_thread")]
async fn snapshots_made_at_once_all_work() {
    let (ws, _server) = workspace(Script::new()).await;
    for i in 0..20 {
        ws.write(
            &format!("src/new_{i}.rs"),
            &format!("pub fn new_{i}() {{}}\n"),
        );
    }

    let made = (0..8).map(|_| {
        let root = ws.repo.clone();
        tokio::spawn(async move { new_git().snapshot(&root).await })
    });
    for snapshot in futures::future::join_all(made).await {
        let commit = snapshot.unwrap().unwrap().expect("uncommitted files");
        let files = git(&ws.repo, &["ls-tree", "-r", "--name-only", &commit]);
        assert!(files.contains("src/new_19.rs"), "{files}");
        assert!(!files.contains(".ork/"), "{files}");
    }
}

#[tokio::test]
async fn a_clean_tree_needs_no_snapshot() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    repo.write(".ork/jobs/x/state.json", "{}\n");

    assert_eq!(new_git().snapshot(&repo.path).await.unwrap(), None);
}

#[tokio::test]
async fn too_many_untracked_files_are_refused_before_a_job_is_made() {
    let (ws, _server) = workspace(adds_sum()).await;
    for i in 0..1001 {
        ws.write(&format!("out/{i}.o"), "x");
    }

    let (code, events, _) = ork(
        &ws,
        &["run", "--goal", "g", "--scope", "src/**", "--check", CHECK],
    )
    .await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("1001 untracked files"), "{error}");
    assert!(
        error.contains(".gitignore") && error.contains("--base head"),
        "{error}"
    );
    assert!(JobStore::new(&ws.repo).list().unwrap().is_empty());
}

#[tokio::test]
async fn a_clean_tree_starts_from_head() {
    let (ws, _server) = workspace(adds_sum()).await;

    let (job, events) = run(&ws, &[]).await;

    assert_eq!(events[0]["base"], "head");
    let state = JobStore::new(&ws.repo).load(&job).unwrap();
    assert_eq!(state.base_sha, git(&ws.repo, &["rev-parse", "HEAD"]).trim());
}

#[tokio::test]
async fn an_untracked_ork_json_alone_starts_from_head() {
    let (ws, _server) = workspace(adds_sum()).await;
    ws.write("ork.json", "{}\n");

    let (job, events) = run(&ws, &[]).await;

    assert_eq!(events[0]["base"], "head");
    let state = JobStore::new(&ws.repo).load(&job).unwrap();
    assert_eq!(state.base_sha, git(&ws.repo, &["rev-parse", "HEAD"]).trim());
}

#[tokio::test]
async fn a_job_from_your_working_tree_lands_as_uncommitted_changes() {
    let (ws, _server) = workspace(adds_sum()).await;
    // Your work in progress: the file the job edits, another file, a new file.
    ws.write("src/calc.rs", &format!("// mine\n{CALC}"));
    ws.write("README.md", "# calc, mine\n");
    ws.write("notes.txt", "my notes\n");
    let head = git(&ws.repo, &["rev-parse", "HEAD"]);

    let (job, events) = run(&ws, &[]).await;
    assert_eq!(events[0]["base"], "worktree");
    let (_, diff, _) = ork(&ws, &["diff", &job]).await;
    let patch = diff.last().unwrap()["data"]["diff"].as_str().unwrap();
    assert!(
        !patch.contains("mine"),
        "the job's diff is only its own work:\n{patch}"
    );

    let (code, events, _) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let data = &events.last().unwrap()["data"];
    assert_eq!(data["mode"], "patch");
    assert_eq!(data["files"], json!(["src/calc.rs"]));
    assert!(data["commit"].is_null(), "{data}");
    assert_eq!(data["landed"], "uncommitted");
    assert_eq!(data["job_tip"].as_str().map(str::len), Some(40), "{data}");
    assert_eq!(
        read(&ws, "src/calc.rs"),
        format!("// mine\n{CALC}").replace(
            "    1\n}",
            "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }"
        ),
        "yours and the job's, together"
    );
    assert_eq!(read(&ws, "README.md"), "# calc, mine\n");
    assert_eq!(read(&ws, "notes.txt"), "my notes\n");
    assert_eq!(git(&ws.repo, &["rev-parse", "HEAD"]), head, "no commit");
    assert_eq!(
        git(&ws.repo, &["diff", "--cached", "--name-only"]),
        "",
        "nothing staged"
    );
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::Applied
    );
    assert!(
        ws.repo
            .join(".ork/jobs")
            .join(&job)
            .join("apply.patch")
            .is_file()
    );
}

#[tokio::test]
async fn a_patch_is_refused_when_a_file_it_changes_moved_on() {
    let (ws, _server) = workspace(adds_sum()).await;
    ws.write("notes.txt", "my notes\n");
    let (job, _) = run(&ws, &[]).await;
    ws.write("src/calc.rs", "// edited since\n");

    let (code, events, _) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(
        error.contains("changed since job") && error.contains("src/calc.rs"),
        "{error}"
    );
    assert_eq!(
        read(&ws, "src/calc.rs"),
        "// edited since\n",
        "nothing touched"
    );
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::Passed
    );
}

#[tokio::test]
async fn squash_is_refused_for_a_job_from_your_working_tree() {
    let (ws, _server) = workspace(adds_sum()).await;
    ws.write("notes.txt", "my notes\n");
    let (job, _) = run(&ws, &[]).await;

    let (code, events, _) = ork(&ws, &["apply", &job, "--squash"]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("uncommitted changes"), "{error}");
    assert_eq!(read(&ws, "src/calc.rs"), CALC);
}

#[tokio::test]
async fn a_job_from_head_merges_onto_a_dirty_tree_and_yours_stays_uncommitted() {
    let (ws, _server) = workspace(adds_sum()).await;
    let (job, _) = run(&ws, &[]).await;
    ws.write("README.md", "# calc, mine\n");
    ws.write("notes.txt", "my notes\n");

    let (code, events, _) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(events.last().unwrap()["data"]["mode"], "merge");
    assert!(read(&ws, "src/calc.rs").contains("Sum"));
    assert_eq!(
        git(&ws.repo, &["rev-list", "--parents", "-n", "1", "HEAD"])
            .split(' ')
            .count(),
        3,
        "a merge commit"
    );
    assert_eq!(read(&ws, "README.md"), "# calc, mine\n");
    assert_eq!(
        status(&ws).lines().filter(|l| !l.contains(".ork")).count(),
        2,
        "yours still uncommitted: {}",
        status(&ws)
    );
}

#[tokio::test]
async fn staged_changes_are_refused_for_a_merge() {
    let (ws, _server) = workspace(adds_sum()).await;
    let (job, _) = run(&ws, &[]).await;
    ws.write("README.md", "# calc, staged\n");
    git(&ws.repo, &["add", "README.md"]);

    let (code, events, _) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("staged"), "{error}");
}

#[tokio::test]
async fn a_patch_apply_works_for_a_job_from_head_too() {
    let (ws, _server) = workspace(adds_sum()).await;
    let (job, _) = run(&ws, &[]).await;
    let head = git(&ws.repo, &["rev-parse", "HEAD"]);

    let (code, events, _) = ork(&ws, &["apply", &job, "--patch"]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(events.last().unwrap()["data"]["mode"], "patch");
    assert!(read(&ws, "src/calc.rs").contains("Sum"));
    assert_eq!(git(&ws.repo, &["rev-parse", "HEAD"]), head);
}

#[tokio::test]
async fn a_rebased_base_is_applied_as_one_commit() {
    let (ws, _server) = workspace(adds_sum()).await;
    ws.write("README.md", "# calc\n\nmore\n");
    ws.commit("readme");
    let (job, _) = run(&ws, &[]).await;
    // You rebase: the commit the job started from is rewritten under a new one.
    git(&ws.repo, &["reset", "-q", "--hard", "HEAD~1"]);
    ws.write("other.txt", "other\n");
    ws.commit("other");
    ws.write("README.md", "# calc\n\nmore\n");
    ws.commit("readme again");

    let (code, events, stderr) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::OK, "{events:?}\n{stderr}");
    assert_eq!(events.last().unwrap()["data"]["mode"], "squash");
    assert!(stderr.contains("applied as one commit"), "{stderr}");
    assert!(read(&ws, "src/calc.rs").contains("Sum"));
    assert_eq!(
        git(&ws.repo, &["rev-list", "--parents", "-n", "1", "HEAD"])
            .split(' ')
            .count(),
        2,
        "one commit, not a merge"
    );
}

#[tokio::test]
async fn base_head_keeps_the_old_way_with_a_warning() {
    let (ws, _server) = workspace(adds_sum()).await;
    ws.write("notes.txt", "my notes\n");

    let (job, events) = run(&ws, &["--base", "head"]).await;

    assert_eq!(events[0]["base"], "head");
    assert_eq!(events[1]["code"], "dirty_checkout");
    let state = JobStore::new(&ws.repo).load(&job).unwrap();
    assert_eq!(state.base_sha, git(&ws.repo, &["rev-parse", "HEAD"]).trim());
}

/// Windows checkouts usually have `core.autocrlf=true`: files have CRLF on disk, LF in git.
#[tokio::test]
async fn a_patch_applies_with_autocrlf() {
    let (ws, _server) = workspace(adds_sum()).await;
    git(&ws.repo, &["config", "core.autocrlf", "true"]);
    std::fs::remove_file(ws.repo.join("src/calc.rs")).unwrap();
    git(&ws.repo, &["checkout", "--", "src/calc.rs"]);
    assert!(
        read(&ws, "src/calc.rs").contains("\r\n"),
        "checked out with CRLF"
    );
    ws.write("notes.txt", "my notes\n");

    let (job, events) = run(&ws, &[]).await;
    assert_eq!(events[0]["base"], "worktree");
    let (code, events, _) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let calc = read(&ws, "src/calc.rs");
    assert!(calc.contains("Sum"), "{calc:?}");
}

#[tokio::test]
async fn a_patch_apply_says_how_many_files_in_plain_words() {
    let (ws, _server) = workspace(adds_sum()).await;
    let (job, _) = run(&ws, &[]).await;

    let out = run_cli(&["apply", &job, "--patch"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert!(out.stdout.contains("(1 file);"), "{}", out.stdout);
}
