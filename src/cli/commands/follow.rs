//! `ork watch` and `ork wait`: follow a job's events live, or block until the job(s) end.

use std::io::{Read, Seek};
use std::time::Duration;

use anyhow::Context;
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

/// `data.escalated`: the jobs a job climbed through to reach this result (none: unchanged).
pub fn with_escalated(mut result: CommandResult, climbed: &[String]) -> CommandResult {
    if !climbed.is_empty()
        && let Some(data) = result.data.as_mut()
    {
        data["escalated"] = json!(climbed);
    }
    result
}

/// `ork watch JOB`: the job's events as they happen, until the job ends.
pub async fn watch(ctx: &CliContext, args: super::jobs::JobArg) -> anyhow::Result<CommandResult> {
    let (_, _, store) = open(ctx).await?;
    let id = job_id(&args.job);
    // An unknown job is an error that says so, not a missing file.
    store.load(id)?;
    let events = store.paths(id).events;

    let mut file = std::fs::File::open(&events)
        .with_context(|| format!("job {id} has no events yet ({})", events.display()))?;
    let mut offset: u64 = 0;
    // Bytes, not text, until a line is whole: a read can end inside a multi-byte character.
    let mut pending: Vec<u8> = Vec::new();
    loop {
        // The status first, then the read: a job that had ended before the read has written
        // everything by then, so nothing written after the status check is lost.
        let ended = !store.load(id)?.status.is_live();
        // What was added since the last read; the offset moves by what was read (the file may
        // have grown since).
        let mut chunk = Vec::new();
        file.seek(std::io::SeekFrom::Start(offset))?;
        file.read_to_end(&mut chunk)?;
        offset += chunk.len() as u64;
        pending.extend_from_slice(&chunk);
        // A line still being written doesn't end in `\n` yet: hold it back for the next read.
        let whole = pending
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |i| i + 1);
        let complete: Vec<u8> = pending.drain(..whole).collect();
        for line in String::from_utf8_lossy(&complete).lines() {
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

        // Ended: what's left without a newline will never be finished (a writer killed mid-line).
        if ended {
            return job_result(&store, id);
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

    // An unknown job is an error at once, not after the wait.
    for id in &ids {
        store.load(id)?;
    }
    loop {
        let mut live = Vec::new();
        let mut results = Vec::new();
        for id in &ids {
            // A job that escalated is waited for up its ladder: the last rung's result.
            let (rung, climbed) = store.last_rung(id)?;
            if store.load(&rung)?.status.is_live() {
                live.push(*id);
            }
            results.push(with_escalated(job_result(&store, &rung)?, &climbed));
        }

        if ids.len() == 1 && live.is_empty() {
            return Ok(results.remove(0));
        }
        if ids.len() > 1 && args.any {
            if let Some(i) = ids.iter().position(|id| !live.contains(id)) {
                let mut result = results.remove(i);
                if let Some(data) = result.data.as_mut() {
                    data["waiting"] = json!(live);
                }
                return Ok(result);
            }
        } else if ids.len() > 1 && live.is_empty() {
            // The worst of them decides the exit code: an error, then failed checks.
            let code = results
                .iter()
                .map(|r| r.exit_code)
                .find(|code| *code == exit::ERROR)
                .or_else(|| {
                    results
                        .iter()
                        .map(|r| r.exit_code)
                        .find(|code| *code == exit::CHECKS_FAILED)
                })
                .unwrap_or(exit::OK);
            return Ok(CommandResult::new("ok", code).with_data(jobs_data(&ids, &results)));
        }

        // The deadline passed, or Ctrl+C: the state as it is, marked `timed_out`, exit 0.
        let done =
            deadline.is_some_and(|d| tokio::time::Instant::now() >= d) || ctx.cancel.is_cancelled();
        if done {
            let mut result = if ids.len() == 1 {
                let mut result = results.remove(0);
                result.exit_code = exit::OK;
                result
            } else {
                CommandResult::ok_with(jobs_data(&ids, &results))
            };
            if let Some(data) = result.data.as_mut() {
                data["timed_out"] = json!(true);
            }
            return Ok(result);
        }

        tokio::select! {
            _ = ctx.cancel.cancelled() => {}
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
}

/// `data.jobs` for several jobs: each one's status, exit code and report.
fn jobs_data(ids: &[&str], results: &[CommandResult]) -> Value {
    let jobs: Vec<Value> = ids
        .iter()
        .zip(results)
        .map(|(id, r)| {
            json!({
                "job": id,
                "status": r.status,
                "exit_code": r.exit_code,
                "report": r.report,
            })
        })
        .collect();
    json!({ "jobs": jobs })
}

/// The repo's git and job store, from wherever in the repo `ork` runs.
async fn open(ctx: &CliContext) -> anyhow::Result<(Git, std::path::PathBuf, JobStore)> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let store = JobStore::new(&root);
    Ok((git, root, store))
}
