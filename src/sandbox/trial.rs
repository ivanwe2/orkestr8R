//! Do a project's own checks work in the sandbox (v0.9.7 T04)? `ork init` finds out before it turns one on: in v0.5's
//! dogfood each project needed a setting of its own, and a first job that fails for that reason is worse than none.
//!
//! - **As a job has it:** a worktree of HEAD with the same links and setup, the same policy, the same runner. What
//!   passes here passes in a job.
//! - **Inside first.** Only a check that fails there is run outside as well: whether it's the sandbox that's in the way
//!   shows in the difference. One that passes outside gets another go inside, since it may only have had to download
//!   something.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use tokio_util::sync::CancellationToken;

use crate::checks::CheckRunner;
use crate::config::{self, OrkConfig, SandboxMode};
use crate::env::Env;
use crate::events::{EventSink, OrkEvent};
use crate::git::Git;
use crate::process::{CommandPolicy, ProcessRunner};

/// At most so many checks, one for each part of a project.
const MOST: usize = 3;

/// What came of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tried {
    /// It passes in the sandbox.
    Works,
    /// It passes without the sandbox only: the end of what it said inside.
    Refused(String),
    /// It fails without the sandbox too, so it says nothing about it; a job's check would fail as well. The end of
    /// what it said outside.
    FailsAnyway(String),
}

struct Quiet;

impl EventSink for Quiet {
    fn emit(&self, _event: &OrkEvent) {}
}

/// The tests of each part of the project in `root`, as a check runs them: from the root. Only what may run there.
pub fn checks_of(root: &Path, config: &OrkConfig, env: &Env) -> Vec<String> {
    let allowed = CommandPolicy::new(&config.allow_commands);
    let mut out: Vec<String> = Vec::new();
    for (folder, commands) in config::detected_in(root) {
        let tests = commands
            .iter()
            .filter_map(|command| in_folder(command, &folder));
        let mut runnable = tests.filter(|check| {
            let argv = allowed.check(check).ok();
            argv.is_some_and(|argv| crate::process::find(&argv[0], env, root).is_some())
        });
        out.extend(runnable.next());
    }
    out.truncate(MOST);
    out
}

/// `command` when it runs tests, said so that it works from the repository's root.
fn in_folder(command: &str, folder: &str) -> Option<String> {
    let here = folder == ".";
    match command {
        "cargo test" if here => Some(command.into()),
        "cargo test" => Some(format!("{command} --manifest-path {folder}/Cargo.toml")),
        "go test" if here => Some(format!("{command} ./...")),
        "dotnet test" | "pytest" | "python -m pytest" if here => Some(command.into()),
        "dotnet test" | "pytest" | "python -m pytest" => Some(format!("{command} {folder}")),
        "npm test" if !here => Some(format!("{command} --prefix {folder}")),
        "npm test" | "pnpm test" | "yarn test" | "bun test" if here => Some(command.into()),
        _ => None,
    }
}

/// Runs each of `checks` in the native sandbox, as a job of `root` would. An error is the trial's own: no commit to
/// start from, a setup command that fails, a sandbox that can't run here.
pub async fn try_out(
    root: &Path,
    config: &OrkConfig,
    env: &Env,
    checks: &[String],
    cancel: &CancellationToken,
) -> anyhow::Result<Vec<Tried>> {
    let mut config = config.clone();
    config.sandbox.mode = SandboxMode::Native;
    let git = Git::new(ProcessRunner::new(env.clone()));
    git.claim_ork_dir(root).await?;
    let sha = git
        .head_sha(root)
        .await
        .context("no commit to start from yet")?;
    let worktree = root.join(".ork").join("baseline").join("try");
    let job_dir = root.join(".ork").join("try");
    let cache = crate::worktree::cargo_target(env, &worktree);
    // What a killed setup left goes first, its links before the rest: they lead into your own folders.
    let left = crate::worktree::load(&job_dir.join("links.json"));
    if worktree.exists() {
        let gone = crate::worktree::remove(&git, root, &worktree, &left, cache.clone()).await;
        // git doesn't know a half-made one. This doesn't go through links.
        if gone.is_err() {
            std::fs::remove_dir_all(&worktree)
                .with_context(|| format!("removing {}", worktree.display()))?;
        }
    }
    let _ = std::fs::remove_dir_all(&job_dir);
    std::fs::create_dir_all(&job_dir).with_context(|| format!("creating {}", job_dir.display()))?;
    git.worktree_add_detached(root, &worktree, &sha).await?;
    let (links, _) = crate::worktree::make(root, &worktree, &config.worktree.link);
    crate::worktree::save(&job_dir.join("links.json"), &links)?;

    let tried = run_all(root, &config, env, checks, cancel, &worktree, &job_dir).await;

    let gone = crate::worktree::remove(&git, root, &worktree, &links, cache.clone()).await;
    if gone.is_err() {
        super::unlabel(&worktree, cache.as_deref());
    }
    let _ = std::fs::remove_dir_all(&job_dir);
    tried
}

async fn run_all(
    root: &Path,
    config: &OrkConfig,
    env: &Env,
    checks: &[String],
    cancel: &CancellationToken,
    worktree: &Path,
    job_dir: &Path,
) -> anyhow::Result<Vec<Tried>> {
    let runner = |process: ProcessRunner| {
        CheckRunner::new(
            CommandPolicy::new(&config.allow_commands),
            process,
            Duration::from_secs(config.defaults.check_timeout_seconds),
        )
    };
    let outside = runner(crate::worktree::job_runner(env, worktree, config));
    // The commands your config has for every job, outside as always (`npm ci`).
    if !config.worktree.setup.is_empty() {
        let setup = runner(crate::worktree::setup_runner(env, worktree, config))
            .run(&config.worktree.setup, worktree, &Quiet, cancel)
            .await?;
        if let Some(failure) = setup.failure {
            anyhow::bail!("setup: {} exited {}", failure.cmd, failure.exit);
        }
    }
    let prepare = || {
        let sandbox = super::prepare(config, env, root, worktree, job_dir)?;
        sandbox.context("the sandbox is off")
    };
    let sandbox = prepare()?;
    let cache = crate::worktree::cargo_target(env, worktree);
    let process = crate::worktree::job_runner(env, worktree, config);
    let inside = runner(process.with_sandbox(sandbox.clone()));
    let mut out = Vec::new();
    for check in checks {
        let check = std::slice::from_ref(check);
        let first = inside.run(check, worktree, &Quiet, cancel).await?;
        if first.passed() {
            out.push(Tried::Works);
            continue;
        }
        // Windows: a program built inside is labeled low, and runs as confined as that, whoever starts it.
        super::unlabel(worktree, cache.as_deref());
        let as_you = outside.run(check, worktree, &Quiet, cancel).await?;
        prepare()?;
        if let Some(failure) = as_you.failure {
            out.push(Tried::FailsAnyway(failure.output));
            continue;
        }
        let again = inside.run(check, worktree, &Quiet, cancel).await?;
        out.push(match again.failure {
            None => Tried::Works,
            Some(failure) => Tried::Refused(failure.output),
        });
    }
    super::Finish::new(&sandbox, worktree, cache).close();
    Ok(out)
}
