//! The escalation ladder (v0.3 T04): when a job whose order says `escalate` fails, ork starts the
//! same order again, from the same base, on its role's `escalate_to`, and links the two jobs.
//!
//! - **A fixed rule, not a guess.** It climbs on `failed_checks` or `gave_up`, if the role has a
//!   next rung and the order hasn't climbed `defaults.max_escalations` times. Nothing reads the
//!   transcript to judge whether a stronger model would do better: a rule is predictable, cheap and
//!   testable, and the chief can always climb by hand with `--role`.
//! - **A fresh start, not stacked work.** The next rung starts from the job's base, not from its
//!   branch: a weaker model's half-done or wrong work is more often a trap than a head start. It
//!   gets one paragraph about the attempt (its end and its open questions) instead.
//! - **Never on an error.** An `error` is infrastructure (the server down, a setup command
//!   failing): no model fixes it.
//! - **Not held back by a check that fails on the base.** The plan said to stay put when every
//!   failing check failed on the base commit too (#85: a broken check). But that's how most feature
//!   orders start: the check for the new code fails until the code exists. "Failed on the base"
//!   can't tell a broken check from unfinished work, and a wrong climb costs one capped run
//!   (`max_escalations`, `max_cost`) of a ladder the order opted into; the report's
//!   `failing_before` still tells the chief.
//! - **But held back when the job's change made no difference** (#161, v0.6): the failing check
//!   fails on the base commit *the same way* (exit code and last lines), though the job changed
//!   files. That's the environment or the check (the v0.5 dogfood: rustup couldn't download with
//!   the network off, on the base and in the job alike), and a stronger model can't fix it. A
//!   warning, `escalation_skipped`, says so; the chief can still climb by hand.
//!
//! - **By strength, when there's a pool (v0.4).** A role with no `escalate_to` climbs to the
//!   cheapest role in `routing.pool` that is up and stronger by the Intelligence Index
//!   (`routing::climb_target`): a step in strength, so a local model's cloud twin, as strong as it,
//!   is skipped. A role's `escalate_to` still wins; a role with no strength climbs only by it.
//!
//! **A move** (`move_job`, v0.9.5 T06) uses the same link for another reason: someone wants a server back. The
//! model did nothing wrong, so the next job starts from its work, and it counts as no climb and no failure.
//!
//! The climb happens before the failed job's status is written as final (see `runs.rs`), so
//! whoever sees that job end also sees where it went: `ork wait` follows `escalated_to`.

use anyhow::bail;
use tokio_util::sync::CancellationToken;

use crate::config::OrkConfig;
use crate::env::Env;
use crate::events::{EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::{Base, JobState, JobStore};
use crate::model::ModelClient;
use crate::orders::{JobStatus, Order, Report};
use crate::process::ProcessRunner;

/// Where a failed job climbs, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Climb {
    /// The next rung's role.
    pub role: String,
    /// `<status>` or `<status>: <reason>`, e.g. `gave_up: max_turns`.
    pub reason: String,
}

/// The rule, along the role's `escalate_to`. `climbs` is how many rungs are below this job already.
pub fn decide(order: &Order, report: &Report, config: &OrkConfig, climbs: u32) -> Option<Climb> {
    let reason = may_climb(order, report, config, climbs)?;
    let role = config.roles.get(order.role_name())?.escalate_to.clone()?;
    Some(Climb { role, reason })
}

/// Whether the job may climb at all, wherever to: the order asked, a rung is left, and it failed
/// its checks or gave up (never on an error). The reason the climb gives: `<status>` or
/// `<status>: <reason>`.
fn may_climb(order: &Order, report: &Report, config: &OrkConfig, climbs: u32) -> Option<String> {
    if !order.escalate || climbs >= config.defaults.max_escalations {
        return None;
    }
    if !matches!(report.status, JobStatus::FailedChecks | JobStatus::GaveUp) {
        return None;
    }
    if report.status == JobStatus::FailedChecks && report.failing_alike {
        return None;
    }
    Some(match &report.reason {
        Some(reason) => format!("{}: {reason}", report.status.as_str()),
        None => report.status.as_str().to_string(),
    })
}

/// The next rung's order: the same, on the new role, with a paragraph about the attempt. Its
/// budget is the new role's (`max_cost` dropped from the order).
pub fn next_order(order: &Order, job: &JobState, report: &Report, climb: &Climb) -> Order {
    let mut note = format!(
        "A previous attempt (role {}, job {}) ended {}.",
        order.role_name(),
        job.id,
        climb.reason
    );
    if !report.open_questions.is_empty() {
        note.push_str(&format!(
            " Its open questions: {}",
            report.open_questions.join(" ")
        ));
    }
    let mut next = order.clone();
    next.role = Some(climb.role.clone());
    next.context = Some(match order.context.as_deref().map(str::trim) {
        Some(context) if !context.is_empty() => format!("{context}\n\n{note}"),
        _ => note,
    });
    next.max_cost = None;
    next
}

/// How many times the work climbed before `job`: its `escalated_from` chain, without the moves.
fn rungs_below(store: &JobStore, job: &JobState) -> u32 {
    let mut climbs = 0;
    let mut from = job.escalated_from.clone();
    // A chain can't loop (each link points at an older job), but a hand-edited file could.
    while let Some(id) = from
        && climbs < 100
    {
        let below = store.load_raw(&id).ok();
        // A move isn't a climb: it says nothing about what the model could do.
        let moved = below.as_ref().is_some_and(was_moved);
        climbs += u32::from(!moved);
        from = below.and_then(|state| state.escalated_from);
    }
    climbs
}

/// When `job` (whose report this is) should climb: makes the next rung (its worktree from the same
/// base), links the two, writes `escalated` to both jobs' events, and starts the new job in the
/// background. Returns its id. `events` are the old job's.
pub async fn climb(
    store: &JobStore,
    job: &JobState,
    order: &Order,
    report: &Report,
    config: &OrkConfig,
    env: &Env,
    events: &dyn EventSink,
) -> anyhow::Result<Option<String>> {
    // Moved to another model while it ended (`move_job`): that one goes on, and its link stays.
    if store.load_raw(&job.id)?.escalated_to.is_some() {
        return Ok(None);
    }
    let climbs = rungs_below(store, job);
    if order.escalate && report.status == JobStatus::FailedChecks && report.failing_alike {
        events.emit(&OrkEvent::Warning {
            code: "escalation_skipped".into(),
            message: "the failing check fails on the base commit the same way, though the job \
                      changed files: the environment or the check, not the model; no climb"
                .into(),
        });
        return Ok(None);
    }
    let climb = match decide(order, report, config, climbs) {
        Some(climb) => climb,
        // No `escalate_to`: with a pool, a step up in strength (v0.4).
        None => {
            let Some(reason) = may_climb(order, report, config, climbs)
                .filter(|_| !config.routing.pool.is_empty())
            else {
                return Ok(None);
            };
            match crate::routing::climb_target(config, env, order.role_name()).await {
                Some((role, from, to)) => Climb {
                    role,
                    reason: format!("{reason}; stronger: {from:.0} → {to:.0}"),
                },
                None => {
                    events.emit(&OrkEvent::Warning {
                        code: "no_climb".into(),
                        message: format!(
                            "escalate: no role in routing.pool is up and stronger than {} (or it has no strength: set its benchmark)",
                            order.role_name()
                        ),
                    });
                    return Ok(None);
                }
            }
        }
    };
    let next = next_order(order, job, report, &climb);
    let (client, _) = ModelClient::for_role(config, &climb.role, env)?;
    let base = job.base.unwrap_or(Base::Head);
    let new = store.create_on(
        &next,
        &job.base_sha,
        base,
        job.base_job.as_deref(),
        Some((client.model(), client.server_name())),
    )?;
    let root = store.root();
    let git = Git::new(ProcessRunner::new(env.clone()));
    if let Err(err) = git
        .worktree_add(
            root,
            &store.worktree_path(&new.id),
            &new.branch,
            &job.base_sha,
        )
        .await
    {
        store.set_status(&new.id, JobStatus::Error, Some(format!("{err:#}")))?;
        return Err(err);
    }
    store.link_escalation(&job.id, &new.id)?;
    // A plan's order stays the plan's: it speaks for its jobs, and its rungs land with it.
    if let (Some(plan), Some(order)) = (&job.plan, &job.plan_order) {
        store.set_plan(&new.id, plan, order)?;
    }

    let new_events = FileSink::new(store.paths(&new.id).events);
    new_events.emit(&OrkEvent::Start {
        command: "run".into(),
        job: Some(new.id.clone()),
        branch: Some(new.branch.clone()),
        worktree: Some(new.worktree.clone()),
        role: Some(climb.role.clone()),
        model: Some(client.model().into()),
        server: Some(client.server_name().into()),
        base: Some(match base {
            Base::Head => "head".to_string(),
            Base::Worktree => "worktree".to_string(),
            Base::Job => job.base_job.clone().unwrap_or_default(),
        }),
    });
    let escalated = OrkEvent::Escalated {
        from: job.id.clone(),
        to: new.id.clone(),
        role: climb.role,
        reason: climb.reason,
    };
    events.emit(&escalated);
    new_events.emit(&escalated);
    crate::work::start_worker(store, &new.id, env)?;
    Ok(Some(new.id))
}

/// The reason of a job that was moved to another model ([`move_job`]).
pub const MOVED: &str = "moved";

/// Whether the job was stopped to go on with another model.
pub fn was_moved(job: &JobState) -> bool {
    job.status == JobStatus::Error && job.reason.as_deref() == Some(MOVED)
}

/// What a move did: the job that was stopped, the one that goes on, and its role.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Moved {
    pub from: String,
    pub to: String,
    pub role: String,
}

/// Moves a job that runs (or waits to) to another role with the work it has: `role`, or whichever the
/// pool offers within the order's `max_cost` (v0.9.5 T06).
///
/// It's linked like a climb (`escalated_to`), and before the old one stops: a plan, `ork wait` and `ork
/// status` follow that link already, so nobody has to be told, and nobody else writes a running plan's
/// state. Unlike a climb it starts from the old job's branch, not from its base.
pub async fn move_job(
    store: &JobStore,
    job: &str,
    role: Option<&str>,
    config: &OrkConfig,
    env: &Env,
    cancel: &CancellationToken,
) -> anyhow::Result<Moved> {
    let old = store.load(job)?;
    if !old.status.is_live() {
        bail!(
            "job {job} is {}: only one that runs, or waits to, can be moved",
            old.status.as_str()
        );
    }
    if let Some(to) = &old.escalated_to {
        bail!("job {job} is being moved already, to {to}");
    }
    let root = store.root();
    if crate::routing::ships_ork_files(env, root).await {
        bail!(
            "{} has .ork files in git: its jobs aren't surely yours, so none is moved",
            root.display()
        );
    }
    // The next one would run under `env`'s config: its sandbox, its allowed commands. They have to be the
    // ones it was started with, whoever asks and from wherever.
    match old.ork_config.as_deref() {
        None => {
            bail!("job {job} hasn't begun yet (its worker is just starting): try again in a moment")
        }
        Some(with) if with != env.get("ORK_CONFIG").unwrap_or_default() => bail!(
            "job {job} was started with another config than this command has (ORK_CONFIG: {}), so its \
             sandbox could change on the way: move it from {}, with the config you started it with",
            if with.is_empty() {
                "none".to_string()
            } else {
                format!("{with:?}")
            },
            root.display()
        ),
        Some(_) => {}
    }
    let mut order = store.load_order(job)?;
    let now = order.role_name().to_string();
    let (role, routed) = match role {
        Some(role) if role == now => bail!("job {job} runs on {role} already"),
        Some(role) => {
            crate::drain::refuse_if_drained(config, env, role)?;
            (role.to_string(), None)
        }
        None => {
            let mut others = config.clone();
            others.routing.pool.retain(|other| *other != now);
            let records = crate::routing::known_records(env, Some(store.root())).await;
            let kind = order.kind.as_deref();
            let decision =
                crate::routing::decide_within(&others, env, kind, &records, order.max_cost).await;
            let Some(pick) = decision.pick else {
                bail!(
                    "job {job} stays where it is: {}; name a role",
                    decision.error.unwrap_or_default()
                );
            };
            (pick.role.clone(), Some(pick))
        }
    };
    let (client, _) = ModelClient::for_role(config, &role, env)?;

    // 1. The new job's record, and the link.
    order.role = Some(role.clone());
    let base = old.base.unwrap_or(Base::Head);
    let of = Some((client.model(), client.server_name()));
    let new = store.create_on(&order, &old.base_sha, base, old.base_job.as_deref(), of)?;
    if let (Some(plan), Some(plan_order)) = (&old.plan, &old.plan_order) {
        store.set_plan(&new.id, plan, plan_order)?;
    }
    store.link_escalation(job, &new.id)?;
    let undo = |why: String| {
        let _ = store.unlink_escalation(job, &new.id);
        let _ = store.set_status(&new.id, JobStatus::Error, Some(why));
    };

    // 2. The old one stops; its work is on its branch then (src/runs.rs commits whatever came of it).
    let stopped = match stop_job(store, job, cancel).await {
        Ok(stopped) => stopped,
        Err(err) => {
            undo(format!("not started: {err:#}"));
            return Err(err);
        }
    };
    if matches!(stopped.status, JobStatus::Passed | JobStatus::Waiting) {
        let ended = stopped.status.as_str();
        undo(format!(
            "not started: job {job} was {ended} before it could be moved"
        ));
        bail!("job {job} ended by itself meanwhile ({ended}): nothing to move");
    }

    // 3. What went before, for the next model; then its worktree, from the old one's work.
    let report = store.load_report(job).ok().flatten();
    let how = "which was stopped to go on with another model";
    let note = went_before(job, how, report.as_ref());
    order.context = Some(match order.context.as_deref().map(str::trim) {
        Some(context) if !context.is_empty() => format!("{context}\n\n{note}"),
        _ => note,
    });
    store.save_order(&new.id, &order)?;
    // Failed by itself at that very moment: that stays its end. The work goes on all the same.
    if stopped.status == JobStatus::Error {
        store.set_status(job, JobStatus::Error, Some(MOVED.into()))?;
    }
    let git = Git::new(ProcessRunner::new(env.clone()));
    // A read-only job's branch goes when it ends, and one that never began may have none.
    let has_branch = git.branch_exists(root, &old.branch).await;
    let from = if has_branch {
        &old.branch
    } else {
        &old.base_sha
    };
    let worktree = store.worktree_path(&new.id);
    if let Err(err) = git.worktree_add(root, &worktree, &new.branch, from).await {
        store.set_status(&new.id, JobStatus::Error, Some(format!("{err:#}")))?;
        return Err(err);
    }

    // 4. Both logs say it, and it starts.
    let moved = Moved {
        from: job.to_string(),
        to: new.id.clone(),
        role: role.clone(),
    };
    let event = OrkEvent::Moved {
        from: moved.from.clone(),
        to: moved.to.clone(),
        role: role.clone(),
    };
    let new_events = FileSink::new(store.paths(&new.id).events);
    new_events.emit(&OrkEvent::Start {
        command: "run".into(),
        job: Some(new.id.clone()),
        branch: Some(new.branch.clone()),
        worktree: Some(new.worktree.clone()),
        role: Some(role.clone()),
        model: Some(client.model().into()),
        server: Some(client.server_name().into()),
        base: Some(job.to_string()),
    });
    new_events.emit(&event);
    FileSink::new(store.paths(job).events).emit(&event);
    if let Some(pick) = routed {
        store.set_routed(&new.id, &pick.reason)?;
        let _ = crate::routing::claim(config, &role, env, root, &new.id);
        new_events.emit(&OrkEvent::Routed {
            role: pick.role,
            reason: pick.reason,
            skipped: pick.skipped,
        });
    }
    crate::work::start_worker(store, &new.id, env)?;
    Ok(moved)
}

/// What a job that goes on from another one's work is told about it: `how` says how that one ended.
pub fn went_before(job: &str, how: &str, report: Option<&Report>) -> String {
    let files: Vec<&str> = report
        .iter()
        .flat_map(|report| &report.files_changed)
        .map(|change| change.path.as_str())
        .take(20)
        .collect();
    let changed = if files.is_empty() {
        "It changed no files.".to_string()
    } else {
        format!(
            "Its changes are in your worktree already: {}. Read them first; keep what's right.",
            files.join(", ")
        )
    };
    format!("You go on from an earlier attempt at this order (job {job}), {how}. {changed}")
}

/// Asks a live job to stop and waits (up to 30 s) until it says it has.
pub async fn stop_job(
    store: &JobStore,
    id: &str,
    cancel: &CancellationToken,
) -> anyhow::Result<JobState> {
    store.request_cancel(id)?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let state = store.load(id)?;
        if !state.status.is_live() {
            return Ok(state);
        }
        if tokio::time::Instant::now() >= deadline {
            bail!(
                "{id} didn't stop within 30 s; if its ork process is gone, it reads as stopped once its \
                 heartbeat is 90 s old (then ork cancel {id} again)"
            );
        }
        tokio::select! {
            _ = cancel.cancelled() => bail!("cancelled"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
        }
    }
}
