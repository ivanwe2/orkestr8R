//! The merge queue (v0.6 T02): finished jobs land on one branch, one at a time, and the checks run
//! on the result after each.
//!
//! - **Why the checks run on the merged result.** Each job passed its own checks against the code
//!   it started from. Two jobs can each pass and still break together: one renames a function the
//!   other calls, or both add a line where only one fits (the v0.4 dogfood's lost brace). Only the
//!   code as it will land shows that, so the checks run there, after every merge.
//! - **Why one at a time.** If two merges ran at once, a broken result couldn't say which one broke
//!   it. In turn, each merge is checked against everything before it, and a failure names one job.
//!   The caller holds the queue (`&mut self`); a lock file beside the worktree keeps a second
//!   process out.
//! - **Why a squash.** Each job lands as one commit (`git merge --squash`, then one commit with the
//!   caller's message), so the branch's history reads as the orders, one line each, and undoing a
//!   merge is moving the branch back one commit (`git reset --hard` to the tip before). A job's
//!   branch keeps its own history if anyone wants it.
//! - **Whose fault a failure is** (v0.7 T07). A check can fail because of the change, or because of
//!   the machine: no database, no network in the sandbox, a flaky build. So once a merge is undone,
//!   the check that failed runs once more on the branch without the change. It fails there the same
//!   way: the order isn't to blame (`environment`), and a new job for it would change nothing.
//! - **Why a worktree of its own.** Your checkout and the jobs' worktrees stay untouched: you can
//!   keep working while the plan merges. It's reused from one merge to the next (and across a
//!   restart), so a build cache there stays warm.
//! - **Whose git.** The checks run code the grunts wrote, and that code could rewrite the worktree's
//!   `.git` file to point git at a repository of its own (with hooks that would run outside any
//!   sandbox). So ork's own git calls here go by git's record in the repo, run no hooks, and put the
//!   file back after the checks ([`Git::in_job`], as in a job's worktree). HEAD goes back on the
//!   branch too, and a check that moved the branch (a commit of its own) undoes the merge: what
//!   lands is what ork merged and checked.
//!
//! The branch's tip moves only on [`Merge::Merged`]; every other outcome leaves it where it was.

use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use tokio_util::sync::CancellationToken;

use crate::checks::{CheckFailure, CheckRun, CheckRunner, alike};
use crate::events::{EventSink, OrkEvent};
use crate::git::Git;
use crate::orders::CheckResult;

/// What came of one merge.
#[derive(Debug, Clone)]
pub enum Merge {
    /// On the branch, as `commit`, and the checks passed. When the job brought nothing new (its
    /// changes are on the branch already: a restarted plan merging again), `commit` is the tip it
    /// found and no check ran. `flaky`: checks that failed once and passed when run again.
    Merged {
        commit: String,
        checks: Vec<CheckResult>,
        flaky: Vec<String>,
    },
    /// Its changes and the branch's touch the same lines in `files`. Nothing was committed.
    Conflict { files: Vec<String> },
    /// It merged, but a check failed on the result; the merge was undone. `environment`: the same
    /// check fails the same way on the branch without it, so the change isn't why.
    ChecksFailed {
        checks: Vec<CheckResult>,
        failure: CheckFailure,
        environment: bool,
    },
}

/// One branch that jobs are merged into, with its worktree. While it lives, it holds the lock:
/// nobody else merges into the branch.
pub struct MergeQueue {
    /// Plain git, for the repo.
    repo_git: Git,
    /// Git in the worktree, by the repo's record ([`Git::in_job`]).
    git: Git,
    repo: PathBuf,
    branch: String,
    worktree: PathBuf,
    lock_path: PathBuf,
    /// The worktree's links and copies, which cleaning it leaves alone ([`MergeQueue::keep`]).
    kept: Vec<String>,
    /// Held for the queue's life: the OS frees it if the process dies (no stale lock to clean).
    _lock: File,
}

impl MergeQueue {
    /// The queue on `branch` (made from `start` when it doesn't exist), in a worktree at
    /// `worktree`: made when missing, reused when it's there and on `branch`. Fails when another
    /// process holds the queue.
    pub async fn open(
        git: &Git,
        repo: &Path,
        branch: &str,
        start: &str,
        worktree: &Path,
    ) -> anyhow::Result<MergeQueue> {
        let repo_git = git.plain();
        let parent = worktree
            .parent()
            .context("the merge worktree needs a parent folder")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        // Beside the worktree, not in it: a file in it would be the branch's business.
        let lock_path = worktree.with_extension("lock");
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .with_context(|| format!("opening {}", lock_path.display()))?;
        if !crate::jobs::lock_briefly(&lock) {
            bail!(
                "another ork process is merging into {branch} (it holds {})",
                lock_path.display()
            );
        }

        let branch_ref = format!("refs/heads/{branch}");
        if worktree.exists() {
            // Reused: it must be one of the repo's worktrees, on the branch. A check of an earlier
            // process may have rewritten its `.git` file: put back before anything follows it.
            let git = repo_git.in_job(repo, worktree).await?;
            git.restore_git_file()?;
            let on = git
                .run(worktree, &["symbolic-ref", "--quiet", "HEAD"])
                .await
                .unwrap_or_default();
            if on.trim() != branch_ref {
                bail!(
                    "{} is on {}, not {branch}",
                    worktree.display(),
                    on.trim().trim_start_matches("refs/heads/")
                );
            }
        } else {
            // A worktree folder deleted by hand is still registered; forget it first.
            repo_git.run(repo, &["worktree", "prune"]).await?;
            let exists = repo_git
                .run(
                    repo,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        "--end-of-options",
                        &branch_ref,
                    ],
                )
                .await
                .is_ok();
            if exists {
                let path = worktree.to_string_lossy();
                repo_git
                    .run(repo, &["worktree", "add", "-q", &path, branch])
                    .await?;
            } else {
                repo_git.worktree_add(repo, worktree, branch, start).await?;
            }
        }
        let git = repo_git.in_job(repo, worktree).await?;
        Ok(MergeQueue {
            repo_git,
            git,
            repo: repo.to_path_buf(),
            branch: branch.to_string(),
            worktree: worktree.to_path_buf(),
            lock_path,
            kept: Vec::new(),
            _lock: lock,
        })
    }

    /// What ork linked or copied into the worktree stays there from one merge to the next. To git a link named
    /// `node_modules` isn't what `node_modules/` in `.gitignore` means, so cleaning would take it, and the
    /// next merge's checks would miss their packages.
    pub fn keep(&mut self, links: &[crate::worktree::Link]) {
        self.kept = links.iter().map(|link| link.path.clone()).collect();
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// Where the merges and their checks happen.
    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    /// The branch's tip, from the repo's own ref.
    pub async fn tip(&self) -> anyhow::Result<String> {
        let branch_ref = format!("refs/heads/{}", self.branch);
        Ok(self
            .repo_git
            .run(
                &self.repo,
                &["rev-parse", "--verify", "--end-of-options", &branch_ref],
            )
            .await?
            .trim()
            .to_string())
    }

    /// Merges `from` (a job's branch, or any commit) into the branch as one commit with `message`,
    /// then runs `checks` in the worktree with `runner`. A conflict or a failing check leaves the
    /// branch where it was. Only a git failure or a cancel is an error (the branch is put back
    /// then too).
    pub async fn merge(
        &mut self,
        from: &str,
        message: &str,
        checks: &[String],
        runner: &CheckRunner,
        events: &dyn EventSink,
        cancel: &CancellationToken,
    ) -> anyhow::Result<Merge> {
        // What an earlier check may have moved goes back first, then the worktree is cleaned:
        // whatever a stopped process left half done goes.
        self.guard(events).await?;
        let before = self.tip().await?;
        self.reset(&before).await?;

        // 1. The squash: the job's changes since it forked, staged, nothing committed yet.
        if let Err(err) = self
            .git
            .run(
                &self.worktree,
                &["merge", "--squash", "--end-of-options", from],
            )
            .await
        {
            let files = self.git.conflicted(&self.worktree).await;
            self.reset(&before).await?;
            if files.is_empty() {
                return Err(err);
            }
            return Ok(Merge::Conflict { files });
        }
        // Nothing staged: its changes are on the branch already.
        if self
            .git
            .run(&self.worktree, &["diff", "--cached", "--quiet"])
            .await
            .is_ok()
        {
            self.reset(&before).await?;
            return Ok(Merge::Merged {
                commit: before,
                checks: Vec::new(),
                flaky: Vec::new(),
            });
        }
        // 2. One commit: the branch moves. From here on, whatever goes wrong puts it back: an
        // error must never leave an unchecked commit as the branch's tip.
        let checked = self
            .commit_and_check(&before, message, checks, runner, events, cancel)
            .await;
        if checked.is_err() {
            self.put_back(&before).await;
        }
        checked
    }

    async fn commit_and_check(
        &mut self,
        before: &str,
        message: &str,
        checks: &[String],
        runner: &CheckRunner,
        events: &dyn EventSink,
        cancel: &CancellationToken,
    ) -> anyhow::Result<Merge> {
        self.git
            .run(&self.worktree, &["commit", "-q", "-m", message])
            .await?;
        let commit = self.tip().await?;

        // 3. The checks, on the merged result.
        let (run, flaky) = self
            .run_checks_twice(&commit, checks, runner, events, cancel)
            .await?;
        let Some(failure) = run.failure else {
            return Ok(Merge::Merged {
                commit,
                checks: run.results,
                flaky,
            });
        };
        // 4. Undone: the branch goes back to the tip before. Then the check that failed, there:
        // is it the change, or would it fail anyway?
        self.reset(before).await?;
        let without = self
            .run_checks(
                before,
                std::slice::from_ref(&failure.cmd),
                runner,
                events,
                cancel,
            )
            .await?;
        let environment = !without.passed()
            && match (run.results.last(), without.results.last()) {
                (Some(with), Some(without)) => alike(with, without),
                _ => false,
            };
        Ok(Merge::ChecksFailed {
            checks: run.results,
            failure,
            environment,
        })
    }

    /// Runs `checks` on the branch as it is, with nothing new merged: what the plan's checks say
    /// before its first merge. A failing check is a result; only a git failure, a check that moved
    /// the branch (put back) or a cancel is an error.
    pub async fn check(
        &mut self,
        checks: &[String],
        runner: &CheckRunner,
        events: &dyn EventSink,
        cancel: &CancellationToken,
    ) -> anyhow::Result<CheckRun> {
        self.guard(events).await?;
        let tip = self.tip().await?;
        self.reset(&tip).await?;
        let run = self.run_checks(&tip, checks, runner, events, cancel).await;
        if run.is_err() {
            self.put_back(&tip).await;
        }
        run
    }

    /// The checks, and once more from the one that failed: a check that fails and then passes on the
    /// same commit doesn't say that the change is wrong (v0.9.5 T02: one such test held an order, and the
    /// chief ran it four times to find out). Those are named beside the run, since the unsteady test may be
    /// one that the change brought.
    ///
    /// Again from the commit as it is: a check that writes files (a snapshot on its first run, say) mustn't
    /// pass the second time on what it wrote itself.
    async fn run_checks_twice(
        &self,
        at: &str,
        checks: &[String],
        runner: &CheckRunner,
        events: &dyn EventSink,
        cancel: &CancellationToken,
    ) -> anyhow::Result<(CheckRun, Vec<String>)> {
        let mut flaky = Vec::new();
        let mut results = Vec::new();
        // The checks from `next` on haven't passed yet; `again` when that one failed already.
        let (mut next, mut again) = (0, false);
        loop {
            let run = self
                .run_checks(at, &checks[next..], runner, events, cancel)
                .await?;
            // Every one that ran, but the last when it failed.
            let passed = run.results.len() - usize::from(run.failure.is_some());
            if again && passed > 0 {
                let cmd = checks[next].clone();
                events.emit(&OrkEvent::Warning {
                    code: "flaky_check".into(),
                    message: format!(
                        "{cmd} failed, and passed when it ran again on the same commit: something in it isn't steady"
                    ),
                });
                flaky.push(cmd);
            }
            results.extend(run.results.iter().take(passed).cloned());
            if run.failure.is_none() || (again && passed == 0) {
                results.extend(run.results.into_iter().skip(passed));
                let failure = run.failure;
                return Ok((CheckRun { results, failure }, flaky));
            }
            next += passed;
            again = true;
            self.reset(at).await?;
        }
    }

    /// The checks, in the worktree, with the branch at `at`. They run the grunts' code: whatever it
    /// moved goes back, and the branch must still be at `at`. A check that committed, or moved the
    /// branch, doesn't get to land that (outside a sandbox it can; this is how it shows).
    async fn run_checks(
        &self,
        at: &str,
        checks: &[String],
        runner: &CheckRunner,
        events: &dyn EventSink,
        cancel: &CancellationToken,
    ) -> anyhow::Result<CheckRun> {
        let run = runner.run(checks, &self.worktree, events, cancel).await;
        self.guard(events).await?;
        let after = self.tip().await?;
        if after != at {
            bail!(
                "a check moved {} (from {at} to {after}); ork put it back, and nothing was merged. \
                 Checks run the grunts' code: run them in the sandbox (docs/cli.md)",
                self.branch
            );
        }
        run
    }

    /// After an error: the branch back to `before` by its ref in the repo, whatever state the
    /// worktree is in, then the worktree tidied as far as it goes (the next merge starts with a
    /// reset anyway).
    async fn put_back(&self, before: &str) {
        let branch_ref = format!("refs/heads/{}", self.branch);
        let _ = self
            .repo_git
            .run(&self.repo, &["update-ref", &branch_ref, before])
            .await;
        if self.guard(&Quiet).await.is_ok() {
            let _ = self.reset(before).await;
        }
    }

    /// The branch and the worktree back to `commit`: for a merge that a stopped process left
    /// unconfirmed (the plan knows the tip before it; the queue can't tell a checked commit from
    /// an unchecked one).
    pub async fn reset_to(&mut self, commit: &str) -> anyhow::Result<()> {
        self.guard(&Quiet).await?;
        self.reset(commit).await
    }

    /// Puts back what a check may have moved: the worktree's `.git` file (which `git worktree
    /// remove` and you would follow), and its HEAD on the branch (or a reset would move another).
    async fn guard(&self, events: &dyn EventSink) -> anyhow::Result<()> {
        match self.git.restore_git_file() {
            Ok(false) => {}
            Ok(true) => events.emit(&OrkEvent::Warning {
                code: "git_file_changed".into(),
                message: "the merge worktree's .git file had been changed by a check; ork put it \
                          back"
                    .into(),
            }),
            Err(err) => return Err(err.context("putting the merge worktree's .git file back")),
        }
        let branch_ref = format!("refs/heads/{}", self.branch);
        let on = self
            .git
            .run(&self.worktree, &["symbolic-ref", "--quiet", "HEAD"])
            .await
            .unwrap_or_default();
        if on.trim() != branch_ref {
            self.git
                .run(&self.worktree, &["symbolic-ref", "HEAD", &branch_ref])
                .await?;
            events.emit(&OrkEvent::Warning {
                code: "head_moved".into(),
                message: format!(
                    "a check had moved the merge worktree off {}; ork put it back",
                    self.branch
                ),
            });
        }
        Ok(())
    }

    /// The branch and the worktree back to `commit`: tracked files as they were, untracked ones
    /// gone. Ignored ones (a build cache) stay.
    async fn reset(&self, commit: &str) -> anyhow::Result<()> {
        self.git
            .run(&self.worktree, &["reset", "-q", "--hard", commit])
            .await?;
        let kept: Vec<String> = self
            .kept
            .iter()
            .map(|path| format!("--exclude=/{}", globset::escape(path)))
            .collect();
        let mut args = vec!["clean", "-fdq"];
        args.extend(kept.iter().map(String::as_str));
        self.git.run(&self.worktree, &args).await?;
        Ok(())
    }

    /// Removes the worktree; the branch stays (it's what the merges were for).
    pub async fn close(self) -> anyhow::Result<()> {
        // `git worktree remove` follows the worktree's `.git` file: it must be git's own.
        self.git.restore_git_file()?;
        let path = self.worktree.to_string_lossy().to_string();
        self.repo_git
            .run(&self.repo, &["worktree", "remove", "--force", &path])
            .await?;
        let lock_path = self.lock_path.clone();
        drop(self);
        let _ = std::fs::remove_file(lock_path);
        Ok(())
    }
}

/// Where the warnings of a tidy-up after an error go: nowhere (the error says what matters).
struct Quiet;

impl EventSink for Quiet {
    fn emit(&self, _event: &OrkEvent) {}
}
