//! `ork plan check PLAN.json`: validate a plan and print its orders in the order of their needs.
//! Running a plan (`ork plan run`) is a later task.

use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config;
use crate::git::Git;
use crate::plans::{self, Plan};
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
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// The plan file (JSON, see docs/cli.md)
    pub file: PathBuf,
}

pub async fn run(ctx: &CliContext, args: PlanArgs) -> anyhow::Result<CommandResult> {
    match args.command {
        PlanCommand::Check(args) => check(ctx, args).await,
    }
}

async fn check(ctx: &CliContext, args: CheckArgs) -> anyhow::Result<CommandResult> {
    let text = std::fs::read_to_string(&args.file)
        .with_context(|| format!("{}: can't read the plan", args.file.display()))?;
    let plan: Plan = serde_json::from_str(&text)
        .with_context(|| format!("{}: the plan isn't valid JSON", args.file.display()))?;

    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let loaded = config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let policy = CommandPolicy::new(&config.allow_commands);

    let runner = ProcessRunner::new(ctx.env.clone());
    let problems = plans::validate(&plan, &root, &policy, config, runner.env());
    if !problems.is_empty() {
        bail!("the plan has problems:\n  {}", problems.join("\n  "));
    }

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
