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

/// The rule. `climbs` is how many rungs are below this job already.
pub fn decide(order: &Order, report: &Report, config: &OrkConfig, climbs: u32) -> Option<Climb> {
    if !order.escalate || climbs >= config.defaults.max_escalations {
        return None;
    }
    if !matches!(report.status, JobStatus::FailedChecks | JobStatus::GaveUp) {
        return None;
    }
    let role = config.roles.get(order.role_name())?.escalate_to.clone()?;
    let reason = match &report.reason {
        Some(reason) => format!("{}: {reason}", report.status.as_str()),
        None => report.status.as_str().to_string(),
    };
    Some(Climb { role, reason })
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
    let Some(climb) = decide(order, report, config, rungs_below(store, job)) else {
        return Ok(None);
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
