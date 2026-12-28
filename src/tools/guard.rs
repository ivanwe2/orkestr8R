//! The path guard: every path the grunt names is resolved here, and refused if it leads outside
//! its worktree, into `.git`, or (for writes) outside the order's `write_scope`.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::orders::FileChange;
use crate::secrets::Secrets;

/// How many refused writes a guard remembers (the report's `refused_writes`).
const MAX_REFUSED: usize = 10;

#[derive(Debug, Clone)]
pub struct PathGuard {
    /// The worktree, canonical.
    root: PathBuf,
    scope: GlobSet,
    scope_patterns: Vec<String>,
    /// Files never read or written (`.env`, keys): see src/secrets.rs.
    secrets: Secrets,
    /// The paths a write was refused for, outside the scope: each once, in the order first tried.
    /// Shared, so a clone of the guard (the context's) sees what the tools recorded.
    refused: Arc<Mutex<Vec<String>>>,
}

/// The files of a job's change that its order's `write_scope` doesn't name. Its tools don't write there, so a command did.
pub fn outside_scope(write_scope: &[String], changed: &[FileChange]) -> Vec<String> {
    // A scope that can't be read was refused before the job began.
    let Ok(scope) = scope_set(write_scope) else {
        return Vec::new();
    };
    let paths = changed.iter().map(|file| file.path.as_str());
    paths
        .filter(|path| !scope.is_match(path))
        .map(String::from)
        .collect()
}

/// An order's `write_scope` as a matcher for paths relative to the root, with `/`.
pub fn scope_set(write_scope: &[String]) -> anyhow::Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    // literal_separator: `*` stays within one directory, as in a shell; `**` crosses them.
    let glob = |pattern: &str| {
        GlobBuilder::new(pattern)
            .literal_separator(true)
            .case_insensitive(cfg!(windows))
            .build()
    };
    for pattern in write_scope {
        // `app/[id]/page.tsx` is a file in Next.js, and so is `[user-id]`, which is no valid choice of letters. A pattern with
        // brackets means the name as it's written too.
        let (open, closed) = (pattern.matches('[').count(), pattern.matches(']').count());
        let named = (open > 0 && open == closed).then(|| {
            let named = pattern.replace('[', "\u{0}").replace(']', "[]]");
            glob(&named.replace('\u{0}', "[[]"))
        });
        let named = named.and_then(Result::ok);
        match glob(pattern) {
            Ok(glob) => drop(builder.add(glob)),
            Err(_) if named.is_some() => {}
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("write_scope: {pattern} is not a valid glob"));
            }
        }
        if let Some(named) = named {
            builder.add(named);
        }
    }
    Ok(builder.build()?)
}

impl PathGuard {
    /// `root` is the worktree; `write_scope` holds globs relative to it (`src/**`, `tests/*.rs`).
    pub fn new(root: &Path, write_scope: &[String], secrets: Secrets) -> anyhow::Result<Self> {
        let root = dunce::canonicalize(root)
            .with_context(|| format!("{} doesn't exist", root.display()))?;
        Ok(Self {
            root,
            scope: scope_set(write_scope)?,
            scope_patterns: write_scope.to_vec(),
            secrets,
            refused: Arc::new(Mutex::new(Vec::new())),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The paths a write was refused for, outside the scope: each once, in the order first tried.
    pub fn refused_writes(&self) -> Vec<String> {
        self.refused
            .lock()
            .map(|refused| refused.clone())
            .unwrap_or_default()
    }

    /// `path` from the root, with `/`, when it's a file of the worktree that the order may not write. `None` for one it may
    /// write, and for one that isn't there under that name: a compiler that runs in another folder or in a container names
    /// files its own way, and nobody can say which one it means.
    pub fn off_limits(&self, path: &str) -> Option<String> {
        let full = normalize(&self.root.join(path));
        let rel = to_slash(&relative_to(&full, &self.root)?);
        (full.is_file() && !self.scope.is_match(&rel)).then_some(rel)
    }

    /// Whether `path` is a link itself, and not only leads through one.
    pub fn is_link(&self, path: &str) -> bool {
        let found = std::fs::symlink_metadata(normalize(&self.root.join(path)));
        found.is_ok_and(|found| found.file_type().is_symlink())
    }

    /// Remembers each of `paths` (relative to the root, with `/`) as a refused write.
    pub fn needs(&self, paths: &[String]) {
        for path in paths {
            self.remember_refused(path);
        }
    }

    /// Remembers `path` as a refused write, once, up to [`MAX_REFUSED`].
    fn remember_refused(&self, path: &str) {
        if let Ok(mut refused) = self.refused.lock()
            && !refused.iter().any(|seen| seen == path)
            && refused.len() < MAX_REFUSED
        {
            refused.push(path.to_string());
        }
    }

    /// The real full path for `rel`, or why it's refused (written for the model to read).
    pub fn resolve(&self, rel: &str, write: bool) -> Result<PathBuf, String> {
        let shown = if rel.is_empty() { "." } else { rel };

        // 1. Lexically: `..` and `.` resolved without touching the disk. An absolute `rel` replaces
        //    the root in `join`, and then fails the same check.
        let path = normalize(&self.root.join(rel));
        let Some(lexical) = relative_to(&path, &self.root) else {
            return Err(format!("refused: {shown} is outside the repository"));
        };
        if cfg!(windows)
            && lexical
                .components()
                .any(|c| is_windows_alias(&c.as_os_str().to_string_lossy()))
        {
            return Err(format!(
                "refused: {shown}: `:` and names ending in `.` or a space aren't allowed (on Windows \
                 they name other files)"
            ));
        }
        if has_git_segment(&lexical) {
            return Err(format!(
                "refused: {shown} is inside .git, which is off limits"
            ));
        }

        // 2. On disk: a link anywhere on the path decides where it really leads. Canonicalize the
        //    deepest part that exists (by symlink_metadata, so a dangling link counts as existing),
        //    put the rest back on, and judge that real path: inside the root, not in .git, and (for
        //    writes) in scope. `src/hooks -> ../.git/hooks` is refused here, though it looks fine.
        let mut existing = path.clone();
        let mut rest = Vec::new();
        while std::fs::symlink_metadata(&existing).is_err() {
            let Some(name) = existing.file_name() else {
                break;
            };
            rest.push(name.to_owned());
            existing.pop();
        }
        let Ok(mut real) = dunce::canonicalize(&existing) else {
            return Err(format!(
                "refused: {shown} goes through a link that leads nowhere"
            ));
        };
        real.extend(rest.iter().rev());
        let Some(inside) = relative_to(&real, &self.root) else {
            return Err(format!(
                "refused: {shown} leads outside the repository through a link"
            ));
        };
        if has_git_segment(&inside) {
            return Err(format!("refused: {shown} leads into .git through a link"));
        }

        // 3. Secret files are never read or written, whatever path or link leads to them.
        let rel_slash = to_slash(&inside);
        if self.secrets.is_secret(&rel_slash) {
            return Err(format!(
                "refused: {shown} is a secret file: ork doesn't show secrets to the model"
            ));
        }

        // 4. Writes must also be in scope.
        if write {
            if self.scope_patterns.is_empty() {
                return Err(format!(
                    "refused: {shown}: this order may not change any files"
                ));
            }
            if !self.scope.is_match(&rel_slash) {
                self.remember_refused(&rel_slash);
                return Err(format!(
                    "refused: {rel_slash} is outside the files you may change ({}). Don't try \
                     another way to it: if the order can't be done without it, stop and say so: \
                     call ask, or finish, and name the file and the change it needs.",
                    self.scope_patterns.join(", ")
                ));
            }
        }
        Ok(real)
    }

    /// Whether `rel` (relative to the root, with `/`) is a secret file: grep leaves those lines out.
    pub fn is_secret(&self, rel: &str) -> bool {
        self.secrets.is_secret(rel)
    }

    /// `path` relative to the root, with `/` (for messages and globs).
    pub fn display(&self, path: &Path) -> String {
        relative_to(path, &self.root)
            .map(|rel| to_slash(&rel))
            .unwrap_or_else(|| path.display().to_string())
    }
}

/// In any case: macOS doesn't tell `.GIT` from `.git` either, nor does Linux on a Windows drive (WSL).
fn has_git_segment(path: &Path) -> bool {
    path.components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
}

/// A Windows name that points at another file: `a.txt:stream` (an alternate data stream), or a
/// trailing `.` or space, which Windows drops (`.git.` is `.git`).
fn is_windows_alias(part: &str) -> bool {
    part.contains(':') || part.ends_with('.') || part.ends_with(' ')
}

/// `.` and `..` resolved without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `path` relative to `root` when it's the root or under it, comparing component by component
/// (case-insensitively on Windows).
fn relative_to(path: &Path, root: &Path) -> Option<PathBuf> {
    let mut path_parts = path.components();
    for root_part in root.components() {
        let part = path_parts.next()?;
        if !same(
            &part.as_os_str().to_string_lossy(),
            &root_part.as_os_str().to_string_lossy(),
        ) {
            return None;
        }
    }
    Some(path_parts.collect())
}

fn same(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn to_slash(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}
