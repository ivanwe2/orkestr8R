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
use crate::orders::CheckResult;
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
    let mut out = detected(root, config, env);
    // Nothing found by itself: what someone allowed because it runs the tests.
    if out.is_empty() {
        let tests = config
            .allow_commands
            .iter()
            .filter(|command| is_test(command));
        out.extend(tests.take(1).cloned());
    }
    out.truncate(MOST);
    out
}

/// Those that ork knows from the project's build files. Any other is the word of whoever wrote `allow_commands`.
pub fn detected(root: &Path, config: &OrkConfig, env: &Env) -> Vec<String> {
    let allowed = CommandPolicy::new(&config.allow_commands);
    let env = &crate::packages::with_programs_of(env, root, &config.worktree.link);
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
    out
}

/// Whether `command` runs tests, by its words: that a linter passes says little about whether tests can run.
pub fn is_test(command: &str) -> bool {
    const RUNNERS: [&str; 15] = [
        "test", "tests", "spec", "rspec", "pytest", "unittest", "phpunit", "pest", "vitest",
        "jest", "mocha", "ava", "ctest", "nextest", "verify",
    ];
    // The system's own `test -f FILE` tests no code.
    if command.split(' ').next() == Some("test") {
        return false;
    }
    let words = command.split([' ', ':', '/', '-', '.', '_']);
    words.into_iter().any(|word| RUNNERS.contains(&word)) || command.ends_with(" check")
}

/// Whether `command` builds the project, by its words: tests may need what it leaves, and that isn't in git.
pub fn is_build(command: &str) -> bool {
    command.split([' ', ':']).any(|word| word == "build")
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
        "cargo build" | "cargo clippy" | "cargo fmt" | "go build" | "go vet" => None,
        // As the project says it, from its own folder, or with the folder in it (config::from_the_root). A script's other name
        // for the same isn't tried twice.
        _ if (here || names(command, folder)) && is_test(command) => Some(command.into()),
        _ => None,
    }
}

/// `pnpm --dir web test` names `web`.
fn names(command: &str, folder: &str) -> bool {
    let mut words = command.split(' ').skip(1);
    matches!(words.next(), Some("--dir" | "--cwd")) && words.next() == Some(folder)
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
    in_a_folder(root, &config, env, async |worktree, job_dir| {
        run_all(root, &config, env, checks, cancel, worktree, job_dir).await
    })
    .await
}

/// What came of one of the project's tests in a job's folder, as jobs are run now.
#[derive(Debug, Clone, PartialEq)]
pub struct Here {
    pub result: CheckResult,
    /// It failed, and passes once this has run: the result is the second one.
    pub after: Option<String>,
    /// The project was built on the way, whether that helped or not.
    pub built: bool,
    /// It failed after the build too, and this is how.
    pub again: Option<CheckResult>,
}

/// Runs each of `checks` as a job of `root` would with `config` as it is, in the sandbox or not (v0.9.8 T04).
pub async fn try_here(
    root: &Path,
    config: &OrkConfig,
    env: &Env,
    checks: &[String],
    cancel: &CancellationToken,
) -> anyhow::Result<Vec<Here>> {
    in_a_folder(root, config, env, async |worktree, job_dir| {
        crate::work::set_up(root, worktree, job_dir, config, env, &Quiet, cancel).await?;
        let mut process = crate::worktree::job_runner(env, worktree, config);
        let sandbox = super::prepare(config, env, root, worktree, job_dir)?;
        // Cleans up however this ends.
        let _finish = sandbox.as_ref().map(|sandbox| {
            let cache = crate::worktree::cargo_target(env, worktree);
            super::Finish::new(sandbox, worktree, cache)
        });
        if let Some(sandbox) = sandbox {
            process = process.with_sandbox(sandbox);
        }
        let mut out = Vec::new();
        for check in checks {
            out.push(try_one(root, config, process.clone(), check, worktree, cancel).await?);
        }
        Ok(out)
    })
    .await
}

/// The project's `build` script, when it's allowed: a failed test is tried once more after it.
pub fn build_allowed(root: &Path, config: &OrkConfig) -> Option<String> {
    let policy = CommandPolicy::new(&config.allow_commands);
    config::build_command(root).filter(|build| policy.check(build).is_ok())
}

/// The project's `build` script, when nobody has allowed it: named, never run.
pub fn build_not_allowed(root: &Path, config: &OrkConfig) -> Option<String> {
    let policy = CommandPolicy::new(&config.allow_commands);
    config::build_command(root).filter(|build| policy.check(build).is_err())
}

/// `check` in `worktree`, and when it fails there, once more after the project has been built, if it has a script for that
/// and it's allowed: what's built isn't in git, so a job doesn't have it.
pub(crate) async fn try_one(
    root: &Path,
    config: &OrkConfig,
    process: ProcessRunner,
    check: &str,
    worktree: &Path,
    cancel: &CancellationToken,
) -> anyhow::Result<Here> {
    let policy = CommandPolicy::new(&config.allow_commands);
    let build = build_allowed(root, config);
    let timeout = Duration::from_secs(config.defaults.check_timeout_seconds);
    let runner = CheckRunner::new(policy, process, timeout);
    let run = async |command: &str| -> anyhow::Result<CheckResult> {
        let run = runner
            .run(&[command.to_string()], worktree, &Quiet, cancel)
            .await?;
        run.results.into_iter().next_back().context("nothing ran")
    };
    let first = run(check).await?;
    // Built by that check already, or nothing to build.
    let build = build.filter(|build| first.exit != 0 && !timed_out(&first) && check != build);
    let built = build.is_some();
    let mut again = None;
    if let Some(build) = build
        && run(&build).await?.exit == 0
    {
        let second = run(check).await?;
        if second.exit == 0 {
            return Ok(Here {
                result: second,
                after: Some(build),
                built,
                again,
            });
        }
        again = Some(second);
    }
    Ok(Here {
        result: first,
        after: None,
        built,
        again,
    })
}

/// Whether a check was stopped for taking too long: that says nothing about the project.
pub fn timed_out(result: &CheckResult) -> bool {
    result.exit == -1 && result.tail.contains("timed out after ")
}

/// Makes a worktree of HEAD as a job's is made, for `work` (it, and the folder for the job's files), and removes both.
async fn in_a_folder<T>(
    root: &Path,
    config: &OrkConfig,
    env: &Env,
    work: impl AsyncFnOnce(&Path, &Path) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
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

    let done = work(&worktree, &job_dir).await;

    let gone = crate::worktree::remove(&git, root, &worktree, &links, cache.clone()).await;
    if gone.is_err() {
        super::unlabel(&worktree, cache.as_deref());
    }
    let _ = std::fs::remove_dir_all(&job_dir);
    done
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
    // A new sandbox, and what cleans up after it however this ends.
    let prepare = || -> anyhow::Result<(CheckRunner, super::Finish)> {
        let sandbox = super::prepare(config, env, root, worktree, job_dir)?;
        let sandbox = sandbox.context("the sandbox is off")?;
        let cache = crate::worktree::cargo_target(env, worktree);
        let finish = super::Finish::new(&sandbox, worktree, cache);
        let process = crate::worktree::job_runner(env, worktree, config);
        Ok((runner(process.with_sandbox(sandbox)), finish))
    };
    let (mut inside, mut finish) = prepare()?;
    let mut out = Vec::new();
    for check in checks {
        let check = std::slice::from_ref(check);
        let first = inside.run(check, worktree, &Quiet, cancel).await?;
        if first.passed() {
            out.push(Tried::Works);
            continue;
        }
        // Windows: a program built inside is labeled low, and runs as confined as that, whoever starts it.
        finish.close();
        let as_you = outside.run(check, worktree, &Quiet, cancel).await?;
        (inside, finish) = prepare()?;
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
    finish.close();
    Ok(out)
}
