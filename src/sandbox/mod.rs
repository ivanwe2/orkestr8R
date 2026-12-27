//! The sandbox (v0.5): where a job's commands run, the model's `run` tool and the checks.
//!
//! Each command goes through a helper, `ork __sandbox --policy FILE -- PROGRAM ARGS…`. It starts itself
//! once more, and that one restricts itself and then becomes the program (`exec`), so the program and everything it
//! starts inherit the restrictions and can't undo them. The first stays beside it and ends whatever is left of it afterwards
//! ([`leftovers`]). The policy is a file in the job's dir,
//! written when the job starts: the folders the commands may read and write, and the network.
//!
//! - Linux ([`linux`]): Landlock for files, seccomp for the network.
//! - Windows ([`windows`]): the low integrity level, for writes only.
//! - macOS ([`macos`]): Seatbelt, for files, the network and the system's services.
//! - Docker ([`container`]): a container per job, every command an `exec` into it; any OS with
//!   docker or podman.
//!
//! `worktree.setup` doesn't go through it: setup commands come from the config, not the model,
//! and run on your own code before the model touches anything (docs/plan-v0.5.md). Where a job goes on from a model's work
//! they do ([`around_setup`]).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

use crate::config::{OrkConfig, SandboxConfig, SandboxMode};
use crate::env::Env;

pub mod container;
pub mod home;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod leftovers;
#[cfg(target_os = "linux")]
pub mod linux;
// Its profile is text: written, and tested, everywhere.
pub mod macos;
#[cfg(target_os = "macos")]
mod marks;
pub mod trial;
#[cfg(windows)]
pub mod windows;

/// Files that tools look for in the folders above where they run: cargo's workspace and config
/// search, rustup's toolchain file, node's package scope, go's workspace, python's and .NET's
/// project files. Readable where they are above a job's worktree; nothing secret (`.npmrc`,
/// `NuGet.Config` can hold tokens: not here).
const ABOVE: &[&str] = &[
    "Cargo.toml",
    ".cargo/config.toml",
    ".cargo/config",
    "rust-toolchain.toml",
    "rust-toolchain",
    "package.json",
    "go.work",
    "go.mod",
    "pyproject.toml",
    "setup.cfg",
    "pytest.ini",
    "tox.ini",
    "Directory.Build.props",
    "Directory.Build.targets",
    "Directory.Packages.props",
    "global.json",
];

/// Folders beside a `Cargo.toml` above the worktree: cargo looks in them for the tests and benches that one names, and stops when
/// it can't. A job may see what the files there are called, not what's in them.
const CARGO_FOLDERS: &[&str] = &["src", "tests", "benches", "examples"];

/// Of `/run`, what programs need: who answers for names on the internet, and where NixOS keeps its programs. Not all of it:
/// your USB disks are in `/run/media`, and your network folders in `/run/user`.
const RUN: &[&str] = &[
    "/run/systemd/resolve",
    "/run/NetworkManager",
    "/run/resolvconf",
    "/run/nscd",
    "/run/current-system",
    "/run/wrappers",
    "/run/opengl-driver",
    // A link, in WSL to somewhere else altogether.
    "/etc/resolv.conf",
];

/// What's beside the folder of an installed tool's programs, one of these at least.
const BESIDE: &[&str] = &[
    "lib",
    "lib64",
    "libexec",
    "pkg",
    "conf",
    "packages",
    "components",
];

/// The oldest Landlock a job's sandbox runs on (Linux 5.19): version 1 breaks builds (`check`).
pub const MIN_ABI: u32 = 2;

/// What the commands may touch: the helper reads it from the job's `sandbox.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    pub network: bool,
    /// Folders (and files) the commands may read, whole trees (Linux; Windows doesn't limit reads).
    pub read: Vec<PathBuf>,
    /// Folders (and files) they may read and write.
    pub write: Vec<PathBuf>,
    /// Folders they may list, with those in them: the names, not what's in the files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<PathBuf>,
    /// Folders they may not read, but for what `read` and `write` let back in: your home folder and your checkout.
    /// Only macOS needs to be told, where all else can be read; on Linux it's the other way round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hide: Vec<PathBuf>,
}

/// What the sandbox enforces here, as the helper found it when it applied a policy to itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    /// `full`, `partial` or `none`.
    pub enforced: String,
    /// Landlock's version on this kernel (Linux); 0 when there's none.
    #[serde(default)]
    pub abi: u32,
    /// What this machine can't enforce, for people: `truncate (Linux 6.2)`.
    #[serde(default)]
    pub missing: Vec<String>,
    /// Folders the commands should write but can't even read once the rules are on: a
    /// filesystem Landlock's rules don't take on (a folder Docker Desktop shares from Windows,
    /// 9p). Everything there is refused, so no job could do anything.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<PathBuf>,
}

/// A job's sandbox: the helper every command goes through, and what it needs.
#[derive(Debug, Clone)]
pub struct Sandbox {
    pub mode: SandboxMode,
    /// The `ork` binary that runs the helper.
    pub exe: PathBuf,
    pub policy: Policy,
    pub policy_file: PathBuf,
    /// The job's temp dir, as `TMPDIR`, `TEMP` and `TMP`. In the system's own: a test that looks for a git repository
    /// above its temp folder mustn't find yours (fd's and ripgrep's do, v0.9.8).
    pub tmp: PathBuf,
    /// The job's home folder ([`home`]). Not in docker mode: a container has one.
    pub home: Option<home::Home>,
    pub probe: Probe,
    /// Docker mode: the job's container, which every command is an `exec` into. Shared by the
    /// clones; the last one dropped removes it.
    pub container: Option<std::sync::Arc<container::Container>>,
}

impl Sandbox {
    /// The program and arguments that run `program args` through the helper.
    pub fn wrap(&self, program: &Path, args: &[String]) -> (PathBuf, Vec<String>) {
        let mut argv = vec![
            "__sandbox".to_string(),
            "--policy".to_string(),
            self.policy_file.display().to_string(),
        ];
        if self.is_supervised() {
            argv.push("--held".into());
        }
        argv.extend(["--".to_string(), program.display().to_string()]);
        argv.extend(args.iter().cloned());
        (self.exe.clone(), argv)
    }

    /// Whether each command has a supervisor, which ends all of it once its stdin is closed ([`leftovers`]).
    pub fn is_supervised(&self) -> bool {
        self.container.is_none() && cfg!(any(target_os = "linux", target_os = "macos"))
    }

    /// What a sandboxed command's environment adds: its temp dir, and `git status` that doesn't
    /// try to write the index (`GIT_OPTIONAL_LOCKS=0`).
    pub fn env(&self) -> Vec<(String, String)> {
        let tmp = self.tmp.display().to_string();
        let mut vars = vec![
            ("TMPDIR".into(), tmp.clone()),
            ("TEMP".into(), tmp.clone()),
            ("TMP".into(), tmp),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
        ];
        vars.extend(self.home.iter().flat_map(|home| home.vars.iter().cloned()));
        vars
    }

    /// Says so when its container was given the warm cache and couldn't start on it.
    pub fn say_cold(&self, events: &dyn crate::events::EventSink) {
        if let Some(why) = self.container.as_ref().and_then(|c| c.cold.as_ref()) {
            events.emit(&crate::events::OrkEvent::Warning {
                code: "warm_failed".into(),
                message: format!("starting without the warm build cache: {why}"),
            });
        }
    }

    /// For the model's first message: where its commands can write, and the network.
    pub fn note(&self) -> String {
        if let Some(container) = &self.container {
            let mut note = format!(
                "Commands run in a container ({}): the worktree is at {} in it, the only place \
                 they can write besides its build cache; the repo's .git is read-only",
                container.plan.image,
                container.worktree()
            );
            if !self.policy.network {
                note.push_str("; the network is off");
            }
            note.push('.');
            return note;
        }
        let mut note = "Commands run in a sandbox: they can write only inside the worktree, its temp dir and a home \
                        folder of its own"
            .to_string();
        if !self.policy.network {
            note.push_str("; the network is off");
        }
        note.push('.');
        note
    }

    /// The same sandbox for one round of checks, with a home folder that nothing of the job's has been in. `None` in docker
    /// mode.
    pub fn for_checks(&self) -> anyhow::Result<Option<Sandbox>> {
        let Some(first) = &self.home else {
            return Ok(None);
        };
        let mut home = first.another()?;
        let mut policy = self.policy.clone();
        policy.write.retain(|dir| dir != &first.dir);
        policy.write.push(home.dir.clone());
        let name = self.policy_file.file_stem().unwrap_or_default();
        let name = format!("{}-checks.json", name.to_string_lossy());
        let policy_file = self.policy_file.with_file_name(name);
        write_policy(&policy_file, &policy)?;
        #[cfg(windows)]
        windows::label_low(&home.dir)?;
        home.fill_again()?;
        Ok(Some(Sandbox {
            policy,
            policy_file,
            home: Some(home),
            ..self.clone()
        }))
    }

    /// The same sandbox for another worktree of the job (a failing check's run on the base
    /// commit): the same rules, plus that worktree and its build cache, in its own policy file.
    pub fn for_worktree(
        &self,
        worktree: &Path,
        cache: Option<&Path>,
        file: &Path,
    ) -> anyhow::Result<Sandbox> {
        // Docker: a container of its own for that worktree.
        if let Some(container) = &self.container {
            return Ok(Sandbox {
                container: Some(std::sync::Arc::new(container.sibling(worktree)?)),
                ..self.clone()
            });
        }
        let mut policy = self.policy.clone();
        let _ = cache.map(std::fs::create_dir_all);
        // Resolved, as every path of a policy: on macOS one that has become a link gives no right.
        for dir in std::iter::once(worktree).chain(cache) {
            let real = dunce::canonicalize(dir);
            policy
                .write
                .push(real.unwrap_or_else(|_| dir.to_path_buf()));
        }
        write_policy(file, &policy)?;
        // Windows: the base worktree and its cache get the low label too, or a check there can't
        // write its build and "fails on the base" for the wrong reason. Both are removed after
        // the base run, so nothing needs labeling back.
        #[cfg(windows)]
        for dir in std::iter::once(worktree)
            .chain(cache)
            .filter(|d| d.is_dir())
        {
            windows::label_low(dir)?;
        }
        Ok(Sandbox {
            policy,
            policy_file: file.to_path_buf(),
            ..self.clone()
        })
    }
}

/// The binary that runs the helper: `ORK_EXE` (the tests point it at the built `ork`), else this
/// one.
pub fn exe(env: &Env) -> anyhow::Result<PathBuf> {
    match env.get("ORK_EXE") {
        Some(exe) => Ok(PathBuf::from(exe)),
        None => std::env::current_exe().context("finding the ork binary for the sandbox"),
    }
}

/// Can the sandbox `config` asks for run here? An error says why not, before a job is made.
pub fn check(config: &SandboxConfig, env: &Env) -> anyhow::Result<()> {
    match config.mode {
        SandboxMode::Off => Ok(()),
        SandboxMode::Docker => container::check(config, env),
        SandboxMode::Native => {
            if !cfg!(any(target_os = "linux", target_os = "macos", windows)) {
                bail!(
                    "the native sandbox isn't available on this OS; use sandbox.mode docker, or off"
                );
            }
            // Windows: the low integrity level is always there, but it can't cut the network, and a
            // sandbox that says it did and didn't is worse than none.
            if cfg!(windows) {
                if !config.network {
                    bail!(
                        "sandbox.network is false, but the native sandbox on Windows can't cut the \
                         network: use sandbox.mode docker for that, or network true"
                    );
                }
                return Ok(());
            }
            let probe = run_probe(env, None)?;
            if cfg!(target_os = "macos") {
                if probe.enforced == "none" {
                    bail!(
                        "the native sandbox can't run here: {}. Use sandbox.mode docker, or off",
                        probe.missing.join(", ")
                    );
                }
                return Ok(());
            }
            if probe.enforced == "none" {
                bail!(
                    "Landlock is off in this kernel, so the native sandbox can't run (ork doctor \
                     says how to turn it on); use sandbox.mode docker, or off"
                );
            }
            // Landlock 1 (Linux 5.13 to 5.18) refuses every move of a file between folders, and
            // compilers write to a temp folder and move the result (rustc's metadata, measured
            // 2026-12-09): builds would fail in the sandbox, not because of the job.
            if probe.abi < MIN_ABI {
                bail!(
                    "Landlock here is version {} (Linux before 5.19): it refuses moving files \
                     between folders, which breaks builds; the native sandbox needs Linux 5.19 or \
                     later. Use sandbox.mode docker, or off",
                    probe.abi
                );
            }
            Ok(())
        }
    }
}

/// A job's sandbox, or `None` when the mode is off: builds the policy from the config and the
/// job's folders, writes it to `<job dir>/sandbox.json`, makes the temp dir, and asks the helper
/// what this machine enforces.
pub fn prepare(
    config: &OrkConfig,
    env: &Env,
    repo: &Path,
    worktree: &Path,
    job_dir: &Path,
) -> anyhow::Result<Option<Sandbox>> {
    let sandbox = &config.sandbox;
    if sandbox.mode == SandboxMode::Off {
        return Ok(None);
    }
    check(sandbox, env)?;
    if sandbox.mode == SandboxMode::Docker {
        return docker(config, env, repo, worktree, job_dir, container::Role::Job).map(Some);
    }
    native(config, env, repo, worktree, job_dir, job_dir).map(Some)
}

/// The native sandbox for `worktree.setup` where a model has worked, with the network on: setup downloads. Its files go into a
/// folder of their own beside the job's, whose own sandbox may be in use (a check on the base commit has a setup too).
pub fn around_setup(
    config: &OrkConfig,
    env: &Env,
    repo: &Path,
    worktree: &Path,
    job_dir: &Path,
) -> anyhow::Result<Sandbox> {
    let mut config = config.clone();
    config.sandbox.network = true;
    check(&config.sandbox, env)?;
    let files = job_dir.join("setup");
    std::fs::create_dir_all(&files).with_context(|| format!("creating {}", files.display()))?;
    native(&config, env, repo, worktree, job_dir, &files)
}

/// The native sandbox around `worktree`. `job_dir` says what's linked there, and `files` gets the policy.
fn native(
    config: &OrkConfig,
    env: &Env,
    repo: &Path,
    worktree: &Path,
    job_dir: &Path,
    files: &Path,
) -> anyhow::Result<Sandbox> {
    let sandbox = &config.sandbox;
    let tmp = new_tmp(env)?;
    let mut own_home = new_home(env, files)?;
    let cache = crate::worktree::cargo_target(env, worktree);
    if let Some(cache) = &cache {
        let _ = std::fs::create_dir_all(cache);
    }
    // The folders of your checkout the worktree links to (a copied file is in the worktree).
    let links: Vec<PathBuf> = crate::worktree::load(&job_dir.join("links.json"))
        .iter()
        .filter(|link| link.kind != crate::worktree::LinkKind::Copy)
        .map(|link| repo.join(&link.path))
        .collect();
    let mut policy = policy_for(sandbox, env, repo, worktree, &tmp, cache.as_deref(), &links);
    // Not the folder with both in it: the checks' home folders come beside them.
    policy
        .write
        .extend([own_home.dir.clone(), own_home.cache()]);
    let policy_file = files.join("sandbox.json");
    write_policy(&policy_file, &policy)?;
    // Windows: the folders the commands may write get the low label (Linux needs no marks: the
    // policy file is the whole rule).
    #[cfg(windows)]
    for dir in policy.write.iter().filter(|dir| dir.is_dir()) {
        windows::label_low(dir)?;
    }
    // Once it's labeled, so that nothing yours it links to is.
    own_home.fill(env, &policy, repo, &tmp)?;
    let probe = run_probe(env, Some(&policy_file))?;
    if let Some(dir) = probe.blocked.first() {
        bail!(
            "the native sandbox can't work on {}: Landlock's rules don't take on its filesystem (a \
             folder Docker Desktop shares from Windows does this, 9p), so every command would be \
             refused; keep the repo on a Linux filesystem, or use sandbox.mode docker",
            dir.display()
        );
    }
    Ok(Sandbox {
        mode: sandbox.mode,
        exe: exe(env)?,
        policy,
        policy_file,
        tmp,
        home: Some(own_home),
        probe,
        container: None,
    })
}

/// A new temp folder for a job, in the system's own. Its name is short (a project's tests print paths, and wrap them) and nobody
/// can take it before.
fn new_tmp(env: &Env) -> anyhow::Result<PathBuf> {
    let system = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .find_map(|var| env.get(var));
    let system = system.map(PathBuf::from).filter(|dir| dir.is_dir());
    let system = system.unwrap_or_else(std::env::temp_dir);
    home::private_in(&system, "ork-")
        .with_context(|| format!("creating a folder in {}", system.display()))
}

/// The home folder of the job whose files are in `job_dir`: with ork's other files, on a disk (a system's temp folder can be in memory, and
/// builds fill gigabytes), and not in your checkout.
fn new_home(env: &Env, job_dir: &Path) -> anyhow::Result<home::Home> {
    let state = crate::queue::state_dir(env);
    let state = state
        .context("no place for the job's home folder: neither HOME nor ORK_STATE_DIR is set")?;
    let id = job_dir.file_name().unwrap_or_default().to_string_lossy();
    let name = format!("{id}-{}", crate::queue::repo_key(job_dir));
    home::Home::new(&state.join("homes"), &name)
}

/// `worktree.setup`'s sandbox: in docker mode a container of its own, with the network on (setup
/// downloads), on the job's worktree and build cache; `None` otherwise (natively, setup runs on
/// your machine: its commands come from your config, not the model).
pub fn for_setup(
    config: &OrkConfig,
    env: &Env,
    repo: &Path,
    worktree: &Path,
    job_dir: &Path,
) -> anyhow::Result<Option<Sandbox>> {
    if config.sandbox.mode != SandboxMode::Docker {
        return Ok(None);
    }
    check(&config.sandbox, env)?;
    docker(config, env, repo, worktree, job_dir, container::Role::Setup).map(Some)
}

/// A docker-mode sandbox: the job's `role` container, started.
fn docker(
    config: &OrkConfig,
    env: &Env,
    repo: &Path,
    worktree: &Path,
    job_dir: &Path,
    role: container::Role,
) -> anyhow::Result<Sandbox> {
    let job = job_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .context("the job's folder has no name")?;
    // The folders the worktree links to, mounted read-only where the links are.
    let links: Vec<(String, PathBuf)> = crate::worktree::load(&job_dir.join("links.json"))
        .iter()
        .filter(|link| link.kind != crate::worktree::LinkKind::Copy)
        .map(|link| (link.path.clone(), repo.join(&link.path)))
        .collect();
    let live = |id: &str| is_live(repo, id);
    let container = container::start(
        &config.sandbox,
        env,
        repo,
        worktree,
        &job,
        role,
        &links,
        job_dir,
        crate::warm::of_job(job_dir),
        &live,
    )?;
    let policy = Policy {
        network: config.sandbox.network || role == container::Role::Setup,
        read: vec![],
        write: vec![worktree.to_path_buf()],
        list: vec![],
        hide: vec![],
    };
    let policy_file = job_dir.join("sandbox.json");
    write_policy(&policy_file, &policy)?;
    Ok(Sandbox {
        mode: SandboxMode::Docker,
        exe: exe(env)?,
        policy,
        policy_file,
        tmp: job_dir.join("tmp"),
        home: None,
        probe: Probe {
            enforced: "full".into(),
            abi: 0,
            missing: vec![],
            blocked: vec![],
        },
        container: Some(std::sync::Arc::new(container)),
    })
}

/// Whether job, plan or warm cache `id` of `repo` may still use its containers and volumes: a seed
/// that's finished or being built (src/warm.rs), a job queued or running, or a
/// plan running (its checks run in a container named for the plan, found dogfooding v0.6: a job's
/// start took it for a dead job's and removed it). Anything else's are left over, and the next
/// container's start removes them.
pub fn is_live(repo: &Path, id: &str) -> bool {
    if let Some(live) = crate::warm::is_live(repo, id) {
        return live;
    }
    if crate::plans::is_plan_id(id) {
        return crate::plans::PlanStore::new(repo)
            .load(id)
            .is_ok_and(|state| state.status == crate::plans::PlanStatus::Running);
    }
    crate::jobs::JobStore::new(repo)
        .load(id)
        .is_ok_and(|state| state.status.is_live())
}

fn write_policy(file: &Path, policy: &Policy) -> anyhow::Result<()> {
    std::fs::write(file, serde_json::to_vec_pretty(policy)?)
        .with_context(|| format!("writing {}", file.display()))
}

/// The policy for a job: the built-in folders, then the config's `read` and `write`. `links` are
/// the folders of your checkout the worktree links to (`worktree.link`): readable, as the rest of
/// your checkout isn't (its `.env`).
///
/// Every path is resolved (symlinks, `..`) before it's checked and kept: a check on the path as
/// written could be fooled (`~/.cargo/..` is the home folder). A path that doesn't exist is dropped
/// (Landlock opens each one).
pub fn policy_for(
    config: &SandboxConfig,
    env: &Env,
    repo: &Path,
    worktree: &Path,
    tmp: &Path,
    cache: Option<&Path>,
    links: &[PathBuf],
) -> Policy {
    let canon = |path: &Path| dunce::canonicalize(path).ok();
    // `~/` is HOME, or on Windows USERPROFILE.
    let home_raw = home::yours(env);
    let home = home_raw.as_deref().and_then(canon);
    let expand = |p: &str| -> PathBuf {
        match (p.strip_prefix("~/"), &home_raw) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(p),
        }
    };
    // Never `/`, the home folder, or a folder above it: each would open what the sandbox hides.
    let too_wide = |dir: &Path| -> bool {
        dir.parent().is_none() || home.as_deref().is_some_and(|h| h.starts_with(dir))
    };
    // Folders with secrets in them: only the parts a toolchain needs are readable. Cargo's
    // `credentials.toml` is your registry token; `~/.local/share` has keyrings.
    let cargo_home = env
        .get("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| home_raw.as_ref().map(|h| h.join(".cargo")))
        .and_then(|p| canon(&p));
    let local = home_raw
        .as_ref()
        .map(|h| h.join(".local"))
        .and_then(|p| canon(&p));
    let narrow = |dir: PathBuf| -> Vec<PathBuf> {
        if Some(&dir) == cargo_home.as_ref() {
            ["bin", "registry", "git", "config.toml", "config"]
                .iter()
                .map(|part| dir.join(part))
                .collect()
        } else if Some(&dir) == local.as_ref() {
            ["bin", "lib"].iter().map(|part| dir.join(part)).collect()
        } else {
            vec![dir]
        }
    };

    // (path as written, whether the checks apply): your own `read` is taken as you wrote it.
    let mut wanted: Vec<(PathBuf, bool)> = [
        "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/proc",
        "/sys", "/dev", "/nix", "/snap",
    ]
    .iter()
    .chain(RUN)
    .map(|p| (PathBuf::from(p), true))
    .collect();
    // Of your checkout: its git data (`git grep` and `git status` in the worktree read it) and the
    // folders the worktree links to.
    wanted.push((repo.join(".git"), true));
    wanted.extend(links.iter().map(|p| (p.clone(), true)));
    // The files tools look for in every folder above the one they run in: the worktree is inside
    // your checkout (`.ork/worktrees/<id>`), and cargo, for one, stops when it can't read your
    // checkout's `Cargo.toml` (found dogfooding). Only these files, where they are.
    // A real file where it says, not a link nor under a linked folder: a cloned repo can commit a
    // `Cargo.toml` that links to your `~/.aws/credentials` (from the security review).
    let mut list: Vec<PathBuf> = Vec::new();
    let real = |path: &Path| canon(path).as_deref() == Some(path);
    let project_files = |dir: &Path| -> Vec<(PathBuf, bool)> {
        let files = ABOVE.iter().map(|name| dir.join(name));
        files
            .filter(|file| file.symlink_metadata().is_ok_and(|meta| meta.is_file()) && real(file))
            .map(|file| (file, true))
            .collect()
    };
    for dir in worktree.ancestors().skip(1).filter_map(canon) {
        wanted.extend(project_files(&dir));
        // Tools look in the folders above for more than this list (`nuget.config`, `.yarnrc`, `.eslintrc.js`), and some
        // stop at one they can't read. What your checkout's folder has just as the job's own says nothing new.
        if canon(repo).as_deref() == Some(dir.as_path()) {
            wanted.extend(
                the_same(worktree, &dir)
                    .into_iter()
                    .map(|file| (file, true)),
            );
            // yarn asks what's in there, and npm which folders its workspace has, and what each is called.
            list.push(dir.clone());
            for folder in crate::packages::workspace(&dir) {
                wanted.extend(project_files(&dir.join(folder)));
            }
        }
        if dir.join("Cargo.toml").is_file() {
            let folders = CARGO_FOLDERS.iter().map(|name| dir.join(name));
            list.extend(folders.filter(|folder| folder.is_dir() && real(folder)));
        }
    }
    // Beside a program's folder is what it needs, and in a folder with a dot right in your home folder maybe your login
    // too: `~/.docker/bin` and `~/.fly/bin` are on many PATHs. Of one that ork doesn't know, only the usual parts, and of
    // one with more in it than a job may read (`~/go`) none but those.
    let tools: Vec<PathBuf> = home::tools(env)
        .iter()
        .filter_map(|dir| canon(dir))
        .collect();
    let of_a_tool = |written: &Path| -> Vec<PathBuf> {
        let Some(dir) = canon(written) else {
            return vec![];
        };
        // By either name: whoever keeps their settings in a repo has links to it. `~/.config` is full of them, one each.
        let private = |dir: &Path| {
            let above = dir.parent().and_then(canon);
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            let config = home.as_ref().map(|home| home.join(".config"));
            above.is_some() && ((above == home && name.starts_with('.')) || above == config)
        };
        let whole = tools.iter().chain(&cargo_home).chain(&local);
        let known = whole.into_iter().any(|known| *known == dir);
        let in_parts = tools.iter().any(|part| part.starts_with(&dir));
        if known || !(private(written) || private(&dir) || in_parts) {
            return vec![dir];
        }
        // The last one: where bundler puts gems.
        let parts = ["bin", "lib", "lib64", "libexec", "share", "ruby"];
        parts.iter().map(|part| dir.join(part)).collect()
    };
    // Beside programs is what they need, when the folder is an installed tool's (`~/flutter/bin`). When it's one of your own
    // among other things of yours (`~/Dropbox/bin`, `~/work/scripts`), only the folder itself.
    let a_tools = |dir: &Path, parent: &Path| {
        let packages = dir.ends_with(".bin") || dir.ends_with("vendor/bin");
        packages || BESIDE.iter().any(|part| parent.join(part).is_dir())
    };
    // Each folder on PATH and its parent (`~/sdk/go1.26/bin` brings `~/sdk/go1.26`), once resolved.
    if let Some(path) = env.get("PATH") {
        for written in std::env::split_paths(path) {
            let Some(dir) = written.is_absolute().then(|| canon(&written)).flatten() else {
                continue;
            };
            if let Some(parent) = dir.parent().filter(|parent| a_tools(&dir, parent)) {
                // The name you know the folder by, when it's the same one.
                let name = written
                    .parent()
                    .filter(|name| canon(name).as_deref() == Some(parent));
                let parts = of_a_tool(name.unwrap_or(parent));
                wanted.extend(parts.into_iter().map(|part| (part, true)));
            }
            wanted.push((dir, true));
        }
    }
    // The toolchains' homes.
    for (var, default) in [("RUSTUP_HOME", ".rustup"), ("NVM_DIR", ".nvm")] {
        match env.get(var) {
            Some(dir) => wanted.push((PathBuf::from(dir), true)),
            None => wanted.extend(home_raw.as_ref().map(|h| (h.join(default), true))),
        }
    }
    let named = home::named(env);
    let named = named.iter().flat_map(|dir| of_a_tool(dir));
    wanted.extend(named.chain(tools.clone()).map(|p| (p, true)));
    wanted.extend(cargo_home.clone().map(|p| (p, true)));
    wanted.extend(env.get("GOROOT").map(|p| (PathBuf::from(p), true)));
    wanted.extend(local.clone().map(|p| (p, true)));
    wanted.extend(config.read.iter().map(|p| (expand(p), false)));

    let mut read: Vec<PathBuf> = Vec::new();
    for (path, checked) in wanted {
        let Some(dir) = canon(&path) else {
            continue;
        };
        if checked && too_wide(&dir) {
            continue;
        }
        for part in narrow(dir) {
            if let Some(part) = canon(&part)
                && !read.contains(&part)
            {
                read.push(part);
            }
        }
    }

    let mut write_wanted = vec![worktree.to_path_buf(), tmp.to_path_buf()];
    write_wanted.extend(cache.map(Path::to_path_buf));
    // Not `/dev/tty`: the commands have no terminal (their own session) and mustn't reach yours.
    write_wanted.extend(["/dev/null", "/dev/zero", "/dev/full"].map(PathBuf::from));
    // Your `write` gets the same check as the built-in folders: a slip like `~` would open your
    // whole home folder, and on Windows label it low for good.
    write_wanted.extend(config.write.iter().map(|p| expand(p)));
    let mut write: Vec<PathBuf> = Vec::new();
    for path in write_wanted {
        if let Some(path) = canon(&path)
            && !too_wide(&path)
            && !write.contains(&path)
        {
            write.push(path);
        }
    }
    Policy {
        network: config.network,
        read,
        write,
        list,
        hide: home.iter().cloned().chain(canon(repo)).collect(),
    }
}

/// The files right in `dir` that `worktree` has with the same name and the same content.
fn the_same(worktree: &Path, dir: &Path) -> Vec<PathBuf> {
    // A real file, not a link to somewhere else, and none that takes long to compare.
    let small = |path: &Path| {
        let meta = path.symlink_metadata().ok()?;
        (meta.is_file() && meta.len() <= 1024 * 1024).then_some(meta.len())
    };
    let entries = std::fs::read_dir(worktree).into_iter().flatten().flatten();
    entries
        .map(|entry| (entry.path(), dir.join(entry.file_name())))
        .filter(|(job, yours)| {
            let sizes = (small(job), small(yours));
            sizes.0.is_some()
                && sizes.0 == sizes.1
                && std::fs::read(job)
                    .is_ok_and(|job| std::fs::read(yours).is_ok_and(|yours| job == yours))
        })
        .map(|(_, yours)| yours)
        .collect()
}

/// The end of a run or a recheck: what the job's commands could write stops being writable to
/// them. On Windows the job's worktree and build cache go back to the medium label, so a low
/// process (a later job's sandbox) can't change a finished job's work before you look at it; then
/// the job's temp dir goes. Your `write` folders keep their label. On Linux only the temp dir: the
/// rules lived in the helper's process.
///
/// A guard: [`Finish::close`] does it and says what failed; dropped unclosed (an error or a cancel
/// cut the run short) it does it all the same, quietly. The idiom is RAII: the cleanup belongs to
/// a value, so no early return (`?`) can skip it.
pub struct Finish {
    job: Option<(Sandbox, PathBuf, Option<PathBuf>)>,
}

impl Finish {
    pub fn new(sandbox: &Sandbox, worktree: &Path, cache: Option<PathBuf>) -> Self {
        Self {
            job: Some((sandbox.clone(), worktree.to_path_buf(), cache)),
        }
    }

    /// Does it now: what failed, one message each (the relabel first: it matters more).
    pub fn close(mut self) -> Vec<String> {
        self.job.take().map(finish).unwrap_or_default()
    }
}

impl Drop for Finish {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            let _ = finish(job);
        }
    }
}

/// Windows: `dir` and `cache` back to the medium label, best effort (a base worktree that couldn't
/// be removed). Nothing to do elsewhere.
pub fn unlabel(dir: &Path, cache: Option<&Path>) {
    let _ = (dir, cache);
    #[cfg(windows)]
    for dir in std::iter::once(dir).chain(cache).filter(|d| d.is_dir()) {
        let _ = windows::label_medium(dir);
    }
}

fn finish((sandbox, worktree, cache): (Sandbox, PathBuf, Option<PathBuf>)) -> Vec<String> {
    let mut failed = Vec::new();
    let _ = (&worktree, &cache);
    // Only the native sandbox labels anything; docker's container goes with its last handle.
    #[cfg(windows)]
    for dir in std::iter::once(worktree.as_path())
        .filter(|_| sandbox.mode == SandboxMode::Native)
        .chain(cache.as_deref())
        .filter(|d| d.is_dir())
    {
        if let Err(err) = windows::label_medium(dir) {
            failed.push(format!(
                "the job's worktree may still be writable by sandboxed commands: {err:#}; look at \
                 it before you apply it"
            ));
        }
    }
    let home = sandbox.home.as_ref().map(|home| home.root());
    for dir in std::iter::once(sandbox.tmp.as_path()).chain(home) {
        if let Err(err) = home::clear(dir) {
            failed.push(format!("{err:#}"));
        }
    }
    failed
}

/// Runs `ork __sandbox --probe` (with the policy, when given) and reads what it says.
pub fn run_probe(env: &Env, policy_file: Option<&Path>) -> anyhow::Result<Probe> {
    let mut command = std::process::Command::new(exe(env)?);
    command.arg("__sandbox");
    if let Some(file) = policy_file {
        command.arg("--policy").arg(file);
    }
    command.arg("--probe");
    let out = command.output().context("running the sandbox's probe")?;
    if !out.status.success() {
        bail!(
            "the sandbox's probe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    serde_json::from_slice(&out.stdout).with_context(|| {
        format!(
            "reading the sandbox's probe: {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

/// `ork __sandbox [--policy FILE] [--probe] [--held] [-- PROGRAM ARGS…]`, before anything else in `ork`
/// starts (no async runtime, one thread): runs the program restricted, and ends what it leaves. With `--held` it ends
/// all of it when its stdin closes. With `--probe` it prints what it could enforce as JSON. `--inside` is how it calls
/// itself on Linux: this one restricts itself and becomes the program.
pub fn helper_main(args: Vec<String>) -> ExitCode {
    let mut policy_file = None;
    let mut probe = false;
    let (mut held, mut inside) = (false, false);
    let mut rest = args.into_iter();
    let mut program: Vec<String> = Vec::new();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--policy" => policy_file = rest.next(),
            "--probe" => probe = true,
            "--held" => held = true,
            "--inside" => inside = true,
            "--" => {
                program = rest.collect();
                break;
            }
            other => {
                eprintln!("ork __sandbox: unexpected {other}");
                return ExitCode::from(125);
            }
        }
    }
    let policy = match &policy_file {
        Some(file) => match std::fs::read(file)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| serde_json::from_slice::<Policy>(&bytes).map_err(Into::into))
        {
            Ok(policy) => policy,
            Err(err) => {
                eprintln!("ork __sandbox: reading {file}: {err:#}");
                return ExitCode::from(125);
            }
        },
        // A bare probe: is there a sandbox at all (Landlock, Seatbelt)? The empty policy allows nothing;
        // it exits at once.
        None => Policy {
            network: true,
            ..Policy::default()
        },
    };
    if !probe && program.is_empty() {
        eprintln!("ork __sandbox: no program to run");
        return ExitCode::from(125);
    }
    // Linux's first one: this program again, by a name that holds also when `ork update` has replaced the file.
    #[cfg(target_os = "linux")]
    if !probe && !inside {
        let mut command = std::process::Command::new("/proc/self/exe");
        command.args(["__sandbox", "--inside"]);
        if let Some(file) = &policy_file {
            command.args(["--policy", file]);
        }
        command.arg("--").args(&program);
        return leftovers::supervise(command, held, "");
    }
    let _ = (held, inside);
    #[cfg(target_os = "macos")]
    if !probe {
        return supervised(&policy, held, &program);
    }
    enforce_and_run(&policy, probe, &program)
}

#[cfg(target_os = "linux")]
fn enforce_and_run(policy: &Policy, probe: bool, program: &[String]) -> ExitCode {
    let found = match linux::enforce(policy) {
        Ok(found) => found,
        Err(err) => {
            eprintln!("ork __sandbox: {err:#}");
            return ExitCode::from(125);
        }
    };
    if probe {
        let mut found = found;
        // With the rules on, a folder they let us write must at least list.
        if found.enforced != "none" {
            found.blocked = policy
                .write
                .iter()
                .filter(|dir| dir.is_dir())
                .filter(|dir| {
                    std::fs::read_dir(dir)
                        .is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied)
                })
                .cloned()
                .collect();
        }
        println!("{}", serde_json::to_string(&found).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    if found.enforced == "none" {
        eprintln!("ork __sandbox: Landlock is off in this kernel; nothing was run");
        return ExitCode::from(125);
    }
    use std::os::unix::process::CommandExt;
    let err = std::process::Command::new(&program[0])
        .args(&program[1..])
        .exec();
    eprintln!("ork __sandbox: starting {}: {err}", program[0]);
    ExitCode::from(127)
}

/// Windows: lower this process to the low integrity level, then run the program (std's
/// `Command` does the command line and `.cmd` files right) and pass its exit code on. Its std
/// handles are inherited; the runner's Job Object holds both, so a kill reaches them.
#[cfg(windows)]
fn enforce_and_run(_policy: &Policy, probe: bool, program: &[String]) -> ExitCode {
    if probe {
        let found = Probe {
            enforced: "partial".to_string(),
            abi: 0,
            missing: vec![
                "limits on reading (Windows: writes only)".to_string(),
                "the network (Windows)".to_string(),
            ],
            blocked: vec![],
        };
        println!("{}", serde_json::to_string(&found).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    if let Err(err) = windows::lower_self() {
        eprintln!("ork __sandbox: {err:#}");
        return ExitCode::from(125);
    }
    match std::process::Command::new(&program[0])
        .args(&program[1..])
        .status()
    {
        // The whole code, as Windows has it: ExitCode holds only a byte, and a code like 256
        // (or a crash's NTSTATUS) cut to its low byte could read as 0, a passed check.
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(err) => {
            eprintln!("ork __sandbox: starting {}: {err}", program[0]);
            ExitCode::from(127)
        }
    }
}

/// macOS: `sandbox-exec` applies the profile and becomes the program. The profile has a mark of this command's own.
#[cfg(target_os = "macos")]
fn supervised(policy: &Policy, held: bool, program: &[String]) -> ExitCode {
    let mut bytes = [0u8; 16];
    if let Err(err) = getrandom::fill(&mut bytes) {
        eprintln!("ork __sandbox: the system's random numbers: {err}");
        return ExitCode::from(125);
    }
    let mark = format!("ork.{:032x}", u128::from_ne_bytes(bytes));
    let profile = macos::profile(&macos::resolved(policy)) + &marks::allowing(&mark);
    leftovers::supervise(macos::command(&profile, program), held, &mark)
}

/// macOS, only for the probe: whether a profile holds here.
#[cfg(target_os = "macos")]
fn enforce_and_run(policy: &Policy, _probe: bool, _program: &[String]) -> ExitCode {
    let profile = macos::profile(&macos::resolved(policy));
    let refused = macos::try_out(&profile).err();
    let enforced = match (&refused, marks::there()) {
        (Some(_), _) => "none",
        (None, true) => "full",
        (None, false) => "partial",
    };
    let mut missing: Vec<String> = refused.into_iter().collect();
    if enforced == "partial" {
        missing.push(
            "ending what a command leaves running (macOS can't say which processes those are)"
                .into(),
        );
    }
    let found = Probe {
        enforced: enforced.to_string(),
        abi: 0,
        missing,
        blocked: vec![],
    };
    println!("{}", serde_json::to_string(&found).unwrap_or_default());
    ExitCode::SUCCESS
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn enforce_and_run(_policy: &Policy, _probe: bool, _program: &[String]) -> ExitCode {
    eprintln!("ork __sandbox: the native sandbox isn't available on this OS yet");
    ExitCode::from(125)
}
