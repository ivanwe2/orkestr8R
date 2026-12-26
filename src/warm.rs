//! The warm build cache (v0.7 T05): each job starts from a build of your code instead of from
//! nothing. `worktree.warm`'s commands run once, on your HEAD, in a container like a job's; what
//! they leave in the build cache is the **seed**, and every container starts on it (docker mode).
//!
//! - **What a build tool trusts, and how it goes wrong.** Cargo doesn't compare contents: an output
//!   newer than its source is taken as built from it. So with a cache shared between worktrees, a
//!   job's edit made before another's build looks built already, and its check tests someone else's
//!   code (#83). Here a job's sources are all made newer than anything in the seed ([`freshen`]):
//!   cargo rebuilds the repo's own crates and trusts the seed only for the dependencies, which it
//!   knows by version. The compiler's incremental cache makes that rebuild short, and it goes by
//!   content, so an old one can't lie.
//! - **Shared, not copied, and still nobody else's to change.** The seed is a read-only layer under
//!   each job's own (overlayfs: how an image sits under its containers). A job's writes land in its
//!   own layer, which goes with it. A copy would do too, but it writes 2 GB per job, more than the
//!   build it saves (measured 2026-12-22, docs/decisions.md).
//! - **Only your code fills it.** A build runs code (build scripts, macros), and what it leaves is
//!   what the next job runs. So the seed is built from your HEAD, never from a job's branch or a
//!   plan's: a model could plant something there for every later job.
//! - **One build per key.** The key is a hash of the commands, the image, and the lock, manifest and
//!   toolchain files at the repo's root. The first job with a new key builds it, holding a file lock
//!   that the others wait for. Code that has moved on since is no reason to build again: the seed is
//!   only a start.
//! - **Cleaning up is the stale sweep's** (`container::remove_stale`). A seed is a "job" called
//!   `seed-<key>`, live while it's being built or has its file here. A new key deletes the other
//!   keys' files; the next container's start removes their volumes, once no container is on them
//!   (Docker refuses to remove a volume in use, and each job mounts the seed it's on).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::checks::CheckRunner;
use crate::config::{OrkConfig, SandboxMode};
use crate::env::Env;
use crate::events::{EventSink, OrkEvent};
use crate::git::Git;
use crate::process::{CommandPolicy, ProcessRunner};

/// Part of the key: a seed from an ork that lays containers out in another way is no use.
const LAYOUT: &str = "1";
/// How often a job looks whether the seed another one builds is there.
const LOOK: Duration = Duration::from_millis(500);

/// How long a build that failed isn't tried again from the same commit: it may have been the network.
const FAILED_FOR: chrono::Duration = chrono::Duration::hours(1);

/// A seed, as a container starts on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seed {
    pub key: String,
    /// The container's clock, in seconds, once nothing in the seed could be newer.
    pub clock: u64,
}

/// `.ork/warm/seed-<key>.json`: a finished seed, or the build that failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub key: String,
    /// The commit of yours it was built from.
    pub commit: String,
    pub built_at: DateTime<Utc>,
    pub seconds: f64,
    #[serde(default)]
    pub size_mb: u64,
    #[serde(default)]
    pub clock: u64,
    /// Why it couldn't be built. It's tried again once your HEAD has moved, or after an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

impl Record {
    fn seed(&self) -> Option<Seed> {
        self.failed.is_none().then(|| Seed {
            key: self.key.clone(),
            clock: self.clock,
        })
    }
}

/// The seed's "job": its container's and its volume's name come from it, as a job's do.
pub fn job(key: &str) -> String {
    format!("seed-{key}")
}

fn dir(root: &Path) -> PathBuf {
    root.join(".ork").join("warm")
}

fn record_file(root: &Path, job: &str) -> PathBuf {
    dir(root).join(format!("{job}.json"))
}

fn read(file: &Path) -> Option<Record> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

/// The repo's finished seeds and failed builds, newest first (`ork doctor`).
pub fn records(root: &Path) -> Vec<Record> {
    let mut found: Vec<Record> = std::fs::read_dir(dir(root))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| read(&entry.path()))
        .collect();
    found.sort_by_key(|record| std::cmp::Reverse(record.built_at));
    found
}

/// Whether `job` is a seed that's finished, or being built now (its lock is held): the stale sweep
/// leaves it alone. `None` when it isn't a seed's name at all.
pub fn is_live(root: &Path, job: &str) -> Option<bool> {
    job.strip_prefix("seed-")?;
    let finished = read(&record_file(root, job)).is_some_and(|record| record.failed.is_none());
    let building = || {
        std::fs::File::open(dir(root).join(format!("{job}.lock")))
            .is_ok_and(|file| file.try_lock().is_err())
    };
    Some(finished || building())
}

/// The seed a job's containers start on: written by [`ensure`] in the job's folder, read by each
/// container's start.
pub fn of_job(job_dir: &Path) -> Option<Seed> {
    serde_json::from_str(&std::fs::read_to_string(job_dir.join("warm.json")).ok()?).ok()
}

/// Gives the job (or plan) in `job_dir` its seed, building it first when this repo has none for its
/// key. A job never fails for want of one: whatever goes wrong is a `warm_failed` warning, and it
/// starts cold. An error is only a cancel.
pub async fn ensure(
    config: &OrkConfig,
    env: &Env,
    root: &Path,
    job_dir: &Path,
    events: &dyn EventSink,
    cancel: &CancellationToken,
) -> anyhow::Result<()> {
    let _ = std::fs::remove_file(job_dir.join("warm.json"));
    let cold = |message: String| {
        events.emit(&OrkEvent::Warning {
            code: "warm_failed".into(),
            message: format!("starting without the warm build cache: {message}"),
        });
    };
    if config.worktree.warm.is_empty() {
        forget_others(root, None);
        return Ok(());
    }
    if config.sandbox.mode != SandboxMode::Docker {
        cold("worktree.warm works in docker mode only (sandbox.mode)".into());
        return Ok(());
    }
    match get(config, env, root, events, cancel).await {
        Ok(seed) => {
            let text = serde_json::to_vec_pretty(&seed)?;
            std::fs::write(job_dir.join("warm.json"), text).context("writing warm.json")?;
        }
        Err(err) if cancel.is_cancelled() => return Err(err),
        Err(err) => cold(format!("{err:#}")),
    }
    Ok(())
}

/// The seed for your HEAD: the one that's there, or a new one.
async fn get(
    config: &OrkConfig,
    env: &Env,
    root: &Path,
    events: &dyn EventSink,
    cancel: &CancellationToken,
) -> anyhow::Result<Seed> {
    let began = Instant::now();
    let git = Git::new(ProcessRunner::new(env.clone()));
    let head = git.head_sha(root).await?;
    let tree = git.run(root, &["ls-tree", &head]).await?;
    let image = config.sandbox.image.as_deref().unwrap_or_default();
    let key = key(&config.worktree.setup, &config.worktree.warm, image, &tree);
    let say = |status: &str| {
        events.emit(&OrkEvent::Warm {
            key: key.clone(),
            status: status.into(),
            seconds: (began.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        });
    };

    let job = job(&key);
    std::fs::create_dir_all(dir(root)).context("creating .ork/warm")?;
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir(root).join(format!("{job}.lock")))
        .context("creating the seed's lock")?;
    let mut waited = false;
    while lock.try_lock().is_err() {
        if !waited {
            say("waiting");
        }
        waited = true;
        tokio::select! {
            _ = cancel.cancelled() => anyhow::bail!("cancelled"),
            _ = tokio::time::sleep(LOOK) => {}
        }
    }
    // Ours now, until `lock` is dropped. Whoever had it may have built what we need.
    let file = record_file(root, &job);
    if let Some(record) = read(&file) {
        match (&record.failed, record.seed()) {
            (Some(why), _)
                if record.commit == head && Utc::now() - record.built_at < FAILED_FOR =>
            {
                anyhow::bail!("it couldn't be built from this commit: {why}")
            }
            (None, Some(seed)) if crate::sandbox::container::has_seed(config, env, root, &job) => {
                say("reused");
                return Ok(seed);
            }
            // Its volume is gone (`docker volume prune`), or it failed a while or a commit ago.
            _ => {}
        }
    }
    let _ = std::fs::remove_file(&file);
    say("building");
    let built = build(config, env, root, &git, &head, &job, cancel).await;
    if cancel.is_cancelled() {
        anyhow::bail!("cancelled");
    }
    let mut record = Record {
        key: key.clone(),
        commit: head,
        built_at: Utc::now(),
        seconds: began.elapsed().as_secs_f64().round(),
        size_mb: 0,
        clock: 0,
        failed: None,
    };
    match built {
        Ok((clock, size_mb)) => (record.clock, record.size_mb) = (clock, size_mb),
        Err(err) => record.failed = Some(format!("{err:#}")),
    }
    crate::jobs::write_atomic(&file, &serde_json::to_vec_pretty(&record)?)?;
    match (record.seed(), record.failed) {
        (Some(seed), _) => {
            forget_others(root, Some(&job));
            say("built");
            Ok(seed)
        }
        (None, why) => anyhow::bail!(why.unwrap_or_default()),
    }
}

/// Runs `worktree.setup` and `worktree.warm` on `head` in a worktree and a container of their own,
/// where a job's setup would (the network is on: they're your commands, on your code). The
/// container's clock at the end, and the seed's size in MB.
async fn build(
    config: &OrkConfig,
    env: &Env,
    root: &Path,
    git: &Git,
    head: &str,
    job: &str,
    cancel: &CancellationToken,
) -> anyhow::Result<(u64, u64)> {
    let job_dir = dir(root).join(job);
    let tree = job_dir.join("tree");
    std::fs::create_dir_all(&job_dir).with_context(|| format!("creating {}", job_dir.display()))?;
    // What a killed build left.
    if tree.exists() {
        let _ = crate::worktree::remove(git, root, &tree, &[], None).await;
    }
    git.worktree_add_detached(root, &tree, head).await?;
    let (links, _) = crate::worktree::make(root, &tree, &config.worktree.link);
    let run = async {
        crate::worktree::save(&job_dir.join("links.json"), &links)?;
        let sandbox = crate::sandbox::for_setup(config, env, root, &tree, &job_dir)?
            .context("no container to build in")?;
        let runner = CheckRunner::new(
            CommandPolicy::new(&config.allow_commands),
            crate::worktree::setup_runner(env, &tree, config).with_sandbox(sandbox.clone()),
            Duration::from_secs(config.defaults.check_timeout_seconds),
        );
        let commands = [&config.worktree.setup[..], &config.worktree.warm[..]].concat();
        let run = runner.run(&commands, &tree, &Silent, cancel).await?;
        if let Some(failure) = run.failure {
            anyhow::bail!(
                "{} exited {}: {}",
                failure.cmd,
                failure.exit,
                crate::checks::last_lines(failure.output.trim_end(), 3)
            );
        }
        let container = sandbox.container.context("no container to build in")?;
        Ok((container.clock()? + 1, container.cache_mb()))
    }
    .await;
    // Best effort: what's left is the next build's to remove, and the seed is no worse for it.
    let _ = crate::worktree::remove(git, root, &tree, &links, None).await;
    run
}

/// The seed's key, from `git ls-tree` of the commit: each line has a file's name and the hash of
/// its content, so nothing is read.
pub fn key(setup: &[String], warm: &[String], image: &str, tree: &str) -> String {
    let mut hash = Sha256::new();
    let layout = if cfg!(windows) { "windows" } else { "unix" };
    let mut add = |text: &str| {
        hash.update(text.as_bytes());
        hash.update([0]);
    };
    add(LAYOUT);
    add(layout);
    add(image);
    setup.iter().chain(warm).for_each(|cmd| add(cmd));
    tree.lines()
        .filter(|line| line.split_once('\t').is_some_and(|(_, name)| decides(name)))
        .for_each(add);
    hash.finalize()
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether the file at the repo's root says which dependencies are built, and how.
fn decides(name: &str) -> bool {
    name.ends_with(".lock")
        || name.ends_with("-lock.json")
        || name.ends_with("-lock.yaml")
        || name.starts_with("rust-toolchain")
        || ["Cargo.toml", ".cargo", "package.json", "go.mod", "go.sum"].contains(&name)
}

/// Deletes the records of every seed but `keep`: the stale sweep then takes their volumes.
fn forget_others(root: &Path, keep: Option<&str>) {
    for entry in std::fs::read_dir(dir(root)).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && path.file_stem().and_then(|stem| stem.to_str()) != keep
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Sets the modification time of every file in `worktree` to `at`, so each is newer than anything
/// in the seed. Not `.git` or `.ork`, and never through a link (what it points to is yours).
pub fn freshen(worktree: &Path, at: SystemTime) -> anyhow::Result<()> {
    let mut folders = vec![worktree.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries =
            std::fs::read_dir(&folder).with_context(|| format!("reading {}", folder.display()))?;
        for entry in entries {
            // One left out would be older than the seed: an error, never skipped.
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            let name = entry.file_name();
            if kind.is_symlink() || name == ".git" || name == ".ork" {
                continue;
            }
            if kind.is_dir() {
                folders.push(path);
            } else {
                std::fs::File::options()
                    .write(true)
                    .open(&path)
                    .and_then(|file| file.set_modified(at))
                    .with_context(|| format!("dating {}", path.display()))?;
            }
        }
    }
    Ok(())
}

/// The seed's commands aren't the job's: a failure is said once, in the warning.
struct Silent;

impl EventSink for Silent {
    fn emit(&self, _event: &OrkEvent) {}
}
