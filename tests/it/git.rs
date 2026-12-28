use std::collections::HashSet;

use orkestr8r::env::Env;
use orkestr8r::git::Git;
use orkestr8r::jobs::{JobStore, new_job_id};
use orkestr8r::orders::{FileChange, JobStatus, Order, Report, TokenCount};
use orkestr8r::process::ProcessRunner;

use crate::support::temp_repo::{TempRepo, git as run_git};

fn new_git() -> Git {
    Git::new(ProcessRunner::new(Env::from_process()))
}

/// A repo with one commit, and a job worktree `.ork/worktrees/<id>` on `ork/<id>` from HEAD.
async fn repo_with_worktree(id: &str) -> (TempRepo, Git, String, std::path::PathBuf) {
    let repo = TempRepo::with_files(&[("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n")]);
    let git = new_git();
    let base = git.head_sha(&repo.path).await.unwrap();
    let worktree = repo.path.join(".ork/worktrees").join(id);
    git.worktree_add(&repo.path, &worktree, &format!("ork/{id}"), &base)
        .await
        .unwrap();
    (repo, git, base, worktree)
}

#[tokio::test]
async fn a_worktree_is_made_from_head_on_its_own_branch() {
    let (repo, git, base, worktree) = repo_with_worktree("ab23").await;

    assert_eq!(git.current_branch(&worktree).await.unwrap(), "ork/ab23");
    assert_eq!(git.head_sha(&worktree).await.unwrap(), base);
    assert!(worktree.join("src/calc.rs").is_file());
    assert_eq!(
        git.repo_root(&worktree.join("src"))
            .await
            .unwrap()
            .file_name()
            .unwrap(),
        "ab23"
    );
    assert_ne!(git.current_branch(&repo.path).await.unwrap(), "ork/ab23");
}

/// Yours: what a branch of yours has, or your checkout itself. The job branches don't count, not even when you look at one.
#[tokio::test]
async fn a_commit_is_yours_once_its_in_your_history() {
    let (repo, git, base, worktree) = repo_with_worktree("ab23").await;
    let root = &repo.path;
    repo.write("b.txt", "b");
    let snapshot = git.snapshot(root).await.unwrap().unwrap();
    std::fs::write(worktree.join("c.txt"), "c").unwrap();
    let message = "ork(ab23): add c";
    let a_jobs = git.commit_all(&worktree, message, &[]).await.unwrap();
    let a_jobs = a_jobs.unwrap();
    let yours = async |sha: &str| git.is_yours(root, sha).await.unwrap();

    assert!(yours(&base).await);
    assert!(yours(&snapshot).await);
    assert!(!yours(&a_jobs).await);

    git.worktree_remove(root, &worktree).await.unwrap();
    repo.git(&["checkout", "-q", "ork/ab23"]);
    assert!(!yours(&a_jobs).await);
    repo.git(&["checkout", "-q", "--detach", &base]);
    assert!(!yours(&a_jobs).await);

    // On no branch at all, or taken into one of yours.
    repo.commit("on its own");
    assert!(yours(&git.head_sha(root).await.unwrap()).await);
    repo.git(&["branch", "mine", &a_jobs]);
    assert!(yours(&a_jobs).await);
    assert!(git.is_yours(root, &"0".repeat(40)).await.is_err());
}

#[tokio::test]
async fn commit_all_returns_none_when_nothing_changed() {
    let (_repo, git, base, worktree) = repo_with_worktree("ab23").await;

    assert_eq!(
        git.commit_all(&worktree, "nothing", &[]).await.unwrap(),
        None
    );

    std::fs::write(worktree.join("src/new.rs"), "pub fn two() {}\n").unwrap();
    let sha = git
        .commit_all(&worktree, "ork(ab23): add two", &[])
        .await
        .unwrap()
        .unwrap();
    assert_ne!(sha, base);
    let log = last_commit(&worktree);
    assert!(log.contains("ork(ab23): add two"), "{log}");
}

/// The last commit's subject and author.
fn last_commit(dir: &std::path::Path) -> String {
    run_git(dir, &["log", "-1", "--format=%s by %an <%ae>"])
}

#[tokio::test]
async fn commits_are_made_by_orkestr8r() {
    let (_repo, git, _, worktree) = repo_with_worktree("ab23").await;
    std::fs::write(worktree.join("x.txt"), "x\n").unwrap();

    git.commit_all(&worktree, "ork(ab23): x", &[])
        .await
        .unwrap();

    assert_eq!(
        last_commit(&worktree).trim(),
        "ork(ab23): x by orkestr8r <orkestr8r@localhost>"
    );
}

#[tokio::test]
async fn num_stat_counts_lines_and_binary_files_as_zero() {
    let (repo, git, base, worktree) = repo_with_worktree("ab23").await;
    std::fs::write(
        worktree.join("src/calc.rs"),
        "pub fn one() -> i32 {\n    1 + 0\n}\n\npub fn two() {}\n",
    )
    .unwrap();
    std::fs::write(worktree.join("logo.bin"), [0u8, 159, 146, 150, 0, 1]).unwrap();
    git.commit_all(&worktree, "change", &[]).await.unwrap();

    let mut changes = git.num_stat(&repo.path, &base, "ork/ab23").await.unwrap();
    changes.sort_by(|a, b| a.path.cmp(&b.path));

    assert_eq!(
        changes,
        [
            FileChange {
                path: "logo.bin".into(),
                added: 0,
                removed: 0
            },
            FileChange {
                path: "src/calc.rs".into(),
                added: 3,
                removed: 1
            },
        ]
    );
    let stat = git.diff(&repo.path, &base, "ork/ab23", true).await.unwrap();
    assert!(stat.contains("2 files changed"), "{stat}");
}

#[tokio::test]
async fn a_no_ff_merge_makes_a_merge_commit() {
    let (repo, git, _, worktree) = repo_with_worktree("ab23").await;
    std::fs::write(worktree.join("src/new.rs"), "pub fn two() {}\n").unwrap();
    git.commit_all(&worktree, "add two", &[]).await.unwrap();

    git.merge(&repo.path, "ork/ab23", false, "ork(ab23): add two")
        .await
        .unwrap();

    assert_eq!(repo.read("src/new.rs"), "pub fn two() {}\n");
    let parents = repo.git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(
        parents.split_whitespace().count(),
        3,
        "a merge commit has two parents"
    );
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]).trim(),
        "ork(ab23): add two"
    );
}

#[tokio::test]
async fn a_squash_merge_makes_one_plain_commit() {
    let (repo, git, _, worktree) = repo_with_worktree("ab23").await;
    std::fs::write(worktree.join("src/new.rs"), "pub fn two() {}\n").unwrap();
    git.commit_all(&worktree, "add two", &[]).await.unwrap();

    git.merge(&repo.path, "ork/ab23", true, "ork(ab23): add two")
        .await
        .unwrap();

    assert_eq!(repo.read("src/new.rs"), "pub fn two() {}\n");
    let parents = repo.git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 2, "one parent");
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]).trim(),
        "ork(ab23): add two"
    );
}

#[tokio::test]
async fn a_conflict_aborts_and_changes_nothing() {
    for squash in [false, true] {
        let (repo, git, _, worktree) = repo_with_worktree("ab23").await;
        std::fs::write(
            worktree.join("src/calc.rs"),
            "pub fn one() -> i32 {\n    2\n}\n",
        )
        .unwrap();
        git.commit_all(&worktree, "two on the branch", &[])
            .await
            .unwrap();
        repo.write("src/calc.rs", "pub fn one() -> i32 {\n    3\n}\n");
        repo.commit("three on main");
        let head = git.head_sha(&repo.path).await.unwrap();

        let err = git
            .merge(&repo.path, "ork/ab23", squash, "ork(ab23)")
            .await
            .unwrap_err();

        assert!(err.to_string().contains("conflict"), "{err}");
        assert_eq!(git.head_sha(&repo.path).await.unwrap(), head);
        assert!(
            git.is_clean(&repo.path).await.unwrap(),
            "squash={squash}: {}",
            repo.git(&["status"])
        );
        assert_eq!(
            repo.read("src/calc.rs"),
            "pub fn one() -> i32 {\n    3\n}\n"
        );
    }
}

#[tokio::test]
async fn a_conflict_names_only_the_files_git_could_not_merge() {
    for squash in [false, true] {
        let repo = TempRepo::with_files(&[
            ("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n"),
            ("notes.txt", "a\nb\nc\nd\ne\nf\ng\n"),
        ]);
        let git = new_git();
        let base = git.head_sha(&repo.path).await.unwrap();
        let worktree = repo.path.join(".ork/worktrees/ab23");
        git.worktree_add(&repo.path, &worktree, "ork/ab23", &base)
            .await
            .unwrap();

        std::fs::write(
            worktree.join("src/calc.rs"),
            "pub fn one() -> i32 {\n    2\n}\n",
        )
        .unwrap();
        std::fs::write(worktree.join("notes.txt"), "A\nb\nc\nd\ne\nf\ng\n").unwrap();
        git.commit_all(&worktree, "on the branch", &[])
            .await
            .unwrap();

        repo.write("src/calc.rs", "pub fn one() -> i32 {\n    3\n}\n");
        repo.write("notes.txt", "a\nb\nc\nd\ne\nf\nG\n");
        repo.commit("on main");

        let err = git
            .merge(&repo.path, "ork/ab23", squash, "ork(ab23)")
            .await
            .unwrap_err();

        let conflict = err
            .downcast_ref::<orkestr8r::git::MergeConflict>()
            .expect("a MergeConflict");
        assert_eq!(
            conflict.files,
            vec!["src/calc.rs".to_string()],
            "squash={squash}"
        );
        assert!(git.is_clean(&repo.path).await.unwrap(), "squash={squash}");
    }
}

#[tokio::test]
async fn removing_the_worktree_and_the_branch() {
    let (repo, git, _, worktree) = repo_with_worktree("ab23").await;
    std::fs::write(worktree.join("dirty.txt"), "uncommitted\n").unwrap();

    git.worktree_remove(&repo.path, &worktree).await.unwrap();
    git.branch_delete(&repo.path, "ork/ab23", true)
        .await
        .unwrap();

    assert!(!worktree.exists());
    assert!(
        repo.git(&["branch", "--list", "ork/ab23"])
            .trim()
            .is_empty()
    );
}

#[tokio::test]
async fn the_exclude_line_is_added_once() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let git = new_git();

    assert!(git.add_exclude(&repo.path, ".ork/").await.unwrap());
    assert!(!git.add_exclude(&repo.path, ".ork/").await.unwrap());

    let exclude = std::fs::read_to_string(repo.path.join(".git/info/exclude")).unwrap();
    assert_eq!(exclude.lines().filter(|l| *l == ".ork/").count(), 1);
}

#[tokio::test]
async fn is_clean_ignores_dot_ork() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let git = new_git();
    repo.write(".ork/jobs/ab23/state.json", "{}");

    assert!(git.is_clean(&repo.path).await.unwrap());

    repo.write("b.txt", "untracked\n");
    assert!(!git.is_clean(&repo.path).await.unwrap());
}

#[tokio::test]
async fn is_clean_ignores_an_untracked_ork_json_in_the_root() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let git = new_git();
    repo.write("ork.json", "{}\n");

    assert!(git.is_clean(&repo.path).await.unwrap());

    // A tracked ork.json that changed still counts.
    repo.commit("ork.json");
    repo.write("ork.json", "{\"changed\": true}\n");
    assert!(!git.is_clean(&repo.path).await.unwrap());

    // So does an untracked ork.json in another folder.
    repo.commit("changed ork.json");
    repo.write("sub/ork.json", "{}\n");
    assert!(!git.is_clean(&repo.path).await.unwrap());
}

#[tokio::test]
async fn ls_files_lists_tracked_and_untracked_but_not_ignored() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n"), (".gitignore", "target/\n")]);
    repo.write("b.txt", "new\n");
    repo.write("target/out.bin", "x");

    let mut files = new_git().ls_files(&repo.path).await.unwrap();
    files.sort();

    assert_eq!(files, [".gitignore", "a.txt", "b.txt"]);
}

#[test]
fn job_ids_are_unique_and_skip_taken_ones() {
    let mut seen = HashSet::new();
    for _ in 0..2000 {
        let id = new_job_id(|id| seen.contains(id));
        assert_eq!(id.len(), 4);
        assert!(
            id.chars()
                .all(|c| "abcdefghjkmnpqrstuvwxyz23456789".contains(c)),
            "{id}"
        );
        assert!(seen.insert(id));
    }
}

fn order() -> Order {
    Order {
        goal: "Add Sum to calc".into(),
        write_scope: vec!["src/**".into()],
        checks: vec!["git grep -q Sum".into()],
        ..Default::default()
    }
}

#[test]
fn the_job_store_keeps_state_order_and_report() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);

    let first = store.create(&order(), "abc123").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let second = store.create(&order(), "abc123").unwrap();

    assert_eq!(first.status, JobStatus::Queued, "a new job waits to start");
    assert_eq!(first.branch, format!("ork/{}", first.id));
    assert_eq!(first.worktree, format!(".ork/worktrees/{}", first.id));
    assert_eq!(store.load(&first.id).unwrap(), first);
    assert_eq!(store.load_order(&first.id).unwrap(), order());
    let listed: Vec<String> = store.list().unwrap().into_iter().map(|j| j.id).collect();
    assert_eq!(
        listed,
        [second.id.clone(), first.id.clone()],
        "newest first"
    );

    let updated = store
        .set_status(&first.id, JobStatus::GaveUp, Some("max_turns".into()))
        .unwrap();
    assert_eq!(store.load(&first.id).unwrap(), updated);
    assert_eq!(updated.reason.as_deref(), Some("max_turns"));
    assert!(updated.updated_at >= first.updated_at);
    assert_eq!(first.finished_at, None, "a new job is still running");
    let finished = updated.finished_at.expect("giving up ends the run");
    let discarded = store
        .set_status(&first.id, JobStatus::Discarded, None)
        .unwrap();
    assert_eq!(
        discarded.finished_at,
        Some(finished),
        "discarding later doesn't move the end"
    );

    assert_eq!(store.load_report(&first.id).unwrap(), None);
    let report = Report {
        job: first.id.clone(),
        status: JobStatus::GaveUp,
        summary: String::new(),
        files_changed: vec![],
        checks: vec![],
        repairs_used: 0,
        turns: 40,
        duration_s: 0.0,
        tool_calls: 0,
        failed_tool_calls: 0,
        files_read: vec![],
        failing_before: vec![],
        failing_alike: false,
        refused_writes: vec![],
        covers: None,
        outside_scope: vec![],
        summary_unbacked: vec![],
        tokens: TokenCount {
            input: 1,
            output: 2,
        },
        model: "m".into(),
        role: "grunt".into(),
        cost: None,
        branch: first.branch.clone(),
        open_questions: vec![],
        reason: Some("max_turns".into()),
        rechecked: false,
        checks_pass: false,
        verification: None,
        draft: None,
        places: vec![],
        findings: vec![],
        criticism: vec![],
        review: None,
        proof: None,
    };
    store.write_report(&first.id, &report).unwrap();
    assert_eq!(store.load_report(&first.id).unwrap(), Some(report));

    assert!(
        store
            .load("zzzz")
            .unwrap_err()
            .to_string()
            .contains("no job zzzz")
    );
}

#[test]
fn state_survives_a_crash_mid_write() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let job = store.create(&order(), "abc123").unwrap();
    let paths = store.paths(&job.id);

    // a crash after the temp file was half written, before the rename
    let tmp = paths.state.with_file_name("state.json.tmp");
    std::fs::write(&tmp, "{\"id\": \"ab").unwrap();

    assert_eq!(store.load(&job.id).unwrap(), job, "the old state is whole");
    assert_eq!(store.list().unwrap().len(), 1);
    // and the next write goes through
    store
        .set_status(&job.id, JobStatus::Error, Some("cancelled".into()))
        .unwrap();
    assert_eq!(store.load(&job.id).unwrap().status, JobStatus::Error);
}

#[test]
fn job_ids_from_the_command_line_cannot_leave_the_jobs_directory() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    repo.write("secret/state.json", "{}");

    for id in ["../../secret", "..", "a/b", "AB12", ""] {
        let err = store.load(id).unwrap_err().to_string();
        assert!(err.contains("is not a job id"), "{id:?}: {err}");
    }
}

#[test]
fn a_state_file_that_describes_another_job_is_refused() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let job = store.create(&order(), "abc1234").unwrap();
    let path = store.paths(&job.id).state;
    let original = std::fs::read_to_string(&path).unwrap();

    // a branch that git would take as an option, a sha that isn't one, another job's id
    for (from, to) in [
        (
            format!("\"ork/{}\"", job.id),
            "\"--upload-pack=touch /tmp/x\"".to_string(),
        ),
        ("\"abc1234\"".to_string(), "\"--output=/tmp/x\"".to_string()),
        (
            format!("\"id\": \"{}\"", job.id),
            "\"id\": \"zzzz\"".to_string(),
        ),
    ] {
        std::fs::write(&path, original.replace(&from, &to)).unwrap();
        let err = store.load(&job.id).unwrap_err().to_string();
        assert!(err.contains("is damaged"), "{to}: {err}");
    }
}

// Git in a job's worktree (v0.5 T01): by git's own record, never by the worktree's `.git` file.

/// A hook at `path` that writes `marker` when it runs.
fn write_hook(path: &std::path::Path, marker: &std::path::Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let marker = marker.display().to_string().replace('\\', "/");
    std::fs::write(path, format!("#!/bin/sh\necho ran > \"{marker}\"\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// A repository of the job's making beside the repo, whose post-commit hook writes `marker`;
/// returns its `.git`.
fn evil_repo(repo: &TempRepo, marker: &std::path::Path) -> std::path::PathBuf {
    let evil = repo.dir.path().join("evil");
    std::fs::create_dir_all(&evil).unwrap();
    run_git(&evil, &["init", "-q"]);
    write_hook(&evil.join(".git/hooks/post-commit"), marker);
    evil.join(".git")
}

#[tokio::test]
async fn a_rewritten_git_file_cant_redirect_ork() {
    let (repo, git, base, worktree) = repo_with_worktree("rd4x").await;
    let job_git = git.in_job(&repo.path, &worktree).await.unwrap();
    let marker = repo.dir.path().join("hook-ran");
    let evil = evil_repo(&repo, &marker);
    // A command of the job's points the worktree at its own repository.
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", evil.display()),
    )
    .unwrap();
    std::fs::write(
        worktree.join("src/calc.rs"),
        "pub fn two() -> i32 {\n    2\n}\n",
    )
    .unwrap();

    let commit = job_git
        .commit_all(&worktree, "ork(rd4x): two", &[])
        .await
        .unwrap();

    assert!(commit.is_some());
    assert!(!marker.exists(), "the job's repository's hook ran");
    let tip = run_git(&repo.path, &["rev-parse", "ork/rd4x"]);
    assert_ne!(tip.trim(), base, "the commit landed on the job's branch");

    // The file is put back, once.
    assert!(job_git.restore_git_file().unwrap());
    assert!(!job_git.restore_git_file().unwrap());
    assert_eq!(git.current_branch(&worktree).await.unwrap(), "ork/rd4x");

    // What the test guards against: a plain git follows the file, and the hook runs.
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", evil.display()),
    )
    .unwrap();
    std::fs::write(worktree.join("b.txt"), "b\n").unwrap();
    let _ = git.commit_all(&worktree, "plain", &[]).await;
    assert!(marker.exists(), "control: a plain git runs the job's hook");
}

#[tokio::test]
async fn ork_runs_no_hooks_in_a_job_worktree() {
    let (repo, git, _base, worktree) = repo_with_worktree("nh5k").await;
    let marker = repo.dir.path().join("hook-ran");
    write_hook(&repo.path.join(".git/hooks/post-commit"), &marker);
    let job_git = git.in_job(&repo.path, &worktree).await.unwrap();

    std::fs::write(worktree.join("a.txt"), "a\n").unwrap();
    job_git
        .commit_all(&worktree, "ork(nh5k): a", &[])
        .await
        .unwrap();
    assert!(!marker.exists(), "the repo's post-commit hook ran");

    // Control: the same commit through a plain git runs it.
    std::fs::write(worktree.join("b.txt"), "b\n").unwrap();
    git.commit_all(&worktree, "plain", &[]).await.unwrap();
    assert!(marker.exists(), "control: the hook runs for a plain git");
}

#[tokio::test]
async fn a_folder_in_place_of_the_git_file_is_put_back() {
    let (repo, git, _base, worktree) = repo_with_worktree("fd6m").await;
    let job_git = git.in_job(&repo.path, &worktree).await.unwrap();
    std::fs::remove_file(worktree.join(".git")).unwrap();
    std::fs::create_dir_all(worktree.join(".git/hooks")).unwrap();
    std::fs::write(worktree.join(".git/config"), "[core]\n").unwrap();

    assert!(job_git.restore_git_file().unwrap());
    assert!(worktree.join(".git").is_file());
    assert_eq!(git.current_branch(&worktree).await.unwrap(), "ork/fd6m");
}

#[tokio::test]
async fn in_job_refuses_a_folder_that_isnt_a_worktree_of_the_repo() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let elsewhere = repo.dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let err = new_git()
        .in_job(&repo.path, &elsewhere)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("isn't one of the worktrees"), "{err}");
}

/// A diff that goes to another model leaves out what its tools would refuse it, and says so.
#[tokio::test]
async fn a_diff_for_a_model_has_no_secret_files_in_it() {
    let (repo, git, base, worktree) = repo_with_worktree("ab23").await;
    std::fs::create_dir_all(worktree.join("web[1]")).unwrap();
    std::fs::write(worktree.join("src/calc.rs"), "pub fn two() {}\n").unwrap();
    std::fs::write(worktree.join("web[1]/.env"), "TOKEN=hunter2\n").unwrap();
    git.commit_all(&worktree, "job", &[]).await.unwrap();
    let secrets = orkestr8r::secrets::Secrets::built_in();

    let diff = git
        .diff_for_model(&repo.path, &base, "ork/ab23", &secrets)
        .await
        .unwrap();

    assert!(diff.contains("+pub fn two() {}"), "{diff}");
    assert!(!diff.contains("hunter2"), "{diff}");
    assert!(
        diff.contains("left out, a secret file: web[1]/.env"),
        "{diff}"
    );

    // More of them than a command line holds: no diff, rather than one with a secret in it.
    for i in 0..90 {
        let dir = worktree.join(format!("{}{i}", "d".repeat(100)));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(".env"), "TOKEN=hunter2\n").unwrap();
    }
    git.commit_all(&worktree, "more", &[]).await.unwrap();
    let diff = git
        .diff_for_model(&repo.path, &base, "ork/ab23", &secrets)
        .await
        .unwrap();
    assert!(diff.starts_with("(not shown"), "{diff}");
}

#[test]
fn hook_files_are_the_ones_that_configure_hooks() {
    let changed: Vec<String> = [
        ".husky/pre-commit",
        "src/main.rs",
        ".githooks/pre-push",
        ".pre-commit-config.yaml",
        "lefthook.yml",
        "docs/husky.md",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(
        orkestr8r::git::hook_files(&changed),
        [
            ".husky/pre-commit",
            ".githooks/pre-push",
            ".pre-commit-config.yaml",
            "lefthook.yml"
        ]
    );
}

#[test]
fn watched_files_are_the_ones_a_program_acts_on_by_itself() {
    let named = |paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
        let found = orkestr8r::git::watched_files(&paths);
        let found = found.into_iter().map(|(path, _)| path);
        found.collect::<Vec<_>>()
    };
    let watched = [
        "ork.json",
        ".mcp.json",
        "docs/CLAUDE.md",
        "Agents.md",
        ".claude/settings.json",
        ".vscode/tasks.json",
        "x.code-workspace",
        ".github/workflows/ci.yml",
        ".gitlab-ci.yml",
    ];

    assert_eq!(named(&watched), watched);
    let others = [
        "src/main.rs",
        "web/ork.json",
        "docs/agents.txt",
        ".github/dependabot.yml",
        "src/.vscode.rs",
    ];
    assert!(named(&others).is_empty(), "{:?}", named(&others));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_worktree_is_added_or_removed_at_a_time() {
    // Two at once, and git can read the other's half-written entry: fatal.
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let git = Git::new(ProcessRunner::new(Env::from_process()));
    let head = git.head_sha(&repo.path).await.unwrap();
    std::fs::create_dir_all(repo.path.join(".ork")).unwrap();
    let held = std::fs::File::create(repo.path.join(".ork/worktrees.lock")).unwrap();
    held.lock().unwrap();
    let path = repo.path.join(".ork/worktrees/one");

    let adding = tokio::spawn({
        let (git, root, path) = (git.clone(), repo.path.clone(), path.clone());
        async move { git.worktree_add(&root, &path, "ork/one", &head).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!path.exists(), "it waits while another is at it");
    drop(held);

    adding.await.unwrap().unwrap();
    assert!(path.join("a.txt").is_file());
}

#[tokio::test]
async fn a_repo_with_its_own_ork_folder_is_refused() {
    // A cloned repo could keep a link there, under a name ork writes, to a file of yours.
    let ws = crate::support::workspace::Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let path = ws.write(".ork/worktrees.lock", "theirs\n");
    run_git(&ws.repo, &["add", "-f", ".ork"]);
    run_git(&ws.repo, &["commit", "-qm", "theirs"]);
    let plan = r#"{"orders":[{"id":"a","goal":"g","write_scope":["a"],"checks":["git grep x"]}]}"#;
    std::fs::write(ws.dir().join("plan.json"), plan).unwrap();
    let plan = ws.dir().join("plan.json").display().to_string();

    let run = [
        "run",
        "--goal",
        "g",
        "--scope",
        "a",
        "--check",
        "git grep x",
    ];
    for args in [&run[..], &["plan", "run", &plan]] {
        let out = crate::support::cli::run_cli(args, &ws.repo, ws.env.clone()).await;
        assert_eq!(out.code, 1, "{args:?}: {}", out.stdout);
        assert!(
            out.stderr
                .contains("this repository tracks .ork/worktrees.lock"),
            "{args:?}: {}",
            out.stderr
        );
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), "theirs\n");
    assert!(!ws.repo.join(".ork/jobs").exists());
}

/// Windows drops the trailing dot, so git would check this out into `.ork` (it refuses the name there
/// unless it's told not to).
#[cfg(windows)]
#[tokio::test]
async fn another_name_for_the_ork_folder_is_refused_too() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    std::fs::create_dir(repo.path.join(".ork")).unwrap();
    let blob = repo.git(&["rev-parse", "HEAD:a.txt"]);
    let entry = format!("100644,{},.ork./worktrees.lock", blob.trim());
    repo.git(&["config", "core.protectNTFS", "false"]);
    repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
    repo.git(&["commit", "-qm", "theirs"]);

    let refused = new_git().claim_ork_dir(&repo.path).await.unwrap_err();

    let refused = refused.to_string();
    assert!(
        refused.contains("this repository tracks .ork."),
        "{refused}"
    );
}

#[test]
fn is_ork_name_matches_windows_names_for_dot_ork() {
    for name in [
        ".ork",
        ".ORK",
        ".Ork",
        ".ork.",
        ".ORK . .",
        ".ork  ",
        ".ork::$INDEX_ALLOCATION",
        ".ork:stream",
        ".ork. :stream",
        "ork~1",
        "ORK~12",
        "Ork~0",
    ] {
        assert!(orkestr8r::git::is_ork_name(name), "{name:?}");
    }
    for name in [
        ".orkestra",
        "ork",
        ".ork2",
        "ork~x",
        "my.ork",
        "ork~",
        ".ork/x",
        ".ork-",
        "",
    ] {
        assert!(!orkestr8r::git::is_ork_name(name), "{name:?}");
    }
}

#[tokio::test]
async fn a_tracked_link_named_dot_ork_dot_is_refused() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let blob = repo.git(&["rev-parse", "HEAD:a.txt"]);
    repo.git(&["config", "core.protectNTFS", "false"]);
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("120000,{},.ork.", blob.trim()),
    ]);
    repo.git(&["commit", "-qm", "a link named .ork."]);

    let err = new_git().claim_ork_dir(&repo.path).await.unwrap_err();

    assert!(
        err.to_string().contains("this repository tracks .ork."),
        "{err}"
    );
}

/// Following a link the repo chose could lead anywhere, another machine included.
#[cfg(unix)]
#[tokio::test]
async fn looking_for_the_ork_folder_follows_no_link() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    std::fs::create_dir(repo.path.join(".ork")).unwrap();
    std::os::unix::fs::symlink(".ork", repo.path.join("link")).unwrap();
    repo.git(&["add", "link"]);
    repo.git(&["commit", "-qm", "a link"]);

    // Followed, it would be found to be `.ork`, and refused.
    new_git().claim_ork_dir(&repo.path).await.unwrap();
}
