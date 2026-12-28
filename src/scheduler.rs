//! The scheduler (v0.6 T03): runs a plan. It starts each order as a job once what it needs has
//! merged, merges each passed job into the plan's branch through the merge queue (src/merge.rs),
//! with the plan's checks after each merge, and holds an order for the chief when something breaks.
//!
//! - **A state machine on disk.** Each order is `pending` → `running` → `merging` → `merged`, or
//!   `held` (with why). After every step the plan's `state.json` is written. The process can die
//!   anywhere and lose nothing: `ork plan resume` reads the file and carries on. Jobs keep
//!   their own files; a job that ended while nobody watched is handled as if just seen.
//! - **Polling, not a daemon.** The loop looks at its jobs' state files twice a second. Jobs are
//!   the v0.2 background workers (`ork __work`); the plan process only starts them and reads how
//!   they ended, the same way `ork wait` does. Files are the only thing the processes share.
//! - **Jobs start from the plan branch's tip.** An order that needs another starts after that one
//!   merged, so its job sees the work it needs, checked together with everything before it.
//! - **Scopes that may overlap wait, rather than conflict.** Two orders whose `write_scope`s may
//!   touch the same file don't run side by side: the second starts from the first's merge. A
//!   conflict would cost a whole job; waiting costs only time.
//! - **The servers decide how many run.** Every order that's ready starts as a job; the v0.2 queue
//!   (one slot per local server by default) decides when each really runs, and routing (v0.4)
//!   spreads them over free roles.
//! - **The plan's checks run once before any merge** (v0.7 T07), while the first orders work. A
//!   check that can't pass on this machine would otherwise hold each order as it's done, one after
//!   the other, with nothing wrong in any of them.
//! - **Broken work is held, not fixed.** A failed job (after its escalation ladder), a conflict, or
//!   plan checks that break after the merge hold that order (Ivan: "stop it, ask the chief"). The
//!   orders that don't need it go on; when nothing else can move the plan is `waiting` (exit 3).
//!   With `auto_retries`, what a merge broke is tried once or twice more first (src/recover.rs).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, bail};
use tokio_util::sync::CancellationToken;

use crate::checks::{CheckRunner, alike};
use crate::config::OrkConfig;
use crate::env::Env;
use crate::events::{EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::{BEAT, Base, JobStore};
use crate::merge::{Merge, MergeQueue};
use crate::model::ModelClient;
use crate::orders::JobStatus;
use crate::plans::{
    CONFLICT, ENVIRONMENT, FindingProof, MAX_AUTO_FIXES, OrderState, OrderStatus, PLAN_CHECKS,
    Plan, PlanFinding, PlanOrder, PlanState, PlanStatus, PlanStore, PlanWidth, ProofStatus,
    Request, VERIFIER, scopes_may_overlap, wants_prove, wants_reviewer, wants_verifier,
    with_dependents,
};
use crate::process::{CommandPolicy, ProcessRunner};
use crate::secrets::Secrets;
use crate::text;
use crate::work::AbortOnDrop;

/// How often the loop looks at its jobs when nothing moved.
const TICK: Duration = Duration::from_millis(500);

/// The orders that may start now, in the plan's order: `pending` or `ready`, everything they need
/// `merged`, and no running or merging order (nor one picked before them here) whose scope may
/// overlap theirs.
pub fn ready<'a>(plan: &'a Plan, state: &PlanState) -> Vec<&'a PlanOrder> {
    let status = |id: &str| state.order(id).map(|o| o.status);
    let busy: Vec<Vec<String>> = plan
        .orders
        .iter()
        .filter(|o| {
            matches!(
                status(&o.id),
                Some(
                    OrderStatus::Running
                        | OrderStatus::Merging
                        | OrderStatus::Waiting
                        | OrderStatus::Verifying
                )
            )
        })
        .map(|o| scope_now(o, state))
        .collect();
    let mut taken = busy;
    let mut out = Vec::new();
    for o in &plan.orders {
        if !matches!(
            status(&o.id),
            Some(OrderStatus::Pending | OrderStatus::Ready)
        ) || !o
            .needs
            .iter()
            .all(|need| status(need) == Some(OrderStatus::Merged))
        {
            continue;
        }
        let own = scope_now(o, state);
        if taken.iter().any(|scope| scopes_may_overlap(scope, &own)) {
            continue;
        }
        taken.push(own);
        out.push(o);
    }
    out
}

/// What the order's next job may change: its `write_scope`, and after a merge it broke, the files the
/// others changed meanwhile (`OrderState::also_scope`).
fn scope_now(o: &PlanOrder, state: &PlanState) -> Vec<String> {
    let mut scope = o.order.write_scope.clone();
    for file in state.order(&o.id).iter().flat_map(|s| &s.also_scope) {
        if !scope.contains(file) {
            scope.push(file.clone());
        }
    }
    scope
}

/// The plan's heartbeat, from a task of its own until the guard drops, as a job's is: the loop below
/// stops at each merge while the plan's checks run, and a build of a few minutes there read as a
/// dead process (found dogfooding v0.6).
fn heartbeat(plans: PlanStore, id: String) -> AbortOnDrop {
    AbortOnDrop(tokio::spawn(async move {
        let mut beat = tokio::time::interval(BEAT);
        loop {
            beat.tick().await;
            let _ = plans.beat(&id);
        }
    }))
}

/// Stops `stop` once `ork plan cancel` asked for it, from a task of its own like the heartbeat's: a
/// plan check that builds for minutes is stopped too, not waited for.
fn watch_cancel(plans: PlanStore, id: String, stop: CancellationToken) -> AbortOnDrop {
    AbortOnDrop(tokio::spawn(async move {
        while !plans.cancel_requested(&id) {
            tokio::time::sleep(TICK).await;
        }
        stop.cancel();
    }))
}

/// Why the plan waits when one of its checks fails on its branch as it is.
fn failing_before(check: &str) -> String {
    format!("{ENVIRONMENT}: `{check}` fails on the plan's branch as it is, whatever the orders do")
}

/// Whether an order that may merge next doesn't have `check` among its own. The plan's check fails
/// before anything is merged, so whichever order merges first has to make it pass; one that runs it
/// itself is meant to, and is held to it by its own checks.
fn nobody_fixes(plan: &Plan, state: &PlanState, check: &str) -> bool {
    let status = |id: &str| state.order(id).map(|o| o.status);
    plan.orders
        .iter()
        .filter(|o| {
            let next = !matches!(
                status(&o.id),
                None | Some(OrderStatus::Merged | OrderStatus::Dropped | OrderStatus::Held)
            );
            next && o
                .needs
                .iter()
                .all(|need| status(need) == Some(OrderStatus::Merged))
        })
        .any(|o| !o.order.checks.iter().any(|own| own == check))
}

/// How wide the plan ran: an interval for every job it started, each retry, each rung of an
/// escalation and each verifier (v0.7 T03). A job that never started, or can't be read, has none;
/// one still running ends now. Reviews aren't counted: they hold nothing up.
pub fn measured_width(jobs: &JobStore, state: &PlanState) -> PlanWidth {
    let now = chrono::Utc::now();
    let intervals: Vec<_> = state
        .orders
        .iter()
        .flat_map(|order| order.jobs.iter().chain(&order.verifiers))
        .flat_map(|first| jobs.ladder(first))
        .filter_map(|id| jobs.load_raw(&id).ok())
        .filter_map(|job| {
            let start = job.started_at?;
            Some((start, job.finished_at.unwrap_or(now).max(start)))
        })
        .collect();
    crate::plans::width(&intervals)
}

/// Runs plan `id` until nothing can move: `done`, `waiting` (something is held), or `error`
/// (cancelled, or the plan itself failed). The caller holds the plan's lock.
pub async fn run(
    root: &Path,
    id: &str,
    config: &OrkConfig,
    env: &Env,
    events: &dyn EventSink,
    cancel: &CancellationToken,
) -> anyhow::Result<PlanState> {
    let plans = PlanStore::new(root);
    let jobs = JobStore::new(root);
    let mut plan = plans.load_plan(id)?;
    let mut state = plans.load(id)?;
    let _beating = heartbeat(plans.clone(), id.to_string());
    let paths = plans.paths(id);
    let git = Git::new(ProcessRunner::new(env.clone()));
    let secrets = secrets_of(config)?;
    let fresh = !paths.merge.exists();
    let mut queue =
        MergeQueue::open(&git, root, &state.branch, &state.base_sha, &paths.merge).await?;

    // The plan's checks run in the merge worktree the way a job's checks run in its worktree:
    // its links, its own build cache, the sandbox (they run the grunts' code).
    crate::worktree::make_recorded(root, &paths.merge, &config.worktree.link, &paths.links)?;
    let links = crate::worktree::load(&paths.links);
    queue.keep(&links);
    crate::worktree::record_cache(&paths.cache, env)?;
    let mut process = crate::worktree::job_runner(env, &paths.merge, config);
    state.preparing = Some("the shared build cache".to_string());
    plans.save(&mut state)?;
    let warmed = crate::warm::ensure(config, env, root, &paths.dir, events, cancel).await;
    state.preparing = None;
    let saved = plans.save(&mut state);
    warmed?;
    saved?;
    // What each job's folder needs first, this one needs too. (A container's caches have it from the warm build.)
    // This runs outside the sandbox, so only where nothing of a model's has been: a new folder, at your own commit. A
    // check of merged work leaves files there that git ignores, even when the merge is undone. The note says that it
    // didn't get done the last time, and then nothing else ran there either.
    let undone = paths.dir.join("setting-up");
    if fresh && queue.tip().await? == state.base_sha {
        std::fs::write(&undone, "")?;
    }
    if undone.exists() {
        if config.sandbox.mode != crate::config::SandboxMode::Docker {
            crate::work::set_up(root, &paths.merge, &paths.dir, config, env, events, cancel)
                .await?;
        }
        std::fs::remove_file(&undone)?;
    }
    let sandbox = crate::sandbox::prepare(config, env, root, &paths.merge, &paths.dir)?;
    let finish = sandbox.as_ref().map(|sandbox| {
        let cache = crate::worktree::cargo_target(env, &paths.merge);
        crate::sandbox::Finish::new(sandbox, &paths.merge, cache)
    });
    if let Some(sandbox) = &sandbox {
        sandbox.say_cold(events);
        process = process.with_sandbox(sandbox.clone());
    }
    let runner = CheckRunner::new(
        CommandPolicy::new(&config.allow_commands),
        process,
        Duration::from_secs(config.defaults.check_timeout_seconds),
    );

    // A merge a stopped process never saw through may not have been checked: back to the tip
    // before it, and the order's job is merged again.
    for o in &mut state.orders {
        if o.status == OrderStatus::Merging {
            if let Some(before) = o.tip_before.take() {
                queue.reset_to(&before).await?;
            }
            o.status = OrderStatus::Running;
        }
    }
    state.status = PlanStatus::Running;
    state.reason = None;
    state.finished_at = None;
    state.width = None;
    plans.save(&mut state)?;
    plans.clear_cancel(id);
    // Ctrl-C (the caller's token) or `ork plan cancel` (the file): either stops what runs here.
    let stop = cancel.child_token();
    let _watching = watch_cancel(plans.clone(), id.to_string(), stop.clone());
    // A plan check that failed before is looked at again: it may have been fixed since.
    let mut branch_checked = state.start_checks.is_some() && state.failing_check().is_none();

    let end = 'plan: loop {
        if stop.is_cancelled() || plans.cancel_requested(id) {
            // Its running jobs stop too; their work stays on their branches.
            for o in &state.orders {
                if o.status == OrderStatus::Running
                    && let Some(job) = &o.job
                    && let Ok((last, _)) = jobs.last_rung(job)
                {
                    let _ = jobs.request_cancel(&last);
                }
                // Its running reviews stop too: a review is a job like any other.
                if let Some(review) = &o.review {
                    let _ = jobs.request_cancel(&last_of(&jobs, review));
                }
            }
            for job in state.findings.iter().filter_map(proving) {
                let _ = jobs.request_cancel(job);
            }
            break (PlanStatus::Error, Some("cancelled".to_string()));
        }
        // 0. The chief's moves since the last look.
        let mut moved = apply_requests(&plans, &jobs, &mut plan, &mut state, events)?;
        if state.start_checks.is_none() {
            branch_checked = false;
        }

        // 1. Reviews whose jobs ended: their findings go in the plan's state, once.
        for i in 0..state.orders.len() {
            let Some(review_job) = state.orders[i].review.clone() else {
                continue;
            };
            let order_id = state.orders[i].id.clone();
            // The job that was merged: the last rung, when it climbed.
            let merged = state.orders[i]
                .job
                .as_deref()
                .map(|first| match jobs.last_rung(first) {
                    Ok((last, _)) => last,
                    Err(_) => first.to_string(),
                });
            // An opinion never stops a plan: a review that can't be read is one with no answer.
            // Moved to another model meanwhile: that one's answer counts.
            let review_job = last_of(&jobs, &review_job);
            let review = match jobs.load(&review_job) {
                Ok(reviewer) if reviewer.status.is_live() => continue,
                Ok(reviewer) => crate::review::outcome(&jobs, &reviewer).0,
                Err(err) => crate::review::Review {
                    job: review_job.clone(),
                    findings: Vec::new(),
                    no_answer: Some(format!("{err:#}")),
                },
            };
            if let Some(merged) = &merged {
                let _ = crate::review::record(&jobs, merged, &review);
            }
            events.emit(&OrkEvent::Review {
                job: merged.unwrap_or_default(),
                review_job: review_job.clone(),
                findings: review.findings.len(),
                no_answer: review.no_answer.is_some(),
            });
            if let Some(reason) = &review.no_answer {
                events.emit(&OrkEvent::Warning {
                    code: "review_no_answer".into(),
                    message: format!("{order_id}: {reason}"),
                });
            }
            for finding in &review.findings {
                state.findings.push(PlanFinding {
                    order: order_id.clone(),
                    job: review_job.clone(),
                    finding: finding.clone(),
                    proof: None,
                });
            }
            if review.no_answer.is_some() && !state.unreviewed.contains(&order_id) {
                state.unreviewed.push(order_id.clone());
            }
            if let Some(o) = state.order_mut(&order_id) {
                o.review = None;
            }
            plans.save(&mut state)?;
            moved = true;
        }

        // 1b. Findings: a proof that ended, then the next ones to try (v0.9 T09).
        let ended = collect_proofs(&mut plan, &mut state, &jobs, events);
        let started = start_proofs(root, &git, &jobs, config, env, &plan, &mut state, events).await;
        if ended {
            plans.save_plan(id, &plan)?;
        }
        if ended || started {
            plans.save(&mut state)?;
            moved = true;
        }

        // 2. Orders whose jobs ended: merged, or held.
        for i in 0..state.orders.len() {
            if !matches!(
                state.orders[i].status,
                OrderStatus::Running | OrderStatus::Waiting | OrderStatus::Verifying
            ) {
                continue;
            }
            let Some(first) = state.orders[i].job.clone() else {
                continue;
            };
            // An escalation's ladder: the last rung is the job that counts.
            let (last, _) = jobs.last_rung(&first)?;
            let job = jobs.load(&last)?;
            // Its grunt asked: the order waits for `ork answer`, which starts the job again.
            if job.status == JobStatus::Waiting {
                if state.orders[i].status != OrderStatus::Waiting {
                    let question = jobs
                        .load_report(&last)
                        .ok()
                        .flatten()
                        .and_then(|report| report.open_questions.first().cloned());
                    let order_id = state.orders[i].id.clone();
                    if let Some(o) = state.order_mut(&order_id) {
                        o.status = OrderStatus::Waiting;
                        o.reason = Some("asks".into());
                        o.detail = question;
                    }
                    plans.save(&mut state)?;
                    emit_order(events, &state, &order_id);
                    moved = true;
                }
                continue;
            }
            if job.status.is_live() {
                // Answered: running again.
                if state.orders[i].status == OrderStatus::Waiting {
                    let order_id = state.orders[i].id.clone();
                    if let Some(o) = state.order_mut(&order_id) {
                        o.status = OrderStatus::Running;
                        o.reason = None;
                        o.detail = None;
                    }
                    plans.save(&mut state)?;
                    emit_order(events, &state, &order_id);
                    moved = true;
                }
                continue;
            }
            let order_id = state.orders[i].id.clone();
            // A verifier first, when the plan or the order wants one (v0.6 T09): another model tries
            // to break the change before it merges. A failing test of its holds the order.
            if job.status == JobStatus::Passed
                && let Some(role) = wants_verifier(&plan, &order_id)
            {
                match state.orders[i].verifier.clone() {
                    None => {
                        moved = true;
                        let started = start_verifier(
                            root,
                            &git,
                            &jobs,
                            config,
                            env,
                            id,
                            &plan,
                            &order_id,
                            &job,
                            role.as_deref(),
                            events,
                        )
                        .await;
                        match started {
                            Ok(verifier) => {
                                if let Some(o) = state.order_mut(&order_id) {
                                    o.status = OrderStatus::Verifying;
                                    o.verifier = Some(verifier.clone());
                                    o.verifiers.push(verifier);
                                }
                                plans.save(&mut state)?;
                                emit_order(events, &state, &order_id);
                                continue;
                            }
                            // No verifier: the order merges unverified, and says so.
                            Err(err) => events.emit(&OrkEvent::Warning {
                                code: "verify_skipped".into(),
                                message: format!("no verifier for {order_id}: {err:#}"),
                            }),
                        }
                    }
                    Some(verifier) => {
                        let verifier = last_of(&jobs, &verifier);
                        let verifier_state = jobs.load(&verifier)?;
                        if verifier_state.status.is_live() {
                            continue;
                        }
                        let verification = crate::verify::verdict(&jobs, &verifier_state);
                        let _ = crate::verify::record(&jobs, &job.id, &verification);
                        events.emit(&OrkEvent::Verify {
                            job: job.id.clone(),
                            verifier: verifier.clone(),
                            verdict: verification.verdict.clone(),
                            test: (!verification.files.is_empty())
                                .then(|| verification.files.join(", ")),
                        });
                        if verification.found() {
                            moved = true;
                            let what = format!(
                                "the verifier (job {verifier}) wrote a test that fails: {}\n{}{}",
                                verification.check.as_deref().unwrap_or("a check failed"),
                                verification.detail.as_deref().unwrap_or_default(),
                                if verification.files.is_empty() {
                                    String::new()
                                } else {
                                    format!("\nits test: {}", verification.files.join(", "))
                                }
                            );
                            let broke = Broke {
                                reason: VERIFIER,
                                what,
                                test: Some(&verifier_state),
                                check: None,
                            };
                            let tip = queue.tip().await?;
                            broke_merge(
                                root, &git, &secrets, &plan, &mut state, &order_id, &job, &tip,
                                broke, events,
                            )
                            .await;
                            plans.save(&mut state)?;
                            emit_order(events, &state, &order_id);
                            continue;
                        }
                        // Held up (or no verdict: a verifier that gave up proves nothing).
                    }
                }
            }
            moved = true;
            // Only what passed goes on to the merge, by the job itself: whatever its order was marked.
            if job.status != JobStatus::Passed {
                let (reason, detail) = why_held(&job);
                hold(&mut state, &order_id, &reason, detail);
                plans.save(&mut state)?;
                emit_order(events, &state, &order_id);
                continue;
            }
            // Merging: the tip before goes in the state first, so a crash mid-merge is undone.
            let before = queue.tip().await?;
            if let Some(o) = state.order_mut(&order_id) {
                o.status = OrderStatus::Merging;
                o.tip_before = Some(before.clone());
            }
            plans.save(&mut state)?;
            emit_order(events, &state, &order_id);
            let goal = plan
                .orders
                .iter()
                .find(|o| o.id == order_id)
                .map(|o| o.order.goal.as_str())
                .unwrap_or_default();
            let message = format!(
                "{order_id}: {}",
                text::ellipsize(goal.lines().next().unwrap_or_default().trim(), 72)
            );
            let merged = queue
                .merge(&job.branch, &message, &plan.checks, &runner, events, &stop)
                .await;
            let (ok, commit, checks) = match merged {
                Ok(Merge::Merged {
                    commit,
                    checks,
                    flaky,
                }) => {
                    for check in flaky {
                        if !state.flaky.contains(&check) {
                            state.flaky.push(check);
                        }
                    }
                    if let Some(o) = state.order_mut(&order_id) {
                        o.status = OrderStatus::Merged;
                        o.commit = Some(commit.clone());
                        o.reason = None;
                        o.detail = None;
                    }
                    let files = git.changed_paths(root, &before, &commit).await;
                    let files = as_scope(files.unwrap_or_default(), &secrets);
                    for o in state.orders.iter_mut().filter(|o| broke_its_merge(o)) {
                        widen(o, &files);
                    }
                    // What the branch's checks say now: they passed.
                    if !checks.is_empty() {
                        state.start_checks = Some(checks.clone());
                        branch_checked = true;
                    }
                    (true, Some(commit), checks)
                }
                Ok(Merge::Conflict { files }) => {
                    let broke = Broke {
                        reason: CONFLICT,
                        what: format!("conflicts in {}", files.join(", ")),
                        test: None,
                        check: None,
                    };
                    broke_merge(
                        root, &git, &secrets, &plan, &mut state, &order_id, &job, &before, broke,
                        events,
                    )
                    .await;
                    (false, None, Vec::new())
                }
                Ok(Merge::ChecksFailed {
                    checks,
                    failure,
                    environment,
                }) => {
                    let what = |when: &str| {
                        format!(
                            "{} exited {} {when}:\n{}",
                            failure.cmd, failure.exit, failure.output
                        )
                    };
                    if environment {
                        // Not the change's doing: another job for it would end here too.
                        let when =
                            "after the merge, and on the plan's branch without this change too";
                        hold(&mut state, &order_id, ENVIRONMENT, Some(what(when)));
                    } else {
                        let broke = Broke {
                            reason: PLAN_CHECKS,
                            what: what("after the merge"),
                            test: None,
                            check: Some(&failure.cmd),
                        };
                        broke_merge(
                            root, &git, &secrets, &plan, &mut state, &order_id, &job, &before,
                            broke, events,
                        )
                        .await;
                    }
                    (false, None, checks)
                }
                // Stopped mid-merge: it stays `merging`, with the tip before it, so a resume puts
                // the branch back whatever state this left it in, and merges the job again.
                Err(_) if stop.is_cancelled() => continue 'plan,
                Err(err) => {
                    hold(&mut state, &order_id, "error", Some(format!("{err:#}")));
                    (false, None, Vec::new())
                }
            };
            if let Some(o) = state.order_mut(&order_id) {
                o.tip_before = None;
            }
            plans.save(&mut state)?;
            events.emit(&OrkEvent::Merge {
                plan: id.to_string(),
                order: order_id.clone(),
                job: job.id.clone(),
                commit: commit.clone(),
                checks,
                ok,
            });
            emit_order(events, &state, &order_id);
            if ok && commit.is_some() {
                let made = plan.orders.iter().find(|o| o.id == order_id);
                for number in made.map(|o| o.fixes.clone()).unwrap_or_default() {
                    let found = state.findings.get_mut(number.wrapping_sub(1));
                    if let Some(found) = found {
                        // One you had fixed may never have been tried.
                        let proof = found
                            .proof
                            .get_or_insert_with(|| FindingProof::of(ProofStatus::Unproved, None));
                        proof.fix = Some(order_id.clone());
                        proof.commit = commit.clone();
                    }
                }
                plans.save(&mut state)?;
            }
            // A review right after the merge (v0.9 T05): beside the next orders, holding none.
            if ok
                && let Some(commit) = &commit
                && let Some(role) = wants_reviewer(&plan, &order_id)
            {
                let started = start_review(
                    root,
                    &git,
                    &jobs,
                    config,
                    env,
                    id,
                    &plan,
                    &state,
                    &order_id,
                    &job,
                    &before,
                    commit,
                    role.as_deref(),
                    events,
                )
                .await;
                match started {
                    Ok(review) => {
                        if let Some(o) = state.order_mut(&order_id) {
                            o.review = Some(review.clone());
                            o.reviews.push(review);
                        }
                        plans.save(&mut state)?;
                        moved = true;
                    }
                    Err(err) => {
                        events.emit(&OrkEvent::Warning {
                            code: "review_skipped".into(),
                            message: format!("no review for {order_id}: {err:#}"),
                        });
                        state.unreviewed.push(order_id.clone());
                        plans.save(&mut state)?;
                    }
                }
            }
        }

        // 2. Orders that can start now, from the branch as it is.
        let tip = queue.tip().await?;
        let mut starting: Vec<&PlanOrder> = ready(&plan, &state);
        if let Some(limit) = plan.max_parallel {
            // An order counts while its own job runs: not when that has asked a question, and not for its review.
            let runs = |s: &&OrderState| {
                let last = s
                    .job
                    .as_deref()
                    .and_then(|first| jobs.last_rung(first).ok());
                let job = last.and_then(|(last, _)| jobs.load(&last).ok());
                job.is_some_and(|job| job.status.is_live())
            };
            let running = state.orders.iter().filter(runs).count();
            starting.truncate((limit as usize).saturating_sub(running));
        }
        for o in starting {
            moved = true;
            let mut order = o.order.clone();
            order.write_scope = scope_now(o, &state);
            if let Some(check) = state.order(&o.id).and_then(|s| s.also_check.clone())
                && plan.checks.contains(&check)
                && !order.checks.contains(&check)
            {
                order.checks.push(check);
            }
            // Again, after its merge broke something: told what, after its own context.
            if let Some(recovery) = state.order(&o.id).and_then(|s| s.recovery.clone()) {
                order.context = Some(match order.context.take() {
                    Some(own) if !own.trim().is_empty() => format!("{own}\n\n{recovery}"),
                    _ => recovery,
                });
            }
            let keep_branch = match state.order(&o.id).and_then(|s| s.keep_from.clone()) {
                Some(job) => match jobs.load(&job) {
                    Ok(old) => Some(old.branch),
                    Err(err) => {
                        hold(&mut state, &o.id, "error", Some(format!("{err:#}")));
                        if let Some(s) = state.order_mut(&o.id) {
                            s.keep_from = None;
                        }
                        plans.save(&mut state)?;
                        emit_order(events, &state, &o.id);
                        continue;
                    }
                },
                None => None,
            };
            let start = Start {
                order_id: &o.id,
                order,
                tip: &tip,
                base: Base::Head,
                base_job: None,
                keep: keep_branch.as_deref(),
            };
            match start_order(root, &git, &jobs, config, env, id, start, events).await {
                Ok(job) => {
                    if let Some(s) = state.order_mut(&o.id) {
                        s.status = OrderStatus::Running;
                        s.job = Some(job.clone());
                        s.jobs.push(job);
                        s.verifier = None;
                        s.recovery = None;
                        s.keep_from = None;
                    }
                }
                Err(err) => {
                    hold(&mut state, &o.id, "error", Some(format!("{err:#}")));
                    if let Some(s) = state.order_mut(&o.id) {
                        s.keep_from = None;
                    }
                }
            }
            plans.save(&mut state)?;
            emit_order(events, &state, &o.id);
        }
        // Their needs merged, but a running order's scope may overlap: `ready`, waiting for it.
        for o in &plan.orders {
            let needs_met = o
                .needs
                .iter()
                .all(|need| state.order(need).map(|s| s.status) == Some(OrderStatus::Merged));
            if needs_met
                && let Some(s) = state.order_mut(&o.id)
                && s.status == OrderStatus::Pending
            {
                s.status = OrderStatus::Ready;
                plans.save(&mut state)?;
                emit_order(events, &state, &o.id);
            }
        }

        // 3. The plan's checks on the branch as it is, once, while the first orders work: one that
        // fails here would hold every order after its merge. The build it does is the one the
        // first merge needs anyway.
        if !branch_checked && !plan.checks.is_empty() {
            branch_checked = true;
            let run = match queue.check(&plan.checks, &runner, events, &stop).await {
                Ok(run) => run,
                Err(_) if stop.is_cancelled() => continue 'plan,
                Err(err) => return Err(err),
            };
            // It failed like this before, and you had the plan carry on.
            let known = match (state.failing_check(), run.results.last()) {
                (Some(before), Some(now)) => before.cmd == now.cmd && alike(before, now),
                _ => false,
            };
            crate::ready::note_job(root, config, &run.results);
            state.start_checks = Some(run.results);
            plans.save(&mut state)?;
            if let Some(failure) = run.failure {
                if !known && nobody_fixes(&plan, &state, &failure.cmd) {
                    break (PlanStatus::Waiting, Some(failing_before(&failure.cmd)));
                }
                events.emit(&OrkEvent::Warning {
                    code: "plan_check_failing".into(),
                    message: format!(
                        "`{}` fails on the plan's branch as it is: the next order to merge has to \
                         make it pass",
                        failure.cmd
                    ),
                });
            }
            continue;
        }

        // 4. The end: everything merged (or dropped), or nothing left that can move.
        if let_failed_fixes_go(&mut state, events) {
            plans.save(&mut state)?;
        }
        if state
            .orders
            .iter()
            .all(|o| matches!(o.status, OrderStatus::Merged | OrderStatus::Dropped))
        {
            // Dropping the order that was to fix it doesn't make a failing plan check pass: a plan
            // is done only when its checks pass on what lands.
            if let Some(failing) = state.failing_check() {
                let reason = failing_before(&failing.cmd);
                break (PlanStatus::Waiting, Some(reason));
            }
            // A review still running holds the plan open: each has its own `max_minutes`, so this
            // ends. A plan that waits doesn't wait for reviews; they're collected when it goes on. The
            // same goes for a proof.
            if state.orders.iter().any(|o| o.review.is_some())
                || state.findings.iter().any(|found| proving(found).is_some())
            {
                if !moved {
                    tokio::select! {
                        _ = stop.cancelled() => {}
                        _ = tokio::time::sleep(TICK) => {}
                    }
                }
                continue 'plan;
            }
            break (PlanStatus::Done, None);
        }
        if !state.orders.iter().any(|o| {
            matches!(
                o.status,
                OrderStatus::Running
                    | OrderStatus::Merging
                    | OrderStatus::Ready
                    | OrderStatus::Verifying
            )
        }) {
            let of = |status: OrderStatus| -> Vec<&str> {
                state
                    .orders
                    .iter()
                    .filter(|o| o.status == status)
                    .map(|o| o.id.as_str())
                    .collect()
            };
            let mut why = Vec::new();
            for (what, ids) in [
                ("asks", of(OrderStatus::Waiting)),
                ("held", of(OrderStatus::Held)),
            ] {
                if !ids.is_empty() {
                    why.push(format!("{what}: {}", ids.join(", ")));
                }
            }
            break (PlanStatus::Waiting, Some(why.join("; ")));
        }
        if !moved {
            tokio::select! {
                _ = stop.cancelled() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
        }
    };

    state.status = end.0;
    state.reason = end.1;
    if state.status != PlanStatus::Running {
        state.finished_at = Some(chrono::Utc::now());
        state.width = Some(measured_width(&jobs, &state));
    }
    plans.save(&mut state)?;
    // Done: the merge worktree goes (the branch is what lands). Waiting: it stays, for a retry.
    if let Some(finish) = finish {
        for problem in finish.close() {
            events.emit(&OrkEvent::Warning {
                code: "sandbox_cleanup".into(),
                message: problem,
            });
        }
    }
    if state.status == PlanStatus::Done {
        crate::worktree::unlink(&paths.merge, &links);
        if let Err(err) = queue.close().await {
            crate::worktree::left(&paths.merge, &err, events);
        }
    }
    Ok(state)
}

/// The chief's moves (`ork plan retry`, `drop`, `add`), left as request files by those commands
/// (which checked them): applied here, so this process stays the only writer of the plan's state.
/// Whether anything changed.
fn apply_requests(
    plans: &PlanStore,
    jobs: &JobStore,
    plan: &mut Plan,
    state: &mut PlanState,
    events: &dyn EventSink,
) -> anyhow::Result<bool> {
    let requests = plans.take_requests(&state.id);
    if requests.is_empty() {
        return Ok(false);
    }
    let warn = |message: String| {
        events.emit(&OrkEvent::Warning {
            code: "request_skipped".into(),
            message,
        })
    };
    for request in requests {
        let request = match request {
            Ok(request) => request,
            Err(err) => {
                warn(format!("a request couldn't be read: {err}"));
                continue;
            }
        };
        match request {
            Request::Retry {
                order,
                role,
                context,
                needs,
                same_job,
                fixed,
                scope,
                keep,
            } => {
                let held = state.order(&order).map(|o| o.status) == Some(OrderStatus::Held);
                let Some(o) = plan
                    .orders
                    .iter_mut()
                    .find(|o| o.id == order)
                    .filter(|_| held)
                else {
                    warn(format!("retry {order}: it isn't held any more"));
                    continue;
                };
                if let Some(role) = role {
                    o.order.role = Some(role);
                }
                if let Some(context) = context {
                    o.order.context = Some(match o.order.context.take() {
                        Some(before) if !before.trim().is_empty() => {
                            format!("{before}\n\n{context}")
                        }
                        _ => context,
                    });
                }
                for need in needs {
                    if !o.needs.contains(&need) {
                        o.needs.push(need);
                    }
                }
                o.order.widen(&scope);
                if let Some(s) = state.order_mut(&order) {
                    s.reason = None;
                    s.detail = None;
                    s.recovery = None;
                    s.keep_from = None;
                    if same_job {
                        // Its job passed: the next look merges it, as if it had just ended. A
                        // verifier that found nothing in it doesn't look again.
                        s.status = OrderStatus::Running;
                        if fixed {
                            s.verifier = None; // what was verified isn't what's merged
                        }
                    } else {
                        s.status = OrderStatus::Pending;
                        s.verifier = None;
                    }
                }
                if keep {
                    let last = state
                        .order(&order)
                        .and_then(|s| s.job.clone())
                        .map(|first| jobs.last_rung(&first));
                    match last {
                        Some(Ok((last, _))) => {
                            if let Ok(job) = jobs.load(&last) {
                                let reason = match job.reason.as_deref() {
                                    Some(reason) if !reason.is_empty() => {
                                        format!("{}: {reason}", job.status.as_str())
                                    }
                                    _ => job.status.as_str().to_string(),
                                };
                                let report = jobs.load_report(&last).ok().flatten();
                                let how = format!("which ended: {reason}");
                                let mut told =
                                    crate::escalation::went_before(&last, &how, report.as_ref());
                                if !scope.is_empty() {
                                    told.push_str(&format!(
                                        " You may now change these too: {}.",
                                        scope.join(", ")
                                    ));
                                }
                                if let Some(s) = state.order_mut(&order) {
                                    s.keep_from = Some(last);
                                    s.recovery = Some(told);
                                }
                            } else {
                                warn(format!("retry {order}: its job {last} can't be read"));
                            }
                        }
                        _ => warn(format!("retry {order}: it has no job to keep")),
                    }
                }
                emit_order(events, state, &order);
            }
            Request::PlanChecks { checks } => {
                plan.checks = checks;
                state.start_checks = None;
            }
            Request::Scope { order, scope } => {
                if let Some(o) = plan.orders.iter_mut().find(|o| o.id == order) {
                    o.order.widen(&scope);
                }
            }
            Request::Drop { order } => {
                for dropped in with_dependents(plan, &order) {
                    let Some(s) = state.order_mut(&dropped) else {
                        continue;
                    };
                    if s.status == OrderStatus::Merged {
                        continue;
                    }
                    // Still running: its job stops; its work stays on its branch.
                    if s.status == OrderStatus::Running
                        && let Some(job) = &s.job
                        && let Ok((last, _)) = jobs.last_rung(job)
                    {
                        let _ = jobs.request_cancel(&last);
                    }
                    s.status = OrderStatus::Dropped;
                    state.fix_dropped(&dropped, "dropped");
                    emit_order(events, state, &dropped);
                }
            }
            Request::Add { order } => {
                if state.order(&order.id).is_some() {
                    warn(format!("add {}: the plan has that order already", order.id));
                    continue;
                }
                state.orders.push(OrderState::pending(&order.id));
                let id = order.id.clone();
                plan.orders.push(*order);
                emit_order(events, state, &id);
            }
        }
    }
    plans.save_plan(&state.id, plan)?;
    plans.save(state)?;
    Ok(true)
}

/// The files no model gets to see, by the user's and the repo's config.
fn secrets_of(config: &OrkConfig) -> anyhow::Result<Secrets> {
    Secrets::new(&config.secrets.deny, &config.secrets.allow)
}

/// What stopped a passed job from landing.
struct Broke<'a> {
    /// `conflict`, `plan_checks` or `verifier`.
    reason: &'a str,
    what: String,
    /// The verifier whose test fails.
    test: Option<&'a crate::jobs::JobState>,
    /// The plan's check that fails.
    check: Option<&'a str>,
}

/// The order's `job` passed, but it can't land on the branch (at `tip`): held for the chief, or, with
/// a recovery left, `pending` again with what its next job is told. The caller saves the state: both
/// are in it, or neither.
#[allow(clippy::too_many_arguments)]
async fn broke_merge(
    root: &Path,
    git: &Git,
    secrets: &Secrets,
    plan: &Plan,
    state: &mut PlanState,
    order_id: &str,
    job: &crate::jobs::JobState,
    tip: &str,
    broke: Broke<'_>,
    events: &dyn EventSink,
) {
    // For the order's next jobs, whoever starts them, a recovery or the chief.
    match changed_since(root, git, secrets, job, tip).await {
        Ok(files) => {
            if let Some(o) = state.order_mut(order_id) {
                widen(o, &files);
                if let Some(check) = broke.check {
                    o.also_check = Some(check.to_string());
                }
            }
        }
        Err(err) => events.emit(&OrkEvent::Warning {
            code: "scope_not_widened".into(),
            message: format!("{order_id}'s next job may change only its own files: {err:#}"),
        }),
    }
    let recovered = state.order(order_id).map_or(0, |o| o.recovered);
    if recovered < plan.auto_retries {
        match recovery(root, git, secrets, plan, state, job, tip, &broke).await {
            Ok(context) => {
                if let Some(o) = state.order_mut(order_id) {
                    o.status = OrderStatus::Pending;
                    o.reason = Some("recover".into());
                    o.detail = Some(broke.what);
                    o.recovered += 1;
                    o.recovery = Some(context);
                }
                return;
            }
            Err(err) => events.emit(&OrkEvent::Warning {
                code: "recover_skipped".into(),
                message: format!("{order_id} is held, not tried again: {err:#}"),
            }),
        }
    }
    hold(state, order_id, broke.reason, Some(broke.what));
}

/// The files on the branch (at `tip`) that changed since `job` parted from it, as globs that match only
/// them. Every one was in the scope of an order of the same plan. Never a secret file.
async fn changed_since(
    root: &Path,
    git: &Git,
    secrets: &Secrets,
    job: &crate::jobs::JobState,
    tip: &str,
) -> anyhow::Result<Vec<String>> {
    let branch = format!("refs/heads/{}", job.branch);
    let forked = git.run(root, &["merge-base", tip, &branch]).await?;
    let files = git.changed_paths(root, forked.trim(), tip).await?;
    Ok(as_scope(files, secrets))
}

fn as_scope(mut files: Vec<String>, secrets: &Secrets) -> Vec<String> {
    files.retain(|file| !secrets.is_secret(file));
    files.iter().map(|file| globset::escape(file)).collect()
}

/// Its next job starts from a branch that has `files` in it, changed by others: it may change them too.
fn widen(o: &mut OrderState, files: &[String]) {
    for file in files {
        if !o.also_scope.contains(file) {
            o.also_scope.push(file.clone());
        }
    }
}

/// Whether the order passed, broke something as it was merged, and waits for its next job.
fn broke_its_merge(o: &OrderState) -> bool {
    match o.status {
        OrderStatus::Held => {
            let broke = [CONFLICT, PLAN_CHECKS, VERIFIER];
            o.reason.as_deref().is_some_and(|why| broke.contains(&why))
        }
        OrderStatus::Pending => o.reason.as_deref() == Some("recover"),
        _ => false,
    }
}

/// What the next job is told (src/recover.rs): what broke, the change `job` made, and what's on the
/// branch now that wasn't when it started.
#[allow(clippy::too_many_arguments)]
async fn recovery(
    root: &Path,
    git: &Git,
    secrets: &Secrets,
    plan: &Plan,
    state: &PlanState,
    job: &crate::jobs::JobState,
    tip: &str,
    broke: &Broke<'_>,
) -> anyhow::Result<String> {
    let branch = format!("refs/heads/{}", job.branch);
    // Where the two parted: the whole change, also when an escalation's rungs built on each other.
    let forked = git.run(root, &["merge-base", tip, &branch]).await?;
    let forked = forked.trim();
    let diff = git.diff_for_model(root, forked, &branch, secrets).await?;
    let since = git
        .run(root, &["rev-list", &format!("{forked}..{tip}")])
        .await?;
    let merged: Vec<(String, String)> = plan
        .orders
        .iter()
        .filter(|o| {
            let commit = state.order(&o.id).and_then(|s| s.commit.as_deref());
            commit.is_some_and(|commit| since.lines().any(|line| line == commit))
        })
        .map(|o| {
            let goal = o.order.goal.lines().next().unwrap_or_default().trim();
            (o.id.clone(), goal.to_string())
        })
        .collect();
    let test = match broke.test {
        Some(verifier) => {
            let branch = format!("refs/heads/{}", verifier.branch);
            let base = &verifier.base_sha;
            Some(git.diff_for_model(root, base, &branch, secrets).await?)
        }
        None => None,
    };
    let recovery = crate::recover::Recovery {
        what: &broke.what,
        test: test.as_deref(),
        diff: &diff,
        merged: &merged,
        check: broke.check,
    };
    Ok(recovery.context())
}

/// Why an order whose job ended without passing is held: the reason, and what the job said.
fn why_held(job: &crate::jobs::JobState) -> (String, Option<String>) {
    let reason = match job.status {
        JobStatus::FailedChecks | JobStatus::GaveUp | JobStatus::Error => {
            job.status.as_str().to_string()
        }
        other => format!("error: its job is {}", other.as_str()),
    };
    (reason, job.reason.clone())
}

/// For `ork plan status` and `ork plan retry`, while no process runs the plan: why a running order is to be held, when
/// its job has ended without passing. `None` when the job still runs, asked a question, passed or can't be read; so
/// it's no gate for a merge.
pub fn ended_hold(
    state: &PlanState,
    order: &str,
    jobs: &JobStore,
) -> Option<(String, Option<String>)> {
    let order = state.order(order)?;
    if order.status != OrderStatus::Running {
        return None;
    }
    let (last, _) = jobs.last_rung(order.job.as_deref()?).ok()?;
    let job = jobs.load(&last).ok()?;
    let goes_on = job.status.is_live() || job.status == JobStatus::Waiting;
    (!goes_on && job.status != JobStatus::Passed).then(|| why_held(&job))
}

/// Holds `order` for the chief.
pub fn hold(state: &mut PlanState, order: &str, reason: &str, detail: Option<String>) {
    if let Some(o) = state.order_mut(order) {
        o.status = OrderStatus::Held;
        o.reason = Some(reason.to_string());
        o.detail = detail;
    }
}

fn emit_order(events: &dyn EventSink, state: &PlanState, order: &str) {
    if let Some(o) = state.order(order) {
        events.emit(&OrkEvent::Order {
            plan: state.id.clone(),
            order: o.id.clone(),
            status: o.status.as_str().to_string(),
            job: o.job.clone(),
            reason: o.reason.clone(),
        });
    }
}

/// Starts a review of the order's merged `job` (v0.9 T05): a read-only job on the merge's commit,
/// told the order, the change and what the plan's other orders will add. It holds nothing up.
#[allow(clippy::too_many_arguments)]
async fn start_review(
    root: &Path,
    git: &Git,
    jobs: &JobStore,
    config: &OrkConfig,
    env: &Env,
    plan_id: &str,
    plan: &Plan,
    state: &PlanState,
    order_id: &str,
    job: &crate::jobs::JobState,
    before: &str,
    commit: &str,
    role: Option<&str>,
    events: &dyn EventSink,
) -> anyhow::Result<String> {
    let order = plan
        .orders
        .iter()
        .find(|o| o.id == order_id)
        .map(|o| o.order.clone())
        .unwrap_or_default();
    let order_text = match order.context.as_deref().map(str::trim) {
        Some(context) if !context.is_empty() => format!("{}\n\n{context}", order.goal),
        _ => order.goal.clone(),
    };
    let secrets = secrets_of(config)?;
    let diff = git.diff_for_model(root, before, commit, &secrets).await?;
    let role = crate::verify::pick_role(config, env, role, job, root).await;
    let not_in_yet: Vec<(String, String)> = plan
        .orders
        .iter()
        .filter(|o| {
            !matches!(
                state.order(&o.id).map(|s| s.status),
                Some(OrderStatus::Merged | OrderStatus::Dropped)
            )
        })
        .map(|o| (o.id.clone(), o.order.goal.clone()))
        .collect();
    let start = Start {
        order_id,
        // The order's budget is per job, and its review is one (`plans::notes` counts it).
        order: crate::orders::Order {
            max_cost: order.max_cost,
            ..crate::review::review_order(
                &order_text,
                &diff,
                &role,
                crate::config::window_of(config, &role),
                &not_in_yet,
            )
        },
        tip: commit,
        base: Base::Head,
        base_job: None,
        keep: None,
    };
    start_order(root, git, jobs, config, env, plan_id, start, events).await
}

/// Starts a verifier on the order's passed `job`: a job built on it, with the verifier's order.
#[allow(clippy::too_many_arguments)]
async fn start_verifier(
    root: &Path,
    git: &Git,
    jobs: &JobStore,
    config: &OrkConfig,
    env: &Env,
    plan_id: &str,
    plan: &Plan,
    order_id: &str,
    job: &crate::jobs::JobState,
    role: Option<&str>,
    events: &dyn EventSink,
) -> anyhow::Result<String> {
    let order = plan
        .orders
        .iter()
        .find(|o| o.id == order_id)
        .map(|o| o.order.clone())
        .unwrap_or_default();
    let tip = git
        .run(
            root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("refs/heads/{}", job.branch),
            ],
        )
        .await?
        .trim()
        .to_string();
    let secrets = secrets_of(config)?;
    let diff = git
        .diff_for_model(root, &job.base_sha, &tip, &secrets)
        .await?;
    let role = crate::verify::pick_role(config, env, role, job, root).await;
    let start = Start {
        order_id,
        order: crate::verify::verifier_order(&order, &diff, &role),
        tip: &tip,
        base: Base::Job,
        base_job: Some(&job.id),
        keep: None,
    };
    start_order(root, git, jobs, config, env, plan_id, start, events).await
}

/// What to start: an order of the plan as a job, from `tip`.
struct Start<'a> {
    order_id: &'a str,
    order: crate::orders::Order,
    tip: &'a str,
    base: Base,
    base_job: Option<&'a str>,
    /// The branch of the order's last job, whose work this one starts from (`--keep`).
    keep: Option<&'a str>,
}

/// Starts an order as a background job, the way `ork run --detach` starts one: routed when it
/// names no role (and there's a pool), its worktree, its `start` event, its worker.
#[allow(clippy::too_many_arguments)]
async fn start_order(
    root: &Path,
    git: &Git,
    jobs: &JobStore,
    config: &OrkConfig,
    env: &Env,
    plan: &str,
    start: Start<'_>,
    events: &dyn EventSink,
) -> anyhow::Result<String> {
    let Start {
        order_id,
        mut order,
        tip,
        base,
        base_job,
        keep,
    } = start;
    let mut routed = None;
    if crate::routing::wants_routing(order.role.as_deref()) {
        if config.routing.pool.is_empty() {
            order.role = Some(config.default_role().to_string());
        } else {
            let records = crate::routing::known_records(env, Some(root)).await;
            let decision =
                crate::routing::decide(config, env, order.kind.as_deref(), &records).await;
            for (code, message) in decision.warnings {
                events.emit(&OrkEvent::Warning {
                    code: code.into(),
                    message,
                });
            }
            match decision.pick {
                Some(pick) => {
                    order.role = Some(pick.role.clone());
                    routed = Some(pick);
                }
                None => bail!(
                    "{}; name a role in the order",
                    decision.error.unwrap_or_default()
                ),
            }
        }
    }
    let client = ModelClient::for_role(config, order.role_name(), env)?.0;
    let job = jobs.create_on(
        &order,
        tip,
        base,
        base_job,
        Some((client.model(), client.server_name())),
    )?;
    jobs.set_plan(&job.id, plan, order_id)?;
    if let Some(pick) = &routed {
        jobs.set_routed(&job.id, &pick.reason)?;
        let _ = crate::routing::claim(config, &pick.role, env, root, &job.id);
    }
    let worktree = jobs.worktree_path(&job.id);
    let from = keep.unwrap_or(tip);
    if let Err(err) = git.worktree_add(root, &worktree, &job.branch, from).await {
        jobs.set_status(&job.id, JobStatus::Error, Some(format!("{err:#}")))?;
        return Err(err);
    }
    if keep.is_some() {
        // The plan's branch as it is now, merged into the work it goes on from: the job sees both.
        let message = format!("ork({}): merge the plan's branch", job.id);
        let merged = match git.in_job(root, &worktree).await {
            Ok(in_job) => in_job.merge(&worktree, tip, false, &message).await,
            Err(err) => Err(err),
        };
        if let Err(err) = merged {
            let why = match err.downcast_ref::<crate::git::MergeConflict>() {
                Some(conflict) => format!(
                    "its last job's work conflicts with the plan's branch ({}): retry it without \
                     --keep",
                    conflict.files.join(", ")
                ),
                None => {
                    format!(
                        "the plan's branch couldn't be merged into its last job's work: {err:#}"
                    )
                }
            };
            jobs.set_status(&job.id, JobStatus::Error, Some(why.clone()))?;
            return Err(anyhow::anyhow!(why));
        }
    }
    let file = FileSink::new(jobs.paths(&job.id).events);
    file.emit(&OrkEvent::Start {
        command: "run".into(),
        job: Some(job.id.clone()),
        branch: Some(job.branch.clone()),
        worktree: Some(job.worktree.clone()),
        role: Some(order.role_name().to_string()),
        model: Some(client.model().into()),
        server: Some(client.server_name().into()),
        base: Some(base_job.map_or_else(|| "head".to_string(), str::to_string)),
    });
    if let Some(pick) = routed {
        file.emit(&OrkEvent::Routed {
            role: pick.role,
            reason: pick.reason,
            skipped: pick.skipped,
        });
    }
    if let Some(warning) = crate::work::start_worker(jobs, &job.id, env)? {
        events.emit(&warning);
    }
    Ok(job.id)
}

/// The job that goes on for `id`: itself, unless it was moved to another model (src/escalation.rs).
fn last_of(jobs: &JobStore, id: &str) -> String {
    jobs.last_rung(id)
        .map_or_else(|_| id.to_string(), |(last, _)| last)
}

/// The job that's proving this finding now.
fn proving(found: &PlanFinding) -> Option<&str> {
    let proof = found.proof.as_ref()?;
    match proof.status {
        ProofStatus::Proving => proof.job.as_deref(),
        _ => None,
    }
}

/// Proofs whose jobs ended (v0.9 T09). A proved finding gets a fix, an order of its own that starts
/// from the proof's work; any other stays an opinion, with why. Whether anything changed.
fn collect_proofs(
    plan: &mut Plan,
    state: &mut PlanState,
    jobs: &JobStore,
    events: &dyn EventSink,
) -> bool {
    let mut changed = false;
    for index in 0..state.findings.len() {
        let Some(job) = proving(&state.findings[index]).map(|job| last_of(jobs, job)) else {
            continue;
        };
        // One that can't be read any more gave no answer: a proof never stops a plan.
        if jobs.load(&job).is_ok_and(|j| j.status.is_live()) {
            continue;
        }
        let report = jobs.load_report(&job).ok().flatten();
        let reason = report.as_ref().and_then(|r| r.reason.clone());
        let files = report.as_ref().map(|r| r.files_changed.as_slice());
        let files: Vec<String> = files
            .unwrap_or_default()
            .iter()
            .map(|file| file.path.clone())
            .collect();
        let answer = report.as_ref().and_then(|r| r.proof.clone());
        let mut fix_id = None;
        let taken = crate::cli::commands::plan::fix_of(plan, state, index + 1).map(str::to_string);
        let found = &mut state.findings[index];
        found.proof = Some(match &answer {
            Some(proof) if proof.proved => {
                // Unless you had it fixed in the meantime.
                if taken.is_none() {
                    let fix = crate::prove::fix_order(plan, found, index + 1, proof, &files);
                    fix_id = Some(fix.id.clone());
                    plan.orders.push(fix);
                }
                FindingProof {
                    test: proof.test.clone(),
                    fix: fix_id.clone().or(taken),
                    sentence: proof.sentence.clone(),
                    source: proof.source.clone(),
                    ..FindingProof::of(ProofStatus::Proved, Some(&job))
                }
            }
            other => {
                let said = other.as_ref().and_then(|proof| proof.reason.clone());
                let why = said.or(reason).unwrap_or_else(|| "no answer".to_string());
                FindingProof::unproved(Some(&job), why)
            }
        });
        let order = found.order.clone();
        events.emit(&OrkEvent::Proof {
            job: state
                .order(&order)
                .and_then(|o| o.job.clone())
                .unwrap_or_default(),
            proof_job: job.clone(),
            proved: answer.as_ref().is_some_and(|a| a.proved),
            test: answer.filter(|a| a.proved).and_then(|a| a.test),
        });
        if let Some(fix) = fix_id {
            state.orders.push(OrderState {
                keep_from: Some(job),
                ..OrderState::pending(&fix)
            });
            emit_order(events, state, &fix);
        }
        changed = true;
    }
    changed
}

/// Starts the proof of the next finding that hasn't been tried, until [`MAX_AUTO_FIXES`] are proved.
/// One at a time: each is a build more beside the plan's orders, and a later one sees what the fixes
/// before it changed. Whether anything changed.
#[allow(clippy::too_many_arguments)]
async fn start_proofs(
    root: &Path,
    git: &Git,
    jobs: &JobStore,
    config: &OrkConfig,
    env: &Env,
    plan: &Plan,
    state: &mut PlanState,
    events: &dyn EventSink,
) -> bool {
    let mut changed = false;
    for index in 0..state.findings.len() {
        let proved = |found: &&PlanFinding| {
            let status = found.proof.as_ref().map(|proof| proof.status);
            status == Some(ProofStatus::Proved)
        };
        if state.findings.iter().any(|found| proving(found).is_some())
            || state.findings.iter().filter(proved).count() >= MAX_AUTO_FIXES
        {
            break;
        }
        let found = state.findings[index].clone();
        // One you're having fixed yourself needs no proof.
        let taken = crate::cli::commands::plan::fix_of(plan, state, index + 1).is_some();
        if found.proof.is_some() || taken || !wants_prove(plan, &found.order) {
            continue;
        }
        let started = start_proof(root, git, jobs, config, env, plan, state, &found, events).await;
        // One that couldn't start isn't tried again on every look.
        state.findings[index].proof = Some(match started {
            Ok(job) => {
                if let Some(o) = state.order_mut(&found.order) {
                    o.proofs.push(job.clone());
                }
                FindingProof::proving(&job)
            }
            Err(err) => {
                events.emit(&OrkEvent::Warning {
                    code: "proof_skipped".into(),
                    message: format!("finding {} of {}: {err:#}", index + 1, found.order),
                });
                FindingProof::unproved(None, format!("couldn't be tried: {err:#}"))
            }
        });
        changed = true;
    }
    changed
}

/// Starts the proof of one finding: a job on the plan's branch as it is now, told only that finding,
/// by the reviewer's model, or another one than the one that wrote the code.
#[allow(clippy::too_many_arguments)]
async fn start_proof(
    root: &Path,
    git: &Git,
    jobs: &JobStore,
    config: &OrkConfig,
    env: &Env,
    plan: &Plan,
    state: &PlanState,
    found: &PlanFinding,
    events: &dyn EventSink,
) -> anyhow::Result<String> {
    let planned = plan.orders.iter().find(|o| o.id == found.order);
    let planned = planned.with_context(|| format!("no order {}", found.order))?;
    let first = state.order(&found.order).and_then(|o| o.job.as_deref());
    let (last, _) = jobs.last_rung(first.context("its order has no job")?)?;
    let branch = format!("refs/heads/{}", state.branch);
    let tip = git
        .run(
            root,
            &["rev-parse", "--verify", "--end-of-options", &branch],
        )
        .await?;
    // The model you named for reviews does this too: what it costs is yours to choose.
    let named = wants_reviewer(plan, &found.order).flatten();
    let author = jobs.load(&last)?;
    let role = crate::verify::pick_role(config, env, named.as_deref(), &author, root).await;
    let start = Start {
        order_id: &found.order,
        order: crate::orders::Order {
            max_cost: planned.order.max_cost,
            ..crate::prove::prove_order(&found.finding, &planned.order, &role)
        },
        tip: tip.trim(),
        base: Base::Head,
        base_job: None,
        keep: None,
    };
    start_order(root, git, jobs, config, env, &state.id, start, events).await
}

/// A fix nobody asked for doesn't make the plan wait when it fails: it's dropped, and its finding says
/// so. The finding is still proved, and it's yours again. Whether one was.
fn let_failed_fixes_go(state: &mut PlanState, events: &dyn EventSink) -> bool {
    let proofs = state.findings.iter().filter_map(|f| f.proof.as_ref());
    let fixes: Vec<String> = proofs.filter_map(|proof| proof.fix.clone()).collect();
    let mut gone = Vec::new();
    for fix in fixes {
        let held = state
            .order_mut(&fix)
            .filter(|o| o.status == OrderStatus::Held);
        if let Some(order) = held {
            let why = order.reason.clone().unwrap_or_default();
            let why = match order.detail.as_deref().and_then(|d| d.lines().next()) {
                Some(detail) => format!("{why}: {detail}"),
                None => why,
            };
            order.status = OrderStatus::Dropped;
            state.fix_dropped(&fix, &why);
            gone.push(fix);
        }
    }
    for order in &gone {
        emit_order(events, state, order);
    }
    !gone.is_empty()
}
