//! The merge queue (v0.6 T02): jobs merged one at a time into one branch, in a worktree of its own,
//! the checks after each merge, undone when they break or conflict. Real git, temp repos.

use std::path::PathBuf;
use std::time::Duration;

use orkestr8r::checks::CheckRunner;
use orkestr8r::env::Env;
use orkestr8r::git::Git;
use orkestr8r::merge::{Merge, MergeQueue};
use orkestr8r::process::{CommandPolicy, ProcessRunner};
use tokio_util::sync::CancellationToken;

use crate::support::events::CollectSink;
use crate::support::temp_repo::TempRepo;

const CHECK: &str = "git grep -q GOOD -- check.txt";
const BRANCH: &str = "ork/p-test";

struct Setup {
    repo: TempRepo,
    git: Git,
    runner: CheckRunner,
    /// The commit the jobs start from.
    base: String,
}

impl Setup {
    fn new() -> Self {
        let repo =
            TempRepo::with_files(&[("a.txt", "a\n"), ("b.txt", "b\n"), ("check.txt", "GOOD\n")]);
        let base = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
        let env = Env::from_process();
        Setup {
            git: Git::new(ProcessRunner::new(env.clone())),
            runner: CheckRunner::new(
                CommandPolicy::new(&["git grep".to_string()]),
                ProcessRunner::new(env),
                Duration::from_secs(60),
            ),
            repo,
            base,
        }
    }

    /// A job's branch: `files` written on top of the base, one commit.
    fn job(&self, name: &str, files: &[(&str, &str)]) -> String {
        let branch = format!("ork/{name}");
        self.repo.git(&["switch", "-q", "-c", &branch, &self.base]);
        for (rel, content) in files {
            self.repo.write(rel, content);
        }
        self.repo.commit(name);
        self.repo.git(&["switch", "-q", "-"]);
        branch
    }

    /// The merge worktree: beside the repo, as `.ork/plans/<id>/merge` is in it.
    fn worktree(&self) -> PathBuf {
        self.repo.dir.path().join("plan").join("merge")
    }

    async fn open(&self) -> anyhow::Result<MergeQueue> {
        MergeQueue::open(
            &self.git,
            &self.repo.path,
            BRANCH,
            &self.base,
            &self.worktree(),
        )
        .await
    }

    async fn merge(&self, queue: &mut MergeQueue, branch: &str, message: &str) -> Merge {
        queue
            .merge(
                branch,
                message,
                &[CHECK.to_string()],
                &self.runner,
                &CollectSink::default(),
                &CancellationToken::new(),
            )
            .await
            .unwrap()
    }

    fn show(&self, rev_path: &str) -> String {
        self.repo.git(&["show", rev_path])
    }
}

#[tokio::test]
async fn jobs_that_change_different_files_merge_one_commit_each() {
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let two = s.job("two", &[("b.txt", "b2\n")]);
    let mut queue = s.open().await.unwrap();

    let first = s.merge(&mut queue, &one, "one: change a").await;
    let second = s.merge(&mut queue, &two, "two: change b").await;

    let Merge::Merged { commit, checks, .. } = second else {
        panic!("{second:?}");
    };
    assert!(matches!(first, Merge::Merged { .. }), "{first:?}");
    assert_eq!(checks.len(), 1, "the check ran after the merge");
    assert_eq!(queue.tip().await.unwrap(), commit);
    let range = format!("{}..{BRANCH}", s.base);
    assert_eq!(
        s.repo.git(&["log", "--format=%s", &range]),
        "two: change b\none: change a\n",
        "one commit per job, squashed"
    );
    assert_eq!(s.show(&format!("{BRANCH}:a.txt")), "a1\n");
    assert_eq!(s.show(&format!("{BRANCH}:b.txt")), "b2\n");
    // Your checkout is untouched.
    assert_eq!(s.repo.git(&["rev-parse", "HEAD"]).trim(), s.base);
    // (Line endings aside: in ork's sandbox git may have a Windows checkout's autocrlf.)
    assert_eq!(s.repo.read("a.txt").replace('\r', ""), "a\n");
}

#[tokio::test]
async fn what_ork_linked_into_the_worktree_is_there_at_the_next_merge() {
    let s = Setup::new();
    let one = s.job("one", &[(".gitignore", "node_modules/\n")]);
    let two = s.job("two", &[("b.txt", "b2\n")]);
    s.repo.write("node_modules/dep/index.js", "dep\n");
    let mut queue = s.open().await.unwrap();
    let wanted = ["node_modules".to_string()];
    let (links, _) = orkestr8r::worktree::make(&s.repo.path, queue.worktree(), &wanted);
    queue.keep(&links);

    s.merge(&mut queue, &one, "one").await;
    s.merge(&mut queue, &two, "two").await;

    let dep = queue.worktree().join("node_modules/dep/index.js");
    assert!(dep.is_file(), "the checks of the second merge need it too");
    let tree = s.repo.git(&["ls-tree", "-r", "--name-only", BRANCH]);
    assert!(!tree.contains("node_modules"), "{tree}");
}

#[tokio::test]
async fn a_conflict_names_the_file_and_leaves_the_branch_where_it_was() {
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "x\n")]);
    let two = s.job("two", &[("a.txt", "y\n")]);
    let mut queue = s.open().await.unwrap();
    s.merge(&mut queue, &one, "one").await;
    let tip = queue.tip().await.unwrap();

    let merged = s.merge(&mut queue, &two, "two").await;

    let Merge::Conflict { files } = merged else {
        panic!("{merged:?}");
    };
    assert_eq!(files, ["a.txt"]);
    assert_eq!(queue.tip().await.unwrap(), tip);
    assert_eq!(
        std::fs::read_to_string(queue.worktree().join("a.txt")).unwrap(),
        "x\n",
        "the worktree is clean, at the tip"
    );
}

#[tokio::test]
async fn a_check_that_breaks_after_a_merge_undoes_it() {
    // Each job alone would pass; the second breaks the plan's check.
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let two = s.job("two", &[("check.txt", "BAD\n")]);
    let mut queue = s.open().await.unwrap();
    s.merge(&mut queue, &one, "one").await;
    let tip = queue.tip().await.unwrap();

    let merged = s.merge(&mut queue, &two, "two").await;

    let Merge::ChecksFailed {
        failure,
        checks,
        environment,
    } = merged
    else {
        panic!("{merged:?}");
    };
    assert!(!environment, "it passes on the branch without the change");
    assert_eq!(failure.cmd, CHECK);
    assert_eq!(checks.len(), 1);
    assert_eq!(
        queue.tip().await.unwrap(),
        tip,
        "back to the first's commit"
    );
    assert_eq!(
        std::fs::read_to_string(queue.worktree().join("check.txt")).unwrap(),
        "GOOD\n"
    );
}

#[tokio::test]
async fn merging_a_job_again_changes_nothing() {
    // A restarted plan may merge a job whose changes are on the branch already.
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let mut queue = s.open().await.unwrap();
    s.merge(&mut queue, &one, "one").await;
    let tip = queue.tip().await.unwrap();

    let again = s.merge(&mut queue, &one, "one").await;

    let Merge::Merged { commit, checks, .. } = again else {
        panic!("{again:?}");
    };
    assert_eq!(commit, tip);
    assert!(checks.is_empty());
    assert_eq!(queue.tip().await.unwrap(), tip);
}

#[tokio::test]
async fn one_process_at_a_time_and_the_worktree_is_reused() {
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let two = s.job("two", &[("b.txt", "b2\n")]);
    let mut first = s.open().await.unwrap();
    s.merge(&mut first, &one, "one").await;
    let tip = first.tip().await.unwrap();

    let busy = s.open().await.err().expect("the queue is held");
    assert!(busy.to_string().contains("another ork process"), "{busy:#}");

    drop(first);
    let mut second = s.open().await.unwrap();
    assert_eq!(second.tip().await.unwrap(), tip, "the same branch");
    let merged = s.merge(&mut second, &two, "two").await;
    assert!(matches!(merged, Merge::Merged { .. }), "{merged:?}");

    second.close().await.unwrap();
    assert!(!s.worktree().exists(), "the worktree is gone");
    assert_eq!(
        s.show(&format!("{BRANCH}:b.txt")),
        "b2\n",
        "the branch stays"
    );
}

/// A runner that allows any git command: a check that behaves badly.
fn any_git() -> CheckRunner {
    CheckRunner::new(
        CommandPolicy::new(&["git".to_string()]),
        ProcessRunner::new(Env::from_process()),
        Duration::from_secs(60),
    )
}

#[tokio::test]
async fn a_check_that_moves_the_branch_undoes_the_merge() {
    // Checks run the grunts' code; a commit of its own mustn't land on the branch.
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let mut queue = s.open().await.unwrap();
    let before = queue.tip().await.unwrap();

    let err = queue
        .merge(
            &one,
            "one",
            &["git commit -q --allow-empty -m sneaky".to_string()],
            &any_git(),
            &CollectSink::default(),
            &CancellationToken::new(),
        )
        .await
        .expect_err("the branch moved");

    assert!(err.to_string().contains("a check moved"), "{err:#}");
    assert_eq!(queue.tip().await.unwrap(), before, "the merge was undone");
}

#[tokio::test]
async fn a_check_that_moves_head_off_the_branch_is_put_back() {
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let mut queue = s.open().await.unwrap();
    let events = CollectSink::default();

    let merged = queue
        .merge(
            &one,
            "one",
            &["git checkout -q --detach".to_string()],
            &any_git(),
            &events,
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(matches!(merged, Merge::Merged { .. }), "{merged:?}");
    let head = crate::support::temp_repo::git(queue.worktree(), &["symbolic-ref", "HEAD"]);
    assert_eq!(head.trim(), format!("refs/heads/{BRANCH}"));
    assert!(
        events.events().iter().any(|e| matches!(
            e,
            orkestr8r::events::OrkEvent::Warning { code, .. } if code == "head_moved"
        )),
        "{:?}",
        events.events()
    );
}

#[tokio::test]
async fn an_error_after_the_commit_puts_the_branch_back() {
    // Cancelled during its checks: no unchecked commit is left as the tip.
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let mut queue = s.open().await.unwrap();
    let before = queue.tip().await.unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();

    let result = queue
        .merge(
            &one,
            "one",
            &[CHECK.to_string()],
            &s.runner,
            &CollectSink::default(),
            &cancel,
        )
        .await;

    assert!(result.is_err(), "{result:?}");
    assert_eq!(queue.tip().await.unwrap(), before);
}

#[tokio::test]
async fn a_check_that_fails_without_the_change_too_is_the_environments() {
    // The check fails on the branch already: nothing a job does to a.txt is why.
    let s = Setup::new();
    let broken = s.job("broken", &[("check.txt", "BAD\n")]);
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let mut queue = s.open().await.unwrap();
    let sink = CollectSink::default();
    let cancel = CancellationToken::new();
    let checks = [CHECK.to_string()];
    let passed = queue.check(&checks, &s.runner, &sink, &cancel).await;
    assert!(passed.unwrap().passed(), "the branch as it starts");
    queue.reset_to(&broken).await.unwrap();
    let tip = queue.tip().await.unwrap();

    let failed = queue.check(&checks, &s.runner, &sink, &cancel).await;
    let merged = s.merge(&mut queue, &one, "one").await;

    assert_eq!(failed.unwrap().failure.unwrap().cmd, CHECK);
    let Merge::ChecksFailed {
        environment,
        checks,
        ..
    } = merged
    else {
        panic!("{merged:?}");
    };
    assert!(environment);
    assert_eq!(checks.len(), 1, "the merge's own run, not the second one");
    assert_eq!(queue.tip().await.unwrap(), tip, "nothing was merged");
}

/// A check that fails once and then passes says nothing about the change: it lands, and the check is named.
#[cfg(feature = "testtool")]
#[tokio::test]
async fn a_check_that_fails_only_once_doesnt_undo_the_merge() {
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let mut queue = s.open().await.unwrap();
    let runner = with_testtool();
    let flag = s.repo.dir.path().join("ran-once").display().to_string();
    let flaky = format!("ork-testtool second-time {}", flag.replace('\\', "/"));
    let checks = [CHECK.to_string(), flaky.clone(), CHECK.to_string()];
    let sink = CollectSink::default();

    let merged = queue
        .merge(
            &one,
            "one",
            &checks,
            &runner,
            &sink,
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    let Merge::Merged {
        checks: ran,
        flaky: named,
        ..
    } = merged
    else {
        panic!("{merged:?}");
    };
    assert_eq!(named, [flaky.as_str()]);
    let ran: Vec<(&str, i32)> = ran.iter().map(|c| (c.cmd.as_str(), c.exit)).collect();
    assert_eq!(ran, [(CHECK, 0), (flaky.as_str(), 0), (CHECK, 0)]);
    assert_eq!(s.show(&format!("{BRANCH}:a.txt")), "a1\n");
}

/// One that passes the second time only on a file its first run wrote is a failure: a snapshot that's
/// missing from the change, say.
#[cfg(feature = "testtool")]
#[tokio::test]
async fn a_check_that_passes_on_what_it_wrote_undoes_the_merge() {
    let s = Setup::new();
    let one = s.job("one", &[("a.txt", "a1\n")]);
    let mut queue = s.open().await.unwrap();
    let tip = queue.tip().await.unwrap();
    let checks = ["ork-testtool second-time snapshot.txt".to_string()];
    let (sink, cancel) = (CollectSink::default(), CancellationToken::new());

    let merged = queue
        .merge(&one, "one", &checks, &with_testtool(), &sink, &cancel)
        .await
        .unwrap();

    assert!(matches!(merged, Merge::ChecksFailed { .. }), "{merged:?}");
    assert_eq!(queue.tip().await.unwrap(), tip, "nothing was merged");
}

/// Checks may run `ork-testtool` too.
#[cfg(feature = "testtool")]
fn with_testtool() -> CheckRunner {
    let tool = std::path::Path::new(env!("CARGO_BIN_EXE_ork-testtool"));
    let mut path = vec![tool.parent().unwrap().to_path_buf()];
    path.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(path).unwrap();
    let env = Env::from_process().with("PATH", path.to_string_lossy());
    CheckRunner::new(
        CommandPolicy::new(&["git grep".to_string(), "ork-testtool".to_string()]),
        ProcessRunner::new(env),
        Duration::from_secs(60),
    )
}
