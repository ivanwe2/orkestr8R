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
use crate::config::{self, OrkConfig};
use crate::events::{CompositeSink, EventLine, EventSink, FileSink, OrkEvent, step_words};
use crate::git::Git;
use crate::grunt::short_args;
use crate::jobs::{Base, JobState, JobStore};
use crate::orders::{JobStatus, OrderMode};
use crate::process::{CommandPolicy, ProcessRunner};
use crate::progress::{self, Progress, ProgressLimits};
use crate::stats::JobStats;
use crate::text;
use crate::tools::guard::outside_scope;

#[derive(Debug, Args)]
pub struct JobArg {
    /// The job id (as `ork jobs` lists it; `ork/<id>` works too)
    pub job: String,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// The job id (as `ork jobs` lists it; `ork/<id>` works too). With no job, everything open.
    pub job: Option<String>,
}

#[derive(Debug, Args)]
pub struct AnswerArgs {
    /// The job that asked (its status is waiting)
    pub job: String,
    /// The answer to its question
    pub answer: String,
    /// It may change this file (or glob) too from here on (repeat for more)
    #[arg(long = "scope", value_name = "GLOB")]
    pub scope: Vec<String>,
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
    /// In a new folder with the job's commit, not in the job's own: what git doesn't show (a package it installed, a file
    /// it left in an ignored folder) can't make them pass there
    #[arg(long)]
    pub fresh: bool,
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
    /// The job id, or a plan's (p-…): all it has merged so far
    pub job: String,
    /// Only the summary: files and line counts
    #[arg(long)]
    pub stat: bool,
    /// Only this part (1, 2, …) of a long diff: each fits what an agent's shell shows of one command.
    /// Lock files and generated ones are left out
    #[arg(long, value_name = "N", conflicts_with = "stat")]
    pub part: Option<usize>,
}

#[derive(Debug, Args)]
pub struct ApplyArgs {
    /// The job ids; several land one at a time, each checked after its merge
    #[arg(required = true)]
    pub jobs: Vec<String>,
    /// With several jobs: run this check too after each merge
    #[arg(long = "check", value_name = "CMD")]
    pub checks: Vec<String>,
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
pub async fn status(ctx: &CliContext, args: StatusArgs) -> anyhow::Result<CommandResult> {
    let Some(job) = args.job else {
        return super::open::status(ctx).await;
    };
    let (_, _, store) = open(ctx).await?;
    let asked = job_id(&job);
    // A job that escalated: the last rung's status, the way `ork wait` follows it.
    let (rung, climbed) = store.last_rung(asked)?;
    if !climbed.is_empty() {
        ctx.say(&format!("{asked} went on as {}", climbed.join(" → ")));
    }
    let id = rung.as_str();
    let state = store.load(id)?;
    let report = store.load_report(id)?;

    let mut result = super::follow::with_escalated(job_result(&store, id)?, &climbed);
    // An ended job's last event is its result, which is all here already.
    if state.status.is_live()
        && let Some(last) = last_event(&store, id)
    {
        result.data.as_mut().unwrap()["last_event"] = last;
    }
    // A live job shows how far it has got, not its goal again.
    let progress = state
        .status
        .is_live()
        .then(|| job_progress(&store, id, &state, &config_for_status(ctx)));
    if let Some(progress) = &progress {
        let data = result.data.get_or_insert_with(|| json!({}));
        data["progress"] = serde_json::to_value(progress)?;
    }

    ctx.say(&format!(
        "{} · {} · {} · {}",
        state.id,
        state.status.as_str(),
        state.branch,
        age(&state)
    ));
    if let Some(progress) = &progress {
        ctx.say(&progress.line());
        if progress.files_changed.is_empty() {
            ctx.say("no files changed yet");
        } else {
            ctx.say(&format!(
                "changed so far: {}",
                progress.files_changed.join(", ")
            ));
        }
        for step in &progress.steps {
            ctx.say(&format!("  {step}"));
        }
    } else {
        ctx.say(&state.goal);
    }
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
        if !report.refused_writes.is_empty() {
            ctx.say(&format!(
                "wanted to change, outside its scope: {}",
                report.refused_writes.join(", ")
            ));
        }
        if !report.outside_scope.is_empty() {
            ctx.say(&outside_line(&report.outside_scope));
        }
        if let Some(covers) = &report.covers {
            ctx.say(&covers_line(covers));
        }
        for entry in &report.summary_unbacked {
            ctx.say(&format!("the summary names {entry}, which didn't change"));
        }
        let mut line = format!(
            "{} turns · {} repairs · {} in / {} out",
            report.turns, report.repairs_used, report.tokens.input, report.tokens.output
        );
        if let Some(cost) = report.cost {
            line += &format!(" · {}", crate::stats::money(cost));
        }
        ctx.say(&line);
        if let Some(draft) = &report.draft {
            for problem in &draft.problems {
                ctx.say(&format!("✗ {problem}"));
            }
            if let Some(file) = &draft.file {
                ctx.say(&format!("draft: {file}"));
            }
        }
    }
    if matches!(
        state.status,
        JobStatus::FailedChecks | JobStatus::GaveUp | JobStatus::Error
    ) {
        say_failed(ctx, &store, &state, report.as_ref());
    }

    Ok(result)
}

/// What a job that didn't pass leaves to know, without its logs: the failing check's lines that
/// matter, what it did last, where its work is, and the moves that work for it.
fn say_failed(
    ctx: &CliContext,
    store: &JobStore,
    state: &JobState,
    report: Option<&crate::orders::Report>,
) {
    let id = &state.id;
    let checks = report.map(|r| r.checks.as_slice()).unwrap_or_default();
    if let Some(check) = checks.iter().find(|check| check.exit != 0) {
        let output = format!("{} exited {}:\n{}", check.cmd, check.exit, check.tail);
        for line in crate::plans::detail_excerpt(&output, 6) {
            ctx.say(&format!("  {line}"));
        }
    }
    if let Some(last) = last_step(store, id) {
        ctx.say(&format!("last: {last}"));
    }
    let writes = store
        .load_order(id)
        .is_ok_and(|order| order.mode == OrderMode::Write);
    let moves = match (&state.plan, &state.plan_order) {
        // Nothing of a read-only job's is left to check or apply.
        _ if !writes => vec![format!("ork logs {id}")],
        (Some(plan), Some(order)) if state.status == JobStatus::Error => {
            vec![
                format!("ork logs {id}"),
                format!("ork plan retry {plan} {order}"),
            ]
        }
        (Some(plan), Some(order)) => vec![
            format!("ork plan retry {plan} {order}"),
            format!("ork plan merge {plan} {order}, once you've finished it in its worktree"),
            format!("ork diff {id}"),
        ],
        // It never got to a report: there's nothing to check again.
        _ if state.status == JobStatus::Error => {
            vec![format!("ork logs {id}"), format!("ork diff {id}")]
        }
        _ => vec![
            format!("ork recheck {id}"),
            format!("ork apply {id} --force"),
            format!("ork diff {id}"),
        ],
    };
    let worktree = store.worktree_path(id);
    if writes && worktree.exists() {
        ctx.say(&format!("worktree: {}", state.worktree));
    }
    ctx.say(&format!("next: {}", moves.join(" · ")));
}

/// The job's last call of a tool, in words; a job that never called one: its last step of any kind.
fn last_step(store: &JobStore, id: &str) -> Option<String> {
    let text = std::fs::read_to_string(store.paths(id).events).ok()?;
    let steps: Vec<OrkEvent> = text
        .lines()
        .filter_map(EventLine::parse)
        .map(|line| line.event)
        .filter(|event| !matches!(event, OrkEvent::Warning { .. }))
        .collect();
    let tool = steps.iter().rfind(|e| matches!(e, OrkEvent::Tool { .. }));
    tool.and_then(step_words)
        .or_else(|| steps.iter().rev().find_map(step_words))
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
        JobStatus::Waiting => exit::WAITING,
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

/// A live job's progress, from its events and its limits. A queued job has no events yet: turn 0.
pub fn job_progress(store: &JobStore, id: &str, state: &JobState, config: &OrkConfig) -> Progress {
    let text = std::fs::read_to_string(store.paths(id).events).unwrap_or_default();
    let lines: Vec<EventLine> = text.lines().filter_map(EventLine::parse).collect();
    let mut stats = JobStats::default();
    for line in &lines {
        stats.push(line);
    }
    let order = store.load_order(id).ok();
    let (max_turns, max_minutes) = match &order {
        Some(order) => (
            order.max_turns.unwrap_or(config.defaults.max_turns),
            order.max_minutes.unwrap_or(config.defaults.max_minutes),
        ),
        None => (config.defaults.max_turns, config.defaults.max_minutes),
    };
    let role = state
        .role
        .clone()
        .or_else(|| order.as_ref().map(|order| order.role_name().to_string()));
    let context_tokens = role
        .as_deref()
        .and_then(|role| config.roles.get(role))
        .map(|role| role.context_tokens);
    progress::progress(
        &lines,
        &stats,
        &ProgressLimits {
            max_turns,
            max_minutes,
            context_tokens,
            started_at: state.started_at.unwrap_or(state.created_at),
        },
        Utc::now(),
    )
}

/// The last line of the job's events.jsonl.
fn last_event(store: &JobStore, id: &str) -> Option<Value> {
    let text = std::fs::read_to_string(store.paths(id).events).ok()?;
    serde_json::from_str(text.lines().last()?).ok()
}

/// `ork diff JOB [--stat]`: what the job changed, from its base to its branch.
pub async fn diff(ctx: &CliContext, args: DiffArgs) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    let (base, branch) = if crate::plans::is_plan_id(&args.job) {
        let plan = crate::plans::PlanStore::new(&root).load(&args.job)?;
        if matches!(
            plan.status,
            crate::plans::PlanStatus::Applied | crate::plans::PlanStatus::Discarded
        ) {
            bail!(
                "plan {} was {}; its branch is gone",
                plan.id,
                plan.status.as_str()
            );
        }
        (plan.base_sha, plan.branch)
    } else {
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
        (state.base_sha, state.branch)
    };
    if let Some(n) = args.part {
        let split = diff_parts(&git, &root, &base, &branch).await?;
        let all = split.parts.len();
        let Some(part) = n.checked_sub(1).and_then(|i| split.parts.get(i)) else {
            bail!(
                "--part {n}: this diff has {all} part{}",
                if all == 1 { "" } else { "s" }
            );
        };
        if !ctx.json {
            ctx.stdout.write_str(&text::clean(&part.text));
        }
        ctx.say(&format!("part {n} of {all}{}", left_out(&split)));
        return Ok(CommandResult::ok_with(json!({
            "diff": part.text,
            "part": n,
            "parts": all,
            "files": part.files,
            "left_out": split.left_out,
        })));
    }
    let diff = git.diff(&root, &base, &branch, args.stat).await?;
    if !ctx.json {
        ctx.stdout.write_str(&text::clean(&diff));
    }
    Ok(CommandResult::ok_with(json!({ "diff": diff })))
}

/// `base..branch` in parts that fit an agent's shell.
pub async fn diff_parts(
    git: &Git,
    root: &Path,
    base: &str,
    branch: &str,
) -> anyhow::Result<crate::diff_parts::Parts> {
    let diff = git.diff(root, base, branch, false).await?;
    let changed = git.num_stat(root, base, branch).await?;
    let paths: Vec<String> = changed.into_iter().map(|file| file.path).collect();
    let generated = git.generated(root, &paths).await?;
    let limit = crate::diff_parts::PART_BYTES;
    Ok(crate::diff_parts::split(&diff, limit, &generated))
}

/// ` · left out: Cargo.lock`; nothing when nothing was.
pub fn left_out(split: &crate::diff_parts::Parts) -> String {
    match split.left_out.as_slice() {
        [] => String::new(),
        [one] => format!(" · left out: {one}"),
        [one, two] => format!(" · left out: {one}, {two}"),
        [one, two, rest @ ..] => format!(" · left out: {one}, {two} and {} more", rest.len()),
    }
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

/// `ork apply JOB…`: one job lands as it started; several land through the merge queue, one at a
/// time, each job's checks (and every `--check`) after its merge.
pub async fn apply(ctx: &CliContext, args: ApplyArgs) -> anyhow::Result<CommandResult> {
    match args.jobs.len() {
        0 => bail!("name at least one job"),
        1 => {
            if !args.checks.is_empty() {
                bail!("--check is for several jobs: one job's own checks ran in its job");
            }
            let id = args.jobs[0].clone();
            apply_one(ctx, args, &id).await
        }
        _ => apply_queue(ctx, args).await,
    }
}

/// `ork apply JOB`: merge the job's branch into the current branch, then clean up.
async fn apply_one(ctx: &CliContext, args: ApplyArgs, job: &str) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    let state = store.load(job_id(job))?;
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
                        jobs: vec![parent.clone()],
                        checks: Vec::new(),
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
    let watched = super::say_watched(ctx, &format!("job {id}"), &changed);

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
    landed(&git, &root, &store, &state, &*ctx.events).await?;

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
        "watched": watched,
    })))
}

/// `ork apply A B C`: the merge queue for loose jobs. Each job merges onto a temporary branch from
/// your branch's tip, one at a time, its own checks (and every `--check`) after its merge; the
/// first that conflicts or breaks stops it, and what merged before lands as one merge.
async fn apply_queue(ctx: &CliContext, args: ApplyArgs) -> anyhow::Result<CommandResult> {
    if args.patch {
        bail!("--patch is for one job");
    }
    let (git, root, store) = open(ctx).await?;
    // Every job first, before anything merges: one message listing every problem.
    let mut ids: Vec<String> = Vec::new();
    let mut states: Vec<JobState> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    for job in &args.jobs {
        let id = job_id(job).to_string();
        if ids.contains(&id) {
            problems.push(format!("{id} is named twice"));
            continue;
        }
        let state = store.load(&id)?;
        match state.status {
            JobStatus::Passed => {}
            JobStatus::FailedChecks | JobStatus::GaveUp if args.force => {}
            JobStatus::FailedChecks | JobStatus::GaveUp => problems.push(format!(
                "{id} is {}; look at it first (ork diff {id}), or pass --force",
                state.status.as_str()
            )),
            other => problems.push(format!(
                "{id} is {}; only a finished job can be applied",
                other.as_str()
            )),
        }
        if readonly(&store, &state) {
            problems.push(format!(
                "{id} was read-only: there's nothing to apply (ork status {id})"
            ));
        }
        if state.plan.is_some() {
            problems.push(format!(
                "{id} runs an order of a plan: it lands with its plan"
            ));
        }
        if !matches!(state.base, Some(Base::Head) | None) {
            problems.push(format!(
                "{id} started from your working tree or another job: apply it alone"
            ));
        }
        ids.push(id);
        states.push(state);
    }
    if !problems.is_empty() {
        bail!("{}", problems.join("; "));
    }
    if git.has_staged(&root).await? {
        bail!(
            "you have staged changes; commit them, or unstage them (git restore --staged .), first"
        );
    }
    let current = git.current_branch(&root).await?;
    let start = git.head_sha(&root).await?;
    let suffix = crate::jobs::new_job_id(|_| false);
    let branch = format!("ork/apply-{suffix}");
    let worktree = root.join(".ork").join("apply").join(&suffix);
    let mut queue = crate::merge::MergeQueue::open(&git, &root, &branch, &start, &worktree).await?;

    // The checks run in the merge worktree the way a plan's do (src/scheduler.rs): its links, its
    // own build cache, the sandbox (they run the grunts' code).
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let (links, _) = crate::worktree::make(&root, &worktree, &config.worktree.link);
    queue.keep(&links);
    let mut process = crate::worktree::job_runner(&ctx.env, &worktree, &config);
    // The sandbox's own files go beside the worktree, not in it: each merge cleans the worktree.
    let sandbox_dir = root.join(".ork").join("apply").join(format!("{suffix}.d"));
    std::fs::create_dir_all(&sandbox_dir)
        .with_context(|| format!("creating {}", sandbox_dir.display()))?;
    let events = &*ctx.events;
    crate::warm::ensure(&config, &ctx.env, &root, &sandbox_dir, events, &ctx.cancel).await?;
    if config.sandbox.mode != crate::config::SandboxMode::Docker {
        let (env, cancel) = (&ctx.env, &ctx.cancel);
        crate::work::set_up(&root, &worktree, &sandbox_dir, &config, env, events, cancel).await?;
    }
    let sandbox = crate::sandbox::prepare(&config, &ctx.env, &root, &worktree, &sandbox_dir)?;
    let finish = sandbox.as_ref().map(|sandbox| {
        let cache = crate::worktree::cargo_target(&ctx.env, &worktree);
        crate::sandbox::Finish::new(sandbox, &worktree, cache)
    });
    if let Some(sandbox) = &sandbox {
        process = process.with_sandbox(sandbox.clone());
    }
    let runner = CheckRunner::new(
        CommandPolicy::new(&config.allow_commands),
        process,
        Duration::from_secs(config.defaults.check_timeout_seconds),
    );

    let mut merged: Vec<usize> = Vec::new();
    let mut stopped: Option<(String, String)> = None;
    // An error (git, a cancel) mustn't leave the temporary worktree and branch behind: it's kept
    // until they're gone.
    let mut failed: Option<anyhow::Error> = None;
    for (i, state) in states.iter().enumerate() {
        let id = &state.id;
        if stopped.is_some() || failed.is_some() {
            ctx.say(&format!("{id} not tried"));
            continue;
        }
        let checks: Vec<String> = match store.load_order(id) {
            Ok(order) => order
                .checks
                .into_iter()
                .chain(args.checks.iter().cloned())
                .collect(),
            Err(err) => {
                failed = Some(err);
                continue;
            }
        };
        let goal = state.goal.lines().next().unwrap_or_default().trim();
        let message = format!("ork({id}): {}", text::ellipsize(goal, 72));
        let outcome = match queue
            .merge(
                &state.branch,
                &message,
                &checks,
                &runner,
                &*ctx.events,
                &ctx.cancel,
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => {
                failed = Some(err);
                continue;
            }
        };
        match outcome {
            crate::merge::Merge::Merged { .. } => {
                merged.push(i);
                ctx.say(&format!("{id} merged"));
            }
            crate::merge::Merge::Conflict { files } => {
                let why = format!("conflicts in {}", files.join(", "));
                ctx.say(&format!("{id} stopped: {why}"));
                stopped = Some((id.clone(), why));
            }
            crate::merge::Merge::ChecksFailed {
                failure,
                environment,
                ..
            } => {
                let mut why = format!("{} exited {}", failure.cmd, failure.exit);
                if environment {
                    why.push_str(", and it does without this job's change too");
                }
                ctx.say(&format!("{id} stopped: {why}"));
                stopped = Some((id.clone(), why));
            }
        }
    }

    // What merged lands as one merge of the temporary branch, unless it touches your uncommitted
    // files (as one apply checks). The queue and its branch go either way.
    let landing = if merged.is_empty() || failed.is_some() {
        Ok(())
    } else {
        land_queue(
            &git,
            &root,
            &store,
            &args,
            &queue,
            &start,
            &branch,
            &states,
            &merged,
            &*ctx.events,
        )
        .await
    };
    drop(finish);
    crate::worktree::unlink(&worktree, &links);
    // What landed stays landed, whatever can't be tidied up.
    if let Err(err) = queue.close().await {
        crate::worktree::left(&worktree, &err, &*ctx.events);
    }
    crate::worktree::delete_branch_or_warn(&git, &root, &branch, &*ctx.events).await;
    let _ = std::fs::remove_dir_all(&sandbox_dir);
    if let Some(err) = failed {
        return Err(err.context("nothing landed; the jobs are as they were"));
    }
    landing?;

    let all = stopped.is_none();
    let not_tried: Vec<String> = ids
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            !merged.contains(i) && stopped.as_ref().map(|(id, _)| id) != Some(&ids[*i])
        })
        .map(|(_, id)| id.clone())
        .collect();
    let applied: Vec<String> = merged.iter().map(|i| ids[*i].clone()).collect();
    Ok(CommandResult::new(
        if all { "applied" } else { "stopped" },
        if all { exit::OK } else { exit::CHECKS_FAILED },
    )
    .with_data(json!({
        "applied": applied,
        "stopped": stopped.map(|(job, why)| json!({ "job": job, "why": why })),
        "not_tried": not_tried,
        "branch": current,
        "commit": git.head_sha(&root).await?,
    })))
}

/// Lands the temporary branch on your branch and marks the merged jobs applied.
#[allow(clippy::too_many_arguments)]
async fn land_queue(
    git: &Git,
    root: &Path,
    store: &JobStore,
    args: &ApplyArgs,
    queue: &crate::merge::MergeQueue,
    start: &str,
    branch: &str,
    states: &[JobState],
    merged: &[usize],
    events: &dyn EventSink,
) -> anyhow::Result<()> {
    let changed = git.changed_paths(root, start, &queue.tip().await?).await?;
    let dirty = git.dirty_paths(root).await?;
    let overlap: Vec<&str> = changed
        .iter()
        .filter(|path| dirty.contains(path))
        .map(String::as_str)
        .collect();
    if !overlap.is_empty() {
        bail!(
            "you have uncommitted changes in files these jobs changed: {}; commit or stash them first",
            overlap.join(", ")
        );
    }
    let ids: Vec<&str> = merged.iter().map(|i| states[*i].id.as_str()).collect();
    let message = format!("ork apply: {}", ids.join(", "));
    git.merge(root, branch, args.squash, &message).await?;
    for i in merged {
        landed(git, root, store, &states[*i], events).await?;
    }
    Ok(())
}

/// A job that landed: its worktree and branch go, its status is `applied`; its files stay, for the
/// logs.
async fn landed(
    git: &Git,
    root: &Path,
    store: &JobStore,
    state: &JobState,
    events: &dyn EventSink,
) -> anyhow::Result<()> {
    let worktree = store.worktree_path(&state.id);
    if worktree.exists() {
        // Its links first: removing the worktree must not walk into what they point to.
        let links = crate::worktree::load(&store.paths(&state.id).links);
        let cache = crate::worktree::recorded_cache(&store.paths(&state.id).cache, &worktree);
        crate::worktree::remove_or_warn(git, root, &worktree, &links, cache, events).await;
    }
    crate::worktree::delete_branch_or_warn(git, root, &state.branch, events).await;
    store.set_status(&state.id, JobStatus::Applied, None)?;
    Ok(())
}

/// The lock of the job's last worker, once that one has let go of it. A job reads `waiting` a moment before its worker is done:
/// it still closes the sandbox, which takes seconds in a big folder. A new worker would find the lock taken and leave, and
/// the job would stay queued with nobody to run it. `None`: `ork run` ran it itself, with no worker.
async fn has_left(store: &JobStore, id: &str) -> anyhow::Result<Option<std::fs::File>> {
    let path = store.paths(id).dir.join("lock");
    let Ok(lock) = std::fs::File::options().write(true).open(path) else {
        return Ok(None);
    };
    // Less than the minute that an agent may give a tool.
    for _ in 0..800 {
        if lock.try_lock().is_ok() {
            return Ok(Some(lock));
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    bail!("job {id} is still tidying up after its question: answer it again in a minute")
}

/// `ork answer JOB "…"` (v0.6): a job whose grunt asked goes on with the answer, from where it
/// stopped: its worker starts again and the conversation resumes from its transcript, the answer
/// as the `ask` call's result. A plan's order: the plan goes on too.
pub async fn answer(ctx: &CliContext, args: AnswerArgs) -> anyhow::Result<CommandResult> {
    let (_, root, store) = open(ctx).await?;
    let id = job_id(&args.job);
    let asked = || {
        let state = store.load(id)?;
        if state.status != JobStatus::Waiting {
            bail!(
                "job {id} is {}: only a job that asked (waiting) takes an answer",
                state.status.as_str()
            );
        }
        Ok(state)
    };
    asked()?;
    if args.answer.trim().is_empty() {
        bail!("the answer is empty");
    }
    // Before anything changes, and again after: someone else may have answered meanwhile.
    let last_worker = has_left(&store, id).await?;
    let state = asked()?;
    if !args.scope.is_empty() {
        // A glob that isn't one is refused before anything moves; a secret file stays refused
        // whatever the scope says (the guard checks secrets before scope).
        crate::tools::guard::scope_set(&args.scope).with_context(|| "the --scope globs")?;
        let mut order = store.load_order(id)?;
        order.widen(&args.scope);
        if let (Some(plan), Some(order_id)) = (&state.plan, &state.plan_order) {
            let plans = crate::plans::PlanStore::new(&root);
            let mut plan_state = plans.load(plan)?;
            let mut plan_doc = plans.load_plan(plan)?;
            crate::plans::with_requests(
                &mut plan_doc,
                &mut plan_state,
                plans.pending_requests(plan),
            );
            if let Some(o) = plan_doc.orders.iter_mut().find(|o| &o.id == order_id) {
                o.order.widen(&args.scope);
            }
            super::plan::check_changed(ctx, &root, &plan_doc)?;
            // The plan's own process writes its files: leave the change as a request, applied
            // before the wake below starts it.
            plans.request(
                plan,
                &crate::plans::Request::Scope {
                    order: order_id.clone(),
                    scope: args.scope.clone(),
                },
            )?;
        }
        store.save_order(id, &order)?;
    }
    crate::jobs::write_atomic(&store.paths(id).answer, args.answer.as_bytes())?;
    // Its heartbeat is as old as the question: fresh, or the queued job would read as stopped.
    store.beat(id)?;
    store.set_status(id, JobStatus::Queued, None)?;
    drop(last_worker);
    if let Some(warning) = crate::work::start_worker(&store, id, &super::run::worker_env(ctx))? {
        ctx.emit(warning);
    }
    if let Some(plan) = &state.plan {
        super::plan::wake(ctx, &root, &crate::plans::PlanStore::new(&root), plan)?;
    }
    ctx.say(&format!("{id} goes on with your answer · ork wait {id}"));
    let mut result = CommandResult::new(JobStatus::Queued.as_str(), exit::OK)
        .with_data(json!({ "state": store.load(id)? }));
    result.job = Some(id.to_string());
    Ok(result)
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
pub(crate) async fn discard_one(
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
        crate::worktree::remove_or_warn(git, root, &worktree, &links, cache, &*ctx.events).await;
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
    if args.fresh {
        return in_a_fresh_folder(ctx, &store, id, &checks, config).await;
    }
    let worktree = store.worktree_path(id);
    run_checks_again(ctx, &store, id, &worktree, &checks, config, true).await
}

/// `ork recheck JOB --fresh`: a worktree of the job's commit, made and set up as a job's is, for one round of its checks.
async fn in_a_fresh_folder(
    ctx: &CliContext,
    store: &JobStore,
    id: &str,
    checks: &[String],
    config: &OrkConfig,
) -> anyhow::Result<CommandResult> {
    let (git, root, _) = open(ctx).await?;
    let own = store.worktree_path(id);
    let job = git.in_job(&root, &own).await?;
    let links = crate::worktree::load(&store.paths(id).links);
    let mut left = job.dirty_paths(&own).await?;
    left.retain(|path| !links.iter().any(|link| path.starts_with(&link.path)));
    if !left.is_empty() {
        bail!(
            "{} in the job's folder isn't committed, so a fresh one wouldn't have it: commit it there, or leave --fresh out",
            left.join(", ")
        );
    }
    let commit = job.head_sha(&own).await?;
    let dir = root.join(".ork").join("baseline").join(id);
    git.worktree_add_detached(&root, &dir, &commit).await?;
    let (links, _) = crate::worktree::make(&root, &dir, &config.worktree.link);
    let done = async {
        let (job_dir, env) = (store.paths(id).dir, &ctx.env);
        crate::work::set_up(
            &root,
            &dir,
            &job_dir,
            config,
            env,
            &*ctx.events,
            &ctx.cancel,
        )
        .await?;
        run_checks_again(ctx, store, id, &dir, checks, config, true).await
    }
    .await;
    let cache = crate::worktree::cargo_target(&ctx.env, &dir);
    crate::worktree::remove_or_warn(&git, &root, &dir, &links, cache, &*ctx.events).await;
    done
}

/// Runs `checks` in `worktree`, the job's or a fresh one, and lands the outcome: the report (marked `rechecked` when
/// asked), the status, and the result appended to events.jsonl. `recheck` and `refresh` both end
/// here, once their checks list is decided.
async fn run_checks_again(
    ctx: &CliContext,
    store: &JobStore,
    id: &str,
    worktree: &Path,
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

    let process = crate::worktree::job_runner(&ctx.env, worktree, config);
    // In the sandbox, as the job's own checks ran (v0.5), cleaned up after as a run is.
    let sandbox = crate::sandbox::prepare(
        config,
        &ctx.env,
        store.root(),
        worktree,
        &store.paths(id).dir,
    )?;
    let finish = sandbox.as_ref().map(|sandbox| {
        let cache = crate::worktree::cargo_target(&ctx.env, worktree);
        crate::sandbox::Finish::new(sandbox, worktree, cache)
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
        .run(checks, worktree, &events, &ctx.cancel)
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
    let place = match worktree == store.worktree_path(id) {
        true => "",
        false => " in a fresh folder",
    };
    let reason = run
        .failure
        .as_ref()
        .map(|failure| format!("{} exited {}{place}", failure.cmd, failure.exit));
    let mut report = report;
    report.checks = run.results;
    report.checks_pass = false; // the job's status says it now
    report.status = status;
    report.reason = reason.clone();
    report.failing_before.clear();
    report.rechecked = rechecked;
    store.write_report(id, &report)?;
    store.set_status(id, status, reason)?;
    ctx.say(&format!("{id} rechecked{place}: {}", status.as_str()));
    let result = job_result(store, id)?;
    // The job's events end with its latest result, as after a run (ork watch, the dashboard).
    FileSink::new(store.paths(id).events).emit(&result.clone().into_event());
    Ok(result)
}

/// The files outside an order's scope, for people: `outside its scope: cover.out (by a command it ran, or by hand)`.
pub fn outside_line(files: &[String]) -> String {
    let made = "by a command it ran, or by hand";
    format!("outside its scope: {} ({made})", files.join(", "))
}

/// Whether the tests notice mistakes, for people: `the tests: 11 of 12 small mistakes noticed. Not noticed:`, and those.
pub fn covers_line(covers: &crate::mistakes::Covers) -> String {
    if covers.tried == 0 {
        return "the tests: no mistake was tried on them".into();
    }
    let mut line = format!("the tests: {}", covers.in_short());
    if !covers.unnoticed.is_empty() {
        line.push_str(". Not noticed:");
    }
    for one in &covers.unnoticed {
        line.push_str(&format!("\n  {one}"));
    }
    line
}

/// Whether someone worked in the job's folder since it ended: something there isn't committed, or its branch has a
/// commit from after that. What ork put there isn't theirs.
pub(crate) async fn worked_on(ctx: &CliContext, job: Option<&str>) -> anyhow::Result<bool> {
    let (git, root, store) = open(ctx).await?;
    let Some(first) = job else {
        return Ok(false);
    };
    let (id, _) = store.last_rung(first)?;
    let (state, worktree) = (store.load(&id)?, store.worktree_path(&id));
    if !worktree.exists() {
        return Ok(false);
    }
    let in_job = git.in_job(&root, &worktree).await?;
    let links = crate::worktree::load(&store.paths(&id).links);
    let dirty = in_job.dirty_paths(&worktree).await?;
    if dirty.iter().any(|path| !under_a_link(path, &links)) {
        return Ok(true);
    }
    let tip = format!("refs/heads/{}", state.branch);
    let committed = git
        .run(
            &root,
            &["log", "-1", "--format=%ct", "--end-of-options", &tip],
        )
        .await?;
    let committed: i64 = committed.trim().parse().unwrap_or(i64::MAX);
    Ok(state
        .finished_at
        .is_none_or(|ended| committed > ended.timestamp()))
}

fn under_a_link(path: &str, links: &[crate::worktree::Link]) -> bool {
    let under = |link: &str| path == link || path.starts_with(&format!("{link}/"));
    links.iter().any(|link| under(&link.path))
}

/// `ork plan merge`: someone finished the job by hand, in its worktree. What's there is
/// committed on its branch, and its checks decide, as they did for the model. When they fail nothing
/// is lost: the commit and the worktree stay.
pub(crate) async fn take_fixed(
    ctx: &CliContext,
    id: &str,
    order: &crate::orders::Order,
) -> anyhow::Result<CommandResult> {
    let (git, root, store) = open(ctx).await?;
    let state = store.load(id)?;
    let worktree = store.worktree_path(id);
    if state.status.is_live() || !worktree.exists() {
        bail!(
            "job {id} is {}, or its worktree is gone: there's nothing finished there to take",
            state.status.as_str()
        );
    }
    let mut report = store
        .load_report(id)?
        .with_context(|| format!("job {id} has no report: it never got to work"))?;
    let config = crate::config::load(&ctx.cwd, &ctx.env)?.config;
    // In the worktree by git's own record of it, with no hooks (Git::in_job).
    let in_job = git.in_job(&root, &worktree).await?;
    if in_job.restore_git_file()? {
        ctx.emit(OrkEvent::Warning {
            code: "git_file_changed".into(),
            message: format!("job {id}'s .git file had been changed by a command; ork put it back"),
        });
    }
    // What ork linked or copied there isn't the job's.
    let links = crate::worktree::load(&store.paths(id).links);
    let leave_out: Vec<String> = links.iter().map(|l| l.path.clone()).collect();
    let mut left = in_job.dirty_paths(&worktree).await?;
    left.retain(|path| !under_a_link(path, &links));
    let secrets = crate::secrets::Secrets::new(&config.secrets.deny, &config.secrets.allow)?;
    let secret: Vec<&str> = left
        .iter()
        .map(String::as_str)
        .filter(|path| secrets.is_secret(path))
        .collect();
    if !secret.is_empty() {
        bail!(
            "{}: ork commits no secret files; take them out of {}",
            secret.join(", "),
            worktree.display()
        );
    }
    if !left.is_empty() {
        let message = format!("ork({id}): finished by hand");
        in_job.commit_all(&worktree, &message, &leave_out).await?;
    }
    report.files_changed = git.num_stat(&root, &state.base_sha, &state.branch).await?;
    if report.files_changed.is_empty() {
        bail!("job {id} changed nothing: there's nothing to merge");
    }
    // Yours to decide, so it's said and not refused.
    report.outside_scope = outside_scope(&order.write_scope, &report.files_changed);
    if !report.outside_scope.is_empty() {
        ctx.say(&format!(
            "outside its scope, and taken: {}",
            report.outside_scope.join(", ")
        ));
    }
    // A verifier's verdict was about the work before.
    report.verification = None;
    store.write_report(id, &report)?;
    let result = run_checks_again(ctx, &store, id, &worktree, &order.checks, &config, true).await?;
    let failing = result.report.as_ref();
    if let Some(check) = failing.and_then(|r| r.checks.iter().find(|check| check.exit != 0)) {
        let output = format!("{} exited {}:\n{}", check.cmd, check.exit, check.tail);
        for line in crate::plans::detail_excerpt(&output, 6) {
            ctx.say(&format!("  {line}"));
        }
    }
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
    report.outside_scope = outside_scope(&store.load_order(id)?.write_scope, &report.files_changed);
    store.write_report(id, &report)?;

    let loaded = crate::config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let order = store.load_order(id)?;
    ctx.say(&format!("{id} refreshed onto {onto}"));
    let worktree = store.worktree_path(id);
    run_checks_again(ctx, &store, id, &worktree, &order.checks, config, false).await
}

/// Asks a live job to stop and waits (up to 30 s) until it says it has.
async fn stop(ctx: &CliContext, store: &JobStore, id: &str) -> anyhow::Result<JobState> {
    crate::escalation::stop_job(store, id, &ctx.cancel).await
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

/// The config a status needs, for limits and context windows. One that doesn't load is said, and the
/// status stands without it.
pub fn config_for_status(ctx: &CliContext) -> OrkConfig {
    match config::load(&ctx.cwd, &ctx.env) {
        Ok(loaded) => loaded.config,
        Err(err) => {
            ctx.emit(OrkEvent::Warning {
                code: "config".into(),
                message: format!("{err:#}"),
            });
            OrkConfig::default()
        }
    }
}
