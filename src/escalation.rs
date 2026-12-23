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
//! The climb happens before the failed job's status is written as final (see `runs.rs`), so
//! whoever sees that job end also sees where it went: `ork wait` follows `escalated_to`.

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

/// How many rungs are below `job`: the length of its `escalated_from` chain.
fn rungs_below(store: &JobStore, job: &JobState) -> u32 {
    let mut climbs = 0;
    let mut from = job.escalated_from.clone();
    // A chain can't loop (each link points at an older job), but a hand-edited file could.
    while let Some(id) = from
        && climbs < 100
    {
        climbs += 1;
        from = store
            .load_raw(&id)
            .ok()
            .and_then(|state| state.escalated_from);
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
