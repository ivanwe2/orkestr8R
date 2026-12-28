//! `ork __work JOB` (hidden): the background worker that `ork run --detach` starts. It runs one
//! queued job to its end through `work::run_job`, the same path a foreground run takes, with the
//! events going only to the job's `events.jsonl` (its own stdout and stderr are `worker.log`).

use std::fs::File;

use anyhow::{Context, bail};
use clap::Args;

use crate::cli::{CliContext, CommandResult};
use crate::config;
use crate::events::FileSink;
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
    if !crate::jobs::lock_briefly(&lock) {
        bail!("job {id} already has a worker");
    }
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let result = work::run_job(&store, id, &config, &ctx.env, None, ctx.cancel.clone()).await;
    // Each rung of an escalated job runs in a process of its own: only the last one has something to
    // say, under the id the job was started as. A plan speaks for its own jobs, a job you cancelled
    // tells you nothing new, and you're watching one you started without `--detach` (it had no
    // worker, so no lock file).
    let ended = store.load(id).ok().and_then(|state| {
        let started_as = store.first_rung(id).ok()?;
        let cancelled = state.reason.as_deref() == Some("cancelled");
        let watched = !store.paths(&started_as).dir.join("lock").exists();
        let quiet = state.escalated_to.is_some() || state.plan.is_some() || cancelled || watched;
        (!quiet).then_some((started_as, state.status))
    });
    // Nobody waits for the message: an answer may start the job's next worker meanwhile.
    drop(lock);
    if let Some((started_as, status)) = ended {
        let report = store.load_report(id).ok().flatten();
        let duration = report.map_or(0.0, |report| report.duration_s);
        let events = FileSink::new(store.paths(id).events);
        crate::notify::notify_job(&config, &ctx.env, &started_as, status, duration, &events).await;
    }
    Ok(result)
}
