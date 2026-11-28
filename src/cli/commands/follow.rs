//! `ork watch` and `ork wait`: follow a job's events live, or block until the job(s) end.

use std::io::{Read, Seek};
use std::time::Duration;

use clap::Args;
use serde_json::{Value, json};

use crate::cli::{CliContext, CommandResult, exit};
use crate::events::EventLine;
use crate::git::Git;
use crate::jobs::JobStore;
use crate::process::ProcessRunner;

use super::jobs::{job_id, job_result};

#[derive(Debug, Args)]
pub struct WaitArgs {
    /// The job ids (as `ork jobs` lists them; `ork/<id>` works too)
    #[arg(required = true)]
    pub jobs: Vec<String>,
    /// Return as soon as one of the jobs has ended
    #[arg(long)]
    pub any: bool,
    /// Give up after this many seconds and return the current state
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<u64>,
}

/// `ork watch JOB`: the job's events as they happen, until the job ends.
pub async fn watch(ctx: &CliContext, args: super::jobs::JobArg) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let id = job_id(&args.job);
    let events = store.paths(id).events;

    let mut file = std::fs::File::open(&events)?;
    let mut offset: u64 = 0;
    let mut pending = String::new();
    loop {
        // What was added since the last read.
        let mut chunk = Vec::new();
        file.seek(std::io::SeekFrom::Start(offset))?;
        file.read_to_end(&mut chunk)?;
        offset = file.metadata()?.len();
        pending.push_str(&String::from_utf8_lossy(&chunk));
        // A line still being written doesn't end in `\n` yet: hold it back for the next read.
        let held = pending
            .rsplit_once('\n')
            .map(|(_, rest)| rest.len())
            .unwrap_or(pending.len());
        let complete = pending[..pending.len() - held].to_string();
        pending = pending[pending.len() - held..].to_string();
        for line in complete.lines() {
            if line.trim().is_empty() {
                continue;
            }
            // The job's own `result` line: watch ends with its own result.
            if line.contains(r#""event":"result""#) {
                continue;
            }
            if ctx.json {
                ctx.stdout.write_line(line);
            } else if let Some(line) = EventLine::parse(line) {
                ctx.emit(line.event);
            }
        }

        let state = store.load(id)?;
        if !state.status.is_live() && pending.is_empty() {
            return Ok(job_result(&store, id)?);
        }
        tokio::select! {
            _ = ctx.cancel.cancelled() => {
                let mut result = job_result(&store, id)?;
                result.exit_code = exit::OK;
                ctx.note(&format!("still running: ork cancel {id} stops it"));
                return Ok(result);
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
}

/// `ork wait JOB… [--any] [--timeout SECONDS]`: block until the job or jobs end, then the same
/// result `ork run` would have returned.
pub async fn wait(ctx: &CliContext, args: WaitArgs) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let ids: Vec<&str> = args.jobs.iter().map(|job| job_id(job)).collect();
    let deadline = args
        .timeout
        .map(|s| tokio::time::Instant::now() + Duration::from_secs(s));

    loop {
        let results: Vec<CommandResult> = ids
            .iter()
            .map(|id| job_result(&store, id))
            .collect::<anyhow::Result<_>>()?;
        let live: Vec<&str> = ids
            .iter()
            .zip(results.iter())
            .filter(|(_, r)| {
                r.data.as_ref().unwrap()["state"]["status"]
                    .as_str()
                    .is_some_and(|s| matches!(s, "queued" | "running"))
            })
            .map(|(id, _)| *id)
            .collect();

        if ids.len() == 1 {
            if live.is_empty() {
                return Ok(results[0].clone());
            }
        } else if args.any {
            if let Some((id, result)) = ids
                .iter()
                .zip(results.iter())
                .find(|(id, _)| !live.contains(id))
            {
                let mut result = result.clone();
                let waiting: Vec<&str> = live.iter().copied().filter(|live_id| live_id != id).collect();
                result.data.as_mut().unwrap()["waiting"] = json!(waiting);
                return Ok(result);
            }
        } else if live.is_empty() {
            let jobs: Vec<Value> = results
                .iter()
                .zip(ids.iter())
                .map(|(r, id)| {
                    json!({
                        "job": id,
                        "status": r.status,
                        "exit_code": r.exit_code,
                        "report": r.report,
                    })
                })
                .collect();
            let code = if results.iter().any(|r| r.status == "error") {
                exit::ERROR
            } else if results
                .iter()
                .any(|r| matches!(r.status.as_str(), "failed_checks" | "gave_up"))
            {
                exit::CHECKS_FAILED
            } else {
                exit::OK
            };
            return Ok(CommandResult::new("ok", code).with_data(json!({ "jobs": jobs })));
        }

        // The deadline passed, or Ctrl+C: the current state, marked `timed_out`.
        let done = deadline.is_some_and(|d| tokio::time::Instant::now() >= d)
            || ctx.cancel.is_cancelled();
        if done {
            let mut data = if ids.len() == 1 {
                let mut result = results[0].clone();
                result.exit_code = exit::OK;
                result.data.take()
            } else {
                let jobs: Vec<Value> = results
                    .iter()
                    .zip(ids.iter())
                    .map(|(r, id)| {
                        json!({
                            "job": id,
                            "status": r.status,
                            "exit_code": r.exit_code,
                            "report": r.report,
                        })
                    })
                    .collect();
                Some(json!({ "jobs": jobs }))
            };
            data.as_mut().unwrap()["timed_out"] = json!(true);
            return Ok(CommandResult::ok_with(data.unwrap()));
        }

        tokio::select! {
            _ = ctx.cancel.cancelled() => {}
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
}

/// The repo's git and job store, from wherever in the repo `ork` runs.
async fn open(ctx: &CliContext) -> anyhow::Result<(Git, std::path::PathBuf, JobStore)> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let store = JobStore::new(&root);
    Ok((git, root, store))
}
