//! Git, through the `git` command: worktrees for jobs, commits, diffs, merges.
//!
//! Every call runs `git -c user.name=orkestr8r -c user.email=orkestr8r@localhost -c
//! core.quotepath=false …`, so no global git config is needed and paths come back as plain text.
//! git runs with the same scrubbed environment as other commands, but with stdout and stderr
//! apart: its warnings on stderr must not end up in what we parse.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, bail};

use crate::orders::FileChange;
use crate::process::{ProcessRunner, find};

/// A merge that stopped on conflicts (and was undone): the files git couldn't merge, and its output.
#[derive(Debug)]
pub struct MergeConflict {
    pub files: Vec<String>,
    pub output: String,
}

impl std::fmt::Display for MergeConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "merge conflict: {}", self.output)
    }
}

impl std::error::Error for MergeConflict {}

#[derive(Debug, Clone)]
pub struct Git {
    runner: ProcessRunner,
}

impl Git {
    pub fn new(runner: ProcessRunner) -> Self {
        Self { runner }
    }

    /// The environment git (and whoever holds this) runs with.
    pub fn env(&self) -> &crate::env::Env {
        self.runner.env()
    }

    /// `git ARGS` in `dir`; stdout on success, an error with the output otherwise.
    pub async fn run(&self, dir: &Path, args: &[&str]) -> anyhow::Result<String> {
        let output = self.output(dir, args).await?;
        if !output.status.success() {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                combined(&output.stdout, &output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn output(&self, dir: &Path, args: &[&str]) -> anyhow::Result<std::process::Output> {
        self.output_env(dir, args, &[]).await
    }

    /// `git ARGS` with extra environment variables (`GIT_INDEX_FILE` for a snapshot).
    pub async fn run_env(
        &self,
        dir: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> anyhow::Result<String> {
        let output = self.output_env(dir, args, env).await?;
        if !output.status.success() {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                combined(&output.stdout, &output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn output_env(
        &self,
        dir: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> anyhow::Result<std::process::Output> {
        let git = find("git", self.runner.env(), dir).context("git: not found on PATH")?;
        tokio::process::Command::new(git)
            .args([
                "-c",
                "user.name=orkestr8r",
                "-c",
                "user.email=orkestr8r@localhost",
                "-c",
                "core.quotepath=false",
            ])
            .args(args)
            .current_dir(dir)
            .env_clear()
            .envs(self.runner.child_env())
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .context("running git")
    }

    /// The top of the working tree that contains `cwd`.
    pub async fn repo_root(&self, cwd: &Path) -> anyhow::Result<PathBuf> {
        let out = self
            .run(cwd, &["rev-parse", "--show-toplevel"])
            .await
            .context("not inside a git repository")?;
        let top = PathBuf::from(out.trim());
        Ok(job_worktree_repo(&top).unwrap_or(top))
    }

    pub async fn head_sha(&self, root: &Path) -> anyhow::Result<String> {
        Ok(self
            .run(root, &["rev-parse", "HEAD"])
            .await?
            .trim()
            .to_string())
    }

    /// The branch checked out in `root`, or `HEAD` when detached.
    pub async fn current_branch(&self, root: &Path) -> anyhow::Result<String> {
        Ok(self
            .run(root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await?
            .trim()
            .to_string())
    }

    /// No uncommitted changes, ignoring anything under `.ork/`.
    pub async fn is_clean(&self, root: &Path) -> anyhow::Result<bool> {
        let status = self.run(root, &["status", "--porcelain"]).await?;
        Ok(status.lines().all(|line| {
            let path = line.get(3..).unwrap_or_default().trim_matches('"');
            path.starts_with(".ork/") || path == ".ork"
        }))
    }

    /// Adds `pattern` to `<git common dir>/info/exclude` unless a line already says it, so `.ork/`
    /// stays out of `git status` without touching the user's `.gitignore`. Returns whether it
    /// added the line.
    pub async fn add_exclude(&self, root: &Path, pattern: &str) -> anyhow::Result<bool> {
        let common = PathBuf::from(
            self.run(root, &["rev-parse", "--git-common-dir"])
                .await?
                .trim(),
        );
        // git prints it relative to the directory it ran in when it can.
        let common = if common.is_absolute() {
            common
        } else {
            root.join(common)
        };
        let exclude = common.join("info").join("exclude");

        let existing = std::fs::read_to_string(&exclude).unwrap_or_default();
        if existing.lines().any(|line| line.trim() == pattern) {
            return Ok(false);
        }
        let mut text = existing;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(pattern);
        text.push('\n');
        if let Some(dir) = exclude.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&exclude, text).with_context(|| format!("writing {}", exclude.display()))?;
        Ok(true)
    }

    /// A new worktree at `path` on a new `branch`, starting at `base_sha`.
    pub async fn worktree_add(
        &self,
        root: &Path,
        path: &Path,
        branch: &str,
        base_sha: &str,
    ) -> anyhow::Result<()> {
        let path = path.to_string_lossy();
        self.run(
            root,
            &["worktree", "add", "-q", "-b", branch, &path, base_sha],
        )
        .await?;
        Ok(())
    }

    /// A worktree at `sha` with no branch: for a look at the base commit (and gone after).
    pub async fn worktree_add_detached(
        &self,
        root: &Path,
        path: &Path,
        sha: &str,
    ) -> anyhow::Result<()> {
        let path = path.to_string_lossy();
        self.run(root, &["worktree", "add", "-q", "--detach", &path, sha])
            .await?;
        Ok(())
    }

    /// Stages everything but `leave_out` and commits it, without the repo's hooks (this is ork's own
    /// commit on a job branch, not the user's). The new commit's sha, or `None` when nothing changed.
    ///
    /// `leave_out`: the worktree's links and copies (`worktree.link`). A symlink named
    /// `node_modules` isn't matched by `node_modules/` in `.gitignore`, and a copied `.env` may not
    /// be ignored at all, so they're unstaged by name after `add -A` (an `:(exclude)` pathspec
    /// fails when the path is ignored). Whether anything is left to commit is then the index's
    /// word, not `status`'s: the links still show there as untracked.
    pub async fn commit_all(
        &self,
        dir: &Path,
        message: &str,
        leave_out: &[String],
    ) -> anyhow::Result<Option<String>> {
        self.run(dir, &["add", "-A"]).await?;
        if !leave_out.is_empty() {
            let mut args = vec!["rm", "-r", "-q", "-f", "--cached", "--ignore-unmatch", "--"];
            args.extend(leave_out.iter().map(String::as_str));
            self.run(dir, &args).await?;
        }
        if !self.has_staged(dir).await? {
            return Ok(None);
        }
        self.run(dir, &["commit", "-q", "--no-verify", "-m", message])
            .await?;
        Ok(Some(self.head_sha(dir).await?))
    }

    /// What changed from `base_sha` to `branch`, per file. Binary files count as 0/0.
    pub async fn num_stat(
        &self,
        root: &Path,
        base_sha: &str,
        branch: &str,
    ) -> anyhow::Result<Vec<FileChange>> {
        let range = format!("{base_sha}..{branch}");
        let out = self
            .run(
                root,
                &[
                    "diff",
                    "--numstat",
                    "--no-renames",
                    "--end-of-options",
                    &range,
                ],
            )
            .await?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let added = parts.next()?.parse().unwrap_or(0);
                let removed = parts.next()?.parse().unwrap_or(0);
                let path = parts.next()?.to_string();
                Some(FileChange {
                    path,
                    added,
                    removed,
                })
            })
            .collect())
    }

    /// `git diff base..branch`, or its `--stat`.
    pub async fn diff(
        &self,
        root: &Path,
        base_sha: &str,
        branch: &str,
        stat: bool,
    ) -> anyhow::Result<String> {
        let range = format!("{base_sha}..{branch}");
        let mut args = vec!["diff"];
        if stat {
            args.push("--stat");
        }
        // Revisions after --end-of-options: nothing that looks like an option is taken as one.
        args.push("--end-of-options");
        args.push(&range);
        self.run(root, &args).await
    }

    /// Merges `branch` into the branch checked out in `root`: a `--no-ff` merge commit, or one
    /// squashed commit. On a conflict the merge is aborted (nothing changes) and it's an error.
    pub async fn merge(
        &self,
        root: &Path,
        branch: &str,
        squash: bool,
        message: &str,
    ) -> anyhow::Result<()> {
        if squash {
            let merged = self
                .output(root, &["merge", "--squash", "--end-of-options", branch])
                .await?;
            if !merged.status.success() {
                let files = self.conflicted(root).await;
                // A squash merge leaves no MERGE_HEAD, so `merge --abort` can't undo it.
                let _ = self.run(root, &["reset", "--merge"]).await;
                return Err(MergeConflict {
                    files,
                    output: combined(&merged.stdout, &merged.stderr).trim().to_string(),
                }
                .into());
            }
            self.run(root, &["commit", "-q", "-m", message]).await?;
        } else {
            let merged = self
                .output(
                    root,
                    &[
                        "merge",
                        "--no-ff",
                        "--no-edit",
                        "-m",
                        message,
                        "--end-of-options",
                        branch,
                    ],
                )
                .await?;
            if !merged.status.success() {
                let files = self.conflicted(root).await;
                let _ = self.run(root, &["merge", "--abort"]).await;
                return Err(MergeConflict {
                    files,
                    output: combined(&merged.stdout, &merged.stderr).trim().to_string(),
                }
                .into());
            }
        }
        Ok(())
    }

    /// The files git couldn't merge, from `git diff --name-only --diff-filter=U` in `root`.
    async fn conflicted(&self, root: &Path) -> Vec<String> {
        self.run(root, &["diff", "--name-only", "--diff-filter=U"])
            .await
            .map(|out| {
                out.lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub async fn worktree_remove(&self, root: &Path, path: &Path) -> anyhow::Result<()> {
        self.run(
            root,
            &["worktree", "remove", "--force", &path.to_string_lossy()],
        )
        .await?;
        Ok(())
    }

    pub async fn branch_delete(
        &self,
        root: &Path,
        branch: &str,
        force: bool,
    ) -> anyhow::Result<()> {
        self.run(
            root,
            &[
                "branch",
                if force { "-D" } else { "-d" },
                "--end-of-options",
                branch,
            ],
        )
        .await?;
        Ok(())
    }

    /// A commit of the working tree as it is now (modified, deleted, staged and untracked files;
    /// not ignored ones, nor `.ork/`), on top of HEAD, made through a temporary index: the user's
    /// index and files are never written. `None` when the working tree is the same as HEAD.
    ///
    /// Not `git stash create`: it leaves untracked files out, and they're usually the new code the
    /// job is for (tests for a file just written).
    pub async fn snapshot(&self, root: &Path) -> anyhow::Result<Option<String>> {
        // Untracked files go in too: refuse when that's a build output nobody ignored.
        let untracked = self
            .run(root, &["ls-files", "--others", "--exclude-standard", "-z"])
            .await?;
        let mut files: Vec<(u64, &str)> = untracked
            .split('\0')
            .filter(|p| !p.is_empty() && !p.starts_with(".ork/"))
            .map(|p| (std::fs::metadata(root.join(p)).map_or(0, |m| m.len()), p))
            .collect();
        let total: u64 = files.iter().map(|(size, _)| size).sum();
        if files.len() > 1000 || total > 100 * 1024 * 1024 {
            files.sort_unstable_by_key(|(size, _)| std::cmp::Reverse(*size));
            let biggest: Vec<&str> = files.iter().take(3).map(|(_, p)| *p).collect();
            bail!(
                "your working tree has {} untracked files ({} MB), too many to start a job from \
                 (biggest: {}); add them to .gitignore, or start from HEAD with --base head",
                files.len(),
                total / (1024 * 1024),
                biggest.join(", ")
            );
        }

        let ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        // Beside the real index, in the git dir: never in the working tree, so `add -A` can't
        // pick it up.
        let tmp = self
            .run(
                root,
                &[
                    "rev-parse",
                    "--git-path",
                    &format!("ork-snapshot-{ns}.index"),
                ],
            )
            .await?;
        let tmp = root.join(tmp.trim());
        let tmp_str = tmp.to_string_lossy().into_owned();
        let index_env = [("GIT_INDEX_FILE", tmp_str.as_str())];
        let made = async {
            // Start from a copy of the real index, so git's file-status cache spares re-hashing
            // every file; without one (a fresh repo), from HEAD.
            let index = self
                .run(root, &["rev-parse", "--git-path", "index"])
                .await?;
            let index = root.join(index.trim());
            if index.is_file() {
                std::fs::copy(&index, &tmp).context("copying the index")?;
            } else {
                self.run_env(root, &["read-tree", "HEAD"], &index_env)
                    .await?;
            }
            // `.ork/` never goes in, even where it isn't in git's exclude file.
            self.run_env(root, &["add", "-A"], &index_env).await?;
            self.run_env(
                root,
                &[
                    "rm",
                    "-r",
                    "-q",
                    "-f",
                    "--cached",
                    "--ignore-unmatch",
                    "--",
                    ".ork",
                ],
                &index_env,
            )
            .await?;
            let tree = self.run_env(root, &["write-tree"], &index_env).await?;
            anyhow::Ok(tree.trim().to_string())
        }
        .await;
        let _ = std::fs::remove_file(&tmp);
        let tree = made?;

        let head_tree = self.run(root, &["rev-parse", "HEAD^{tree}"]).await?;
        if tree == head_tree.trim() {
            return Ok(None);
        }
        let commit = self
            .run(
                root,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    "HEAD",
                    "-m",
                    "ork: snapshot of the working tree",
                ],
            )
            .await?;
        Ok(Some(commit.trim().to_string()))
    }

    /// Paths with uncommitted changes (staged, unstaged or untracked), relative to the root, with
    /// `/`; `.ork/` left out.
    pub async fn dirty_paths(&self, root: &Path) -> anyhow::Result<Vec<String>> {
        let status = self
            .run(
                root,
                &[
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--no-renames",
                    "--untracked-files=all",
                ],
            )
            .await?;
        Ok(status
            .split('\0')
            .filter_map(|entry| entry.get(3..))
            .filter(|path| !path.is_empty() && !path.starts_with(".ork/") && *path != ".ork")
            .map(String::from)
            .collect())
    }

    /// Whether anything is staged (the index differs from HEAD).
    pub async fn has_staged(&self, root: &Path) -> anyhow::Result<bool> {
        let output = self.output(root, &["diff", "--cached", "--quiet"]).await?;
        Ok(!output.status.success())
    }

    /// The paths that differ between two commits, with `/`.
    pub async fn changed_paths(
        &self,
        root: &Path,
        from: &str,
        to: &str,
    ) -> anyhow::Result<Vec<String>> {
        let names = self
            .run(
                root,
                &[
                    "diff",
                    "--name-only",
                    "-z",
                    "--no-renames",
                    "--end-of-options",
                    from,
                    to,
                ],
            )
            .await?;
        Ok(names
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect())
    }

    /// Whether `ancestor` is an ancestor of (or the same as) `of`.
    pub async fn is_ancestor(&self, root: &Path, ancestor: &str, of: &str) -> anyhow::Result<bool> {
        let output = self
            .output(root, &["merge-base", "--is-ancestor", ancestor, of])
            .await?;
        Ok(output.status.success())
    }

    /// The blob id of `path` in commit `rev`, or `None` when the commit doesn't have it.
    pub async fn blob_at(
        &self,
        root: &Path,
        rev: &str,
        path: &str,
    ) -> anyhow::Result<Option<String>> {
        let output = self
            .output(
                root,
                &["rev-parse", "--verify", "--quiet", &format!("{rev}:{path}")],
            )
            .await?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    /// The blob id the working tree's `path` would get (git's filters applied, CRLF included), or
    /// `None` when there's no such file.
    pub async fn blob_of_file(&self, root: &Path, path: &str) -> anyhow::Result<Option<String>> {
        if !root.join(path).is_file() {
            return Ok(None);
        }
        let id = self
            .run(root, &["hash-object", "--path", path, "--", path])
            .await?;
        Ok(Some(id.trim().to_string()))
    }

    /// The job's own changes, `from..to`, as a patch git can apply anywhere (binary included).
    pub async fn patch(&self, root: &Path, from: &str, to: &str) -> anyhow::Result<String> {
        self.run(
            root,
            &[
                "diff",
                "--binary",
                "--full-index",
                "--no-renames",
                "--end-of-options",
                from,
                to,
            ],
        )
        .await
    }

    /// Only the commits `base..tip`, each merged against its own parent, as one new commit on top
    /// of HEAD: for a job whose base isn't in your history (you rebased, or the job it built on
    /// was squashed), where `merge --squash` would merge from an older common base and bring that
    /// work in a second time. A conflict leaves everything as it was (your unstaged changes too).
    pub async fn pick(
        &self,
        root: &Path,
        base: &str,
        tip: &str,
        message: &str,
    ) -> anyhow::Result<()> {
        let range = format!("{base}..{tip}");
        let picked = self
            .output(
                root,
                &["cherry-pick", "--no-commit", "--allow-empty", &range],
            )
            .await?;
        if !picked.status.success() {
            let _ = self.run(root, &["reset", "--merge"]).await;
            let _ = self.run(root, &["cherry-pick", "--quit"]).await;
            bail!(
                "merge conflict: {}",
                combined(&picked.stdout, &picked.stderr).trim()
            );
        }
        let _ = self.run(root, &["cherry-pick", "--quit"]).await;
        self.run(root, &["commit", "-q", "--allow-empty", "-m", message])
            .await?;
        Ok(())
    }

    /// Lays `patch_file` onto the working tree only (the index untouched); all or nothing.
    pub async fn apply_patch(&self, root: &Path, patch_file: &Path) -> anyhow::Result<()> {
        self.run(root, &["apply", "--", &patch_file.to_string_lossy()])
            .await?;
        Ok(())
    }

    /// Tracked and untracked (not ignored) files under `dir`, relative to it, with `/`.
    pub async fn ls_files(&self, dir: &Path) -> anyhow::Result<Vec<String>> {
        let out = self
            .run(
                dir,
                &["ls-files", "--cached", "--others", "--exclude-standard"],
            )
            .await?;
        Ok(out.lines().map(String::from).collect())
    }
}

fn combined(stdout: &[u8], stderr: &[u8]) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    )
}

/// Inside a job's worktree, `<repo>/.ork/worktrees/<id>`, git's top level is the worktree; the
/// jobs live in the repo three levels up. Only when that repo really has the job (`.ork/jobs/<id>`):
/// any other layout is taken as it is.
fn job_worktree_repo(top: &Path) -> Option<PathBuf> {
    let id = top.file_name()?;
    let worktrees = top.parent()?;
    let ork = worktrees.parent()?;
    let repo = ork.parent()?;
    let is_job = worktrees.file_name()? == "worktrees"
        && ork.file_name()? == ".ork"
        && ork.join("jobs").join(id).is_dir();
    is_job.then(|| repo.to_path_buf())
}
