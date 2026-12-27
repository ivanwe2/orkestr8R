//! Docker mode (v0.5 T04): each job gets one container, started before its first command and
//! removed when it ends; every command is an `exec` into it.
//!
//! - **One warm container, an `exec` per command.** Starting a container costs about 0.6 s on
//!   Docker Desktop, an `exec` about 0.25 s (measured 2026-12-09), and the container keeps what a
//!   command leaves for the next one (the build cache, a tool it installed).
//! - **What it sees** (the mounts): the job's worktree, read-write; the repo's `.git`, read-only
//!   (git in the worktree works, but the job can't rewrite its history, hooks or config, the way
//!   out T01 closes natively; no `GIT_DIR` is set, which would take over the git of every command,
//!   a test suite's own temp repos included: found dogfooding); the build cache (`CARGO_TARGET_DIR`) in a
//!   volume of the job's own (fast: a bind mount crosses into Docker Desktop's VM), on the repo's
//!   warm cache when it has one (a read-only layer under it: [`crate::warm`]); each
//!   `sandbox.cache` path in a named volume of the repo's, kept from one job to the next,
//!   written by setup and read-only to the job's commands (as your caches are natively: a job
//!   can't plant something in it for the next job to build); each `worktree.link` folder,
//!   read-only, where the link is. Nothing else of your machine.
//! - **Paths:** on Linux everything is at its own path, so a path in the output means the same
//!   inside and out, and the worktree's `.git` file leads to the repo. On Windows the worktree is
//!   at `/work/repo` and `.git` at `/ork/git`, and ork mounts a `.git` file of its own over the
//!   worktree's (read-only), naming `/ork/git/worktrees/<name>`: the one it has names a Windows path.
//!   The same path for every job, since the compiler's incremental cache is only good at the path it
//!   was made at: with the warm cache, a job's first lint and tests take 24 s so, 71 s otherwise.
//! - **Its user:** on Linux the commands run as you (your uid and gid), so what they write in the
//!   worktree is yours; rootless podman maps that itself (`--userns=keep-id`). On Windows, as
//!   root: Docker Desktop's file sharing makes the files yours anyway.
//! - **Nothing outlives its command.** Natively a command's process group (Job Object) goes with
//!   it; here each command runs under a small `sh` that, when the program ends, kills every
//!   process in the container but the init, the idle `tail` and itself (a job's commands run one
//!   at a time), then exits with the program's code. Killing `docker exec` leaves its process
//!   running inside (tested), so a command ork kills (a timeout, a cancel) gets the same sweep
//!   from outside.
//! - **Setup** (`worktree.setup`) runs in a container of its own with the network on (it
//!   downloads), sharing the worktree and the build cache volume; the job's container starts
//!   after, with the network as configured.
//! - **Removed** when the job ends, however it ends (dropping the last handle to its
//!   [`Container`]), by `ork discard`, and, when ork itself was killed, at the next job's start
//!   (a running plan's, where its checks run, is kept: [`crate::sandbox::is_live`]).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};

use crate::config::SandboxConfig;
use crate::env::Env;
use crate::warm::Seed;

/// The build cache inside (`CARGO_TARGET_DIR`).
pub const TARGET: &str = "/ork/target";
/// The warm cache's volume inside: under [`TARGET`] as its lower layer, and mounted here so the
/// engine knows it's in use.
const SEED: &str = "/ork/seed";
/// The worktree inside, on Windows.
const WORK: &str = "/work/repo";
/// The repo's `.git` inside, on Windows (on Linux it's at its own path).
const GIT_INSIDE: &str = "/ork/git";
/// A quick engine call: `version`, `ps`, `rm`.
const QUICK: Duration = Duration::from_secs(60);
/// Pulling an image, or starting a container that pulls one.
const PULL: Duration = Duration::from_secs(30 * 60);

/// Which of a job's containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The job's own: the model's commands and the checks.
    Job,
    /// `worktree.setup`'s, with the network on, before the job's.
    Setup,
    /// The base run's (a failing check run on the base commit), for its own worktree.
    Base,
}

impl Role {
    fn suffix(self) -> &'static str {
        match self {
            Role::Job => "",
            Role::Setup => "-setup",
            Role::Base => "-base",
        }
    }
}

/// What a container is made of. Paths are canonical.
#[derive(Debug, Clone)]
pub struct Inputs {
    pub config: SandboxConfig,
    pub repo: PathBuf,
    pub worktree: PathBuf,
    pub job: String,
    pub role: Role,
    /// The worktree's folder in the repo's `.git` (`.git/worktrees/<name>`): what the Windows
    /// layout's `.git` file names.
    pub git_dir: Option<PathBuf>,
    /// A folder of the job's for the files ork makes for the container (that `.git` file).
    pub scratch: PathBuf,
    /// `worktree.link` folders: the path in the worktree (with `/`) and the folder it points to.
    pub links: Vec<(String, PathBuf)>,
    /// Your `core.autocrlf`, for git inside (a Windows checkout has CRLF files).
    pub autocrlf: Option<String>,
    /// Linux: the commands run as this uid and gid.
    pub user: Option<(u32, u32)>,
    /// Rootless podman: `--userns=keep-id` (it maps your uid itself).
    pub keep_id: bool,
    /// The Windows layout inside ([`WORK`]); else each at its own path.
    pub windows: bool,
    /// The warm cache its build cache starts on.
    pub seed: Option<Seed>,
}

/// What [`start`] runs, worked out without running anything.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub name: String,
    pub image: String,
    /// The engine's arguments that start it.
    pub run: Vec<String>,
    /// The job's build cache volume: made first (labeled, so a leftover is found).
    pub volume: Option<String>,
    /// The warm cache's volume, when the job starts on one: `volume` is then a layer over it.
    pub seed: Option<String>,
    /// Host path → its path inside, the longest host path first.
    pub map: Vec<(PathBuf, String)>,
    /// Set inside for every command.
    pub env: Vec<(String, String)>,
    /// `-u` for every command.
    pub user: Option<String>,
    /// Made the user's, as root, once it's up (a new volume is root's).
    pub chown: Vec<String>,
    /// Windows: the `.git` file mounted over the worktree's: where it's written here, its text.
    pub git_file: Option<(PathBuf, String)>,
}

/// The container for `inputs`.
pub fn plan(inputs: &Inputs) -> anyhow::Result<Plan> {
    let image = inputs
        .config
        .image
        .clone()
        .context("sandbox.mode docker needs sandbox.image")?;
    let key = crate::queue::repo_key(&inputs.repo);
    let job_name = format!("ork-{key}-{}", inputs.job);
    let name = format!("{job_name}{}", inputs.role.suffix());
    let common = inputs.repo.join(".git");
    let (worktree_in, git_in) = if inputs.windows {
        (WORK.to_string(), GIT_INSIDE.to_string())
    } else {
        (slash(&inputs.worktree), slash(&common))
    };
    let mut map = vec![
        (inputs.worktree.clone(), worktree_in.clone()),
        (common.clone(), git_in.clone()),
    ];
    map.sort_by_key(|(host, _)| std::cmp::Reverse(host.as_os_str().len()));

    let mut run: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--rm".into(),
        "--init".into(),
        "--name".into(),
        name.clone(),
        "--label".into(),
        format!("ork.repo={key}"),
        "--label".into(),
        format!("ork.job={}", inputs.job),
    ];
    if inputs.role != Role::Setup && !inputs.config.network {
        run.extend(["--network".into(), "none".into()]);
    }
    // Nothing in there gets more rights than it starts with: with an image's `sudo` a command could leave files of root's in
    // your worktree. Setup's commands are your config's, and may install things.
    if inputs.role != Role::Setup {
        run.extend(["--security-opt".into(), "no-new-privileges".into()]);
    }
    if inputs.keep_id {
        run.push("--userns=keep-id".into());
    }
    let mut mount = |spec: String| run.extend(["--mount".into(), spec]);
    mount(bind(&inputs.worktree, &worktree_in, false));
    mount(bind(&common, &git_in, true));
    // The job's build cache: one volume for its setup and its own container; the base run's is
    // anonymous, gone with it, unless it's a layer over the warm cache (that one needs a name).
    let volume = match inputs.role {
        Role::Base => inputs.seed.is_some().then(|| format!("{name}-target")),
        Role::Job | Role::Setup => Some(format!("{job_name}-target")),
    };
    let seed = inputs
        .seed
        .as_ref()
        .map(|seed| seed_volume(&key, &seed.key));
    if let Some(seed) = &seed {
        mount(format!(
            "type=volume,{},{},readonly",
            csv("src", seed),
            csv("dst", SEED)
        ));
    }
    mount(match &volume {
        Some(volume) => format!("type=volume,{},{}", csv("src", volume), csv("dst", TARGET)),
        None => format!("type=volume,{}", csv("dst", TARGET)),
    });
    // Writable only by setup, whose commands are your config's, not the model's.
    for path in &inputs.config.cache {
        let mut spec = format!(
            "type=volume,{},{}",
            csv("src", &cache_volume(&key, path)),
            csv("dst", path)
        );
        if inputs.role != Role::Setup {
            spec.push_str(",readonly");
        }
        mount(spec);
    }
    // Docker follows the link when it places the mount (tested on Windows, where a junction shows
    // as a link to `/mnt/host/…`), so reading through the link reads the folder.
    for (path, folder) in &inputs.links {
        mount(bind(folder, &format!("{worktree_in}/{path}"), true));
    }
    // Windows: the worktree's `.git` file names a Windows path; one of ork's goes over it.
    let git_file = match (inputs.windows, inputs.git_dir.as_deref()) {
        (true, Some(dir)) => inside(&map, dir).map(|dir| {
            let file = inputs
                .scratch
                .join(format!("container{}.git", inputs.role.suffix()));
            (file, format!("gitdir: {dir}\n"))
        }),
        _ => None,
    };
    if let Some((file, _)) = &git_file {
        mount(bind(file, &format!("{worktree_in}/.git"), true));
    }
    run.push(image.clone());
    run.extend(["tail".into(), "-f".into(), "/dev/null".into()]);

    let mut env: Vec<(String, String)> = crate::process::runner::SET
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    for name in ["TMPDIR", "TEMP", "TMP"] {
        env.push((name.into(), "/tmp".into()));
    }
    env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    // Your `core.autocrlf`, as your git has it outside (a Windows checkout has CRLF files): git
    // config for every command in there, as natively. Nothing else of git's: a `GIT_DIR` would
    // take over every command's git, a test suite's own repos included.
    if let Some(autocrlf) = &inputs.autocrlf {
        env.push(("GIT_CONFIG_COUNT".into(), "1".into()));
        env.push(("GIT_CONFIG_KEY_0".into(), "core.autocrlf".into()));
        env.push(("GIT_CONFIG_VALUE_0".into(), autocrlf.clone()));
    }
    env.push(("CARGO_TARGET_DIR".into(), TARGET.into()));
    // The job's code before a copy of the project that the image or an environment has, as natively
    // (src/packages.rs). Not for `worktree.setup`, which installs.
    if inputs.role != Role::Setup {
        let folders: Vec<String> = crate::packages::source_folders(&inputs.worktree)
            .iter()
            .filter_map(|folder| inside(&map, folder))
            .collect();
        if !folders.is_empty() {
            env.push(("PYTHONPATH".into(), folders.join(":")));
        }
        if inputs
            .links
            .iter()
            .any(|(path, _)| path.ends_with("node_modules"))
        {
            env.push(("pnpm_config_verify_deps_before_run".into(), "false".into()));
        }
    }

    let user = match (inputs.keep_id, inputs.user) {
        (false, Some((uid, gid))) if uid != 0 => Some(format!("{uid}:{gid}")),
        _ => None,
    };
    let mut chown = Vec::new();
    if user.is_some() || inputs.keep_id {
        // Not root: a home it can write (npm, git and cargo look there).
        env.push(("HOME".into(), "/tmp".into()));
    }
    if user.is_some() {
        chown.push(TARGET.to_string());
        if inputs.role == Role::Setup {
            chown.extend(inputs.config.cache.iter().cloned());
        }
    }
    Ok(Plan {
        name,
        image,
        run,
        volume,
        seed,
        map,
        env,
        user,
        chown,
        git_file,
    })
}

/// Kills every process in the container but PID 1 (the init), `idle` (what it runs) and the shell
/// running this: builtins only, so it starts nothing it would have to spare.
pub fn sweep(idle: &str) -> String {
    format!(
        "for p in /proc/[0-9]*; do i=${{p#/proc/}}; case $i in 1|{idle}|$$) ;; \
         *) kill -9 $i 2>/dev/null ;; esac; done"
    )
}

impl Plan {
    /// The engine's arguments that run `argv` in `cwd` (a host path in the worktree) inside,
    /// under a shell that sweeps up after it (`idle`: the container's idle process).
    pub fn exec_args(
        &self,
        cwd: &Path,
        argv: &[String],
        idle: &str,
    ) -> anyhow::Result<Vec<String>> {
        let dir = inside(&self.map, cwd).with_context(|| {
            format!(
                "{} isn't in the job's container (only its worktree is)",
                cwd.display()
            )
        })?;
        let mut args = vec!["exec".to_string(), "-w".into(), dir];
        if let Some(user) = &self.user {
            args.extend(["-u".into(), user.clone()]);
        }
        for (name, value) in &self.env {
            args.extend(["-e".into(), format!("{name}={value}")]);
        }
        args.push(self.name.clone());
        // `sh -c SCRIPT sh PROGRAM ARGS…`: the program is "$@", quoted by nobody (no shell
        // parses it); its exit code is passed on.
        let script = format!("\"$@\"; c=$?; {}; exit $c", sweep(idle));
        args.extend(["sh".into(), "-c".into(), script, "sh".into()]);
        args.extend(argv.iter().cloned());
        Ok(args)
    }
}

/// The path inside for `host`, when it's in a mounted folder.
fn inside(map: &[(PathBuf, String)], host: &Path) -> Option<String> {
    map.iter().find_map(|(prefix, inside)| {
        let rest = host.strip_prefix(prefix).ok()?;
        let mut path = inside.clone();
        for part in rest.components() {
            path.push('/');
            path.push_str(&part.as_os_str().to_string_lossy());
        }
        Some(path)
    })
}

/// A path with `/` (Linux paths already are).
fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn bind(host: &Path, inside: &str, readonly: bool) -> String {
    let mut spec = format!(
        "type=bind,{},{}",
        csv("src", &host.display().to_string()),
        csv("dst", inside)
    );
    if readonly {
        spec.push_str(",readonly");
    }
    spec
}

/// One `key=value` field of `--mount`, which is CSV: quoted when it holds a comma or a quote.
fn csv(key: &str, value: &str) -> String {
    let field = format!("{key}={value}");
    if field.contains([',', '"']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field
    }
}

/// The named volume for a `sandbox.cache` path of the repo `key`: one repo's jobs share it,
/// another repo's never do.
pub fn cache_volume(key: &str, path: &str) -> String {
    let hash = Sha256::digest(path.as_bytes());
    let hex: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("ork-cache-{key}-{hex}")
}

/// The volume of the repo `key`'s warm cache `seed`: the build cache volume of its "job".
fn seed_volume(key: &str, seed: &str) -> String {
    format!("ork-{key}-{}-target", crate::warm::job(seed))
}

/// The volume that takes a job's own writes, when its build cache `volume` is a layer over the warm
/// one.
fn upper_volume(volume: &str) -> String {
    format!("{}-upper", volume.trim_end_matches("-target"))
}

/// A started container. Dropping the last handle removes it (and its build cache volume, for the
/// job's own), so no early return can leave one running.
#[derive(Debug)]
pub struct Container {
    pub engine: PathBuf,
    pub plan: Plan,
    inputs: Inputs,
    /// Your environment, for the engine's own CLI (its context, its socket): not the commands',
    /// which get only the plan's.
    env: Env,
    /// The pid of what the init runs (`tail`): the one process a sweep spares.
    idle: String,
    /// Why it couldn't start on the warm cache it was given: its build cache is empty.
    pub cold: Option<String>,
}

impl Container {
    pub fn name(&self) -> &str {
        &self.plan.name
    }

    /// The worktree's path inside.
    pub fn worktree(&self) -> String {
        inside(&self.plan.map, &self.inputs.worktree).unwrap_or_default()
    }

    /// The engine's arguments that run `argv` in `cwd` (in the worktree) inside.
    pub fn exec_args(&self, cwd: &Path, argv: &[String]) -> anyhow::Result<Vec<String>> {
        let cwd = dunce::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        self.plan.exec_args(&cwd, argv, &self.idle)
    }

    /// Your environment, for running the engine.
    pub fn engine_env(&self) -> &Env {
        &self.env
    }

    /// Kills every process inside but the init and the idle one, as root: what a killed command
    /// (and its sweeping shell) left running.
    pub fn sweep(&self) {
        let _ = engine_run(
            &self.engine,
            &self.env,
            &[
                "exec",
                "-u",
                "0",
                &self.plan.name,
                "sh",
                "-c",
                &sweep(&self.idle),
            ],
            QUICK,
        );
    }

    /// The time inside, in seconds.
    pub fn clock(&self) -> anyhow::Result<u64> {
        let out = self.ask(&["date", "+%s"])?;
        out.trim()
            .parse()
            .with_context(|| format!("the container's clock says {:?}", out.trim()))
    }

    /// How big its build cache is, in MB; 0 when the image can't say.
    pub fn cache_mb(&self) -> u64 {
        self.ask(&["du", "-sm", TARGET])
            .ok()
            .and_then(|out| out.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    }

    /// What a command of ork's own prints inside.
    fn ask(&self, argv: &[&str]) -> anyhow::Result<String> {
        let args = [&["exec", self.name()], argv].concat();
        let out = engine_run(&self.engine, &self.env, &args, QUICK)?;
        if !out.status.success() {
            bail!("{} in the container: {}", argv[0], last_line(&out.stderr));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// A container like this one for another worktree: the base run's.
    pub fn sibling(&self, worktree: &Path) -> anyhow::Result<Container> {
        let worktree = dunce::canonicalize(worktree)
            .with_context(|| format!("finding {}", worktree.display()))?;
        let inputs = Inputs {
            git_dir: crate::git::worktree_git_dir(&self.inputs.repo.join(".git"), &worktree),
            worktree,
            role: Role::Base,
            ..self.inputs.clone()
        };
        launch(&self.engine, &self.env, inputs)
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = engine_run(
            &self.engine,
            &self.env,
            &["rm", "-f", "-v", &self.plan.name],
            QUICK,
        );
        // The job's build cache goes with the job's container; setup's container shares it.
        if self.inputs.role != Role::Setup {
            remove_cache(&self.engine, &self.env, &self.plan);
        }
    }
}

/// Removes a container's build cache volume, and the layer that took its writes.
fn remove_cache(engine: &Path, env: &Env, plan: &Plan) {
    if let Some(volume) = &plan.volume {
        let upper = upper_volume(volume);
        for volume in [volume, &upper] {
            let _ = engine_run(engine, env, &["volume", "rm", "-f", volume], QUICK);
        }
    }
}

/// Sweeps the container when dropped armed: a command that timed out, was cancelled, or whose
/// run was dropped. Killing `docker exec` alone leaves it running inside.
pub struct ExecGuard {
    container: Arc<Container>,
    armed: bool,
}

impl ExecGuard {
    pub fn new(container: Arc<Container>) -> Self {
        Self {
            container,
            armed: true,
        }
    }

    /// The command ended by itself: its shell swept up.
    pub fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for ExecGuard {
    fn drop(&mut self) {
        if self.armed {
            self.container.sweep();
        }
    }
}

/// `sandbox.engine`, or the first of docker and podman on `PATH`.
pub fn engine(config: &SandboxConfig, env: &Env) -> anyhow::Result<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_default();
    match &config.engine {
        Some(name) => crate::process::find(name, env, &cwd)
            .with_context(|| format!("sandbox.engine {name} isn't on PATH")),
        None => ["docker", "podman"]
            .iter()
            .find_map(|name| crate::process::find(name, env, &cwd))
            .context("sandbox.mode docker needs docker or podman on PATH, and neither is"),
    }
}

fn engine_name(engine: &Path) -> String {
    engine
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "docker".into())
}

/// What `ork doctor` says: the engine answers, the image is here (or not yet), without pulling.
pub fn status(config: &SandboxConfig, env: &Env) -> anyhow::Result<(String, bool)> {
    let engine = engine(config, env)?;
    let name = engine_name(&engine);
    let version = engine_run(&engine, env, &["version"], QUICK)?;
    if !version.status.success() {
        bail!(
            "{name} doesn't answer: start Docker Desktop, or the {name} service ({})",
            last_line(&version.stderr)
        );
    }
    let image = config
        .image
        .as_deref()
        .context("sandbox.mode docker needs sandbox.image")?;
    let here = engine_run(&engine, env, &["image", "inspect", image], QUICK)?
        .status
        .success();
    Ok((name, here))
}

/// Can a job's container start? The engine answers and the image is here: pulled now when it
/// isn't, so a job doesn't wait for it.
pub fn check(config: &SandboxConfig, env: &Env) -> anyhow::Result<()> {
    let (_, here) = status(config, env)?;
    if !here {
        let engine = engine(config, env)?;
        let image = config.image.as_deref().unwrap_or_default();
        let pulled = engine_run(&engine, env, &["pull", image], PULL)?;
        if !pulled.status.success() {
            bail!(
                "can't pull sandbox.image {image}: {}",
                last_line(&pulled.stderr)
            );
        }
    }
    Ok(())
}

/// Starts the `role` container for a job. First removes the containers and volumes of this
/// repo's jobs that aren't running (`live` says which are): what a killed ork left.
#[allow(clippy::too_many_arguments)]
pub fn start(
    config: &SandboxConfig,
    env: &Env,
    repo: &Path,
    worktree: &Path,
    job: &str,
    role: Role,
    links: &[(String, PathBuf)],
    scratch: &Path,
    seed: Option<Seed>,
    live: &dyn Fn(&str) -> bool,
) -> anyhow::Result<Container> {
    let engine = engine(config, env)?;
    let repo = dunce::canonicalize(repo).with_context(|| format!("finding {}", repo.display()))?;
    let worktree =
        dunce::canonicalize(worktree).with_context(|| format!("finding {}", worktree.display()))?;
    let common = repo.join(".git");
    if !common.is_dir() {
        bail!(
            "sandbox.mode docker needs the repo's .git folder at {}",
            common.display()
        );
    }
    remove_stale(&engine, env, &crate::queue::repo_key(&repo), live);
    let autocrlf = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["config", "--get", "core.autocrlf"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|value| !value.is_empty());
    let (user, keep_id) = user_for(&engine, env, &worktree);
    let links = links
        .iter()
        .filter_map(|(path, folder)| Some((path.clone(), dunce::canonicalize(folder).ok()?)))
        .collect();
    let inputs = Inputs {
        config: config.clone(),
        git_dir: crate::git::worktree_git_dir(&common, &worktree),
        scratch: scratch.to_path_buf(),
        repo,
        worktree,
        job: job.to_string(),
        role,
        links,
        autocrlf,
        user,
        keep_id,
        windows: cfg!(windows),
        seed,
    };
    launch(&engine, env, inputs)
}

/// Linux: the commands run as you (the worktree's owner: ork made it). Rootless podman maps your
/// uid itself (`keep_id`). Elsewhere, as the image's user.
fn user_for(engine: &Path, env: &Env, worktree: &Path) -> (Option<(u32, u32)>, bool) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if engine_name(engine) == "podman" {
            let rootless = engine_run(
                engine,
                env,
                &["info", "--format", "{{.Host.Security.Rootless}}"],
                QUICK,
            )
            .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "true")
            .unwrap_or(false);
            if rootless {
                return (None, true);
            }
        }
        let user = std::fs::metadata(worktree)
            .ok()
            .map(|meta| (meta.uid(), meta.gid()));
        (user, false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (engine, env, worktree);
        (None, false)
    }
}

/// Starts the container: on the warm cache when it's given one, else (or when that can't be done)
/// with an empty build cache. Only a container that wouldn't start cold either is an error.
fn launch(engine: &Path, env: &Env, inputs: Inputs) -> anyhow::Result<Container> {
    if inputs.seed.is_none() {
        return launch_one(engine, env, inputs);
    }
    let cold = Inputs {
        seed: None,
        ..inputs.clone()
    };
    let plan = plan(&inputs)?;
    launch_one(engine, env, inputs).or_else(|why| {
        // What the try left: its volumes can't be started on.
        let _ = engine_run(engine, env, &["rm", "-f", "-v", &plan.name], QUICK);
        remove_cache(engine, env, &plan);
        let mut container = launch_one(engine, env, cold)?;
        container.cold = Some(format!("{why:#}"));
        Ok(container)
    })
}

/// Makes the job's build cache a layer over the warm one: reads fall through to `seed`, writes go to
/// a volume of the job's own (overlayfs, mounted by the engine when the container starts).
fn layer(
    engine: &Path,
    env: &Env,
    inputs: &Inputs,
    plan: &Plan,
    volume: &str,
    seed: &str,
) -> anyhow::Result<()> {
    if !volume_exists(engine, env, seed) {
        bail!("the warm cache's volume {seed} is gone");
    }
    let upper = upper_volume(volume);
    make_volume(engine, env, inputs, &upper, &[])?;
    // overlayfs wants two folders on one filesystem: the layer, and a work folder of its own.
    let args = [
        "run",
        "--rm",
        "--network",
        "none",
        "--mount",
        &format!("type=volume,src={upper},dst=/upper"),
        &plan.image,
        "mkdir",
        "-p",
        "/upper/layer",
        "/upper/work",
    ];
    let made = engine_run(engine, env, &args, PULL)?;
    if !made.status.success() {
        bail!("making its layer: {}", last_line(&made.stderr));
    }
    let at = |volume: &str| -> anyhow::Result<String> {
        let args = ["volume", "inspect", "--format", "{{.Mountpoint}}", volume];
        let out = engine_run(engine, env, &args, QUICK)?;
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        // The options are one list with commas, and a lower layer's paths are split at colons.
        if !path.starts_with('/') || path.contains([',', ':']) {
            bail!("the engine keeps {volume} at {path:?}");
        }
        Ok(path)
    };
    let (seed, upper) = (at(seed)?, at(&upper)?);
    let layers = format!("o=lowerdir={seed},upperdir={upper}/layer,workdir={upper}/work");
    let options = ["type=overlay", "device=overlay", &layers];
    make_volume(engine, env, inputs, volume, &options)
}

fn volume_exists(engine: &Path, env: &Env, volume: &str) -> bool {
    engine_run(engine, env, &["volume", "inspect", volume], QUICK)
        .is_ok_and(|out| out.status.success())
}

/// Whether the finished seed `job` of `repo` still has its volume (`docker volume prune` takes it).
pub fn has_seed(config: &crate::config::OrkConfig, env: &Env, repo: &Path, job: &str) -> bool {
    let volume = format!("ork-{}-{job}-target", crate::queue::repo_key(repo));
    engine(&config.sandbox, env).is_ok_and(|engine| volume_exists(&engine, env, &volume))
}

/// Makes a volume of the job's, labeled so a leftover is found; one that's there is left as it is.
fn make_volume(
    engine: &Path,
    env: &Env,
    inputs: &Inputs,
    volume: &str,
    options: &[&str],
) -> anyhow::Result<()> {
    let labels = [
        format!("ork.repo={}", crate::queue::repo_key(&inputs.repo)),
        format!("ork.job={}", inputs.job),
    ];
    let mut args = vec!["volume", "create"];
    args.extend(labels.iter().flat_map(|label| ["--label", label]));
    args.extend(options.iter().flat_map(|option| ["--opt", option]));
    args.push(volume);
    let made = engine_run(engine, env, &args, QUICK)?;
    if !made.status.success() {
        bail!(
            "making the build cache volume {volume}: {}",
            last_line(&made.stderr)
        );
    }
    Ok(())
}

fn launch_one(engine: &Path, env: &Env, inputs: Inputs) -> anyhow::Result<Container> {
    let plan = plan(&inputs)?;
    if let Some((file, text)) = &plan.git_file {
        std::fs::write(file, text).with_context(|| format!("writing {}", file.display()))?;
    }
    // A build cache that's there already is the setup container's, or a stopped plan's: its layer
    // is made and its sources are dated.
    let mut on_new_layer = false;
    match (&plan.volume, &plan.seed) {
        (Some(volume), Some(seed)) if !volume_exists(engine, env, volume) => {
            layer(engine, env, &inputs, &plan, volume, seed)?;
            on_new_layer = true;
        }
        (Some(volume), _) => make_volume(engine, env, &inputs, volume, &[])?,
        (None, _) => {}
    }
    let args: Vec<&str> = plan.run.iter().map(String::as_str).collect();
    let mut started = engine_run(engine, env, &args, PULL)?;
    // Its own name taken: a container a killed process left, of a job or plan that's still live
    // (a plan resumed with `ork plan run --resume`), so the stale sweep kept it. It's ours: replace
    // it.
    if !started.status.success()
        && String::from_utf8_lossy(&started.stderr).contains("already in use")
    {
        let _ = engine_run(engine, env, &["rm", "-f", &plan.name], QUICK);
        started = engine_run(engine, env, &args, PULL)?;
    }
    if !started.status.success() {
        bail!(
            "starting the job's container ({}): {}",
            plan.image,
            last_line(&started.stderr)
        );
    }
    // From here an error drops `container`, which removes it.
    let mut container = Container {
        engine: engine.to_path_buf(),
        plan,
        inputs,
        env: env.clone(),
        idle: String::new(),
        cold: None,
    };
    // The idle process: the init's one child, before any command runs (field 4 of a process's
    // `stat` is its parent's pid).
    let found = engine_run(
        engine,
        env,
        &[
            "exec",
            container.name(),
            "sh",
            "-c",
            "for s in /proc/[0-9]*/stat; do read -r l < $s; set -- $l; \
             [ \"$4\" = 1 ] && echo $1; done; true",
        ],
        QUICK,
    )?;
    container.idle = String::from_utf8_lossy(&found.stdout)
        .lines()
        .map(str::trim)
        .find(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
        .context("the job's container has no idle process to keep (does the image have sh?)")?
        .to_string();
    if !container.plan.chown.is_empty() {
        let owner = container.plan.user.clone().unwrap_or_default();
        let mut args = vec!["exec", "-u", "0", container.name(), "chown", &owner];
        args.extend(container.plan.chown.iter().map(String::as_str));
        // Best effort: a cache folder that isn't there yet is made by its tool, as the user.
        let _ = engine_run(engine, env, &args, QUICK);
    }
    // Before any command: every source newer than all of the seed (crate::warm says why). By the
    // latest of the clocks: yours, the container's now, and the container's when the seed was done.
    if on_new_layer && let Some(seed) = &container.inputs.seed {
        let inside = UNIX_EPOCH + Duration::from_secs(container.clock()?.max(seed.clock));
        crate::warm::freshen(&container.inputs.worktree, inside.max(SystemTime::now()))?;
    }
    Ok(container)
}

/// Removes this repo's containers and volumes whose job isn't running.
fn remove_stale(engine: &Path, env: &Env, key: &str, live: &dyn Fn(&str) -> bool) {
    let prefix = format!("ork-{key}-");
    let job_of = |name: &str| -> Option<String> {
        let rest = name.strip_prefix(&prefix)?;
        // `<job>`, `<job>-base`, `<job>-target`, `<job>-base-upper`…
        let less = |rest: &'_ str, of: [&str; 2]| {
            of.iter()
                .find_map(|suffix| rest.strip_suffix(suffix))
                .unwrap_or(rest)
                .to_string()
        };
        let rest = less(rest, ["-target", "-upper"]);
        Some(less(&rest, ["-setup", "-base"]))
    };
    let filter = format!("label=ork.repo={key}");
    let listed = |args: &[&str]| -> Vec<String> {
        engine_run(engine, env, args, QUICK)
            .map(|out| {
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(|line| line.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    for name in listed(&["ps", "-a", "--filter", &filter, "--format", "{{.Names}}"]) {
        if job_of(&name).is_some_and(|job| !live(&job)) {
            let _ = engine_run(engine, env, &["rm", "-f", "-v", &name], QUICK);
        }
    }
    for name in listed(&["volume", "ls", "--filter", &filter, "--format", "{{.Name}}"]) {
        if job_of(&name).is_some_and(|job| !live(&job)) {
            let _ = engine_run(engine, env, &["volume", "rm", "-f", &name], QUICK);
        }
    }
}

/// `ork discard`: the job's containers and its build cache volume, if any are left.
pub fn remove_job(config: &SandboxConfig, env: &Env, repo: &Path, job: &str) {
    let Ok(engine) = engine(config, env) else {
        return;
    };
    let name = format!("ork-{}-{job}", crate::queue::repo_key(repo));
    for role in [Role::Job, Role::Setup, Role::Base] {
        let container = format!("{name}{}", role.suffix());
        let _ = engine_run(&engine, env, &["rm", "-f", "-v", &container], QUICK);
    }
    // A layer before the volume that takes its writes.
    for volume in ["-target", "-upper", "-base-target", "-base-upper"] {
        let volume = format!("{name}{volume}");
        let _ = engine_run(&engine, env, &["volume", "rm", "-f", &volume], QUICK);
    }
}

/// Runs the engine to the end, or until `timeout` (killed: an error).
fn engine_run(
    engine: &Path,
    env: &Env,
    args: &[&str],
    timeout: Duration,
) -> anyhow::Result<Output> {
    let mut child = Command::new(engine)
        .args(args)
        .env_clear()
        .envs(env.iter())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {}", engine.display()))?;
    // Both pipes read while it runs: a full one would block it.
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let began = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if began.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "{} {}: no answer in {} s",
                engine_name(engine),
                args.first().unwrap_or(&""),
                timeout.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

fn last_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no output")
        .trim()
        .to_string()
}
