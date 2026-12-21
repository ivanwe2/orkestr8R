//! One job's run, wherever it runs: `ork run` in the foreground, or the background worker
//! (`ork __work JOB`, v0.2). The job already exists (`queued`, its worktree made, its `start`
//! event written); this takes it from there to its `result` line.
//!
//! - **A ticker** runs beside the job, once a second: it watches for `ork cancel`'s marker file
//!   (separate processes share files, not memory) and, every tenth tick, rewrites the heartbeat
//!   that tells readers the job is alive.
//! - **The job's own token** is a child of the caller's: Ctrl+C on a foreground run still reaches
//!   it, and a cancel reaches only this job.
//! - **The `result` line** is always written to `events.jsonl`, whatever happened, so whoever
//!   follows the file (`ork watch`, the TUI) sees the end.

use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::checks::CheckRunner;
use crate::cli::{CommandResult, exit};
use crate::config::OrkConfig;
use crate::env::Env;
use crate::events::{CompositeSink, EventSink, FileSink, OrkEvent};
use crate::jobs::{BEAT, JobStore};
use crate::model::ModelClient;
use crate::orders::{JobStatus, OrderMode, Report};
use crate::process::CommandPolicy;
use crate::process::detach::{self, Detached};
use crate::queue::{self, Queue};
use crate::runs::RunService;

/// How often the ticker looks for a cancel request.
const TICK: Duration = Duration::from_secs(1);

/// Runs job `id` to its end and returns its result (also appended to `events.jsonl`). `also`
/// gets the events too (the caller's stdout in the foreground; nothing in the worker).
pub async fn run_job(
    store: &JobStore,
    id: &str,
    config: &OrkConfig,
    env: &Env,
    also: Option<Arc<dyn EventSink>>,
    cancel: CancellationToken,
) -> CommandResult {
    let token = cancel.child_token();
    let _ticker = ticker(store.clone(), id.to_string(), token.clone());

    let file: Arc<dyn EventSink> = Arc::new(FileSink::new(store.paths(id).events));
    let mut sinks = vec![file.clone()];
    sinks.extend(also);
    let events = CompositeSink(sinks);

    let result = match run(store, id, config, env, &events, token).await {
        Ok(report) => result_for(&report),
        Err(err) => {
            // It couldn't run at all (its order unreadable, its role gone from the config…).
            let message = format!("{err:#}");
            let _ = store.set_status(id, JobStatus::Error, Some(message.clone()));
            let mut result = CommandResult::error(message);
            result.job = Some(id.to_string());
            result
        }
    };
    file.emit(&result.clone().into_event());
    store.clear_cancel(id);
    result
}

async fn run(
    store: &JobStore,
    id: &str,
    config: &OrkConfig,
    env: &Env,
    events: &dyn EventSink,
    token: CancellationToken,
) -> anyhow::Result<Report> {
    let order = store.load_order(id)?;
    let role_name = order.role_name().to_string();
    let (client, role) = ModelClient::for_role(config, &role_name, env)?;

    // The worktree's extras first: links to your checkout's untracked directories, then the
    // setup commands. Before the slot: an `npm ci` needs no GPU, so it doesn't hold one.
    // Where its build cache goes, recorded before anything builds: whoever removes the worktree
    // later reads it, whatever their own CARGO_TARGET_DIR (#83).
    crate::worktree::record_cache(&store.paths(id).cache, env)?;
    // Routed here (v0.4): hold the claim routing wrote, so the server counts as taken while the
    // worktree is prepared, until the job has its slot (dropped, it's removed).
    let claim = match (config.servers.get(&role.server), queue::state_dir(env)) {
        (Some(server), Some(state_dir)) => {
            Queue::new(&state_dir, &server.url).hold_claim(&queue::claim_name(store.root(), id))
        }
        _ => None,
    };
    prepare(store, id, config, env, events, &token).await?;

    // Wait for a slot on the role's server, in turn: still `queued` while it waits. The slot is
    // held until this function returns, so the whole run counts against the server's limit.
    let _slot = match (
        config.servers.get(&role.server).and_then(queue::limit),
        queue::state_dir(env),
    ) {
        (Some(max), Some(state_dir)) => {
            let server = &config.servers[&role.server];
            let queue = Queue::new(&state_dir, &server.url);
            let ticket = queue::ticket_name(store.root(), id);
            let granted = queue
                .acquire(max, &ticket, &token, |ahead| {
                    events.emit(&OrkEvent::Queued {
                        server: role.server.clone(),
                        ahead,
                        max,
                    });
                })
                .await?;
            if let Some(waited) = granted.waited {
                events.emit(&OrkEvent::Slot {
                    server: role.server.clone(),
                    waited_s: (waited.as_secs_f64() * 10.0).round() / 10.0,
                });
            }
            Some(granted.slot)
        }
        _ => None,
    };
    drop(claim);
    let job = store.start(id)?;
    let service = RunService {
        model: &client,
        config,
        role,
        role_name: &role_name,
        env,
        events,
    };
    service.run(&order, &job, store, token).await
}

/// `worktree.link`, `worktree.warm` and `worktree.setup`: the links (recorded in `links.json`, for whoever removes
/// the worktree), then each setup command in the worktree, one `setup` event each. A failing one
/// ends the job as `error` before any model request.
async fn prepare(
    store: &JobStore,
    id: &str,
    config: &OrkConfig,
    env: &Env,
    events: &dyn EventSink,
    token: &CancellationToken,
) -> anyhow::Result<()> {
    let worktree = store.worktree_path(id);
    let wanted = &config.worktree;
    if !wanted.link.is_empty() {
        let (links, skipped) = crate::worktree::make(store.root(), &worktree, &wanted.link);
        for message in skipped {
            events.emit(&OrkEvent::Warning {
                code: "link_skipped".into(),
                message,
            });
        }
        crate::worktree::save(&store.paths(id).links, &links)?;
    }
    // The warm build cache, before the job's first container: built here when it's the first job to
    // need it, waited for when another builds it. No slot is held meanwhile.
    // Not for a job that runs nothing: a read-only one with no checks.
    let order = store.load_order(id)?;
    if order.mode == OrderMode::Write || !order.checks.is_empty() {
        let job_dir = store.paths(id).dir;
        crate::warm::ensure(config, env, store.root(), &job_dir, events, token).await?;
    }
    if wanted.setup.is_empty() {
        return Ok(());
    }
    // Docker mode: in a container of its own, network on, removed when `process` goes.
    let mut process = crate::worktree::job_runner(env, &worktree, config);
    if let Some(sandbox) =
        crate::sandbox::for_setup(config, env, store.root(), &worktree, &store.paths(id).dir)?
    {
        sandbox.say_cold(events);
        process = process.with_sandbox(sandbox);
    }
    let runner = CheckRunner::new(
        CommandPolicy::new(&config.allow_commands),
        process,
        Duration::from_secs(config.defaults.check_timeout_seconds),
    );
    // The runner's own `check` events aren't wanted: these are `setup` events.
    let run = runner
        .run(&wanted.setup, &worktree, &NoEvents, token)
        .await?;
    for result in &run.results {
        events.emit(&OrkEvent::Setup {
            cmd: result.cmd.clone(),
            exit: result.exit,
            seconds: result.seconds,
            tail: result.tail.clone(),
        });
    }
    if let Some(failure) = run.failure {
        anyhow::bail!("setup: {} exited {}", failure.cmd, failure.exit);
    }
    Ok(())
}

struct NoEvents;

impl EventSink for NoEvents {
    fn emit(&self, _event: &OrkEvent) {}
}

/// Once a second: a cancel request cancels the job's token; every tenth tick, the heartbeat.
fn ticker(store: JobStore, id: String, token: CancellationToken) -> AbortOnDrop {
    let beat_every = (BEAT.as_secs() / TICK.as_secs()).max(1);
    AbortOnDrop(tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            if store.cancel_requested(&id) {
                token.cancel();
            }
            if n.is_multiple_of(beat_every) {
                let _ = store.beat(&id);
            }
            n = n.wrapping_add(1);
        }
    }))
}

/// Starts job `id`'s background worker, `ork __work ID`, cut off from the caller, in the repo root;
/// its output goes to the job's `worker.log`. `env` is the worker's whole environment (an
/// `ORK_CONFIG` in it must be absolute). Returns the `worker_in_job` warning, already in the job's
/// events, when the worker couldn't leave the caller's job object.
pub fn start_worker(store: &JobStore, id: &str, env: &Env) -> anyhow::Result<Option<OrkEvent>> {
    let started = detach::ork_exe(env).and_then(|exe| {
        detach::spawn_detached(
            &exe,
            &["__work".to_string(), id.to_string()],
            store.root(),
            env,
            &store.paths(id).dir.join("worker.log"),
        )
    });
    match started {
        Ok(Detached::Free) => Ok(None),
        Ok(Detached::InCallersJob) => {
            let warning = OrkEvent::Warning {
                code: "worker_in_job".into(),
                message:
                    "the worker couldn't leave this program's job object: if whatever started \
                          ork closes it, the job stops too (then it reads as stopped)"
                        .into(),
            };
            FileSink::new(store.paths(id).events).emit(&warning);
            Ok(Some(warning))
        }
        Err(err) => {
            let reason = format!("couldn't start the worker: {err:#}");
            store.set_status(id, JobStatus::Error, Some(reason.clone()))?;
            anyhow::bail!(reason);
        }
    }
}

/// passed → 0; failed_checks or gave_up → 4; error → 1; waiting (it asked) → 3.
pub fn result_for(report: &Report) -> CommandResult {
    let code = match report.status {
        JobStatus::FailedChecks | JobStatus::GaveUp => exit::CHECKS_FAILED,
        JobStatus::Waiting => exit::WAITING,
        JobStatus::Error => exit::ERROR,
        _ => exit::OK,
    };
    let mut result = CommandResult::new(report.status.as_str(), code);
    result.job = Some(report.job.clone());
    result.report = Some(report.clone());
    if report.status == JobStatus::Error {
        result.error = Some(
            report
                .reason
                .clone()
                .unwrap_or_else(|| "the run failed".into()),
        );
    }
    result
}

/// Stops a background task when it goes out of scope, however the scope ends.
pub struct AbortOnDrop(pub tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
