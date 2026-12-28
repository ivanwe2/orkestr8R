//! What a job's worktree needs beyond git's files: links to the main checkout's untracked
//! directories (`node_modules`, a venv) and copies of its untracked files (`.env`), from the
//! config's `worktree.link`; and how a worktree is removed without touching what they point to.
//!
//! - **A directory** is linked, not copied: a symlink on Unix; on Windows a junction, which needs
//!   no admin rights or developer mode (a symlink does). Both point at the real directory: the
//!   grunt's `npm test` uses your installed packages, and nothing is copied.
//! - **`node_modules`** is a directory of the job's own, with a link for each entry (src/packages.rs): through one link
//!   a job's tests could run your copy of the code (#288), and tools would keep their caches in yours.
//! - **A file** is copied: a link to a file could let the job's edits reach your checkout.
//! - **Removal** takes the links out first (`remove_file` on a symlink, `remove_dir` on a
//!   junction: neither follows it), then `git worktree remove --force`: a recursive delete must
//!   never walk through a link into your real directory.
//! - The links are recorded in the job's `links.json`, so whoever removes the worktree later
//!   (`apply`, `discard`, another process) knows them, whatever the config says by then.
//! - **The build cache** (#83): with `CARGO_TARGET_DIR` set, each worktree builds in its own dir
//!   under yours ([`cargo_env`]), removed with the worktree. A job records yours in its `cache`
//!   file when it starts, like the links, so it's found whatever the remover's environment says.

use std::path::{Component, Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::events::{EventSink, OrkEvent};
use crate::git::Git;

/// Where [`cargo_env`] keeps your own `CARGO_TARGET_DIR`, so a job's env still knows it. ork's
/// only: commands never get it (it isn't on the runner's pass list).
const SHARED_TARGET: &str = "ORK_SHARED_CARGO_TARGET_DIR";

/// The build cache for commands run in `worktree`: its own dir under your `CARGO_TARGET_DIR`,
/// `<it>/ork/<worktree name>-<hash of its path>`. `None` when there's no `CARGO_TARGET_DIR`
/// (cargo then builds in the worktree's own `target/`, which goes with it) or it's relative (cargo
/// resolves that in the worktree too).
///
/// Why not share yours: cargo names its outputs by paths relative to the workspace, and trusts an
/// output that is newer than the sources. Two worktrees of one repo sharing a target dir then run
/// each other's builds: a worktree edited before another one's build reuses that build, so a check
/// could test another job's code, or yours (#83).
pub fn cargo_target(env: &Env, worktree: &Path) -> Option<PathBuf> {
    cache_under(&shared_target(env)?, worktree)
}

/// Your `CARGO_TARGET_DIR`, when it's absolute (from a job's env too).
fn shared_target(env: &Env) -> Option<PathBuf> {
    env.get(SHARED_TARGET)
        .or_else(|| env.get("CARGO_TARGET_DIR"))
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

/// `<shared>/ork/<worktree name>-<hash of its path>`: always that shape, whoever names `shared`.
fn cache_under(shared: &Path, worktree: &Path) -> Option<PathBuf> {
    let name = worktree.file_name()?.to_string_lossy().into_owned();
    Some(
        shared
            .join("ork")
            .join(format!("{name}-{}", crate::queue::repo_key(worktree))),
    )
}

/// Records your `CARGO_TARGET_DIR` in a job's `cache` file when the job starts, so whoever
/// removes its worktree later (`apply`, `discard`, the dashboard, from another terminal) finds
/// the cache, whatever their environment says. Nothing is written without one.
pub fn record_cache(file: &Path, env: &Env) -> anyhow::Result<()> {
    match shared_target(env) {
        Some(shared) => std::fs::write(file, shared.display().to_string())
            .with_context(|| format!("writing {}", file.display())),
        None => Ok(()),
    }
}

/// The build cache of `worktree` from a job's `cache` file: only the dir it's under comes from
/// the file, so a doctored one can't point the removal anywhere but `<dir>/ork/<worktree>-<hash>`.
pub fn recorded_cache(file: &Path, worktree: &Path) -> Option<PathBuf> {
    let shared = PathBuf::from(std::fs::read_to_string(file).ok()?.trim());
    if shared.as_os_str().is_empty() || !shared.is_absolute() {
        return None;
    }
    cache_under(&shared, worktree)
}

/// `env` for the commands run in `worktree` (its setup, the grunt's `run` tool, the checks):
/// `CARGO_TARGET_DIR` set to [`cargo_target`]. The same from your env or a job's.
pub fn cargo_env(env: &Env, worktree: &Path) -> Env {
    let mut out = env.clone();
    if let Some(dir) = cargo_target(env, worktree) {
        if env.get(SHARED_TARGET).is_none()
            && let Some(shared) = env.get("CARGO_TARGET_DIR")
        {
            out.set(SHARED_TARGET, shared);
        }
        out.set("CARGO_TARGET_DIR", dir.display().to_string());
    }
    out
}

/// The runner for a job's commands (its setup, the grunt's `run` tool, the checks): the worktree's
/// build cache, and one of the machine's command slots (`defaults.max_concurrent_commands`) when
/// there's a state dir to keep them in. They run the job's code, not yours ([`crate::packages::vars`]).
pub fn job_runner(
    env: &Env,
    worktree: &Path,
    config: &crate::config::OrkConfig,
) -> crate::process::ProcessRunner {
    setup_runner(env, worktree, config).with_code_of(worktree)
}

/// The same for `worktree.setup`: outside the sandbox, so nothing in the worktree is put in the way of the programs it
/// starts. A job that goes on from another one's work has what a model wrote in there.
pub fn setup_runner(
    env: &Env,
    worktree: &Path,
    config: &crate::config::OrkConfig,
) -> crate::process::ProcessRunner {
    let runner = crate::process::ProcessRunner::new(cargo_env(env, worktree));
    match crate::queue::state_dir(env) {
        Some(state_dir) => runner.with_slots(crate::process::runner::CommandSlots {
            state_dir,
            max: config.defaults.max_concurrent_commands,
        }),
        None => runner,
    }
}

/// One path made in a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// Relative to the root, with `/`.
    pub path: String,
    pub kind: LinkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Symlink,
    Junction,
    Copy,
    /// A directory of the worktree's own, its entries linked one by one (src/packages.rs).
    Entries,
}

/// What's wrong with a `worktree.link` entry, for the config check: it must stay inside the repo
/// and keep out of git's and ork's own directories.
pub fn link_problem(path: &str) -> Option<String> {
    let rel = Path::new(path);
    if path.trim().is_empty() {
        return Some("is empty".into());
    }
    if rel.is_absolute() || rel.has_root() {
        return Some("must be relative to the repo".into());
    }
    let mut first = None;
    for part in rel.components() {
        match part {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                // Windows reads `.git.` and `.git ` as `.git`, and `a:b` as a stream of `a`: names
                // it would rewrite are refused, so what's checked is what's opened. (8.3 short
                // names like `GIT~1` are caught by `make`, on the real path.)
                if (name.ends_with(['.', ' ']) && name != ".") || name.contains(':') {
                    return Some("must be a plain path (no trailing dot or space, no `:`)".into());
                }
                first.get_or_insert(name.to_lowercase());
            }
            Component::CurDir => {}
            _ => return Some("must stay inside the repo (no `..`)".into()),
        }
    }
    match first.as_deref() {
        Some(".git") | Some(".ork") => Some("can't be .git or .ork".into()),
        None => Some("is empty".into()),
        _ => None,
    }
}

/// Makes each of `paths` in `worktree` from the same path in `root`. A path the checkout doesn't
/// have, or the worktree has already (a tracked file), is skipped, with a warning.
pub fn make(root: &Path, worktree: &Path, paths: &[String]) -> (Vec<Link>, Vec<String>) {
    make_beside(root, worktree, paths, Vec::new())
}

/// [`make`] for a worktree that may have its links already (a job that goes on after an answer, a plan that's
/// resumed), recorded in `file`: those stay, and stay recorded. A link that nobody knows of would be committed
/// with the job's work, and a removal would go through it into your folder. What was skipped, and why.
pub fn make_recorded(
    root: &Path,
    worktree: &Path,
    paths: &[String],
    file: &Path,
) -> anyhow::Result<Vec<String>> {
    let mut had = load(file);
    had.retain(|link| worktree.join(&link.path).symlink_metadata().is_ok());
    let (links, skipped) = make_beside(root, worktree, paths, had);
    save(file, &links)?;
    Ok(skipped)
}

fn make_beside(
    root: &Path,
    worktree: &Path,
    paths: &[String],
    had: Vec<Link>,
) -> (Vec<Link>, Vec<String>) {
    let mut links = had;
    let mut skipped = Vec::new();
    for path in paths {
        let rel = path.trim_end_matches(['/', '\\']).replace('\\', "/");
        if links.iter().any(|link| link.path == rel) {
            continue;
        }
        let from = root.join(&rel);
        let to = worktree.join(&rel);
        if !from.exists() {
            skipped.push(format!("{rel}: not in your checkout"));
            continue;
        }
        // The real path, as the OS opens it: inside the repo, and not in .git or .ork, whatever the
        // spelling (8.3 short names on Windows) or a symlink in your checkout says.
        if let Some(problem) = outside(root, &from) {
            skipped.push(format!("{rel}: {problem}"));
            continue;
        }
        if to.symlink_metadata().is_ok() {
            skipped.push(format!("{rel}: the worktree has it already (tracked)"));
            continue;
        }
        if !stays_in(worktree, &to) {
            skipped.push(format!("{rel}: a link in the worktree leads out of it"));
            continue;
        }
        match make_one(root, worktree, &from, &to) {
            Ok(kind) => links.push(Link { path: rel, kind }),
            Err(err) => {
                crate::packages::remove(&to);
                skipped.push(format!("{rel}: {err:#}"));
            }
        }
    }
    // A lock file that git doesn't track, silently: nobody asked for it, and it's never committed.
    for rel in crate::packages::lock_files(root, worktree) {
        let (from, to) = (root.join(&rel), worktree.join(&rel));
        if outside(root, &from).is_none()
            && stays_in(worktree, &to)
            && std::fs::copy(&from, &to).is_ok()
        {
            let kind = LinkKind::Copy;
            links.push(Link { path: rel, kind });
        }
    }
    // A workspace's packages have a `node_modules` of their own beside the one at the top.
    let tops: Vec<String> = links
        .iter()
        .filter(|link| link.kind == LinkKind::Entries)
        .filter_map(|link| Some(link.path.strip_suffix("node_modules")?.to_string()))
        .collect();
    for top in tops {
        for member in crate::packages::members(&root.join(&top)) {
            let rel = format!("{top}{member}/node_modules");
            let (from, to) = (root.join(&rel), worktree.join(&rel));
            // Not in a package that this commit doesn't have.
            let there = to.parent().is_some_and(Path::is_dir) && stays_in(worktree, &to);
            if !there || to.symlink_metadata().is_ok() || outside(root, &from).is_some() {
                continue;
            }
            let layout = crate::packages::Layout::Node;
            match crate::packages::make(root, worktree, &from, &to, layout) {
                Ok(()) => links.push(Link {
                    path: rel,
                    kind: LinkKind::Entries,
                }),
                Err(err) => {
                    crate::packages::remove(&to);
                    skipped.push(format!("{rel}: {err:#}"));
                }
            }
        }
    }
    (links, skipped)
}

/// Whether `to` is really in `worktree`: what a model committed there, or left there before it asked, may be a link to
/// one of your folders, and ork writes outside the sandbox.
fn stays_in(worktree: &Path, to: &Path) -> bool {
    let nearest = to.ancestors().skip(1).find(|dir| dir.exists());
    let (Some(Ok(nearest)), Ok(worktree)) = (
        nearest.map(dunce::canonicalize),
        dunce::canonicalize(worktree),
    ) else {
        return false;
    };
    nearest.starts_with(worktree)
}

/// Why the real `from` can't be linked: outside the repo, or inside `.git` or `.ork`.
fn outside(root: &Path, from: &Path) -> Option<&'static str> {
    let (Ok(root), Ok(from)) = (dunce::canonicalize(root), dunce::canonicalize(from)) else {
        return Some("can't be resolved");
    };
    if !from.starts_with(&root) || from == root {
        return Some("is outside the repo");
    }
    if from.starts_with(root.join(".git")) || from.starts_with(root.join(".ork")) {
        return Some("is in .git or .ork");
    }
    None
}

fn make_one(root: &Path, worktree: &Path, from: &Path, to: &Path) -> anyhow::Result<LinkKind> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    if from.is_dir() {
        match crate::packages::layout(from) {
            crate::packages::Layout::Whole => link_dir(from, to),
            layout => {
                crate::packages::make(root, worktree, from, to, layout)?;
                Ok(LinkKind::Entries)
            }
        }
    } else {
        std::fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
        Ok(LinkKind::Copy)
    }
}

#[cfg(unix)]
pub(crate) fn link_dir(from: &Path, to: &Path) -> anyhow::Result<LinkKind> {
    std::os::unix::fs::symlink(from, to).context("making a symlink")?;
    Ok(LinkKind::Symlink)
}

#[cfg(windows)]
pub(crate) fn link_dir(from: &Path, to: &Path) -> anyhow::Result<LinkKind> {
    junction::create(from, to).context("making a junction")?;
    Ok(LinkKind::Junction)
}

/// Takes the links out of `worktree` (copies stay: `git worktree remove` deletes them with the
/// rest). Never follows a link: what it points to is left alone. Nor does it go where a folder above has become one: a job
/// that put a link to your `packages` in the place of its own would have yours emptied.
pub fn unlink(worktree: &Path, links: &[Link]) {
    for link in links {
        let path = worktree.join(&link.path);
        if !stays_in(worktree, &path) {
            continue;
        }
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_symlink() => remove_link(&path),
            Ok(meta) if meta.is_dir() && link.kind == LinkKind::Entries => {
                crate::packages::unlink(&path);
            }
            _ => {}
        }
    }
}

/// Removes the link `path`, not what it leads to. A directory symlink or junction on Windows goes with
/// `remove_dir`; on Unix a symlink is a file, whatever it points to.
pub(crate) fn remove_link(path: &Path) {
    if std::fs::remove_file(path).is_err() {
        let _ = std::fs::remove_dir(path);
    }
}

/// The links of a job, from its `links.json` (none when there's no file).
pub fn load(file: &Path) -> Vec<Link> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(file: &Path, links: &[Link]) -> anyhow::Result<()> {
    std::fs::write(file, serde_json::to_string_pretty(links)?)
        .with_context(|| format!("writing {}", file.display()))
}

/// [`remove`] for work that has landed or been dropped: a folder that can't go is a
/// `worktree_left` warning that names it. On Windows a program that has it as its current folder is
/// enough (a terminal looking at the job's work), and what was done stays done (#216).
pub async fn remove_or_warn(
    git: &Git,
    root: &Path,
    worktree: &Path,
    links: &[Link],
    cache: Option<PathBuf>,
    events: &dyn EventSink,
) {
    if let Err(err) = remove(git, root, worktree, links, cache).await {
        left(worktree, &err, events);
    }
}

/// The `worktree_left` warning.
pub fn left(worktree: &Path, err: &anyhow::Error, events: &dyn EventSink) {
    events.emit(&OrkEvent::Warning {
        code: "worktree_left".into(),
        message: format!(
            "{} couldn't be removed; close what uses it and delete it: {err:#}",
            worktree.display()
        ),
    });
}

/// Deletes the branch of work that has landed or been dropped. Git keeps the branch of a worktree
/// that's still there: a `branch_left` warning, not an error.
pub async fn delete_branch_or_warn(git: &Git, root: &Path, branch: &str, events: &dyn EventSink) {
    if let Err(err) = git.branch_delete(root, branch, true).await {
        events.emit(&OrkEvent::Warning {
            code: "branch_left".into(),
            message: format!("the branch {branch} couldn't be deleted: {err:#}"),
        });
    }
}

/// Whether `path`, relative to the worktree, is one of ork's links in it or below one: not the job's own work.
pub fn under_a_link(path: &str, links: &[Link]) -> bool {
    let under = |link: &str| path == link || path.starts_with(&format!("{link}/"));
    links.iter().any(|link| under(&link.path))
}

/// A job's throwaway worktree, `.ork/baseline/<id>`: its checks run there on the base commit, on its own commit in a new
/// folder, and with small mistakes in the code. One at a time, for as long as this lives.
pub struct Throwaway {
    pub dir: PathBuf,
    /// Its own build cache.
    pub cache: Option<PathBuf>,
    _alone: std::fs::File,
}

impl Throwaway {
    pub fn of(root: &Path, job: &str, env: &Env) -> anyhow::Result<Self> {
        let path = root
            .join(".ork")
            .join("jobs")
            .join(job)
            .join("baseline.lock");
        let alone = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        if !crate::jobs::lock_briefly(&alone) {
            anyhow::bail!(
                "another ork is running checks of job {job} in {}",
                Self::folder(root, job).display()
            );
        }
        let dir = Self::folder(root, job);
        let cache = cargo_target(env, &dir);
        Ok(Self {
            dir,
            cache,
            _alone: alone,
        })
    }

    fn folder(root: &Path, job: &str) -> PathBuf {
        root.join(".ork").join("baseline").join(job)
    }

    /// What an ork that was killed left there goes. Its links go as links: nothing is deleted behind them.
    pub async fn clear(&self, git: &Git, root: &Path) -> anyhow::Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }
        std::fs::remove_dir_all(&self.dir)
            .with_context(|| format!("removing {}", self.dir.display()))?;
        if let Some(cache) = &self.cache {
            let _ = std::fs::remove_dir_all(cache);
        }
        git.run(root, &["worktree", "prune"]).await?;
        Ok(())
    }

    /// The same for a job that's over. It's no reason not to end it.
    pub async fn clear_for(git: &Git, root: &Path, job: &str, env: &Env) {
        if Self::folder(root, job).exists()
            && let Ok(left) = Self::of(root, job, env)
        {
            let _ = left.clear(git, root).await;
        }
    }
}

/// Removes a worktree: its links first, then the worktree itself, then its build cache `cache`
/// (it can be gigabytes, and it's no use to anyone else): [`recorded_cache`] for a job's, or
/// [`cargo_target`] in the process that made it.
pub async fn remove(
    git: &Git,
    root: &Path,
    worktree: &Path,
    links: &[Link],
    cache: Option<PathBuf>,
) -> anyhow::Result<()> {
    unlink(worktree, links);
    // `git worktree remove` follows the worktree's `.git` file: put it back first if a job's
    // command changed it (Git::restore_git_file).
    let git = git.plain();
    if let Ok(in_job) = git.in_job(root, worktree).await {
        let _ = in_job.restore_git_file();
    }
    git.worktree_remove(root, worktree).await?;
    // Best effort: the work has landed or been dropped by now, and a file Windows still holds
    // open shouldn't undo that. What's left is named after the worktree, under `ork/`.
    if let Some(cache) = cache {
        let _ = std::fs::remove_dir_all(cache);
    }
    Ok(())
}
