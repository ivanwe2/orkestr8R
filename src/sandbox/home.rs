//! A home folder of its own for a sandboxed job (v0.9.8 T05, #290).
//!
//! Build tools keep two kinds of things in your home folder: what they downloaded, which a job may use, and what they make
//! as they build, which it can't be let at, since what one job leaves in a shared cache the next one runs. So a job's `HOME`
//! is a new folder, gone when the job ends:
//!
//! - **What it may read of yours is there as a link,** where tools look for it: [`TOOLS`], the toolchains on your PATH,
//!   your `sandbox.read`.
//! - **What it may not read isn't there.** Tools take "no such file" for "nobody set this up" and "permission denied" for
//!   an error: Maven stops at a `settings.xml` that it can't read, bundler at its config.
//! - **Everything else they make for themselves,** empty at first.
//!
//! Beside it is `cache`, for what takes long to make: Go's build cache, npm's, Maven's store. That stays as long as the job.
//! **Every round of checks gets another home folder** ([`Home::another`]), with the same caches: a line in `~/.npmrc` or in Go's
//! settings can make any test pass, and the job's diff wouldn't show it. Each is at a path that no command had a right to before,
//! since on macOS a right goes by the path, and a program of the job's may still run.
//!
//! Java asks the system for the home folder, not `HOME`, so it's told on its own. Maven, Gradle and NuGet get a store
//! of their own with yours behind it, by the settings each has for a CI machine with a read-only cache.
//!
//! On Windows a job can read everything and only its writes are limited: there `HOME` stays, and only the stores move.

use std::path::{Path, PathBuf};

use anyhow::Context;

use super::Policy;
use crate::env::Env;

/// Folders (and files) of your home folder that hold programs and what was downloaded for them. None has a login in it;
/// where one lies beside, only the other parts are named (`~/.gem/credentials`). A job finds each at the same place in its own.
const TOOLS: &[&str] = &[
    // languages, and what keeps their versions
    ".pyenv",
    ".rbenv",
    ".rvm",
    ".nvm",
    ".nodenv",
    ".goenv",
    ".jenv",
    ".phpenv",
    ".asdf",
    ".tool-versions",
    ".sdkman/candidates",
    ".volta",
    ".bun",
    ".dotnet/tools",
    ".dotnet/sdk",
    ".dotnet/shared",
    ".dotnet/host",
    ".dotnet/packs",
    ".conda/envs",
    ".pixi/envs",
    ".proto",
    ".juliaup",
    ".ghcup",
    ".opam",
    ".elan",
    ".swiftly",
    ".local/share/mise",
    ".local/share/fnm",
    ".local/share/uv/python",
    ".local/share/uv/tools",
    ".local/share/pipx",
    ".local/share/pypoetry/venv",
    ".local/share/pnpm",
    ".local/share/swiftly",
    // packages that were installed (not `~/go/src`: your projects may be there)
    "go/bin",
    "go/pkg",
    ".gem/ruby",
    ".local/share/gem/ruby",
    ".local/share/virtualenvs",
    ".composer/vendor",
    ".config/composer/vendor",
    ".mix",
    ".hex/packages",
    ".pub-cache/hosted",
    ".m2/wrapper",
    ".cache/pypoetry/virtualenvs",
    ".cache/node/corepack",
    // browsers for tests
    ".cache/ms-playwright",
    ".cache/puppeteer",
    ".cache/Cypress",
    // macOS
    "Library/pnpm",
    "Library/Android/sdk",
    "Library/Java/JavaVirtualMachines",
    "Library/Application Support/fnm",
    "Library/Caches/ms-playwright",
    "Library/Caches/Cypress",
    "Library/Caches/pypoetry/virtualenvs",
];

/// Stores a job may read, but not where a tool looks for its own: it would write there. The tool is told of them
/// ([`stores`]).
const STORES: &[&str] = &[
    ".m2/repository",
    ".gradle/caches/modules-2",
    ".gradle/wrapper/dists",
    ".gradle/jdks",
    ".nuget/packages",
];

/// Variables that say where a tool lies: a job may read what they name.
const PLACES: &[&str] = &[
    "GOMODCACHE",
    "JAVA_HOME",
    "MAVEN_HOME",
    "M2_HOME",
    "GRADLE_HOME",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "BUNDLE_PATH",
    "RBENV_ROOT",
    "PYENV_ROOT",
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "POETRY_VIRTUALENVS_PATH",
    "PNPM_HOME",
    "COREPACK_HOME",
    "VOLTA_HOME",
    "BUN_INSTALL",
    "ASDF_DIR",
    "ASDF_DATA_DIR",
    "MISE_DATA_DIR",
];

/// Variables that name a folder with more in it than a job may read, and the parts it may.
const PARTS: &[(&str, &[&str])] = &[
    ("GOPATH", &["bin", "pkg"]),
    ("DOTNET_ROOT", &["dotnet", "sdk", "shared", "host", "packs"]),
    ("GEM_HOME", GEMS),
    ("GEM_PATH", GEMS),
];
const GEMS: &[&str] = &[
    "bin",
    "bundler",
    "extensions",
    "gems",
    "plugins",
    "specifications",
];

/// Variables that name the folder where a tool keeps what it can make again, what it's called in a job's `cache`, and where the
/// tool looks without one.
const CACHES: &[(&str, &str, &[&str])] = &[
    (
        "GOCACHE",
        "go-build",
        &[
            ".cache/go-build",
            "Library/Caches/go-build",
            "AppData/Local/go-build",
        ],
    ),
    (
        "GOLANGCI_LINT_CACHE",
        "golangci-lint",
        &[
            ".cache/golangci-lint",
            "Library/Caches/golangci-lint",
            "AppData/Local/golangci-lint",
        ],
    ),
    (
        "UV_CACHE_DIR",
        "uv",
        &[".cache/uv", "AppData/Local/uv/cache"],
    ),
    (
        "npm_config_cache",
        "npm",
        &[".npm", "AppData/Local/npm-cache"],
    ),
    (
        "pnpm_config_store_dir",
        "pnpm",
        &[
            ".local/share/pnpm/store",
            "Library/pnpm/store",
            "AppData/Local/pnpm/store",
        ],
    ),
    (
        "DENO_DIR",
        "deno",
        &[".cache/deno", "Library/Caches/deno", "AppData/Local/deno"],
    ),
];

/// The folders that `XDG_*` moves somewhere else.
const XDG: [(&str, &str); 3] = [
    ("XDG_CACHE_HOME", ".cache"),
    ("XDG_CONFIG_HOME", ".config"),
    ("XDG_DATA_HOME", ".local/share"),
];

/// Your home folder: `HOME`, on Windows `USERPROFILE`.
pub fn yours(env: &Env) -> Option<PathBuf> {
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// Where `place` of your home folder is, wherever `XDG_*` says it is.
fn place_of(env: &Env, home: &Path, place: &str) -> PathBuf {
    for (var, default) in XDG {
        if let Some(rest) = place.strip_prefix(default)
            && let Some(set) = env.get(var).filter(|set| !set.is_empty())
        {
            return Path::new(set).join(rest.trim_start_matches('/'));
        }
    }
    home.join(place)
}

/// What a job may read of folders that have more in them, as it's written: it may not be there.
pub fn tools(env: &Env) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(home) = yours(env) {
        let places = TOOLS.iter().chain(STORES);
        out.extend(places.map(|place| place_of(env, &home, place)));
    }
    if let Some(gradle) = env.get("GRADLE_USER_HOME").map(PathBuf::from) {
        let parts = STORES
            .iter()
            .filter_map(|store| store.strip_prefix(".gradle/"));
        out.extend(parts.map(|part| gradle.join(part)));
    }
    for (var, parts) in PARTS {
        // `GOPATH` and `GEM_PATH` are lists.
        let folders = env.get(var).into_iter().flat_map(std::env::split_paths);
        out.extend(folders.flat_map(|dir| parts.iter().map(move |part| dir.join(part))));
    }
    out.retain(|path| path.is_absolute());
    out
}

/// The folders that variables name. For a tool alone, or so it's meant: `BUNDLE_PATH` can be `~/.bundle`, with your logins in it.
pub fn named(env: &Env) -> Vec<PathBuf> {
    let vars = PLACES.iter().chain(&["NUGET_PACKAGES"]);
    let mut out: Vec<PathBuf> = vars
        .filter_map(|var| env.get(var))
        .map(PathBuf::from)
        .collect();
    out.retain(|path| path.is_absolute());
    out
}

/// A job's home folder and its caches, in one folder that goes with the job.
#[derive(Debug, Clone)]
pub struct Home {
    root: PathBuf,
    /// What `HOME` is.
    pub dir: PathBuf,
    /// What the job's commands are told.
    pub vars: Vec<(String, String)>,
    made_of: Option<MadeOf>,
}

/// What a home folder is filled from.
#[derive(Debug, Clone)]
struct MadeOf {
    env: Env,
    policy: Policy,
    repo: PathBuf,
    tmp: PathBuf,
}

impl Home {
    /// Two new folders for the job `name`, in one of its own in `homes`. What an earlier run of the same job left goes.
    pub fn new(homes: &Path, name: &str) -> anyhow::Result<Home> {
        sweep(homes, name);
        let made = || -> std::io::Result<PathBuf> {
            std::fs::create_dir_all(homes)?;
            // Resolved, as every path of a policy.
            private_in(&dunce::canonicalize(homes)?, &format!("{name}-"))
        };
        let root = made().with_context(|| format!("creating a folder in {}", homes.display()))?;
        let dir = root.join("home");
        for dir in [&dir, &root.join("cache")] {
            private(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        Ok(Home {
            root,
            dir,
            vars: Vec::new(),
            made_of: None,
        })
    }

    /// The folder with all of it.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// A new home folder, as this one was at first, with the same caches. Not filled yet: it has to be labeled before
    /// (Windows).
    pub fn another(&self) -> anyhow::Result<Home> {
        let dir = private_in(&self.root, "checks-");
        let dir = dir.with_context(|| format!("creating a folder in {}", self.root.display()))?;
        Ok(Home {
            dir,
            ..self.clone()
        })
    }

    /// Fills [`Home::another`] from what the first was filled from.
    pub fn fill_again(&mut self) -> anyhow::Result<()> {
        if let Some(made_of) = &self.made_of {
            self.vars = self.filled(made_of)?;
        }
        Ok(())
    }

    /// Fills the home folder with links to what `policy` lets a job read of yours. `repo` is your checkout (what a job sees of
    /// that is in its worktree), `tmp` its temp folder.
    pub fn fill(
        &mut self,
        env: &Env,
        policy: &Policy,
        repo: &Path,
        tmp: &Path,
    ) -> anyhow::Result<()> {
        let made_of = MadeOf {
            env: env.clone(),
            policy: policy.clone(),
            repo: repo.to_path_buf(),
            tmp: tmp.to_path_buf(),
        };
        self.vars = self.filled(&made_of)?;
        self.made_of = Some(made_of);
        Ok(())
    }

    fn filled(&self, made_of: &MadeOf) -> anyhow::Result<Vec<(String, String)>> {
        let MadeOf { env, policy, .. } = made_of;
        let Some(home) = yours(env) else {
            return Ok(Vec::new());
        };
        let (dir, cache) = (self.dir.clone(), self.cache());
        let mut vars: Vec<(String, String)> = Vec::new();
        let mut tell = |name: &str, value: &Path| {
            vars.push((name.to_string(), value.display().to_string()));
        };
        if cfg!(unix) {
            link_yours(env, policy, &made_of.repo, &home, &self.root, &dir)?;
            tell("HOME", &dir);
            // Tests make repositories of their own and commit in them. Yours says who you are, and may have more in it.
            let git = "[user]\n\tname = ork\n\temail = ork@localhost\n";
            std::fs::write(dir.join(".gitconfig"), git)?;
            tell("GIT_CONFIG_GLOBAL", &dir.join(".gitconfig"));
            for (var, default) in XDG {
                if env.get(var).is_some() {
                    tell(var, &dir.join(default));
                }
            }
            // Its settings can have a login in them, beside the programs.
            if env.get("COMPOSER_HOME").is_some() {
                tell("COMPOSER_HOME", &dir.join(".config/composer"));
            }
            // cargo and rustup do with yours, read-only. In a new place cargo would take every package for another one.
            for (var, default) in [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")] {
                if env.get(var).is_none() && home.join(default).is_dir() {
                    tell(var, &home.join(default));
                }
            }
        }
        for (var, name, usual) in CACHES {
            // One that you let jobs write (`sandbox.write`) is meant to be used.
            let yours: Vec<PathBuf> = match env.get(var) {
                Some(set) => vec![PathBuf::from(set)],
                None => usual.iter().map(|place| home.join(place)).collect(),
            };
            if !yours.iter().any(|place| may(&policy.write, place)) {
                tell(var, &cache.join(name));
            }
        }
        vars.extend(stores(made_of, &home, &dir, &cache)?);
        // MSBuild starts a helper per processor and talks to them through Unix sockets, which a job can't have.
        if cfg!(unix) {
            vars.push(("DOTNET_PROCESSOR_COUNT".into(), "1".into()));
        }
        // Another version of pnpm than the project names would do: it's there to run scripts. To look for the named one it
        // locks a file in `/tmp`, wherever `TMPDIR` is.
        vars.push(("pnpm_config_pm_on_fail".into(), "ignore".into()));
        Ok(vars)
    }
}

/// Removes what's left in `homes` of an earlier run of the job `name`, and of any whose ork was killed: no job runs for a week.
fn sweep(homes: &Path, name: &str) {
    let week = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    for entry in std::fs::read_dir(homes).into_iter().flatten().flatten() {
        let mine = entry
            .file_name()
            .to_string_lossy()
            .starts_with(&format!("{name}-"));
        let made = entry.metadata().and_then(|meta| meta.modified()).ok();
        if mine || made.is_some_and(|made| made.elapsed().is_ok_and(|age| age > week)) {
            let _ = clear(&entry.path());
        }
    }
}

/// Makes a new folder in `dir` that only you can look into, called `prefix` and something that nobody could know before.
pub fn private_in(dir: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    loop {
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
        let made = dir.join(format!("{prefix}{:08x}", u32::from_ne_bytes(bytes)));
        match private(&made) {
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            done => return done.map(|()| made),
        }
    }
}

/// Makes a folder that only you can look into. An error when there's something already.
pub fn private(dir: &Path) -> std::io::Result<()> {
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(dir)
}

/// Removes `dir` with all that a job left there, also where it made folders read-only (Go does, with what it downloads).
/// Links are taken out, never followed.
pub fn clear(dir: &Path) -> anyhow::Result<()> {
    let gone = |result: std::io::Result<()>| match result {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    };
    if gone(std::fs::remove_dir_all(dir)).is_ok() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        let here = rustix::fs::CWD;
        open_up(here, dir);
    }
    gone(std::fs::remove_dir_all(dir)).with_context(|| format!("removing {}", dir.display()))
}

/// Makes the folder `name` in `parent` and all in it writable for you. Each is opened from the one above it and never through a
/// link: a program of the job's that still runs can't put a link in the way and have a folder of yours opened up.
#[cfg(unix)]
fn open_up(parent: impl std::os::fd::AsFd, name: impl rustix::path::Arg) {
    use rustix::fs::{Dir, Mode, OFlags, fchmod, openat};
    let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let Ok(dir) = openat(parent, name, folder, Mode::empty()) else {
        return;
    };
    let _ = fchmod(&dir, Mode::RWXU);
    for entry in Dir::read_from(&dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name != c"." && name != c".." {
            open_up(&dir, name);
        }
    }
}

/// Whether one of `folders` is `path` or has it in it.
fn may(folders: &[PathBuf], path: &Path) -> bool {
    dunce::canonicalize(path).is_ok_and(|real| folders.iter().any(|dir| real.starts_with(dir)))
}

fn link_yours(
    env: &Env,
    policy: &Policy,
    repo: &Path,
    home: &Path,
    root: &Path,
    dir: &Path,
) -> anyhow::Result<()> {
    let real = |path: &Path| dunce::canonicalize(path).ok();
    let (repo, own, home_real) = (real(repo), real(root), real(home));
    let mut places: Vec<PathBuf> = TOOLS.iter().map(PathBuf::from).collect();
    // What's on your PATH, and your own `read` and `write`.
    for path in policy.read.iter().chain(&policy.write) {
        if let Some(home) = &home_real
            && let Ok(place) = path.strip_prefix(home)
        {
            places.push(place.to_path_buf());
        }
    }
    places.retain(|place| {
        let store = |store: &str| place.starts_with(store);
        !place.as_os_str().is_empty() && !STORES.iter().any(|name| store(name))
    });
    // The outer ones first: what's in a linked folder is there already.
    places.sort_by_key(|place| (place.components().count(), place.clone()));
    let mut linked: Vec<PathBuf> = Vec::new();
    for place in places {
        let Some(target) = real(&place_of(env, home, &place.to_string_lossy())) else {
            continue;
        };
        let ours = [&repo, &own].into_iter().flatten();
        let mut ours = ours.map(|ours| target.starts_with(ours) || ours.starts_with(&target));
        let open = may(&policy.read, &target) || may(&policy.write, &target);
        if !open || ours.any(|ours| ours) || linked.iter().any(|outer| place.starts_with(outer)) {
            continue;
        }
        let at = dir.join(&place);
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &at)
            .with_context(|| format!("linking {}", at.display()))?;
        linked.push(place);
    }
    Ok(())
}

/// The Java tools' and NuGet's stores: the job's own, with yours behind it.
fn stores(
    made_of: &MadeOf,
    home: &Path,
    dir: &Path,
    cache: &Path,
) -> anyhow::Result<Vec<(String, String)>> {
    let MadeOf {
        env, policy, tmp, ..
    } = made_of;
    let mut vars: Vec<(String, String)> = Vec::new();
    let mut tell = |name: &str, value: String| vars.push((name.to_string(), value));
    let closed = |path: &Path| !may(&policy.write, path);
    let open = |path: &Path| may(&policy.read, path) || cfg!(windows);

    if cfg!(unix) {
        // Java goes by the system's word for both, not by `HOME` and `TMPDIR`. Every JVM says that it saw this.
        let (home, tmp) = (dir.display(), tmp.display());
        let told = format!("\"-Duser.home={home}\" \"-Djava.io.tmpdir={tmp}\"");
        tell("JAVA_TOOL_OPTIONS", told);
    }

    // Maven 3.9 and later: one store of its own, and one behind it that's only read.
    let store = home.join(".m2/repository");
    let own = cache.join("maven");
    // Its start script splits this at spaces. On Windows quotes help.
    let spaces = |path: &Path| path.to_string_lossy().contains(char::is_whitespace);
    if closed(&store) && (cfg!(windows) || (!spaces(&store) && !spaces(&own))) {
        let quote = if cfg!(windows) { "\"" } else { "" };
        let mut args = format!("{quote}-Dmaven.repo.local={}{quote}", own.display());
        if store.is_dir() && open(&store) {
            let tail = format!(" {quote}-Dmaven.repo.local.tail={}{quote}", store.display());
            args.push_str(&tail);
        }
        tell("MAVEN_ARGS", args);
    }

    let gradle = env.get("GRADLE_USER_HOME").map(PathBuf::from);
    let gradle = gradle.unwrap_or_else(|| home.join(".gradle"));
    if closed(&gradle) {
        let own = dir.join(".gradle");
        std::fs::create_dir_all(&own)?;
        // One that stays would outlive the job.
        std::fs::write(own.join("gradle.properties"), "org.gradle.daemon=false\n")?;
        let kept = cache.join("gradle");
        std::fs::create_dir_all(&kept)?;
        crate::worktree::link_dir(&kept, &own.join("caches"))?;
        let caches = gradle.join("caches");
        if caches.join("modules-2").is_dir() && open(&caches.join("modules-2")) {
            tell("GRADLE_RO_DEP_CACHE", caches.display().to_string());
        }
        if gradle.join("jdks").is_dir() && open(&gradle.join("jdks")) {
            crate::worktree::link_dir(&gradle.join("jdks"), &own.join("jdks"))?;
        }
        let dists = gradle.join("wrapper/dists");
        if open(&dists) {
            link_gradles(&dists, &own.join("wrapper/dists"))?;
        }
        tell("GRADLE_USER_HOME", own.display().to_string());
    }

    let packages = env.get("NUGET_PACKAGES").map(PathBuf::from);
    let packages = packages.unwrap_or_else(|| home.join(".nuget/packages"));
    if closed(&packages) {
        if packages.is_dir() && open(&packages) {
            tell("NUGET_FALLBACK_PACKAGES", packages.display().to_string());
        }
        tell("NUGET_PACKAGES", cache.join("nuget").display().to_string());
    }
    Ok(vars)
}

/// The Gradle versions that projects' wrappers downloaded, `<name>/<hash>/gradle-<version>/`: the wrapper locks a file beside
/// the last one, so the folders above it are the job's own.
fn link_gradles(from: &Path, to: &Path) -> anyhow::Result<()> {
    let folders = |dir: &Path| -> Vec<std::fs::DirEntry> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.collect()
    };
    for name in folders(from) {
        for hash in folders(&name.path()) {
            let own = to.join(name.file_name()).join(hash.file_name());
            for entry in folders(&hash.path()) {
                std::fs::create_dir_all(&own)?;
                let at = own.join(entry.file_name());
                if entry.path().is_dir() {
                    crate::worktree::link_dir(&entry.path(), &at)?;
                } else if entry.path().extension().is_some_and(|ext| ext == "ok") {
                    // "It's all there."
                    std::fs::copy(entry.path(), &at)?;
                }
            }
        }
    }
    Ok(())
}
