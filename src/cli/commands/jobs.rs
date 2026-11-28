//! The job commands: `jobs`, `status`, `diff`, `logs`, `apply`, `discard`. What the chief does
//! with a job after `ork run`: read it, look at it, land it or drop it.

use std::path::PathBuf;

use anyhow::{Context, bail};
use chrono::Utc;
use clap::Args;
use serde_json::{Value, json};

use crate::cli::{CliContext, CommandResult, exit};
use crate::git::Git;
use crate::grunt::short_args;
use crate::jobs::{Base, JobState, JobStore};
use crate::orders::{JobStatus, OrderMode};
use crate::process::ProcessRunner;
use crate::text;

#[derive(Debug, Args)]
pub struct JobArg {
    /// The job id (as `ork jobs` lists it; `ork/<id>` works too)
    pub job: String,
}

#[derive(Debug, Args)]
pub struct DiffArgs {
    /// The job id
    pub job: String,
    /// Only the summary: files and line counts
    #[arg(long)]
    pub stat: bool,
}

#[derive(Debug, Args)]
pub struct ApplyArgs {
    /// The job id
    pub job: String,
    /// One commit instead of a merge commit
    #[arg(long)]
    pub squash: bool,
    /// Lay its changes onto your working tree as uncommitted changes, no commit (how a job that
    /// started from your working tree always lands)
    #[arg(long, conflicts_with = "squash")]
    pub patch: bool,
    /// Apply a job whose checks failed or that gave up
    #[arg(long)]
    pub force: bool,
}

/// The repo's git and job store, from wherever in the repo `ork` runs.
async fn open(ctx: &CliContext) -> anyhow::Result<(Git, PathBuf, JobStore)> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let store = JobStore::new(&root);
    Ok((git, root, store))
}

pub fn job_id(arg: &str) -> &str {
    arg.strip_prefix("ork/").unwrap_or(arg)
}

/// `ork jobs`: every job, newest first.
pub async fn jobs(ctx: &CliContext) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let jobs = store.list()?;
    if jobs.is_empty() {
        ctx.say("no jobs yet (ork run starts one)");
    }
    for job in &jobs {
        let files = match store.load_report(&job.id) {
            Ok(Some(report)) => match report.files_changed.len() {
                1 => "1 file".to_string(),
                n => format!("{n} files"),
            },
            _ => "-".to_string(),
        };
        ctx.say(&format!(
            "{}  {:<13}  {:>4}  {:>8}  {}",
            job.id,
            job.status.as_str(),
            age(job),
            files,
            text::ellipsize(job.goal.lines().next().unwrap_or_default(), 60)
        ));
    }
    Ok(CommandResult::ok_with(json!({ "jobs": jobs })))
}

/// `ork status JOB`: the state, the report when there is one, the last event while it runs. The
/// result's status is the job's, with `ork run`'s exit codes, so polling a running job ends with
/// exactly what the run would have returned.
pub async fn status(ctx: &CliContext, args: JobArg) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let id = job_id(&args.job);
    let state = store.load(id)?;
    let report = store.load_report(id)?;

    let mut result = job_result(&store, id)?;
    if state.status.is_live()
        && let Some(last) = last_event(&store, id)
    {
        result.data.as_mut().unwrap()["last_event"] = last;
    }

    ctx.say(&format!(
        "{} · {} · {} · {}",
        state.id,
        state.status.as_str(),
        state.branch,
        age(&state)
    ));
    ctx.say(&state.goal);
    if let Some(reason) = &state.reason {
        ctx.say(&format!("reason: {reason}"));
    }
    if let Some(report) = &report {
        if !report.summary.is_empty() {
            ctx.say(&report.summary);
        }
        ctx.say(&format!(
            "{} turns · {} repairs · {} in / {} out",
            report.turns, report.repairs_used, report.tokens.input, report.tokens.output
        ));
    }

    Ok(result)
}

/// The result of a finished or running job: its status, `ork run`'s exit code for it, its report
/// and its state. `status`, `watch` and `wait` all end with it, so polling a job ends with exactly
/// what the run would have returned.
pub fn job_result(store: &JobStore, id: &str) -> anyhow::Result<CommandResult> {
    let state = store.load(id)?;
    let report = store.load_report(id)?;
    let code = match state.status {
        JobStatus::FailedChecks | JobStatus::GaveUp => exit::CHECKS_FAILED,
        JobStatus::Error => exit::ERROR,
        _ => exit::OK,
    };
    let mut result =
        CommandResult::new(state.status.as_str(), code).with_data(json!({ "state": state }));
    result.job = Some(state.id.clone());
    result.report = report;
    if state.status == JobStatus::Error {
        result.error = Some(
            state
                .reason
                .clone()
                .unwrap_or_else(|| "the job failed".into()),
        );
    }
    Ok(result)
}

/// The last line of the job's events.jsonl.
fn last_event(store: &JobStore, id: &str) -> Option<Value> {
    let text = std::fs::read_to_string(store.paths(id).events).ok()?;
    serde_json::from_str(text.lines().last()?).ok()
}

/// `ork diff JOB [--stat]`: what the job changed, from its base to its branch.
pub async fn diff(ctx: &CliContext, args: DiffArgs) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    let state = store.load(job_id(&args.job))?;
    if readonly(&store, &state) {
        bail!("job {} was read-only: it changed nothing", state.id);
    }
    if matches!(state.status, JobStatus::Applied | JobStatus::Discarded) {
        bail!(
            "job {} was {}; its branch is gone",
            state.id,
            state.status.as_str()
        );
    }
    let diff = git
        .diff(&root, &state.base_sha, &state.branch, args.stat)
        .await?;
    if !ctx.json {
        ctx.stdout.write_str(&text::clean(&diff));
    }
    Ok(CommandResult::ok_with(json!({ "diff": diff })))
}

/// `ork logs JOB`: the transcript, every message to and from the model.
pub async fn logs(ctx: &CliContext, args: JobArg) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let state = store.load(job_id(&args.job))?;
    let path = store.paths(&state.id).transcript;
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("job {} has no transcript yet", state.id))?;
    let lines: Vec<Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    if !ctx.json {
        for line in &lines {
            for human in readable(line) {
                ctx.say(&human);
            }
        }
    }
    Ok(CommandResult::ok_with(json!({ "lines": lines })))
}

/// One transcript line, for people: `#3 assistant → edit_file {"path": …}`, `#3 tool ← edited …`.
fn readable(line: &Value) -> Vec<String> {
    let turn = line["turn"].as_u64().unwrap_or(0);
    let content = line["content"]
        .as_str()
        .map(|c| text::ellipsize(c.lines().next().unwrap_or_default(), 120));
    match line["role"].as_str().unwrap_or_default() {
        "meta" => vec![format!(
            "#{turn} meta {} · {}→{} tok · {:.1}s",
            line["finish_reason"].as_str().unwrap_or("?"),
            line["tokens_in"],
            line["tokens_out"],
            line["seconds"].as_f64().unwrap_or(0.0)
        )],
        "assistant" => {
            let mut out: Vec<String> = content
                .into_iter()
                .filter(|c| !c.is_empty())
                .map(|c| format!("#{turn} assistant {c}"))
                .collect();
            for call in line["tool_calls"].as_array().into_iter().flatten() {
                let name = call["function"]["name"].as_str().unwrap_or("?");
                let args = call["function"]["arguments"]
                    .as_str()
                    .and_then(short_args)
                    .map(|a| a.to_string())
                    .unwrap_or_default();
                out.push(format!(
                    "#{turn} assistant → {name} {}",
                    text::ellipsize(&args, 120)
                ));
            }
            out
        }
        "tool" => vec![format!("#{turn} tool ← {}", content.unwrap_or_default())],
        role => vec![format!("#{turn} {role} {}", content.unwrap_or_default())],
    }
}

/// `ork apply JOB`: merge the job's branch into the current branch, then clean up.
pub async fn apply(ctx: &CliContext, args: ApplyArgs) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    let state = store.load(job_id(&args.job))?;
    if readonly(&store, &state) {
        bail!(
            "job {} was read-only: there's nothing to apply; its answer is the report's summary (ork status {})",
            state.id,
            state.id
        );
    }
    match state.status {
        JobStatus::Passed => {}
        JobStatus::FailedChecks | JobStatus::GaveUp if args.force => {}
        JobStatus::FailedChecks | JobStatus::GaveUp => bail!(
            "job {} is {}; look at it first (ork diff {}), then apply it with --force if you want it",
            state.id,
            state.status.as_str(),
            state.id
        ),
        other => bail!(
            "job {} is {}; only a finished job can be applied",
            state.id,
            other.as_str()
        ),
    }
    let current = git.current_branch(&root).await?;
    if current == state.branch {
        bail!("you're on the job's branch ({current}); switch to the branch to apply it to");
    }
    let id = state.id.clone();
    let base = state.base_sha.clone();
    let tip = git
        .run(
            &root,
            &["rev-parse", "--verify", "--end-of-options", &state.branch],
        )
        .await?
        .trim()
        .to_string();
    let changed = git.changed_paths(&root, &base, &tip).await?;

    // A job lands the way it started: from your working tree → as uncommitted changes (its base
    // holds your uncommitted work, so a merge would bring that in twice); from a commit → as a
    // commit, unless you ask for --patch.
    let from_worktree = state.base == Some(Base::Worktree);
    if from_worktree && args.squash {
        bail!(
            "job {id} started from your working tree, so it lands as uncommitted changes: \
             `ork apply {id}` (--squash is for jobs that started from a commit)"
        );
    }
    let (mode, commit) = if from_worktree || args.patch {
        // Every file the job changed must be as the job found it, or its patch won't fit.
        let mut moved = Vec::new();
        for path in &changed {
            let found = git.blob_at(&root, &base, path).await?;
            let now = git.blob_of_file(&root, path).await?;
            if found != now {
                moved.push(path.as_str());
            }
        }
        if !moved.is_empty() {
            bail!(
                "these files changed since job {id} started, so its changes can't be laid on \
                 cleanly: {}; commit or stash yours first, or look at it with ork diff {id}",
                moved.join(", ")
            );
        }
        let patch = git.patch(&root, &base, &tip).await?;
        let patch_file = store.paths(&id).dir.join("apply.patch");
        std::fs::write(&patch_file, &patch)
            .with_context(|| format!("writing {}", patch_file.display()))?;
        if !patch.trim().is_empty() {
            git.apply_patch(&root, &patch_file).await?;
        }
        ("patch", tip.clone())
    } else {
        // A merge works onto a dirty checkout as long as none of your uncommitted files are
        // the job's, and nothing is staged (it would end up in the merge commit).
        if git.has_staged(&root).await? {
            bail!(
                "you have staged changes; commit them, or unstage them (git restore --staged .), first"
            );
        }
        let dirty = git.dirty_paths(&root).await?;
        let overlap: Vec<&str> = changed
            .iter()
            .filter(|path| dirty.contains(path))
            .map(String::as_str)
            .collect();
        if !overlap.is_empty() {
            bail!(
                "you have uncommitted changes in files job {id} changed: {}; commit or stash them, \
                 or lay its changes onto your working tree with ork apply {id} --patch",
                overlap.join(", ")
            );
        }
        // Its base must be in your branch's history for a merge; otherwise (you rebased, or the
        // job it built on was squashed) only its own changes can go in: as one commit.
        let squash = args.squash || !git.is_ancestor(&root, &base, "HEAD").await?;
        if squash && !args.squash {
            ctx.note(&format!(
                "{id} started from a commit that isn't in {current}'s history: applied as one commit"
            ));
        }
        // Cut like the job's own commit message, so a long goal doesn't make a page-wide subject.
        let goal = state.goal.lines().next().unwrap_or_default().trim();
        let message = format!("ork({id}): {}", text::ellipsize(goal, 72));
        git.merge(&root, &state.branch, squash, &message).await?;
        (
            if squash { "squash" } else { "merge" },
            git.head_sha(&root).await?,
        )
    };

    // Landed: the worktree and the branch have done their job. The job's files stay, for the logs.
    let worktree = store.worktree_path(&state.id);
    if worktree.exists() {
        git.worktree_remove(&root, &worktree).await?;
    }
    git.branch_delete(&root, &state.branch, true).await?;
    store.set_status(&state.id, JobStatus::Applied, None)?;

    match mode {
        "patch" => ctx.say(&format!(
            "{id} laid onto your working tree as uncommitted changes ({} files); review them, then commit",
            changed.len()
        )),
        _ => ctx.say(&format!(
            "{id} {} into {current} ({})",
            if mode == "squash" { "squashed" } else { "merged" },
            &commit[..commit.len().min(10)]
        )),
    }
    // `commit`: the new commit, or for a patch the job's own tip (what was laid on).
    Ok(CommandResult::ok_with(json!({
        "job": id,
        "branch": current,
        "mode": mode,
        "commit": commit,
        "squash": mode == "squash",
        "files": changed,
    })))
}

/// `ork discard JOB`: drop the worktree and the branch. Safe to repeat.
pub async fn discard(ctx: &CliContext, args: JobArg) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    let id = job_id(&args.job);
    // A job still going is stopped first: its worktree can't go from under a running grunt.
    if store.load(id)?.status.is_live() {
        stop(ctx, &store, id).await?;
    }
    let state = store.load(id)?;
    if state.status == JobStatus::Applied {
        bail!(
            "job {} was applied already; there's nothing to discard",
            state.id
        );
    }
    let worktree = store.worktree_path(&state.id);
    if worktree.exists() {
        git.worktree_remove(&root, &worktree).await?;
    }
    // Gone already is fine: discard is idempotent.
    let _ = git.branch_delete(&root, &state.branch, true).await;
    store.set_status(&state.id, JobStatus::Discarded, state.reason.clone())?;
    ctx.say(&format!("{} discarded", state.id));
    Ok(CommandResult::ok_with(json!({ "job": state.id })))
}

/// `ork cancel JOB`: stop a queued or running job. It ends as `error`, reason `cancelled`, its
/// work kept on its branch.
pub async fn cancel(ctx: &CliContext, args: JobArg) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let id = job_id(&args.job);
    let raw = store.load_raw(id)?;
    let state = store.load(id)?;
    if !raw.status.is_live() {
        ctx.say(&format!("{id} already ended: {}", raw.status.as_str()));
        return Ok(CommandResult::ok_with(json!({ "job": id, "state": raw })));
    }
    if !state.status.is_live() {
        // Its process is gone (no heartbeat): write down what the readers already say, so
        // `discard` can clean it up.
        let state = store.set_status(id, JobStatus::Error, state.reason.clone())?;
        ctx.say(&format!("{id} had stopped already; marked as error"));
        return Ok(CommandResult::ok_with(json!({ "job": id, "state": state })));
    }
    let state = stop(ctx, &store, id).await?;
    ctx.say(&format!("{id} cancelled"));
    Ok(CommandResult::ok_with(json!({ "job": id, "state": state })))
}

/// Asks a live job to stop and waits (up to 30 s) until it says it has.
async fn stop(ctx: &CliContext, store: &JobStore, id: &str) -> anyhow::Result<JobState> {
    store.request_cancel(id)?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let state = store.load(id)?;
        if !state.status.is_live() {
            return Ok(state);
        }
        if tokio::time::Instant::now() >= deadline {
            bail!(
                "{id} didn't stop within 30 s; if its ork process is gone, it reads as stopped once its \n                 heartbeat is 90 s old (then ork cancel {id} again)"
            );
        }
        tokio::select! {
            _ = ctx.cancel.cancelled() => bail!("cancelled"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
        }
    }
}

/// A read-only job (`--readonly`): nothing to diff or apply; its worktree is gone when it ends.
fn readonly(store: &JobStore, state: &JobState) -> bool {
    store
        .load_order(&state.id)
        .is_ok_and(|order| order.mode == OrderMode::Readonly)
}

fn age(job: &JobState) -> String {
    let seconds = (Utc::now() - job.created_at).num_seconds().max(0);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}
