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
//! - **Why a worktree of its own.** Your checkout and the jobs' worktrees stay untouched: you can
//!   keep working while the plan merges. It's reused from one merge to the next (and across a
//!   restart), so a build cache there stays warm.
//! - **Whose git.** The checks run code the grunts wrote, and that code could rewrite the worktree's
//!   `.git` file to point git at a repository of its own (with hooks that would run outside any
//!   sandbox). So ork's own git calls here go by git's record in the repo, run no hooks, and put the
//!   file back after the checks ([`Git::in_job`], as in a job's worktree).
//!
//! The branch's tip moves only on [`Merge::Merged`]; every other outcome leaves it where it was.

use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use tokio_util::sync::CancellationToken;

use crate::checks::{CheckFailure, CheckRunner};
use crate::events::{EventSink, OrkEvent};
use crate::git::Git;
use crate::orders::CheckResult;

/// What came of one merge.
#[derive(Debug, Clone)]
pub enum Merge {
    /// On the branch, as `commit`, and the checks passed. When the job brought nothing new (its
    /// changes are on the branch already: a restarted plan merging again), `commit` is the tip it
    /// found and no check ran.
    Merged {
        commit: String,
        checks: Vec<CheckResult>,
    },
    /// Its changes and the branch's touch the same lines in `files`. Nothing was committed.
    Conflict { files: Vec<String> },
    /// It merged, but a check failed on the result; the merge was undone.
    ChecksFailed {
        checks: Vec<CheckResult>,
        failure: CheckFailure,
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
        if lock.try_lock().is_err() {
            bail!(
                "another ork process is merging into {branch} (it holds {})",
                lock_path.display()
            );
        }

        let branch_ref = format!("refs/heads/{branch}");
        if worktree.exists() {
            // Reused: it must be one of the repo's worktrees, on the branch.
            let git = repo_git.in_job(repo, worktree).await?;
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
            _lock: lock,
        })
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
        let before = self.tip().await?;
        // From a clean worktree: whatever a stopped process left half done goes.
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
            });
        }
        // 2. One commit: the branch moves.
        if let Err(err) = self
            .git
            .run(&self.worktree, &["commit", "-q", "-m", message])
            .await
        {
            self.reset(&before).await?;
            return Err(err);
        }
        let commit = self.tip().await?;

        // 3. The checks, on the merged result.
        let run = runner.run(checks, &self.worktree, events, cancel).await;
        match self.git.restore_git_file() {
            Ok(false) => {}
            Ok(true) => events.emit(&OrkEvent::Warning {
                code: "git_file_changed".into(),
                message: "the merge worktree's .git file had been changed by a check; ork put it \
                          back"
                    .into(),
            }),
            Err(err) => events.emit(&OrkEvent::Warning {
                code: "git_file_changed".into(),
                message: format!("the merge worktree's .git file couldn't be put back: {err:#}"),
            }),
        }
        let run = match run {
            Ok(run) => run,
            Err(err) => {
                self.reset(&before).await?;
                return Err(err);
            }
        };
        match run.failure {
            None => Ok(Merge::Merged {
                commit,
                checks: run.results,
            }),
            // 4. Undone: the branch goes back to the tip before.
            Some(failure) => {
                self.reset(&before).await?;
                Ok(Merge::ChecksFailed {
                    checks: run.results,
                    failure,
                })
            }
        }
    }

    /// The branch and the worktree back to `commit`: tracked files as they were, untracked ones
    /// gone. Ignored ones (a build cache) stay.
    async fn reset(&self, commit: &str) -> anyhow::Result<()> {
        self.git
            .run(&self.worktree, &["reset", "-q", "--hard", commit])
            .await?;
        self.git.run(&self.worktree, &["clean", "-fdq"]).await?;
        Ok(())
    }

    /// Removes the worktree; the branch stays (it's what the merges were for).
    pub async fn close(self) -> anyhow::Result<()> {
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
