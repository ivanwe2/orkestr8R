//! `ork plan …` (v0.6): check a plan, run it (src/scheduler.rs does the work), and the hidden
//! `ork __plan ID`, the plan's background process.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config::{self, OrkConfig};
use crate::events::{CompositeSink, EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::JobStore;
use crate::plans::{self, OrderStatus, Plan, PlanOrder, PlanState, PlanStatus, PlanStore, Request};
use crate::process::detach::{self, Detached};
use crate::process::{CommandPolicy, ProcessRunner};

#[derive(Debug, Args)]
pub struct PlanArgs {
    #[command(subcommand)]
    pub command: PlanCommand,
}

#[derive(Debug, Subcommand)]
pub enum PlanCommand {
    /// Validate a plan: its orders, what they need, what may not run side by side
    Check(CheckArgs),
    /// Run a plan: its branch, its orders as what they need merges, the merge queue
    Run(RunArgs),
    /// One plan: each order's status and job, what's held and why, what you can do
    Status(PlanIdArg),
    /// Wait until a plan is done (0), waiting for you (3) or failed (1)
    Wait(WaitArgs),
    /// Run a held order again, from the plan's branch as it is now
    Retry(RetryArgs),
    /// Drop an order, and the orders that need it
    Drop(OrderArg),
    /// Add an order to a plan (a fix), with its id and needs
    Add(AddArgs),
    /// Stop a plan and its running jobs; their work stays
    Cancel(PlanIdArg),
}

#[derive(Debug, Args)]
pub struct PlanIdArg {
    /// The plan id (p-…)
    pub plan: String,
}

#[derive(Debug, Args)]
pub struct WaitArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// Give up after this many seconds: the plan as it is, marked timed_out (exit 0)
    #[arg(long, value_name = "S")]
    pub timeout: Option<u64>,
}

#[derive(Debug, Args)]
pub struct RetryArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// The held order's id
    pub order: String,
    /// Run it on this role instead
    #[arg(long, value_name = "NAME")]
    pub role: Option<String>,
    /// Add this to the order's context: what to do differently
    #[arg(long, value_name = "TEXT")]
    pub context: Option<String>,
    /// It needs this order merged first, too (one you added, say)
    #[arg(long = "needs", value_name = "ORDER")]
    pub needs: Vec<String>,
}

#[derive(Debug, Args)]
pub struct OrderArg {
    /// The plan id (p-…)
    pub plan: String,
    /// The order's id
    pub order: String,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// The order (JSON: an order with its `id` and `needs`, as in a plan)
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// The plan file (JSON, see docs/cli.md)
    #[arg(required_unless_present = "resume", conflicts_with = "resume")]
    pub file: Option<PathBuf>,
    /// Run it in the background: this returns its id at once
    #[arg(long)]
    pub detach: bool,
    /// Carry on with a plan whose process stopped (or that waits, once you've seen to it)
    #[arg(long, value_name = "ID")]
    pub resume: Option<String>,
}

/// `ork __plan ID` (hidden): the plan's background process, started by `ork plan run --detach`.
#[derive(Debug, Args)]
pub struct WorkArgs {
    pub plan: String,
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// The plan file (JSON, see docs/cli.md)
    pub file: PathBuf,
}

pub async fn run(ctx: &CliContext, args: PlanArgs) -> anyhow::Result<CommandResult> {
    match args.command {
        PlanCommand::Check(args) => check(ctx, args).await,
        PlanCommand::Run(args) => run_plan(ctx, args).await,
        PlanCommand::Status(args) => status(ctx, args).await,
        PlanCommand::Wait(args) => wait(ctx, args).await,
        PlanCommand::Retry(args) => retry(ctx, args).await,
        PlanCommand::Drop(args) => drop_order(ctx, args).await,
        PlanCommand::Add(args) => add(ctx, args).await,
        PlanCommand::Cancel(args) => cancel(ctx, args).await,
    }
}

/// The plan in `file`, checked: every problem at once, as `ork plan check` says them.
fn read_checked(
    ctx: &CliContext,
    file: &Path,
    root: &Path,
    config: &OrkConfig,
) -> anyhow::Result<Plan> {
    let text = std::fs::read_to_string(file)
        .with_context(|| format!("{}: can't read the plan", file.display()))?;
    let plan: Plan = serde_json::from_str(&text)
        .with_context(|| format!("{}: the plan isn't valid JSON", file.display()))?;
    let policy = CommandPolicy::new(&config.allow_commands);
    let runner = ProcessRunner::new(ctx.env.clone());
    let problems = plans::validate(&plan, root, &policy, config, runner.env());
    if !problems.is_empty() {
        bail!("the plan has problems:\n  {}", problems.join("\n  "));
    }
    Ok(plan)
}

async fn check(ctx: &CliContext, args: CheckArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let loaded = config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let plan = read_checked(ctx, &args.file, &root, config)?;

    let orders = plans::in_order(&plan);
    let mut may_overlap: Vec<Vec<String>> = vec![Vec::new(); orders.len()];
    for o in &orders {
        ctx.say(&o.id);
        if !o.needs.is_empty() {
            ctx.say(&format!("  needs {}", o.needs.join(", ")));
        }
    }
    for (i, a) in orders.iter().enumerate() {
        for (j, b) in orders.iter().enumerate().skip(i + 1) {
            if plans::scopes_may_overlap(&a.order.write_scope, &b.order.write_scope) {
                ctx.say(&format!(
                    "{} and {} may overlap (write_scope): they won't run side by side",
                    a.id, b.id
                ));
                may_overlap[i].push(b.id.clone());
                may_overlap[j].push(a.id.clone());
            }
        }
    }

    let data = json!({
        "orders": orders.iter().enumerate().map(|(i, o)| json!({
            "id": o.id,
            "needs": o.needs,
            "may_overlap": may_overlap[i],
        })).collect::<Vec<_>>(),
    });
    Ok(CommandResult::ok_with(data))
}

/// `ork plan run`: a new plan from a file (checked first), or `--resume ID`; here (it waits, like
/// `ork run`) or in its own background process (`--detach`).
async fn run_plan(ctx: &CliContext, args: RunArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let problems = config.validate();
    if !problems.is_empty() {
        bail!("the config has problems:\n  {}", problems.join("\n  "));
    }
    let plans = PlanStore::new(&root);
    let env = super::run::worker_env(ctx);
    let id = match (&args.resume, &args.file) {
        (Some(id), _) => {
            let state = plans.load(id)?;
            if matches!(
                state.status,
                PlanStatus::Done | PlanStatus::Applied | PlanStatus::Discarded
            ) {
                bail!(
                    "plan {id} is {}: there's nothing to carry on with",
                    state.status.as_str()
                );
            }
            id.clone()
        }
        (None, Some(file)) => {
            let plan = read_checked(ctx, file, &root, &config)?;
            crate::sandbox::check(&config.sandbox, &ctx.env)?;
            git.add_exclude(&root, ".ork/").await?;
            let head = git
                .head_sha(&root)
                .await
                .context("the repository has no commits yet")?;
            let base = plan.base.clone().unwrap_or_else(|| "head".to_string());
            let base_sha = if base == "worktree" {
                git.snapshot(&root).await?.unwrap_or(head)
            } else {
                if !git.is_clean(&root).await? {
                    ctx.emit(OrkEvent::Warning {
                        code: "dirty_checkout".into(),
                        message: "your checkout has uncommitted changes; the plan starts from \
                                  HEAD, so they're not in it (\"base\": \"worktree\" takes them)"
                            .into(),
                    });
                }
                head
            };
            let state = plans.create(&plan, &base, &base_sha)?;
            let started = OrkEvent::Plan {
                plan: state.id.clone(),
                name: state.name.clone(),
                orders: state.orders.iter().map(|o| o.id.clone()).collect(),
                branch: state.branch.clone(),
                base: state.base.clone(),
            };
            ctx.emit(started.clone());
            FileSink::new(plans.paths(&state.id).events).emit(&started);
            if let Some(dir) =
                crate::queue::state_dir(&ctx.env).filter(|_| ctx.env.get("ORK_EVAL").is_none())
            {
                let _ = crate::jobs::remember_repo(&dir, &root);
            }
            state.id
        }
        (None, None) => bail!("a plan file, or --resume ID"),
    };

    if args.detach {
        let exe = detach::ork_exe(&env)?;
        let started = detach::spawn_detached(
            &exe,
            &["__plan".to_string(), id.clone()],
            &root,
            &env,
            &plans.paths(&id).log,
        )?;
        if let Detached::InCallersJob = started {
            ctx.emit(OrkEvent::Warning {
                code: "worker_in_job".into(),
                message: "the plan's process couldn't leave this program's job object: if \
                          whatever started ork closes it, the plan stops too (ork plan run \
                          --resume carries on)"
                    .into(),
            });
        }
        ctx.say(&format!(
            "plan {id} runs in the background; its state: .ork/plans/{id}/state.json"
        ));
        let state = plans.load(&id)?;
        return Ok(
            CommandResult::new(PlanStatus::Running.as_str(), crate::cli::exit::OK)
                .with_data(json!({ "plan": state })),
        );
    }

    let _lock = plans.lock(&id)?;
    let file: Arc<dyn EventSink> = Arc::new(FileSink::new(plans.paths(&id).events));
    let events = CompositeSink(vec![ctx.events.clone(), file]);
    let state = crate::scheduler::run(&root, &id, &config, &env, &events, &ctx.cancel).await?;
    Ok(finished(ctx, &state))
}

/// `ork __plan ID`: runs the plan to where it stops, its events going only to its events.jsonl
/// (its own output is worker.log).
pub async fn work(ctx: &CliContext, args: WorkArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let plans = PlanStore::new(&root);
    let id = args.plan.as_str();
    plans.load(id)?;
    let _lock = plans.lock(id)?;
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let events = FileSink::new(plans.paths(id).events);
    let state = crate::scheduler::run(&root, id, &config, &ctx.env, &events, &ctx.cancel).await?;
    Ok(finished(ctx, &state))
}

/// The plan's result: its state, and a line for people.
fn finished(ctx: &CliContext, state: &PlanState) -> CommandResult {
    let (merged, all) = state.merged();
    ctx.say(&match state.status {
        PlanStatus::Done => format!(
            "plan {} done: {merged} of {all} orders merged on {}",
            state.id, state.branch
        ),
        PlanStatus::Waiting => format!(
            "plan {} waits for you ({}): {merged} of {all} orders merged on {}",
            state.id,
            state.reason.as_deref().unwrap_or("held"),
            state.branch
        ),
        other => format!(
            "plan {} {}{}",
            state.id,
            other.as_str(),
            state
                .reason
                .as_ref()
                .map(|r| format!(": {r}"))
                .unwrap_or_default()
        ),
    });
    CommandResult::new(state.status.as_str(), state.status.exit_code())
        .with_data(json!({ "plan": state }))
}

/// The repo and its plans, from wherever in it `ork` runs.
async fn open(ctx: &CliContext) -> anyhow::Result<(Git, PathBuf, PlanStore)> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let plans = PlanStore::new(&root);
    Ok((git, root, plans))
}

/// The hint for a plan whose process is gone.
fn stale_hint(id: &str) -> String {
    format!("plan {id}'s process is gone (its heartbeat stopped): ork plan run --resume {id}")
}

/// `ork plan status`: the plan, each order (its last job, minutes, cost), and for each held order
/// why and what to do.
async fn status(ctx: &CliContext, args: PlanIdArg) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let state = plans.load(&args.plan)?;
    let plan = plans.load_plan(&args.plan)?;
    let jobs = JobStore::new(&root);
    let stale = plans.is_stale(&state);
    let (merged, all) = state.merged();
    ctx.say(&format!(
        "plan {}{} {}{} · {merged} of {all} merged on {}",
        state.id,
        state
            .name
            .as_ref()
            .map(|n| format!(" ({n})"))
            .unwrap_or_default(),
        state.status.as_str(),
        state
            .reason
            .as_ref()
            .map(|r| format!(": {r}"))
            .unwrap_or_default(),
        state.branch
    ));
    if stale {
        ctx.say(&format!("  {}", stale_hint(&state.id)));
    }
    for o in &state.orders {
        let mut line = format!("  {:<12} {:<8}", o.id, o.status.as_str());
        let last = o
            .job
            .as_ref()
            .and_then(|job| jobs.last_rung(job).ok())
            .map(|(last, _)| last);
        if let Some(last) = &last {
            line.push_str(&format!(" job {last}"));
            if let Ok(Some(report)) = jobs.load_report(last) {
                line.push_str(&format!(" · {:.1} min", report.duration_s / 60.0));
                if let Some(cost) = report.cost.filter(|c| *c > 0.0) {
                    line.push_str(&format!(" · ${cost:.2}"));
                }
            }
        }
        if o.status == OrderStatus::Pending
            && let Some(p) = plan.orders.iter().find(|p| p.id == o.id)
            && !p.needs.is_empty()
        {
            line.push_str(&format!(" · needs {}", p.needs.join(", ")));
        }
        if let Some(reason) = &o.reason {
            line.push_str(&format!(": {reason}"));
        }
        ctx.say(&line);
        if o.status == OrderStatus::Held {
            if let Some(detail) = &o.detail {
                for detail_line in detail.lines().take(6) {
                    ctx.say(&format!("      {detail_line}"));
                }
            }
            ctx.say(&format!(
                "      next: ork plan retry {id} {order} [--context \"…\"] [--role R] [--needs ORDER] · ork plan drop {id} {order}{diff}",
                id = state.id,
                order = o.id,
                diff = last
                    .as_ref()
                    .map(|j| format!(" · ork diff {j}"))
                    .unwrap_or_default()
            ));
        }
    }
    Ok(
        CommandResult::new(state.status.as_str(), state.status.exit_code())
            .with_data(json!({ "plan": state, "stale": stale })),
    )
}

/// `ork plan wait`: until the plan isn't running any more. A plan whose process is gone is an
/// error, with the way to carry on.
async fn wait(ctx: &CliContext, args: WaitArgs) -> anyhow::Result<CommandResult> {
    let (_, _, plans) = open(ctx).await?;
    let deadline = args
        .timeout
        .map(|s| tokio::time::Instant::now() + std::time::Duration::from_secs(s));
    loop {
        let state = plans.load(&args.plan)?;
        if state.status != PlanStatus::Running {
            return Ok(finished(ctx, &state));
        }
        if plans.is_stale(&state) {
            bail!("{}", stale_hint(&state.id));
        }
        if deadline.is_some_and(|d| tokio::time::Instant::now() >= d) || ctx.cancel.is_cancelled() {
            return Ok(
                CommandResult::new(state.status.as_str(), crate::cli::exit::OK)
                    .with_data(json!({ "plan": state, "timed_out": true })),
            );
        }
        tokio::select! {
            _ = ctx.cancel.cancelled() => {}
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
    }
}

/// Leaves `request` for the plan's process, and starts one when none runs (a plan that waits has
/// none): marked `running` first, under its lock, so a `wait` right after doesn't see it waiting.
fn send(
    ctx: &CliContext,
    root: &Path,
    plans: &PlanStore,
    id: &str,
    request: &Request,
) -> anyhow::Result<()> {
    plans.request(id, request)?;
    let Ok(lock) = plans.lock(id) else {
        // Its process holds the lock: it applies the request within a second.
        return Ok(());
    };
    let mut state = plans.load(id)?;
    state.status = PlanStatus::Running;
    state.reason = None;
    state.finished_at = None;
    plans.save(&mut state)?;
    plans.beat(id)?;
    drop(lock);
    let env = super::run::worker_env(ctx);
    let exe = detach::ork_exe(&env)?;
    detach::spawn_detached(
        &exe,
        &["__plan".to_string(), id.to_string()],
        root,
        &env,
        &plans.paths(id).log,
    )?;
    Ok(())
}

/// The plan and its state, for a move on one of its orders: refused once the plan has landed or
/// gone.
fn for_a_move(plans: &PlanStore, id: &str) -> anyhow::Result<(Plan, PlanState)> {
    let state = plans.load(id)?;
    if matches!(state.status, PlanStatus::Applied | PlanStatus::Discarded) {
        bail!("plan {id} is {}", state.status.as_str());
    }
    let mut plan = plans.load_plan(id)?;
    let mut state = state;
    plans::with_requests(&mut plan, &mut state, plans.pending_requests(id));
    Ok((plan, state))
}

/// `plan` with a change, checked as a whole as `ork plan check` would.
fn check_changed(ctx: &CliContext, root: &Path, plan: &Plan) -> anyhow::Result<()> {
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let policy = CommandPolicy::new(&config.allow_commands);
    let runner = ProcessRunner::new(ctx.env.clone());
    let problems = plans::validate(plan, root, &policy, &config, runner.env());
    if !problems.is_empty() {
        bail!(
            "that would give the plan problems:\n  {}",
            problems.join("\n  ")
        );
    }
    Ok(())
}

async fn retry(ctx: &CliContext, args: RetryArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let (mut plan, state) = for_a_move(&plans, &args.plan)?;
    let status = state
        .order(&args.order)
        .map(|o| o.status)
        .with_context(|| format!("plan {} has no order {}", args.plan, args.order))?;
    if status != OrderStatus::Held {
        bail!(
            "order {} is {}: only a held order is retried",
            args.order,
            status.as_str()
        );
    }
    for need in &args.needs {
        if state.order(need).map(|o| o.status) == Some(OrderStatus::Dropped) {
            bail!("order {need} was dropped: it can't be needed");
        }
    }
    // The order as it will run, checked with the rest.
    if let Some(o) = plan.orders.iter_mut().find(|o| o.id == args.order) {
        if let Some(role) = &args.role {
            o.order.role = Some(role.clone());
        }
        o.needs.extend(args.needs.iter().cloned());
    }
    check_changed(ctx, &root, &plan)?;
    send(
        ctx,
        &root,
        &plans,
        &args.plan,
        &Request::Retry {
            order: args.order.clone(),
            role: args.role,
            context: args.context,
            needs: args.needs,
        },
    )?;
    ctx.say(&format!(
        "{} runs again in plan {} · ork plan wait {}",
        args.order, args.plan, args.plan
    ));
    Ok(CommandResult::ok_with(
        json!({ "plan": args.plan, "order": args.order }),
    ))
}

async fn drop_order(ctx: &CliContext, args: OrderArg) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let (plan, state) = for_a_move(&plans, &args.plan)?;
    match state.order(&args.order).map(|o| o.status) {
        None => bail!("plan {} has no order {}", args.plan, args.order),
        Some(OrderStatus::Merged) => bail!(
            "order {} is merged on the plan's branch already",
            args.order
        ),
        Some(_) => {}
    }
    let dropped: Vec<String> = plans::with_dependents(&plan, &args.order)
        .into_iter()
        .filter(|o| state.order(o).map(|s| s.status) != Some(OrderStatus::Merged))
        .collect();
    send(
        ctx,
        &root,
        &plans,
        &args.plan,
        &Request::Drop {
            order: args.order.clone(),
        },
    )?;
    ctx.say(&format!(
        "dropped from plan {}: {}",
        args.plan,
        dropped.join(", ")
    ));
    Ok(CommandResult::ok_with(
        json!({ "plan": args.plan, "dropped": dropped }),
    ))
}

async fn add(ctx: &CliContext, args: AddArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let (mut plan, state) = for_a_move(&plans, &args.plan)?;
    let text = std::fs::read_to_string(&args.file)
        .with_context(|| format!("{}: can't read the order", args.file.display()))?;
    let order: PlanOrder = serde_json::from_str(&text)
        .with_context(|| format!("{}: the order isn't valid JSON", args.file.display()))?;
    for need in &order.needs {
        if state.order(need).map(|o| o.status) == Some(OrderStatus::Dropped) {
            bail!("order {need} was dropped: it can't be needed");
        }
    }
    plan.orders.push(order.clone());
    check_changed(ctx, &root, &plan)?;
    let id = order.id.clone();
    send(
        ctx,
        &root,
        &plans,
        &args.plan,
        &Request::Add {
            order: Box::new(order),
        },
    )?;
    ctx.say(&format!(
        "{id} added to plan {} · ork plan wait {}",
        args.plan, args.plan
    ));
    Ok(CommandResult::ok_with(
        json!({ "plan": args.plan, "order": id }),
    ))
}

/// `ork plan cancel`: its process stops it (its running jobs too); with no process, it's marked
/// here.
async fn cancel(ctx: &CliContext, args: PlanIdArg) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let state = plans.load(&args.plan)?;
    if !matches!(state.status, PlanStatus::Running | PlanStatus::Waiting) {
        bail!(
            "plan {} is {}: nothing to cancel",
            args.plan,
            state.status.as_str()
        );
    }
    if let Ok(_lock) = plans.lock(&args.plan) {
        // No process: its jobs may still run (it died); they stop too.
        let mut state = plans.load(&args.plan)?;
        let jobs = JobStore::new(&root);
        for o in &state.orders {
            if o.status == OrderStatus::Running
                && let Some(job) = &o.job
                && let Ok((last, _)) = jobs.last_rung(job)
            {
                let _ = jobs.request_cancel(&last);
            }
        }
        state.status = PlanStatus::Error;
        state.reason = Some("cancelled".into());
        state.finished_at = Some(chrono::Utc::now());
        plans.save(&mut state)?;
        return Ok(finished(ctx, &state));
    }
    plans.request_cancel(&args.plan)?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let state = plans.load(&args.plan)?;
        if state.status != PlanStatus::Running {
            return Ok(finished(ctx, &state));
        }
        if tokio::time::Instant::now() >= deadline {
            bail!(
                "plan {} didn't stop within 30 s; ork plan status {}",
                args.plan,
                args.plan
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}
