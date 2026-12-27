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

/// The folder under `<common>/worktrees/` whose `gitdir` file names `worktree`: git's own
/// record of it, inside the repo's `.git`, out of the job's reach.
pub(crate) fn worktree_git_dir(common: &Path, worktree: &Path) -> Option<PathBuf> {
    let want = dunce::canonicalize(worktree).ok()?;
    for entry in std::fs::read_dir(common.join("worktrees")).ok()?.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path().join("gitdir")) else {
            continue;
        };
        // `<worktree>/.git`; relative to this folder with `worktree.useRelativePaths`.
        let named = entry.path().join(text.trim());
        let Some(dir) = named.parent() else {
            continue;
        };
        if dunce::canonicalize(dir).ok().as_ref() == Some(&want) {
            return Some(entry.path());
        }
    }
    None
}

/// Whether the `.git` file `file` (in `work_tree`) says `gitdir: <git_dir>`.
fn points_at(file: &Path, work_tree: &Path, git_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(file) else {
        return false;
    };
    let Some(named) = text.trim().strip_prefix("gitdir:") else {
        return false;
    };
    let named = work_tree.join(named.trim());
    match (dunce::canonicalize(named), dunce::canonicalize(git_dir)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The paths among `changed` that configure git hooks in a repo (husky, a hooks folder,
/// pre-commit, lefthook): applying a job that changed them lets your hooks run what it wrote.
pub fn hook_files(changed: &[String]) -> Vec<String> {
    changed
        .iter()
        .filter(|path| {
            path.starts_with(".husky/")
                || path.starts_with(".githooks/")
                || matches!(
                    path.as_str(),
                    ".pre-commit-config.yaml" | "lefthook.yml" | ".lefthook.yml" | "lefthook.yaml"
                )
        })
        .cloned()
        .collect()
}

/// The paths among `changed` that a program of yours acts on by itself, each with why: what a model wrote there has a say
/// outside its sandbox once it's applied. Hooks are [`hook_files`].
pub fn watched_files(changed: &[String]) -> Vec<(String, &'static str)> {
    let why = |path: &str| {
        // Some systems don't tell upper case from lower.
        let path = path.to_ascii_lowercase();
        let name = path.rsplit('/').next().unwrap_or(&path);
        let under = |folders: &[&str]| folders.iter().any(|folder| path.starts_with(folder));
        if path == "ork.json" {
            Some("what ork may run")
        } else if matches!(name, "agents.md" | "claude.md" | "gemini.md")
            || matches!(path.as_str(), ".mcp.json" | "opencode.json")
            || under(&[
                ".claude/",
                ".codex/",
                ".cursor/",
                ".gemini/",
                ".agents/",
                ".opencode/",
            ])
        {
            Some("what your agents are told, and which tools they start")
        } else if under(&[".vscode/", ".idea/", ".devcontainer/"])
            || path.ends_with(".code-workspace")
        {
            Some("what your editor starts")
        } else if under(&[".github/workflows/", ".github/actions/", ".circleci/"])
            || matches!(path.as_str(), ".gitlab-ci.yml" | "azure-pipelines.yml")
        {
            Some("what your CI runs once it's pushed")
        } else {
            None
        }
    };
    let found = changed
        .iter()
        .filter_map(|path| Some((path.clone(), why(path)?)));
    found.collect()
}

/// Whether `name` is one Windows takes for `.ork`, in any case: `.ork`, then dots and spaces
/// (Windows drops them), then a stream's name (from a `:` on); or the short name, `ORK~1`.
pub fn is_ork_name(name: &str) -> bool {
    if let Some(rest) = name.get(..4).filter(|p| p.eq_ignore_ascii_case("ork~")) {
        let rest = &name[rest.len()..];
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    let Some(rest) = name.get(..4).filter(|p| p.eq_ignore_ascii_case(".ork")) else {
        return false;
    };
    let rest = name[rest.len()..].trim_start_matches(['.', ' ']);
    rest.is_empty() || rest.starts_with(':')
}

/// The message of [`Git::snapshot`]'s commit. Whatever a job changes is committed as `ork(<id>): …`.
const SNAPSHOT: &str = "ork: snapshot of the working tree";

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
    /// Set for a job's worktree ([`Git::in_job`]): where its git dir really is.
    job: Option<InJob>,
}

/// A job's worktree, as git itself recorded it in the repo's `.git`, not as the worktree's own
/// `.git` file says: that file is the job's to write, the record isn't.
#[derive(Debug, Clone)]
struct InJob {
    /// `<repo>/.git/worktrees/<name>`.
    git_dir: PathBuf,
    work_tree: PathBuf,
    /// A folder that doesn't exist, as `core.hooksPath`: no hook runs.
    no_hooks: PathBuf,
}

impl Git {
    pub fn new(runner: ProcessRunner) -> Self {
        Self { runner, job: None }
    }

    /// The same, for git commands in a job's worktree (or a check's base worktree). Every call
    /// names the git dir and the work tree itself (`GIT_DIR`, `GIT_WORK_TREE`) instead of
    /// following the worktree's `.git` file, and runs no hooks and no fsmonitor. The job's
    /// commands can rewrite that file to point git at a repository of theirs, whose settings
    /// (`core.fsmonitor`, hooks) would run a program the next time ork runs git there: outside
    /// any sandbox the commands were in. The same goes for a `.git` that they put into a submodule's folder, so git
    /// never looks into one here: `status` and `diff` are told on the command line, which nothing in the worktree
    /// can overrule (`.gitmodules` overrules the config), and [`Git::commit_all`] leaves them out by name.
    pub async fn in_job(&self, repo: &Path, worktree: &Path) -> anyhow::Result<Git> {
        let common = PathBuf::from(
            self.plain()
                .run(
                    repo,
                    &["rev-parse", "--path-format=absolute", "--git-common-dir"],
                )
                .await?
                .trim(),
        );
        let git_dir = worktree_git_dir(&common, worktree).with_context(|| {
            format!(
                "{} isn't one of the worktrees of {}",
                worktree.display(),
                repo.display()
            )
        })?;
        Ok(Git {
            runner: self.runner.clone(),
            job: Some(InJob {
                no_hooks: git_dir.join("ork-no-hooks"),
                git_dir,
                work_tree: worktree.to_path_buf(),
            }),
        })
    }

    /// The same git without [`Git::in_job`]'s worktree: for commands in the repo itself.
    pub fn plain(&self) -> Git {
        Git::new(self.runner.clone())
    }

    /// Puts the worktree's `.git` file back when it no longer points at the job's git dir: a
    /// job's command rewrote it, or put a folder or a link there. ork's own calls don't follow it
    /// ([`Git::in_job`]), but `git worktree remove`, and you looking at the worktree, do.
    /// `Ok(true)` when it had to. Nothing for a `Git` that isn't [`Git::in_job`].
    pub fn restore_git_file(&self) -> anyhow::Result<bool> {
        let Some(job) = &self.job else {
            return Ok(false);
        };
        let file = job.work_tree.join(".git");
        let meta = std::fs::symlink_metadata(&file).ok();
        let is_file = meta.as_ref().is_some_and(|m| m.file_type().is_file());
        if is_file && points_at(&file, &job.work_tree, &job.git_dir) {
            return Ok(false);
        }
        match meta {
            Some(m) if m.is_dir() => std::fs::remove_dir_all(&file),
            Some(_) => std::fs::remove_file(&file),
            None => Ok(()),
        }
        .with_context(|| format!("removing {}", file.display()))?;
        std::fs::write(&file, format!("gitdir: {}\n", job.git_dir.display()))
            .with_context(|| format!("writing {}", file.display()))?;
        Ok(true)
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
        let mut command = tokio::process::Command::new(git);
        command.args([
            "-c",
            "user.name=orkestr8r",
            "-c",
            "user.email=orkestr8r@localhost",
            "-c",
            "core.quotepath=false",
        ]);
        let mut job_env: Vec<(&str, &Path)> = Vec::new();
        if let Some(job) = &self.job {
            command
                .arg("-c")
                .arg(format!("core.hooksPath={}", job.no_hooks.display()))
                .args(["-c", "core.fsmonitor=false"]);
            job_env.push(("GIT_DIR", &job.git_dir));
            job_env.push(("GIT_WORK_TREE", &job.work_tree));
            command.args(["-c", "submodule.recurse=false"]);
        }
        let (first, rest) = args.split_at(args.len().min(1));
        command.args(first);
        if self.job.is_some() && matches!(first, ["status" | "diff"]) {
            command.arg("--ignore-submodules=all");
        }
        command
            .args(rest)
            .current_dir(dir)
            .env_clear()
            .envs(self.runner.child_env())
            .envs(job_env)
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

    /// No uncommitted changes, ignoring anything under `.ork/`, and an untracked `ork.json` in
    /// the root: `ork init` writes it, and jobs read the config from your checkout, not their
    /// worktree. A tracked `ork.json` that changed, or one in another folder, still counts.
    pub async fn is_clean(&self, root: &Path) -> anyhow::Result<bool> {
        let status = self.run(root, &["status", "--porcelain"]).await?;
        Ok(status.lines().all(|line| {
            let path = line.get(3..).unwrap_or_default().trim_matches('"');
            path.starts_with(".ork/")
                || path == ".ork"
                || (line.starts_with("??") && path == "ork.json")
        }))
    }

    /// Makes `.ork/` ork's own: out of `git status`, and an error when the repo has files of its own in
    /// it. What ork writes there has known names, and a repo you cloned could keep a link under one
    /// of them, to a file of yours.
    pub async fn claim_ork_dir(&self, root: &Path) -> anyhow::Result<()> {
        if let Some(first) = self.shipped_ork_file(root).await? {
            bail!(
                "this repository tracks {first}, and .ork/ is ork's own folder: look at what \
                 it is, then take it out of the repository (git rm -r .ork, and commit)"
            );
        }
        self.add_exclude(root, ".ork/").await?;
        Ok(())
    }

    /// The first thing the repo tracks in `.ork/`, under whatever name: what's there may have come with a
    /// clone. The one rule for it: `ork run` refuses such a repo, a move starts nothing in it, and routing
    /// doesn't count its jobs.
    pub async fn shipped_ork_file(&self, root: &Path) -> anyhow::Result<Option<String>> {
        let tracked = self
            .run(root, &["ls-files", "--", ":(top,icase).ork"])
            .await?;
        // Or under another name for the same folder: Windows takes `.ork.` and maybe `ORK~1` for `.ork`
        // (git refuses the first there by default). Such a name is enough, whatever has it: it may be
        // a link. Then each tracked folder of the root is asked where it really is, for a name nobody
        // thought of. Not a link: following one the repo chose could lead to another machine.
        let top = self
            .run(root, &["ls-tree", "-z", "--name-only", "HEAD"])
            .await
            .unwrap_or_default();
        let by_name = top
            .split('\0')
            .find(|name| !name.is_empty() && is_ork_name(name));
        let real = |name: &str| {
            let path = root.join(name);
            let kind = path.symlink_metadata().ok()?.file_type();
            kind.is_dir().then(|| dunce::canonicalize(path).ok())?
        };
        let ork = real(".ork");
        let alias = || {
            top.split('\0')
                .find(|name| !name.is_empty() && ork.is_some() && real(name) == ork)
        };
        let first = tracked.lines().next().or(by_name).or_else(alias);
        Ok(first.map(str::to_string))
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
        let _alone = alone(&root.join(".ork").join("worktrees.lock")).await;
        self.run(
            root,
            &["worktree", "add", "-q", "-b", branch, &path, base_sha],
        )
        .await?;
        self.fill_submodules(root, Path::new(&*path), base_sha)
            .await;
        Ok(())
    }

    /// The files of the submodules your checkout has, in a new worktree of it at `commit`: git leaves their folders empty
    /// there. They come from the submodule's own repository, at the commit that this one names, so nothing is cloned or
    /// downloaded. One that your checkout doesn't have, or not that commit, stays empty.
    ///
    /// - Only the files, with no `.git` among them: git asks a submodule for its state by running in its folder, with
    ///   the settings that the folder's `.git` leads to, and a job can write there ([`Git::in_job`]).
    /// - Only the submodules that your own checkout has. The commit may be a model's: it says which version, never where
    ///   to look. A path of its choosing could be another job's folder.
    async fn fill_submodules(&self, root: &Path, worktree: &Path, commit: &str) {
        let mut left = vec![(
            root.to_path_buf(),
            worktree.to_path_buf(),
            commit.to_string(),
        )];
        while let Some((from, to, commit)) = left.pop() {
            let index = ["ls-files", "--stage", "-z"];
            let index = self.run(&from, &index).await.unwrap_or_default();
            let yours: Vec<&str> = submodules_in(&index).map(|(path, _)| path).collect();
            if yours.is_empty() {
                continue;
            }
            let tree = ["ls-tree", "-r", "-z", "--end-of-options", &commit];
            let listed = self.run(&from, &tree).await.unwrap_or_default();
            for (path, commit) in submodules_in(&listed) {
                let (known, here) = (yours.contains(&path), to.join(path));
                let yours = from.join(path);
                if !known || !yours.join(".git").exists() {
                    continue;
                }
                let place = here.to_string_lossy();
                let no_hooks = format!(
                    "core.hooksPath={}",
                    yours.join(".git/ork-no-hooks").display()
                );
                let add = [
                    "-c",
                    &no_hooks,
                    "-c",
                    "core.fsmonitor=false",
                    "worktree",
                    "add",
                    "-q",
                    "--detach",
                    &place,
                    commit,
                ];
                if self.run(&yours, &add).await.is_err() {
                    continue;
                }
                let _ = std::fs::remove_file(here.join(".git"));
                // It isn't a worktree any more: git forgets it.
                let _ = self.run(&yours, &["worktree", "prune"]).await;
                left.push((yours, here, commit.to_string()));
            }
        }
    }

    /// A worktree at `sha` with no branch: for a look at the base commit (and gone after).
    pub async fn worktree_add_detached(
        &self,
        root: &Path,
        path: &Path,
        sha: &str,
    ) -> anyhow::Result<()> {
        let path = path.to_string_lossy();
        let _alone = alone(&root.join(".ork").join("worktrees.lock")).await;
        self.run(root, &["worktree", "add", "-q", "--detach", &path, sha])
            .await?;
        self.fill_submodules(root, Path::new(&*path), sha).await;
        Ok(())
    }

    /// The worktree `dir` as `commit` has it: what was changed goes back, new files go. Ignored ones (a build cache)
    /// stay, and so do ork's own links.
    pub async fn undo_all(
        &self,
        dir: &Path,
        commit: &str,
        links: &[crate::worktree::Link],
    ) -> anyhow::Result<()> {
        self.run(dir, &["reset", "-q", "--hard", commit]).await?;
        // To git a link named `node_modules` isn't what `node_modules/` in `.gitignore` means.
        let kept: Vec<String> = links
            .iter()
            .map(|link| format!("--exclude=/{}", globset::escape(&link.path)))
            .collect();
        let mut args = vec!["clean", "-fdq"];
        args.extend(kept.iter().map(String::as_str));
        self.run(dir, &args).await?;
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
        // git looks into the folder of a submodule it knows, and what's in there is the job's ([`Git::in_job`]): they're
        // left out, by name. A repository that the job made in a folder of its own would become one: it never does.
        let known = self.submodules(dir).await?;
        let left: Vec<String> = known
            .iter()
            .map(|path| format!(":(top,exclude,literal){path}"))
            .collect();
        let mut add = vec!["add", "-A", "--", ":(top)"];
        add.extend(left.iter().map(String::as_str));
        self.run(dir, &add).await?;
        let mut new = self.submodules(dir).await?;
        new.retain(|path| !known.contains(path));
        if !new.is_empty() {
            let mut args = vec!["rm", "-q", "-f", "--cached", "--"];
            let places: Vec<String> = new
                .iter()
                .map(|path| format!(":(top,literal){path}"))
                .collect();
            args.extend(places.iter().map(String::as_str));
            self.run(dir, &args).await?;
        }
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

    /// The submodules that the index of `dir` has. An error when one's name can't be given back to git as it is: it
    /// couldn't be left out then, and nobody names a submodule like that by accident.
    async fn submodules(&self, dir: &Path) -> anyhow::Result<Vec<String>> {
        let index = self.run(dir, &["ls-files", "--stage", "-z"]).await?;
        let paths: Vec<String> = submodules_in(&index)
            .map(|(path, _)| path.to_string())
            .collect();
        if let Some(odd) = paths.iter().find(|path| path.contains('\u{FFFD}')) {
            bail!("nothing is committed: there's a repository in {odd:?}, a name that isn't UTF-8");
        }
        Ok(paths)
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

    /// Whether `branch` is there.
    pub async fn branch_exists(&self, root: &Path, branch: &str) -> bool {
        let full = format!("refs/heads/{branch}");
        self.run(root, &["show-ref", "--verify", "--quiet", &full])
            .await
            .is_ok()
    }

    /// Which of `paths` the repo's `.gitattributes` call generated (`linguist-generated`).
    pub async fn generated(&self, root: &Path, paths: &[String]) -> anyhow::Result<Vec<String>> {
        let mut out = Vec::new();
        // A few at a time: a command line has an end.
        for some in paths.chunks(100) {
            let mut args = vec!["check-attr", "-z", "linguist-generated", "--"];
            args.extend(some.iter().map(String::as_str));
            // path NUL attribute NUL value NUL
            let said = self.run(root, &args).await?;
            let fields: Vec<&str> = said.split('\0').collect();
            for set in fields.as_chunks::<3>().0 {
                if matches!(set[2], "set" | "true") {
                    out.push(set[0].to_string());
                }
            }
        }
        Ok(out)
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
    pub(crate) async fn conflicted(&self, root: &Path) -> Vec<String> {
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
        let _alone = alone(&root.join(".ork").join("worktrees.lock")).await;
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

        // In the git dir: `.ork/` may not be ignored yet, and a snapshot changes nothing you'd see.
        let lock = self
            .run(root, &["rev-parse", "--git-path", "ork-snapshot.lock"])
            .await?;
        let _alone = alone(&root.join(lock.trim())).await;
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
            .run(root, &["commit-tree", &tree, "-p", "HEAD", "-m", SNAPSHOT])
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

    /// Whether nobody but you made the commit `sha`, or you took it into your work: it's in the history of a branch of yours
    /// (every one but ork's own, `ork/…`) or of your checkout's own commit, or it's [`Git::snapshot`]'s.
    pub async fn is_yours(&self, root: &Path, sha: &str) -> anyhow::Result<bool> {
        let subject = ["log", "-1", "--format=%s", "--end-of-options", sha];
        if self.run(root, &subject).await?.trim() == SNAPSHOT {
            return Ok(true);
        }
        let has_it = format!("--contains={sha}");
        let branches = ["for-each-ref", "--format=%(refname)", &has_it, "refs/heads"];
        let branches = self.run(root, &branches).await?;
        if branches
            .lines()
            .any(|branch| !branch.starts_with("refs/heads/ork/"))
        {
            return Ok(true);
        }
        // On no branch at all: a commit that you have checked out by itself.
        let detached = self.current_branch(root).await? == "HEAD";
        Ok(detached && self.is_ancestor(root, sha, "HEAD").await?)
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

    /// `from..to` as a diff to show a model: without the files its tools would refuse it
    /// (src/secrets.rs), which are named instead, and without binary contents.
    pub async fn diff_for_model(
        &self,
        root: &Path,
        from: &str,
        to: &str,
        secrets: &crate::secrets::Secrets,
    ) -> anyhow::Result<String> {
        let mut left_out = self.changed_paths(root, from, to).await?;
        left_out.retain(|path| secrets.is_secret(path));
        // They're left out by name. A name that isn't UTF-8 can't be given back to git as it was, and
        // hundreds don't fit on a command line: then no diff at all, rather than one with a secret.
        let named: usize = left_out.iter().map(String::len).sum();
        if named > 8_000 || left_out.iter().any(|path| path.contains('\u{FFFD}')) {
            return Ok("(not shown: there are secret files in it; read the files)\n".into());
        }
        let mut args = vec!["diff", "--no-renames", "--end-of-options", from, to, "--"];
        let excluded: Vec<String> = left_out
            .iter()
            .map(|path| format!(":(top,exclude,literal){path}"))
            .collect();
        if !excluded.is_empty() {
            args.push(":(top)");
            args.extend(excluded.iter().map(String::as_str));
        }
        let mut diff = self.run(root, &args).await?;
        if !left_out.is_empty() {
            diff.push_str(&format!(
                "(left out, a secret file: {})\n",
                left_out.join(", ")
            ));
        }
        Ok(diff)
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

    /// The files of commit `rev` and their sizes in bytes; the paths from the root, with `/`.
    pub async fn files_at(&self, root: &Path, rev: &str) -> anyhow::Result<Vec<(String, u64)>> {
        let out = self.run(root, &["ls-tree", "-r", "-l", "-z", rev]).await?;
        // `<mode> <type> <object> <size>\t<path>`, each ended by a NUL.
        let entry = |line: &str| {
            let (about, path) = line.split_once('\t')?;
            let size = about.split_whitespace().nth(3)?.parse().ok()?;
            Some((path.to_string(), size))
        };
        Ok(out.split('\0').filter_map(entry).collect())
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
/// any other layout is taken as it is. The same for `<repo>/.ork/plans/<id>/merge`, where a plan's jobs come
/// together.
pub(crate) fn job_worktree_repo(top: &Path) -> Option<PathBuf> {
    let (kind, id) = match top.file_name()? {
        merge if merge == "merge" => ("plans", top.parent()?),
        _ => ("worktrees", top),
    };
    let ork = id.parent()?.parent()?;
    let record = match kind {
        "plans" => id.join("state.json"),
        _ => ork.join("jobs").join(id.file_name()?),
    };
    let is_orks =
        id.parent()?.file_name()? == kind && ork.file_name()? == ".ork" && record.exists();
    is_orks.then(|| ork.parent().map(Path::to_path_buf))?
}

/// The path and the commit of each submodule in what `ls-files --stage -z` says (`160000 <commit> 0\t<path>`), or
/// `ls-tree -z` (`160000 commit <commit>\t<path>`).
fn submodules_in(listed: &str) -> impl Iterator<Item = (&str, &str)> {
    listed.split('\0').filter_map(|line| {
        let (facts, path) = line.split_once('\t')?;
        let facts = facts.strip_prefix("160000 ")?;
        let commit = facts.trim_start_matches("commit ").split(' ').next()?;
        Some((path, commit))
    })
}

/// Held (the file `lock`) while git adds or removes one of a repo's worktrees, so only one ork process does at a time.
/// Git doesn't lock its list of worktrees: an `add` reads every entry, and one that another `add` is
/// still writing is fatal (8 of 600 failed, 24 at a time; none with this lock). A repo where the
/// lock can't be made or had in a minute goes without: the clash is rare. A snapshot of the working
/// tree has a lock of its own: two that write the same new object at once fail on Windows with
/// "Permission denied" (two `ork ask` started together did).
async fn alone(lock: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(lock.parent()?).ok()?;
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .ok()?;
    for _ in 0..3000 {
        if file.try_lock().is_ok() {
            return Some(file);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    None
}
