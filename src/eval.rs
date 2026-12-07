//! `ork eval` (v0.3 T05): the same orders on several roles, each task in a throwaway repo, judged
//! by hidden checks the models never see. Its table is the scoreboard's controlled experiment:
//! `ork stats` counts real work, where every order is different; here every role gets the same.
//!
//! What makes it fair:
//! - **The same base:** one fresh repo per task, made from the fixture with one commit; every role's
//!   job starts from that commit, side by side (a comparison group).
//! - **The same budget:** the task's order, `max_turns` and `max_cost` included, for every role.
//! - **Hidden checks:** `hidden/` is copied into each job's worktree only after the job ended, and
//!   `verify` runs there. A model can't pass by writing to the visible checks, or by deleting them.
//!
//! What it can't tell: one run per cell is noise (a model that passes once may fail the next time),
//! and a suite of a few tasks is small. It ranks, roughly; it doesn't prove.
//!
//! The suite: `eval/<task>/{task.json, repo/, hidden/}`. The jobs live in the throwaway repos, so
//! they never reach `ork stats` (`ORK_EVAL` keeps them out of the list of repos).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::checks::CheckRunner;
use crate::cli::commands::{follow, jobs, run};
use crate::cli::{CliContext, CliIo, settle};
use crate::env::Env;
use crate::events::CompositeSink;
use crate::git::Git;
use crate::jobs::JobStore;
use crate::orders::{JobStatus, Order};
use crate::process::{CommandPolicy, ProcessRunner};

/// `task.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct EvalTask {
    pub name: String,
    #[serde(default)]
    pub kind: Option<String>,
    /// Programs the task needs on PATH (`cargo`, `python`, `node`): without one it's skipped.
    #[serde(default)]
    pub requires: Vec<String>,
    pub order: Order,
    /// The hidden checks, run in each finished job's worktree after `hidden/` is copied in.
    #[serde(default)]
    pub verify: Vec<String>,
}

/// A task and the directory it came from.
#[derive(Debug, Clone)]
pub struct SuiteTask {
    pub dir: PathBuf,
    pub task: EvalTask,
}

/// The suite's tasks, by name; `only` picks some (each must exist).
pub fn load_suite(suite: &Path, only: &[String]) -> anyhow::Result<Vec<SuiteTask>> {
    let entries = std::fs::read_dir(suite)
        .with_context(|| format!("reading the suite {}", suite.display()))?;
    let mut tasks = Vec::new();
    for entry in entries {
        let dir = entry?.path();
        let file = dir.join("task.json");
        if !file.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&file)?;
        let task: EvalTask = serde_json::from_str(&text)
            .with_context(|| format!("{} is not a task", file.display()))?;
        tasks.push(SuiteTask { dir, task });
    }
    tasks.sort_by(|a, b| a.task.name.cmp(&b.task.name));
    for name in only {
        if !tasks.iter().any(|t| &t.task.name == name) {
            let known: Vec<&str> = tasks.iter().map(|t| t.task.name.as_str()).collect();
            bail!(
                "no task {name:?} in {} ({})",
                suite.display(),
                known.join(", ")
            );
        }
    }
    if !only.is_empty() {
        tasks.retain(|t| only.contains(&t.task.name));
    }
    if tasks.is_empty() {
        bail!(
            "no tasks in {} (each is a directory with a task.json)",
            suite.display()
        );
    }
    Ok(tasks)
}

/// The programs in `requires` that aren't on PATH.
pub fn missing(task: &EvalTask, env: &Env, cwd: &Path) -> Vec<String> {
    task.requires
        .iter()
        .filter(|program| crate::process::find(program, env, cwd).is_none())
        .cloned()
        .collect()
}

/// The commands a task's jobs may run: its checks and its hidden checks, exactly.
pub fn allowed(task: &EvalTask) -> Vec<String> {
    let mut allow = task.order.checks.clone();
    for cmd in &task.verify {
        if !allow.contains(cmd) {
            allow.push(cmd.clone());
        }
    }
    allow
}

/// Copies `from` into `to`, recursively (`to` is created). Every copied file gets the current
/// time: Windows keeps the source's, and a file older than the last build (a `hidden/` file over a
/// source file, a solution) would look unchanged to cargo, which would skip compiling it.
pub fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
            std::fs::File::options()
                .write(true)
                .open(&target)?
                .set_modified(std::time::SystemTime::now())?;
        }
    }
    Ok(())
}

/// One role's result on one task.
#[derive(Debug, Clone, Serialize)]
pub struct Cell {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// The job's status (`passed`, `failed_checks`, `gave_up`, `error`).
    pub status: String,
    /// The hidden checks passed.
    pub verified: bool,
    pub turns: u32,
    pub minutes: f64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Cell {
    fn failed(role: &str, error: String) -> Self {
        Self {
            role: role.to_string(),
            job: None,
            status: JobStatus::Error.as_str().to_string(),
            verified: false,
            turns: 0,
            minutes: 0.0,
            tokens_in: 0,
            tokens_out: 0,
            cost: None,
            error: Some(error),
        }
    }

    /// The table's cell: `✓ 3.1m $0.01`, `✗ verify`, or the job's status.
    pub fn text(&self) -> String {
        if self.verified {
            let cost = self.cost.map_or("free".to_string(), crate::stats::money);
            format!("✓ {:.1}m {cost}", self.minutes)
        } else if self.status == JobStatus::Passed.as_str() {
            "✗ verify".to_string()
        } else {
            self.status.clone()
        }
    }
}

/// One task's row.
#[derive(Debug, Clone, Serialize)]
pub struct TaskResult {
    pub task: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Why it didn't run (a program missing from PATH).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    pub cells: Vec<Cell>,
}

/// Runs one task on every role: its throwaway repo, the comparison, the wait, the hidden checks.
/// The repo is removed at the end unless `keep` (then its path is in the result's cells' jobs).
pub async fn run_task(
    ctx: &CliContext,
    task: &SuiteTask,
    roles: &[String],
    keep: bool,
) -> anyhow::Result<TaskResult> {
    let mut result = TaskResult {
        task: task.task.name.clone(),
        kind: task.task.kind.clone(),
        skipped: None,
        cells: Vec::new(),
    };
    let missing = missing(&task.task, &ctx.env, &ctx.cwd);
    if !missing.is_empty() {
        result.skipped = Some(format!("needs {} on PATH", missing.join(", ")));
        return Ok(result);
    }

    // The throwaway repo: the fixture, one commit.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("ork-eval-{stamp}-{}", task.task.name));
    let repo = dir.join("repo");
    copy_dir(&task.dir.join("repo"), &repo)
        .with_context(|| format!("copying {}", task.dir.join("repo").display()))?;
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    for args in [
        &["init", "-q"][..],
        &["add", "-A"][..],
        &["commit", "-q", "-m", "the fixture"][..],
    ] {
        git.run(&repo, args).await?;
    }

    // Its config: yours (the user file, or ORK_CONFIG; the throwaway repo has no ork.json, so
    // nothing of the repo you're in), with exactly the task's commands allowed. It goes outside
    // the repo, as ORK_CONFIG, so the model never sees it.
    let mut config = crate::config::load(&repo, &ctx.env)?.config;
    config.allow_commands = allowed(&task.task);
    let config_file = dir.join("ork.json");
    std::fs::write(&config_file, serde_json::to_string_pretty(&config)?)?;
    let env = ctx
        .env
        .clone()
        .with("ORK_CONFIG", config_file.display().to_string())
        .with("ORK_EVAL", "1");

    // The comparison, in the background, from the fixture's commit.
    let mut order = task.task.order.clone();
    if order.kind.is_none() {
        order.kind = task.task.kind.clone();
    }
    order.base = Some("head".into());
    let stdin = serde_json::to_string(&order)?;
    let quiet = |stdin: Option<&str>| {
        let (mut io, _, _) = CliIo::capture();
        if let Some(text) = stdin {
            io = io.with_stdin(text);
        }
        CliContext::new(
            io,
            repo.clone(),
            env.clone(),
            ctx.cancel.child_token(),
            true,
        )
    };
    let run_ctx = quiet(Some(&stdin));
    let started = settle(&run_ctx, run::run(&run_ctx, run_args(roles))).await;
    if let Some(error) = started.error.clone() {
        result.cells = roles
            .iter()
            .map(|r| Cell::failed(r, error.clone()))
            .collect();
        cleanup(&dir, &[], &repo, keep);
        return Ok(result);
    }
    let ids = started_jobs(&started.job, started.data.as_ref());

    // Wait for every job. Ctrl+C: cancel the ones still going, and keep what's there.
    let wait_ctx = quiet(None);
    let wait_args = follow::WaitArgs {
        jobs: ids.clone(),
        any: false,
        timeout: None,
    };
    settle(&wait_ctx, follow::wait(&wait_ctx, wait_args)).await;
    let store = JobStore::new(&repo);
    if ctx.cancel.is_cancelled() {
        let cancel_ctx = quiet(None);
        for id in &ids {
            if store.load(id).is_ok_and(|s| s.status.is_live()) {
                let arg = jobs::JobArg { job: id.clone() };
                settle(&cancel_ctx, jobs::cancel(&cancel_ctx, arg)).await;
            }
        }
    }

    for id in &ids {
        result
            .cells
            .push(judge(task, &store, id, &config, &env, &ctx.cancel).await);
    }
    cleanup(&dir, &ids, &repo, keep);
    Ok(result)
}

fn run_args(roles: &[String]) -> run::RunArgs {
    run::RunArgs {
        order: Some(PathBuf::from("-")),
        goal: None,
        context: None,
        paths: Vec::new(),
        scope: Vec::new(),
        checks: Vec::new(),
        readonly: false,
        roles: roles.to_vec(),
        kind: None,
        max_turns: None,
        max_repairs: None,
        max_minutes: None,
        max_tokens: None,
        max_cost: None,
        escalate: false,
        // A single role is a background job too: the eval waits for it like the rest.
        detach: true,
        wait: false,
        timeout: None,
        base: None,
    }
}

/// The job ids `ork run` started: one (`job`), or a group's (`data.jobs[].id`).
fn started_jobs(job: &Option<String>, data: Option<&Value>) -> Vec<String> {
    match job {
        Some(id) => vec![id.clone()],
        None => data
            .and_then(|d| d["jobs"].as_array())
            .map(|jobs| {
                jobs.iter()
                    .filter_map(|job| job["id"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// One finished job: `hidden/` into its worktree, then the hidden checks there, with the job's
/// own runner (its build cache, the machine's command limit).
async fn judge(
    task: &SuiteTask,
    store: &JobStore,
    id: &str,
    config: &crate::config::OrkConfig,
    env: &Env,
    cancel: &tokio_util::sync::CancellationToken,
) -> Cell {
    let Ok(state) = store.load(id) else {
        return Cell::failed("?", format!("job {id} is gone"));
    };
    let role = state.role.clone().unwrap_or_default();
    let report = store.load_report(id).ok().flatten();
    let mut cell = Cell {
        role: role.clone(),
        job: Some(id.to_string()),
        status: state.status.as_str().to_string(),
        verified: false,
        turns: report.as_ref().map_or(0, |r| r.turns),
        minutes: report.as_ref().map_or(0.0, |r| r.duration_s / 60.0),
        tokens_in: report.as_ref().map_or(0, |r| r.tokens.input),
        tokens_out: report.as_ref().map_or(0, |r| r.tokens.output),
        cost: report.as_ref().and_then(|r| r.cost),
        error: state
            .reason
            .clone()
            .filter(|_| state.status == JobStatus::Error),
    };
    let worktree = store.worktree_path(id);
    if state.status == JobStatus::Error || !worktree.is_dir() {
        return cell;
    }
    let hidden = task.dir.join("hidden");
    if hidden.is_dir()
        && let Err(err) = copy_dir(&hidden, &worktree)
    {
        cell.error = Some(format!("copying hidden/: {err}"));
        return cell;
    }
    if task.task.verify.is_empty() {
        cell.verified = state.status == JobStatus::Passed;
        return cell;
    }
    let runner = CheckRunner::new(
        CommandPolicy::new(&config.allow_commands),
        crate::worktree::job_runner(env, &worktree, config),
        Duration::from_secs(config.defaults.check_timeout_seconds),
    );
    let quiet = CompositeSink(Vec::new());
    match runner
        .run(&task.task.verify, &worktree, &quiet, cancel)
        .await
    {
        Ok(run) => cell.verified = run.failure.is_none(),
        Err(err) => cell.error = Some(format!("verify: {err:#}")),
    }
    cell
}

/// Removes the throwaway repo and the jobs' build caches, unless `keep`.
fn cleanup(dir: &Path, ids: &[String], repo: &Path, keep: bool) {
    if keep {
        return;
    }
    let store = JobStore::new(repo);
    for id in ids {
        let worktree = store.worktree_path(id);
        if let Some(cache) = crate::worktree::recorded_cache(&store.paths(id).cache, &worktree) {
            let _ = std::fs::remove_dir_all(cache);
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}
