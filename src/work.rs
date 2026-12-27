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

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use tokio_util::sync::CancellationToken;

use crate::checks::CheckRunner;
use crate::cli::{CommandResult, exit};
use crate::config::{OrkConfig, SandboxMode};
use crate::env::Env;
use crate::events::{CompositeSink, EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::{BEAT, JobStore};
use crate::model::ModelClient;
use crate::orders::{JobStatus, OrderMode, Report};
use crate::process::detach::{self, Detached};
use crate::process::{CommandPolicy, ProcessRunner};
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
    // Where its build cache goes, recorded before anything builds: whoever removes the worktree
    // later reads it, whatever their own CARGO_TARGET_DIR (#83).
    crate::worktree::record_cache(&store.paths(id).cache, env)?;
    // Which config it runs under: a move must not change that (src/escalation.rs). At every start, since
    // an answered job may go on under another one.
    store.set_ork_config(id, env.get("ORK_CONFIG").unwrap_or_default())?;
    // Until it has a place on a server that isn't drained: every job passes here before its model gets a
    // request (a plan's order, its review, a proof, a fix, an answered one), so nothing else has to know.
    let mut prepared = false;
    loop {
        let role_name = settle_role(store, id, config, env, events).await?;
        let (client, role) = ModelClient::for_role(config, &role_name, env)?;
        let placed = place(store, id, config, env, events, &token, role, &mut prepared);
        // Drained while it prepared or waited: another role, from the top.
        let _slot = match placed.await {
            Ok(slot) => slot,
            Err(err) if err.is::<queue::Drained>() => continue,
            Err(err) => return Err(err),
        };
        let order = store.load_order(id)?;
        let job = store.start(id)?;
        let service = RunService {
            model: &client,
            config,
            role,
            role_name: &role_name,
            env,
            events,
        };
        return service.run(&order, &job, store, token).await;
    }
}

/// The role the job runs on: its order's, or another one from the pool, within the order's `max_cost`,
/// when that one's server was drained (v0.9.5 T06). With no other, the job ends and says how to go on.
async fn settle_role(
    store: &JobStore,
    id: &str,
    config: &OrkConfig,
    env: &Env,
    events: &dyn EventSink,
) -> anyhow::Result<String> {
    let order = store.load_order(id)?;
    let role = order.role_name().to_string();
    if !crate::drain::role_drained(config, env, &role) {
        return Ok(role);
    }
    let server = crate::drain::server_of(config, &role).map(|(name, _)| name.to_string());
    let server = server.unwrap_or_default();
    let records = crate::routing::known_records(env, Some(store.root())).await;
    let kind = order.kind.as_deref();
    let decision = crate::routing::decide_within(config, env, kind, &records, order.max_cost).await;
    let to = decision.pick.as_ref().map(|pick| pick.role.clone());
    events.emit(&OrkEvent::Drained {
        server: server.clone(),
        role,
        to,
    });
    let Some(pick) = decision.pick else {
        anyhow::bail!(
            "drained: {server} was given back (ork drain {server} --off uses it again), and {}",
            decision.error.unwrap_or_default()
        );
    };
    let (client, _) = ModelClient::for_role(config, &pick.role, env)?;
    store.reassign(id, &pick.role, client.model(), client.server_name())?;
    store.set_routed(id, &pick.reason)?;
    let _ = crate::routing::claim(config, &pick.role, env, store.root(), id);
    Ok(pick.role)
}

/// Prepares the job's worktree (once) and waits for its place on the role's server: the slot, held as
/// long as the job runs, or `None` when the server has no limit.
#[allow(clippy::too_many_arguments)]
async fn place(
    store: &JobStore,
    id: &str,
    config: &OrkConfig,
    env: &Env,
    events: &dyn EventSink,
    token: &CancellationToken,
    role: &crate::config::RoleConfig,
    prepared: &mut bool,
) -> anyhow::Result<Option<queue::Slot>> {
    // The worktree's extras first: links to your checkout's untracked directories, then the
    // setup commands. Before the slot: an `npm ci` needs no GPU, so it doesn't hold one.
    // Routed here (v0.4): hold the claim routing wrote, so the server counts as taken while the
    // worktree is prepared, until the job has its slot (dropped, it's removed).
    let claim = match (config.servers.get(&role.server), queue::state_dir(env)) {
        (Some(server), Some(state_dir)) => {
            Queue::new(&state_dir, &server.url).hold_claim(&queue::claim_name(store.root(), id))
        }
        _ => None,
    };
    if !*prepared {
        prepare(store, id, config, env, events, token).await?;
        *prepared = true;
    }

    // Wait for a slot on the role's server, in turn: still `queued` while it waits. The slot is
    // held until this function returns, so the whole run counts against the server's limit.
    let slot = match (
        config.servers.get(&role.server).and_then(queue::limit),
        queue::state_dir(env),
    ) {
        (Some(max), Some(state_dir)) => {
            let server = &config.servers[&role.server];
            let queue = Queue::new(&state_dir, &server.url);
            let ticket = queue::ticket_name(store.root(), id);
            let granted = queue
                .acquire(max, &ticket, token, |ahead| {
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
        // No queue to wake it: a server without a limit may have been drained while it prepared.
        (_, Some(state_dir)) => {
            let drained = |server: &crate::config::ServerConfig| {
                crate::drain::is_drained(&state_dir, &server.url)
            };
            if config.servers.get(&role.server).is_some_and(drained) {
                return Err(queue::Drained.into());
            }
            None
        }
        _ => None,
    };
    drop(claim);
    Ok(slot)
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
    let recorded = store.paths(id).links;
    let skipped = crate::worktree::make_recorded(store.root(), &worktree, &wanted.link, &recorded)?;
    for message in skipped {
        events.emit(&OrkEvent::Warning {
            code: "link_skipped".into(),
            message,
        });
    }
    // The warm build cache, before the job's first container: built here when it's the first job to
    // need it, waited for when another builds it. No slot is held meanwhile.
    // Not for a job that runs nothing: a read-only one with no checks.
    let order = store.load_order(id)?;
    if order.mode == OrderMode::Write || !order.checks.is_empty() {
        let job_dir = store.paths(id).dir;
        crate::warm::ensure(config, env, store.root(), &job_dir, events, token).await?;
    }
    if order.only_reads_code() {
        return Ok(());
    }
    // Once for a job, where that's outside its sandbox. One that goes on after an answer has it already, and a model has worked
    // there since: what `npx` or `npm ci` starts could be its own by now, git's files or not.
    let job_dir = store.paths(id).dir;
    let done = job_dir.join("set-up");
    let native = config.sandbox.mode == SandboxMode::Native;
    if native && done.exists() {
        return Ok(());
    }
    set_up(
        store.root(),
        &worktree,
        &job_dir,
        config,
        env,
        events,
        token,
    )
    .await?;
    if native && !wanted.setup.is_empty() {
        std::fs::write(&done, "").with_context(|| format!("writing {}", done.display()))?;
    }
    Ok(())
}

/// `worktree.setup` in `worktree`, a job's or one made like it; `job_dir` is where the job's files are.
///
/// Its commands are your config's and run as you, also in a repo with the native sandbox: they download, some with your login.
/// But they start what's in the worktree (`npm ci` the scripts that `package.json` names), and in one that goes on from a job's
/// work, or from a plan's, a model may have written that. There they run in the sandbox too, with the network on.
pub(crate) async fn set_up(
    root: &Path,
    worktree: &Path,
    job_dir: &Path,
    config: &OrkConfig,
    env: &Env,
    events: &dyn EventSink,
    token: &CancellationToken,
) -> anyhow::Result<()> {
    let setup = &config.worktree.setup;
    if setup.is_empty() {
        return Ok(());
    }
    // Docker mode: in a container of its own, network on, removed when `process` goes.
    let mut process = crate::worktree::setup_runner(env, worktree, config);
    if let Some(sandbox) = crate::sandbox::for_setup(config, env, root, worktree, job_dir)? {
        sandbox.say_cold(events);
        process = process.with_sandbox(sandbox);
    }
    // Cleans up after it, however this ends.
    let mut confined = None;
    if config.sandbox.mode == SandboxMode::Native && !all_yours(env, root, worktree).await {
        let sandbox = crate::sandbox::around_setup(config, env, root, worktree, job_dir)?;
        let cache = crate::worktree::cargo_target(env, worktree);
        confined = Some(crate::sandbox::Finish::new(&sandbox, worktree, cache));
        process = process.with_sandbox(sandbox);
    }
    let runner = CheckRunner::new(
        CommandPolicy::new(&config.allow_commands),
        process,
        Duration::from_secs(config.defaults.check_timeout_seconds),
    );
    // The runner's own `check` events aren't wanted: these are `setup` events.
    let run = runner.run(setup, worktree, &NoEvents, token).await?;
    for result in &run.results {
        events.emit(&OrkEvent::Setup {
            cmd: result.cmd.clone(),
            exit: result.exit,
            seconds: result.seconds,
            tail: result.tail.clone(),
        });
    }
    if let Some(failure) = run.failure {
        let why = match confined {
            Some(_) => {
                " in the sandbox: this job goes on from a model's work, so its setup doesn't run as you \
                 (worktree.setup in docs/cli.md)"
            }
            None => "",
        };
        anyhow::bail!("setup: {} exited {}{why}", failure.cmd, failure.exit);
    }
    Ok(())
}

/// Whether nobody but you wrote what git has in `worktree`. When git can't say, no.
async fn all_yours(env: &Env, root: &Path, worktree: &Path) -> bool {
    let git = Git::new(ProcessRunner::new(env.clone()));
    let at = async { git.in_job(root, worktree).await?.head_sha(worktree).await };
    match at.await {
        Ok(at) => git.is_yours(root, &at).await.unwrap_or(false),
        Err(_) => false,
    }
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
