//! The installed packages a job borrows from your checkout, and whose code they lead to (v0.9.8, #288).
//!
//! A worktree has only what git tracks, so your `node_modules` or `.venv` is linked in (src/worktree.rs). A linked folder
//! *is* your folder: what in there says "the code is over there" means your checkout. A job's tests then run your copy of
//! the code, and pass on it, whatever the job wrote. That's how it's kept from happening:
//!
//! - **`node_modules`** links a workspace's own packages (`@ws/a` → `../../packages/a`). The job gets a `node_modules`
//!   of its own, whose entries are links one by one: what's installed leads to yours, a package of the project leads to
//!   the job's copy. What tools keep in there (`.cache`, `.vite`) is the job's own too. The same for composer's `vendor`,
//!   whose `autoload.php` goes by where it lies.
//! - **A Python environment** names the folder of a project that's installed in place (`pip install -e .`, `uv sync`), or
//!   has an older copy of it. The job's own folders come first for its commands: `PYTHONPATH`, which Python looks through
//!   before what's installed ([`vars`]).
//! - **Nothing is installed again.** It takes milliseconds and no network, and no install script runs, which for a job
//!   that goes on from another one's work would be code a model may have written, outside the sandbox.

use std::path::{Component, Path, PathBuf};

use anyhow::Context;

use crate::config::project_folders;
use crate::env::Env;

/// How a folder of your checkout is made in a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// One link to it.
    Whole,
    /// `node_modules`: a folder of the job's own, its entries links.
    Node,
    /// composer's `vendor`: the same, with its own copy of the files that say where classes are.
    Composer,
}

/// The folders with a dot in `node_modules` that have packages in them. The others are what tools keep there: a job starts
/// its own, and yours stays as it is.
const INSTALLED: [&str; 5] = [".bin", ".bun", ".pnpm", ".prisma", ".store"];

/// Files that say which versions are installed. A library's is often left out of git, and without it a job's tools would
/// choose again, and ask the network.
const LOCKS: [&str; 9] = [
    "Cargo.lock",
    "Gemfile.lock",
    "composer.lock",
    "mix.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "poetry.lock",
    "uv.lock",
    "yarn.lock",
];

/// How deep a workspace's packages are looked for.
const DEEP: usize = 5;

/// What `folder` needs.
pub fn layout(folder: &Path) -> Layout {
    if folder.join("autoload.php").is_file() && folder.join("composer").is_dir() {
        return Layout::Composer;
    }
    if folder
        .file_name()
        .is_some_and(|name| name == "node_modules")
    {
        return Layout::Node;
    }
    Layout::Whole
}

/// Whether the packages of the project in `dir` are linked to each other: npm, yarn and bun say so in `package.json`,
/// pnpm in a file of its own.
fn is_workspace(dir: &Path) -> bool {
    let listed = || {
        let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
        let json: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(json.get("workspaces").is_some())
    };
    dir.join("pnpm-workspace.yaml").is_file() || listed().unwrap_or_default()
}

/// The names in `folder` and what each is, a link as a link; in order.
fn entries(folder: &Path) -> Vec<(String, std::fs::FileType)> {
    let mut found: Vec<(String, std::fs::FileType)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some((name, entry.file_type().ok()?))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Where in the checkout `target` is, when it's the project's own code: not installed, and not git's or ork's.
fn of_the_project(root: &Path, target: &Path) -> Option<PathBuf> {
    let rel = target.strip_prefix(root).ok()?;
    let not_ours = [
        "node_modules",
        "site-packages",
        ".venv",
        "venv",
        ".git",
        ".ork",
    ];
    let theirs = |part: Component| {
        let name = part.as_os_str().to_string_lossy();
        not_ours.contains(&name.as_ref())
    };
    (!rel.components().any(theirs)).then(|| rel.to_path_buf())
}

/// The packages of the workspace in `dir` that have a `node_modules` of their own, each by its path from `dir` with `/`.
pub fn members(dir: &Path) -> Vec<String> {
    let mut all = workspace(dir);
    all.retain(|member| dir.join(member).join("node_modules").is_dir());
    all
}

/// The folders with a `package.json` in the workspace in `dir`, each by its path from `dir` with `/`.
pub fn workspace(dir: &Path) -> Vec<String> {
    fn look(dir: &Path, prefix: &str, deep: usize, out: &mut Vec<String>) {
        let skipped = ["node_modules", "target", "dist", "build", "vendor"];
        for (name, kind) in entries(dir) {
            if !kind.is_dir() || name.starts_with('.') || skipped.contains(&name.as_str()) {
                continue;
            }
            let path = dir.join(&name);
            let rel = format!("{prefix}{name}");
            if path.join("package.json").is_file() {
                out.push(rel.clone());
            }
            if deep > 1 {
                look(&path, &format!("{rel}/"), deep - 1, out);
            }
        }
    }
    let mut out = Vec::new();
    if is_workspace(dir) {
        look(dir, "", DEEP, &mut out);
    }
    out
}

/// Makes `to` in `worktree` a folder of its own with what's in `from`, a folder of the checkout `root`: a link for each
/// package, to yours or, for a package of the project itself, to the job's copy of it.
pub fn make(
    root: &Path,
    worktree: &Path,
    from: &Path,
    to: &Path,
    layout: Layout,
) -> anyhow::Result<()> {
    let root = dunce::canonicalize(root).context("finding your checkout")?;
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    for (name, kind) in entries(from) {
        let (source, place) = (from.join(&name), to.join(&name));
        let in_parts = match layout {
            Layout::Composer => !["composer", "bin"].contains(&name.as_str()),
            _ => name.starts_with('@') || name == ".bin",
        };
        let kept = layout == Layout::Node && kind.is_dir() && name.starts_with('.');
        if kept && !INSTALLED.contains(&name.as_str()) {
            continue;
        } else if kind.is_dir() && in_parts {
            std::fs::create_dir_all(&place)
                .with_context(|| format!("creating {}", place.display()))?;
            for (name, kind) in entries(&source) {
                one(
                    &root,
                    worktree,
                    &source.join(&name),
                    &place.join(&name),
                    kind,
                )?;
            }
        } else if kind.is_dir() && layout == Layout::Composer {
            copy(&source, &place)?;
        } else {
            one(&root, worktree, &source, &place, kind)?;
        }
    }
    Ok(())
}

/// One entry: a link to what it is or leads to, a copy of a file.
fn one(
    root: &Path,
    worktree: &Path,
    source: &Path,
    place: &Path,
    kind: std::fs::FileType,
) -> anyhow::Result<()> {
    let mut target = source.to_path_buf();
    if kind.is_symlink() {
        // A link to nothing is left out, and so is a package that this commit doesn't have.
        let Ok(found) = dunce::canonicalize(source) else {
            return Ok(());
        };
        target = match of_the_project(root, &found) {
            Some(rel) => worktree.join(rel),
            None => found,
        };
        if !target.exists() {
            return Ok(());
        }
    }
    if target.is_dir() {
        crate::worktree::link_dir(&target, place)?;
        return Ok(());
    }
    // A program's link in `.bin` finds its package by where it leads; Windows has small scripts there instead.
    #[cfg(unix)]
    if kind.is_symlink() {
        return std::os::unix::fs::symlink(&target, place).context("making a symlink");
    }
    std::fs::copy(&target, place).with_context(|| format!("copying {}", target.display()))?;
    Ok(())
}

fn copy(from: &Path, to: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    for (name, kind) in entries(from) {
        let (source, place) = (from.join(&name), to.join(&name));
        if kind.is_dir() {
            copy(&source, &place)?;
        } else if source.is_file() {
            std::fs::copy(&source, &place)
                .with_context(|| format!("copying {}", source.display()))?;
        }
    }
    Ok(())
}

/// Removes a folder that [`make`] didn't get done, or a link in its place: half a folder is worse than none.
pub fn remove(folder: &Path) {
    if folder.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        unlink(folder);
        let _ = std::fs::remove_dir_all(folder);
    } else {
        crate::worktree::remove_link(folder);
    }
}

/// Takes the links out of a folder made by [`make`], and any that a job added. None is followed.
pub fn unlink(folder: &Path) {
    for (name, kind) in entries(folder) {
        let path = folder.join(name);
        if kind.is_symlink() {
            crate::worktree::remove_link(&path);
        } else if kind.is_dir() {
            unlink(&path);
        }
    }
}

/// The lock files that your checkout has and `worktree` doesn't, by their path from the repo's root with `/`.
pub fn lock_files(root: &Path, worktree: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for (folder, path) in project_folders(root) {
        for name in LOCKS {
            let rel = match folder.as_str() {
                "." => name.to_string(),
                folder => format!("{folder}/{name}"),
            };
            let to = worktree.join(&rel);
            let missing = to.symlink_metadata().is_err() && to.parent().is_some_and(Path::is_dir);
            if missing && path.join(name).is_file() {
                out.push(rel);
            }
        }
    }
    out
}

/// `env` with the programs of your Python environments first on the PATH, those that are linked into `worktree`, as when
/// they're active: an agent's shell rarely has them. By their place in your checkout, never the job's: a job could put a
/// program of its own there, named like the check's, and git wouldn't show it.
pub fn with_programs(env: &Env, worktree: &Path) -> Env {
    let Some(root) = checkout_of(worktree) else {
        return env.clone();
    };
    let borrowed = |place: &String| {
        let link = worktree.join(place).symlink_metadata();
        link.is_ok_and(|meta| meta.is_symlink())
    };
    let places = project_folders(&root)
        .into_iter()
        .flat_map(|(folder, _)| [".venv", "venv"].map(|name| format!("{folder}/{name}")));
    first_on_path(env, &root, places.filter(borrowed))
}

/// The same before there's a worktree: what a job of the checkout `root` will find, by the folders it will be linked to.
pub fn with_programs_of(env: &Env, root: &Path, links: &[String]) -> Env {
    first_on_path(env, root, links.iter().cloned())
}

/// The programs of those of `places` in `root` that are Python environments, before what `env` has on the PATH.
fn first_on_path(env: &Env, root: &Path, places: impl Iterator<Item = String>) -> Env {
    let programs = if cfg!(windows) { "Scripts" } else { "bin" };
    let path = env.get("PATH").unwrap_or_default();
    let now: Vec<PathBuf> = std::env::split_paths(path).collect();
    // By its components: `./.venv` is `.venv`.
    let place = |place: String| -> PathBuf { root.join(place).components().collect() };
    let mut all: Vec<PathBuf> = places
        .map(place)
        .filter(|place| place.join("pyvenv.cfg").is_file())
        .map(|place| place.join(programs))
        .filter(|place| !now.contains(place))
        .collect();
    if all.is_empty() {
        return env.clone();
    }
    all.extend(now);
    match std::env::join_paths(all) {
        Ok(path) => env.clone().with("PATH", path.to_string_lossy()),
        Err(_) => env.clone(),
    }
}

/// The checkout that `worktree` was made from: every one of ork's is under its `.ork`.
fn checkout_of(worktree: &Path) -> Option<PathBuf> {
    let ork = worktree
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == ".ork"))?;
    dunce::canonicalize(ork.parent()?).ok()
}

/// What a job's commands get to know so that they run the job's code, and leave what's installed as it is. For commands
/// that run in the job's sandbox (or as you, without one): what's in these folders may be a model's, so neither ork's git
/// nor `worktree.setup` gets them.
pub fn vars(worktree: &Path, env: &Env) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    let folders = python_folders(worktree, env);
    if let Ok(path) = std::env::join_paths(&folders)
        && !folders.is_empty()
    {
        vars.push(("PYTHONPATH".into(), path.to_string_lossy().into_owned()));
        // Compiled files beside the job's code would be committed with it where `.gitignore` doesn't name them.
        vars.push(("PYTHONDONTWRITEBYTECODE".into(), "1".into()));
    }
    let is_link = |path: PathBuf| path.symlink_metadata().is_ok_and(|m| m.is_symlink());
    let any = |path: &[&str]| {
        let mut all = project_folders(worktree).into_iter();
        all.any(|(_, dir)| path.iter().any(|path| is_link(dir.join(path))))
    };
    // `uv run` would first install the project again, into the environment that's yours.
    if any(&[".venv", "venv"]) {
        vars.push(("UV_NO_SYNC".into(), "1".into()));
    }
    // `pnpm test` would first install, since the folder isn't the one it installed in.
    if any(&["node_modules/.pnpm"]) {
        vars.push(("pnpm_config_verify_deps_before_run".into(), "false".into()));
    }
    vars
}

/// The job's folders that Python looks through first: where your environment has something of the checkout installed in
/// place, and where projects usually keep their code, whatever the environment says.
fn python_folders(worktree: &Path, env: &Env) -> Vec<PathBuf> {
    let checkout = checkout_of(worktree);
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if dir.is_dir() && !out.contains(&dir) {
            out.push(dir);
        }
    };
    if let Some(root) = checkout {
        for folder in installed_in_place(&root, env) {
            // Without a last `/`, which joining an empty path would leave.
            let same = folder.as_os_str().is_empty();
            add(if same {
                worktree.to_path_buf()
            } else {
                worktree.join(folder)
            });
        }
    }
    source_folders(worktree).into_iter().for_each(add);
    out
}

/// Where the Python projects in `dir` keep their code: `src`, else the project's own folder.
pub fn source_folders(dir: &Path) -> Vec<PathBuf> {
    let python = |dir: &Path| {
        ["pyproject.toml", "setup.py", "setup.cfg"]
            .iter()
            .any(|file| dir.join(file).is_file())
    };
    project_folders(dir)
        .into_iter()
        .map(|(_, path)| path)
        .filter(|path| python(path))
        .map(|path| {
            let src = path.join("src");
            if src.is_dir() { src } else { path }
        })
        .collect()
}

/// The folders of the checkout `root` that a Python environment in use names, relative to it: one in the project, the
/// one that's active, the one that `python` on the PATH belongs to, and what's installed for you alone.
fn installed_in_place(root: &Path, env: &Env) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    for (_, folder) in project_folders(root) {
        places.extend([folder.join(".venv"), folder.join("venv")]);
    }
    places.extend(
        ["VIRTUAL_ENV", "CONDA_PREFIX"]
            .iter()
            .filter_map(|v| env.get(v))
            .map(PathBuf::from),
    );
    for program in ["python3", "python", "pytest"] {
        let found = crate::process::find(program, env, root);
        // `<place>/bin/python`; not where it leads: an environment's python is a link to the system's.
        places.extend(found.and_then(|exe| Some(exe.parent()?.parent()?.to_path_buf())));
    }
    places.extend(env.get("HOME").map(|home| Path::new(home).join(".local")));
    let mut out: Vec<PathBuf> = Vec::new();
    for packages in places.iter().flat_map(|place| site_packages(place)) {
        for folder in named_in(&packages) {
            let folder = dunce::canonicalize(&folder).unwrap_or(folder);
            if let Some(rel) = of_the_project(root, &folder)
                && !out.contains(&rel)
            {
                out.push(rel);
            }
        }
    }
    out
}

/// `lib/python3.14/site-packages` of an environment, `Lib/site-packages` on Windows.
fn site_packages(place: &Path) -> Vec<PathBuf> {
    let versions = entries(&place.join("lib"));
    versions
        .iter()
        .filter(|(name, _)| name.starts_with("python3"))
        .flat_map(|(name, _)| {
            let lib = place.join("lib").join(name);
            [lib.join("site-packages"), lib.join("dist-packages")]
        })
        .chain([place.join("Lib").join("site-packages")])
        .filter(|dir| dir.is_dir())
        .collect()
}

/// The folders that `packages` sends Python to: the lines of its `.pth` files, and for setuptools' own way of installing
/// in place the folders in its finder's table (`MAPPING = {'pkg': '/p/pkg'}`), each by the one it's in.
fn named_in(packages: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for (name, _) in entries(packages) {
        let finder = name.starts_with("__editable__") && name.ends_with("_finder.py");
        if !finder && !name.ends_with(".pth") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(packages.join(&name)) else {
            continue;
        };
        if !finder {
            let lines = text.lines().map(str::trim);
            out.extend(lines.map(PathBuf::from).filter(|line| line.is_absolute()));
            continue;
        }
        let tables = text.lines().filter(|line| line.starts_with("MAPPING"));
        for (key, value) in tables.flat_map(pairs) {
            let folder = PathBuf::from(value);
            // A package whose folder has another name can't be found by the folder it's in.
            let same = key.rsplit('.').next().map(std::ffi::OsStr::new) == folder.file_stem();
            let up = key.split('.').count();
            if same && folder.is_absolute() {
                out.extend(folder.ancestors().nth(up).map(Path::to_path_buf));
            }
        }
    }
    out
}

/// The pairs of a Python table of texts, as `repr` writes it: `{'a': '/p/a', 'b.c': 'C:\\p\\b\\c'}`.
fn pairs(line: &str) -> Vec<(String, String)> {
    let Some(at) = line.find('{') else {
        return Vec::new();
    };
    let (mut texts, mut text, mut quote) = (Vec::new(), String::new(), None);
    let mut chars = line[at..].chars();
    while let Some(c) = chars.next() {
        match quote {
            None if c == '\'' || c == '"' => quote = Some(c),
            None => {}
            Some(end) if c == end => {
                texts.push(std::mem::take(&mut text));
                quote = None;
            }
            Some(_) if c == '\\' => text.extend(chars.next()),
            Some(_) => text.push(c),
        }
    }
    let mut texts = texts.into_iter();
    std::iter::from_fn(|| Some((texts.next()?, texts.next()?))).collect()
}
