//! The job commands: `jobs`, `status`, `diff`, `logs`, `apply`, `discard`. What the chief does
//! with a job after `ork run`: read it, look at it, land it or drop it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use chrono::Utc;
use clap::Args;
use serde_json::{Value, json};

use crate::checks::CheckRunner;
use crate::cli::{CliContext, CommandResult, exit};
use crate::config::OrkConfig;
use crate::events::{CompositeSink, EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::grunt::short_args;
use crate::jobs::{Base, JobState, JobStore};
use crate::orders::{JobStatus, OrderMode};
use crate::process::{CommandPolicy, ProcessRunner};
use crate::text;

#[derive(Debug, Args)]
pub struct JobArg {
    /// The job id (as `ork jobs` lists it; `ork/<id>` works too)
    pub job: String,
}

#[derive(Debug, Args)]
pub struct DiscardArgs {
    /// The job ids (as `ork jobs` lists them; `ork/<id>` works too)
    #[arg(required = true)]
    pub jobs: Vec<String>,
}

#[derive(Debug, Args)]
pub struct RecheckArgs {
    /// The job id (as `ork jobs` lists it; `ork/<id>` works too)
    pub job: String,
    /// A check to run instead of the order's (repeat for more), e.g. a corrected one
    #[arg(long = "check")]
    pub checks: Vec<String>,
}

#[derive(Debug, Args)]
pub struct RefreshArgs {
    /// The job id (as `ork jobs` lists it; `ork/<id>` works too)
    pub job: String,
    /// The branch or commit to merge into the job's branch (default: the branch your checkout is on)
    #[arg(long)]
    pub onto: Option<String>,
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
        let report = store.load_report(&job.id).ok().flatten();
        let files = match &report {
            Some(report) => match report.files_changed.len() {
                1 => "1 file".to_string(),
                n => format!("{n} files"),
            },
            None => "-".to_string(),
        };
        let cost = report
            .as_ref()
            .and_then(|report| report.cost)
            .map(crate::stats::money)
            .unwrap_or_default();
        ctx.say(&format!(
            "{}  {:<13}  {:>4}  {:>8}  {:>7}  {}",
            job.id,
            job.status.as_str(),
            age(job),
            files,
            cost,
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
    let asked = job_id(&args.job);
    // A job that escalated: the last rung's status, the way `ork wait` follows it.
    let (rung, climbed) = store.last_rung(asked)?;
    if !climbed.is_empty() {
        ctx.say(&format!("{asked} escalated: {}", climbed.join(" → ")));
    }
    let id = rung.as_str();
    let state = store.load(id)?;
    let report = store.load_report(id)?;

    let mut result = super::follow::with_escalated(job_result(&store, id)?, &climbed);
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
    if let Some(routed) = &state.routed {
        ctx.say(&format!(
            "routed to {}: {routed}",
            state.role.as_deref().unwrap_or_default()
        ));
    }
    if let Some(reason) = &state.reason {
        ctx.say(&format!("reason: {reason}"));
    }
    if let Some(report) = &report {
        if !report.summary.is_empty() {
            ctx.say(&report.summary);
        }
        let mut line = format!(
            "{} turns · {} repairs · {} in / {} out",
            report.turns, report.repairs_used, report.tokens.input, report.tokens.output
        );
        if let Some(cost) = report.cost {
            line += &format!(" · {}", crate::stats::money(cost));
        }
        ctx.say(&line);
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
    if let Some(plan) = &state.plan {
        bail!(
            "job {} runs order {} of plan {plan}: it lands with the plan (its branch ork/{plan})",
            state.id,
            state.plan_order.as_deref().unwrap_or("?")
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
    // A passed child carries its parents' work: its checks ran on all of it, so the unapplied
    // parents land first, the oldest first, failed ones included (no --force needed for them
    // then). A discarded parent stops the walk: the check below gives its message.
    if state.status == JobStatus::Passed && !args.patch {
        let mut chain: Vec<String> = Vec::new();
        let mut ancestor = state.clone();
        // A chain is short; the bound only guards against a cycle in hand-edited state files.
        for _ in 0..64 {
            let (Some(Base::Job), Some(parent)) = (ancestor.base, ancestor.base_job.clone()) else {
                break;
            };
            let parent_state = store.load(&parent)?;
            if matches!(
                parent_state.status,
                JobStatus::Applied | JobStatus::Discarded
            ) {
                break;
            }
            chain.push(parent);
            ancestor = parent_state;
        }
        if !chain.is_empty() {
            chain.reverse();
            let list = chain.join(", ");
            ctx.say(&format!(
                "{} carries the work of {list}: applying {list}, then {}",
                state.id, state.id
            ));
            for parent in &chain {
                Box::pin(apply(
                    ctx,
                    ApplyArgs {
                        job: parent.clone(),
                        squash: args.squash,
                        patch: false,
                        force: true,
                    },
                ))
                .await?;
            }
        }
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
    let hooks = crate::git::hook_files(&changed);
    if !hooks.is_empty() {
        ctx.emit(OrkEvent::Warning {
            code: "hook_files_changed".into(),
            message: format!(
                "job {id} changed {}: your git hooks will run what it wrote",
                hooks.join(", ")
            ),
        });
    }

    // A job lands the way it started: from your working tree → as uncommitted changes (its base
    // holds your uncommitted work, so a merge would bring that in twice); from a commit → as a
    // commit, unless you ask for --patch.
    // A job built on another lands once that one has (unless you take its own changes alone,
    // --patch); built on a working-tree job, it lands as uncommitted changes too.
    if let (Some(Base::Job), Some(parent), false) =
        (state.base, state.base_job.as_deref(), args.patch)
    {
        match store.load(parent).map(|p| p.status) {
            Ok(JobStatus::Applied) => {}
            Ok(JobStatus::Discarded) => bail!(
                "job {parent}, which {id} builds on, was discarded: run {id}'s order again, or lay \n                 on {id}'s own changes alone with ork apply {id} --patch"
            ),
            _ => bail!("apply {parent} first: {id} starts from its work"),
        }
    }
    let from_worktree = starts_from_worktree(&store, &state);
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
        // Cut like the job's own commit message, so a long goal doesn't make a page-wide subject.
        let goal = state.goal.lines().next().unwrap_or_default().trim();
        let message = format!("ork({id}): {}", text::ellipsize(goal, 72));
        let squash = if git.is_ancestor(&root, &base, "HEAD").await? {
            git.merge(&root, &state.branch, args.squash, &message)
                .await
                .map_err(|err| {
                    err.context(format!("ork refresh {id} brings the job up to date first"))
                })?;
            args.squash
        } else {
            // Only its own commits: a merge from the older common base would bring in work that
            // is already in your branch in another form (rebased, or a parent squashed).
            ctx.note(&format!(
                "{id} started from a commit that isn't in {current}'s history: its own changes applied as one commit"
            ));
            git.pick(&root, &base, &tip, &message).await?;
            true
        };
        (
            if squash { "squash" } else { "merge" },
            git.head_sha(&root).await?,
        )
    };

    // Other open jobs changing the same files may not apply cleanly after this one.
    for (code, message) in overlaps(&git, &root, &store, &state, &changed).await {
        ctx.emit(OrkEvent::Warning {
            code: code.into(),
            message,
        });
    }

    // Landed: the worktree and the branch have done their job. The job's files stay, for the logs.
    let worktree = store.worktree_path(&state.id);
    if worktree.exists() {
        // Its links first: removing the worktree must not walk into what they point to.
        let links = crate::worktree::load(&store.paths(&state.id).links);
        let cache = crate::worktree::recorded_cache(&store.paths(&state.id).cache, &worktree);
        crate::worktree::remove(&git, &root, &worktree, &links, cache).await?;
    }
    git.branch_delete(&root, &state.branch, true).await?;
    store.set_status(&state.id, JobStatus::Applied, None)?;

    match mode {
        "patch" => ctx.say(&format!(
            "{id} laid onto your working tree as uncommitted changes ({} file{}); review them, then commit",
            changed.len(),
            if changed.len() == 1 { "" } else { "s" }
        )),
        _ => ctx.say(&format!(
            "{id} {} into {current} ({})",
            if mode == "squash" { "squashed" } else { "merged" },
            &commit[..commit.len().min(10)]
        )),
    }
    // `commit`: the new commit, or null when it landed uncommitted (a patch); `job_tip`: the job's
    // own last commit, on ork's branch; `landed`: `commit` or `uncommitted`.
    Ok(CommandResult::ok_with(json!({
        "job": id,
        "branch": current,
        "mode": mode,
        "commit": if mode == "patch" { Value::Null } else { Value::String(commit) },
        "job_tip": tip,
        "landed": if mode == "patch" { "uncommitted" } else { "commit" },
        "squash": mode == "squash",
        "files": changed,
    })))
}

/// `ork discard JOB…`: drop the worktrees and the branches. Safe to repeat.
pub async fn discard(ctx: &CliContext, args: DiscardArgs) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    // Every id first, before anything goes: an unknown or applied job stops the lot.
    let mut ids: Vec<String> = Vec::new();
    for job in &args.jobs {
        let id = job_id(job);
        let state = store.load(id)?;
        if state.status == JobStatus::Applied {
            bail!(
                "job {} was applied already; there's nothing to discard",
                state.id
            );
        }
        if !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_string());
        }
    }
    for id in &ids {
        discard_one(ctx, &git, &root, &store, id).await?;
    }
    let mut result = json!({ "jobs": ids });
    if let [id] = ids.as_slice() {
        result["job"] = json!(id);
    }
    Ok(CommandResult::ok_with(result))
}

/// Drops one job's worktree and branch, and marks it discarded.
async fn discard_one(
    ctx: &CliContext,
    git: &Git,
    root: &Path,
    store: &JobStore,
    id: &str,
) -> anyhow::Result<()> {
    // A job still going is stopped first: its worktree can't go from under a running grunt.
    if store.load(id)?.status.is_live() {
        stop(ctx, store, id).await?;
    }
    let state = store.load(id)?;
    if state.status == JobStatus::Applied {
        bail!(
            "job {} was applied already; there's nothing to discard",
            state.id
        );
    }
    let children: Vec<String> = store
        .list()?
        .into_iter()
        .filter(|j| {
            j.base_job.as_deref() == Some(id)
                && !matches!(j.status, JobStatus::Applied | JobStatus::Discarded)
        })
        .map(|j| j.id)
        .collect();
    if !children.is_empty() {
        ctx.emit(OrkEvent::Warning {
            code: "base_discarded".into(),
            message: format!(
                "{} built on {id}: now only their own changes can be applied (--patch)",
                children.join(", ")
            ),
        });
    }
    let worktree = store.worktree_path(&state.id);
    if worktree.exists() {
        // Its links first: removing the worktree must not walk into what they point to.
        let links = crate::worktree::load(&store.paths(&state.id).links);
        let cache = crate::worktree::recorded_cache(&store.paths(&state.id).cache, &worktree);
        crate::worktree::remove(git, root, &worktree, &links, cache).await?;
    }
    // Gone already is fine: discard is idempotent.
    let _ = git.branch_delete(root, &state.branch, true).await;
    // Docker mode: its containers and build cache volume, if a killed ork left them.
    if state.sandbox.as_deref() == Some("docker")
        && let Ok(loaded) = super::load_config(ctx)
    {
        crate::sandbox::container::remove_job(&loaded.config.sandbox, &ctx.env, root, &state.id);
    }
    store.set_status(&state.id, JobStatus::Discarded, state.reason.clone())?;
    ctx.say(&format!("{} discarded", state.id));
    Ok(())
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

/// `ork recheck JOB [--check CMD]…`: run a finished job's checks again in its worktree (the
/// order's, or the corrected ones given with `--check`), and update its report and status. The
/// report is marked `rechecked`: the scoreboard doesn't count it as the model's first try.
pub async fn recheck(ctx: &CliContext, args: RecheckArgs) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let id = job_id(&args.job);
    let state = store.load(id)?;
    if state.status.is_live() {
        bail!("job {id} is still going: ork wait {id} first, then recheck it");
    }
    if matches!(state.status, JobStatus::Applied | JobStatus::Discarded) {
        bail!(
            "job {id} is {}: its worktree is gone, so its checks can't be run again",
            state.status.as_str()
        );
    }
    if store.load_order(id)?.mode == OrderMode::Readonly {
        bail!("job {id} was read-only: it changed nothing, so there's nothing to recheck");
    }
    let loaded = crate::config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let checks = if args.checks.is_empty() {
        store.load_order(id)?.checks
    } else {
        args.checks.clone()
    };
    run_checks_again(ctx, &store, id, &checks, config, true).await
}

/// Runs `checks` in the job's worktree and lands the outcome: the report (marked `rechecked` when
/// asked), the status, and the result appended to events.jsonl. `recheck` and `refresh` both end
/// here, once their checks list is decided.
async fn run_checks_again(
    ctx: &CliContext,
    store: &JobStore,
    id: &str,
    checks: &[String],
    config: &OrkConfig,
    rechecked: bool,
) -> anyhow::Result<CommandResult> {
    let report = store
        .load_report(id)?
        .with_context(|| format!("job {id} has no report; it can't be rechecked"))?;
    let policy = CommandPolicy::new(&config.allow_commands);
    for cmd in checks {
        policy
            .check(cmd)
            .map_err(|refused| anyhow::anyhow!("check {cmd}: {refused}"))?;
    }

    let worktree = store.worktree_path(id);
    let process = crate::worktree::job_runner(&ctx.env, &worktree, config);
    // In the sandbox, as the job's own checks ran (v0.5), cleaned up after as a run is.
    let sandbox = crate::sandbox::prepare(
        config,
        &ctx.env,
        store.root(),
        &worktree,
        &store.paths(id).dir,
    )?;
    let finish = sandbox.as_ref().map(|sandbox| {
        let cache = crate::worktree::cargo_target(&ctx.env, &worktree);
        crate::sandbox::Finish::new(sandbox, &worktree, cache)
    });
    let process = match sandbox {
        Some(sandbox) => process.with_sandbox(sandbox),
        None => process,
    };
    let checks_runner = CheckRunner::new(
        policy,
        process,
        Duration::from_secs(config.defaults.check_timeout_seconds),
    );
    let file: Arc<dyn EventSink> = Arc::new(FileSink::new(store.paths(id).events));
    let events = CompositeSink(vec![ctx.events.clone(), file]);
    let run = checks_runner
        .run(checks, &worktree, &events, &ctx.cancel)
        .await?;
    for message in finish
        .map(crate::sandbox::Finish::close)
        .unwrap_or_default()
    {
        ctx.emit(OrkEvent::Warning {
            code: "sandbox_cleanup_failed".into(),
            message,
        });
    }

    let status = if run.passed() {
        JobStatus::Passed
    } else {
        JobStatus::FailedChecks
    };
    let reason = run
        .failure
        .as_ref()
        .map(|failure| format!("{} exited {}", failure.cmd, failure.exit));
    let mut report = report;
    report.checks = run.results;
    report.status = status;
    report.reason = reason.clone();
    report.failing_before.clear();
    report.rechecked = rechecked;
    store.write_report(id, &report)?;
    store.set_status(id, status, reason)?;
    ctx.say(&format!("{id} rechecked: {}", status.as_str()));
    let result = job_result(store, id)?;
    // The job's events end with its latest result, as after a run (ork watch, the dashboard).
    FileSink::new(store.paths(id).events).emit(&result.clone().into_event());
    Ok(result)
}

/// `ork refresh JOB [--onto REF]`: bring a stale job up to date by merging your branch (or `--onto`)
/// into its branch in its worktree, then run its checks again. On a conflict nothing changes.
pub async fn refresh(ctx: &CliContext, args: RefreshArgs) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    let id = job_id(&args.job);
    let state = store.load(id)?;
    if state.status.is_live() {
        bail!("job {id} is still going: ork wait {id} first, then refresh it");
    }
    if matches!(state.status, JobStatus::Applied | JobStatus::Discarded) {
        bail!(
            "job {id} is {}: its worktree is gone, so it can't be refreshed",
            state.status.as_str()
        );
    }
    if store.load_order(id)?.mode == OrderMode::Readonly {
        bail!("job {id} was read-only: it changed nothing, so there's nothing to refresh");
    }
    store
        .load_report(id)?
        .with_context(|| format!("job {id} has no report; it can't be refreshed"))?;
    if starts_from_worktree(&store, &state) {
        bail!("job {id} started from your uncommitted work: apply it with --patch instead");
    }

    let onto = match &args.onto {
        Some(onto) => onto.clone(),
        None => {
            let current = git.current_branch(&root).await?;
            if current == "HEAD" {
                bail!("your checkout is detached: say which branch, --onto REF");
            }
            current
        }
    };
    // Resolve it to a commit first: an unknown ref is an error naming it, before anything moves.
    let rev = format!("{onto}^{{commit}}");
    let onto_sha = git
        .run(&root, &["rev-parse", "--verify", "--end-of-options", &rev])
        .await
        .with_context(|| format!("unknown ref {onto}"))?
        .trim()
        .to_string();

    let worktree = store.worktree_path(id);
    let message = format!("ork({id}): merge {onto}");
    // In the worktree by git's own record of it, with no hooks (Git::in_job).
    let in_job = git.in_job(&root, &worktree).await?;
    if in_job.restore_git_file()? {
        ctx.emit(OrkEvent::Warning {
            code: "git_file_changed".into(),
            message: format!("job {id}'s .git file had been changed by a command; ork put it back"),
        });
    }
    if let Err(err) = in_job.merge(&worktree, &onto_sha, false, &message).await {
        // Name the files git couldn't merge: its own output only says "fix conflicts".
        let files: Vec<String> = err
            .downcast_ref::<crate::git::MergeConflict>()
            .map(|c| c.files.clone())
            .unwrap_or_default();
        let named = if files.is_empty() {
            String::new()
        } else {
            format!(" in {}", files.join(", "))
        };
        return Err(err.context(format!(
            "conflicted files{named}: nothing changed; to have a model resolve the conflict, ork run --base {id}"
        )));
    }

    // The job now sits on what it was merged with: `ork diff` shows only its own changes.
    let state = store.set_base_sha(id, &onto_sha)?;
    let mut report = store
        .load_report(id)?
        .with_context(|| format!("job {id} has no report; it can't be refreshed"))?;
    report.files_changed = git.num_stat(&root, &onto_sha, &state.branch).await?;
    store.write_report(id, &report)?;

    let loaded = crate::config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let order = store.load_order(id)?;
    ctx.say(&format!("{id} refreshed onto {onto}"));
    run_checks_again(ctx, &store, id, &order.checks, config, false).await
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
/// Whether the job, or the first job in its chain of parents, started from your working tree: its
/// base then holds your uncommitted work, so it lands as uncommitted changes.
fn starts_from_worktree(store: &JobStore, state: &JobState) -> bool {
    let mut current = state.clone();
    // A chain is short; the bound only guards against a cycle in hand-edited state files.
    for _ in 0..64 {
        match (current.base, current.base_job.as_deref()) {
            (Some(Base::Worktree), _) => return true,
            (Some(Base::Job), Some(parent)) => match store.load(parent) {
                Ok(parent) => current = parent,
                Err(_) => return false,
            },
            _ => return false,
        }
    }
    false
}

/// `scope_overlap` warnings: other open jobs that change (or, still going, may change) files the
/// applied job changed. Its parent and the jobs built on it are left out: they're one line of work.
async fn overlaps(
    git: &Git,
    root: &Path,
    store: &JobStore,
    applied: &JobState,
    changed: &[String],
) -> Vec<(&'static str, String)> {
    let mut warnings = Vec::new();
    let Ok(jobs) = store.list() else {
        return warnings;
    };
    for other in jobs {
        if other.id == applied.id
            || other.base_job.as_deref() == Some(applied.id.as_str())
            || applied.base_job.as_deref() == Some(other.id.as_str())
            // Its siblings in a comparison change the same files by design: only one lands.
            || (applied.group.is_some() && other.group == applied.group)
            || matches!(other.status, JobStatus::Applied | JobStatus::Discarded)
            || readonly(store, &other)
        {
            continue;
        }
        let mut shared = std::collections::BTreeSet::new();
        // What it has changed: its branch against its base.
        let branch = format!("refs/heads/{}", other.branch);
        let tip = git
            .run(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "--end-of-options",
                    &branch,
                ],
            )
            .await;
        if let Ok(tip) = tip
            && let Ok(paths) = git.changed_paths(root, &other.base_sha, tip.trim()).await
        {
            shared.extend(paths.into_iter().filter(|p| changed.contains(p)));
        }
        // Still going: what it may change, its write_scope.
        if other.status.is_live()
            && let Ok(order) = store.load_order(&other.id)
            && let Ok(scope) = crate::tools::guard::scope_set(&order.write_scope)
        {
            shared.extend(
                changed
                    .iter()
                    .filter(|p| scope.is_match(p.as_str()))
                    .cloned(),
            );
        }
        if !shared.is_empty() {
            let files: Vec<String> = shared.into_iter().collect();
            warnings.push((
                "scope_overlap",
                format!(
                    "job {} ({}) {} {}: it may not apply cleanly after this one",
                    other.id,
                    other.status.as_str(),
                    if other.status.is_live() {
                        "may change"
                    } else {
                        "changes"
                    },
                    files.join(", ")
                ),
            ));
        }
    }
    warnings
}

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
