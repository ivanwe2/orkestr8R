//! `ork move JOB [--role X]`: stop a job, keep its work, and go on from it with another model
//! (src/escalation.rs). In a plan too: it follows the job by itself.

use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config;
use crate::escalation;
use crate::git::Git;
use crate::jobs::JobStore;
use crate::process::ProcessRunner;

#[derive(Debug, Args)]
pub struct MoveArgs {
    /// The job id: one that runs, or waits for its turn
    pub job: String,
    /// The role that goes on (default: the cheapest free one of routing.pool, within the order's budget)
    #[arg(long, value_name = "NAME")]
    pub role: Option<String>,
}

pub async fn run(ctx: &CliContext, args: MoveArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let env = super::run::worker_env(ctx);
    let store = JobStore::new(&root);
    let job = super::jobs::job_id(&args.job);
    // A job that went on as another one: the one that runs now is meant.
    let (job, _) = store.last_rung(job)?;
    let role = args.role.as_deref();
    let moved = escalation::move_job(&store, &job, role, &config, &env, &ctx.cancel).await?;
    ctx.say(&format!(
        "{} goes on as {} on {} · ork wait {}",
        moved.from, moved.to, moved.role, moved.to
    ));
    Ok(CommandResult::ok_with(json!(moved)))
}
