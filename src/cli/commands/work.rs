//! `ork __work JOB` (hidden): the background worker that `ork run --detach` starts. It runs one
//! queued job to its end through `work::run_job`, the same path a foreground run takes, with the
//! events going only to the job's `events.jsonl` (its own stdout and stderr are `worker.log`).

use std::fs::File;

use anyhow::{Context, bail};
use clap::Args;

use crate::cli::{CliContext, CommandResult};
use crate::config;
use crate::git::Git;
use crate::jobs::JobStore;
use crate::orders::JobStatus;
use crate::process::ProcessRunner;
use crate::work;

#[derive(Debug, Args)]
pub struct WorkArgs {
    /// The queued job to run
    pub job: String,
}

pub async fn run(ctx: &CliContext, args: WorkArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let store = JobStore::new(&root);
    let id = args.job.as_str();
    let state = store.load_raw(id)?;
    if state.status != JobStatus::Queued {
        bail!(
            "job {id} is {}, not queued: nothing to run",
            state.status.as_str()
        );
    }
    // One worker per job: the lock is held for the whole run, and the OS lets go of it if this
    // process dies, so a second worker (or a retry) can tell.
    let lock_path = store.paths(id).dir.join("lock");
    let lock =
        File::create(&lock_path).with_context(|| format!("creating {}", lock_path.display()))?;
    if lock.try_lock().is_err() {
        bail!("job {id} already has a worker");
    }
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let result = work::run_job(&store, id, &config, &ctx.env, None, ctx.cancel.clone()).await;
    drop(lock);
    Ok(result)
}
