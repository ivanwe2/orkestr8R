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
use crate::plans::{self, Plan, PlanState, PlanStatus, PlanStore};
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
