//! What a job's worktree needs beyond git's files: links to the main checkout's untracked
//! directories (`node_modules`, a venv) and copies of its untracked files (`.env`), from the
//! config's `worktree.link`; and how a worktree is removed without touching what they point to.
//!
//! - **A directory** is linked, not copied: a symlink on Unix; on Windows a junction, which needs
//!   no admin rights or developer mode (a symlink does). Both point at the real directory: the
//!   grunt's `npm test` uses your installed packages, and nothing is copied.
//! - **A file** is copied: a link to a file could let the job's edits reach your checkout.
//! - **Removal** takes the links out first (`remove_file` on a symlink, `remove_dir` on a
//!   junction: neither follows it), then `git worktree remove --force`: a recursive delete must
//!   never walk through a link into your real directory.
//! - The links are recorded in the job's `links.json`, so whoever removes the worktree later
//!   (`apply`, `discard`, another process) knows them, whatever the config says by then.

use std::path::{Component, Path};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::git::Git;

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
    let mut links = Vec::new();
    let mut skipped = Vec::new();
    for path in paths {
        let rel = path.trim_end_matches(['/', '\\']).replace('\\', "/");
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
        match make_one(&from, &to) {
            Ok(kind) => links.push(Link { path: rel, kind }),
            Err(err) => skipped.push(format!("{rel}: {err:#}")),
        }
    }
    (links, skipped)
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

fn make_one(from: &Path, to: &Path) -> anyhow::Result<LinkKind> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    if from.is_dir() {
        link_dir(from, to)
    } else {
        std::fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
        Ok(LinkKind::Copy)
    }
}

#[cfg(unix)]
fn link_dir(from: &Path, to: &Path) -> anyhow::Result<LinkKind> {
    std::os::unix::fs::symlink(from, to).context("making a symlink")?;
    Ok(LinkKind::Symlink)
}

#[cfg(windows)]
fn link_dir(from: &Path, to: &Path) -> anyhow::Result<LinkKind> {
    junction::create(from, to).context("making a junction")?;
    Ok(LinkKind::Junction)
}

/// Takes the links out of `worktree` (copies stay: `git worktree remove` deletes them with the
/// rest). Never follows a link: what it points to is left alone.
pub fn unlink(worktree: &Path, links: &[Link]) {
    for link in links {
        let path = worktree.join(&link.path);
        let is_link = path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink());
        if !is_link {
            continue;
        }
        // A directory symlink or junction on Windows goes with remove_dir; on Unix a symlink is
        // a file, whatever it points to.
        if std::fs::remove_file(&path).is_err() {
            let _ = std::fs::remove_dir(&path);
        }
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

/// Removes a worktree: its links first, then the worktree itself.
pub async fn remove(git: &Git, root: &Path, worktree: &Path, links: &[Link]) -> anyhow::Result<()> {
    unlink(worktree, links);
    git.worktree_remove(root, worktree).await
}
