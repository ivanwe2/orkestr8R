//! Verifiers (v0.6 T09): after a change passes, another model tries to break it.
//!
//! - **A failing test is the verdict.** The verifier is a job built on the verified one (`base:
//!   JOB`), with the order's scope and the order's checks, told to write a test that fails because
//!   of the change, or to say why it finds none. Its checks failing is a finding (`found`), with the
//!   test to show for it: something you can run, where an opinion can't be. Its checks passing is
//!   `held_up`. A verifier that gave up or failed proves nothing (`none`).
//! - **No repairs, no climb, no questions.** A repair turn would have it "fix" its own failing test
//!   until it passes; a climb would retry a finding; nobody is there to answer. So `max_repairs` 0,
//!   no `escalate`, `ask: false`.
//! - **Another model.** The same model tends to share the blind spots it had writing the change:
//!   the verifier is the cheapest free role in the pool whose model isn't the verified job's, else
//!   the verified job's own role.

use serde::{Deserialize, Serialize};

use crate::config::OrkConfig;
use crate::env::Env;
use crate::jobs::{JobState, JobStore};
use crate::orders::{JobStatus, Order, OrderMode, Report};

/// How much of the diff the verifier is shown; it reads the rest itself.
const MAX_DIFF_LINES: usize = 400;

/// `verify` in a plan or one of its orders: `true`, `false`, or `{ "role": NAME }`. A `review`
/// may also carry `prove`: `{ "prove": false }` leaves proving its findings out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum VerifySetting {
    Flag(bool),
    Role {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prove: Option<bool>,
    },
}

impl VerifySetting {
    /// `Some(role)` when a verifier is wanted (the role, if one is named).
    pub fn wanted(&self) -> Option<Option<String>> {
        match self {
            VerifySetting::Flag(true) => Some(None),
            VerifySetting::Flag(false) => None,
            VerifySetting::Role { role, .. } => Some(role.clone()),
        }
    }

    /// Whether proving is wanted, when this is a `review`: `prove` as given, else on.
    pub fn prove(&self) -> bool {
        match self {
            VerifySetting::Flag(true) => true,
            VerifySetting::Flag(false) => false,
            VerifySetting::Role { prove, .. } => prove.unwrap_or(true),
        }
    }
}

/// The verdict, in the verified job's report (`verification`) and the `verify` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verification {
    /// `held_up`, `found` or `none`.
    pub verdict: String,
    /// The verifier's job.
    pub job: String,
    /// The check that failed, with its exit code (`found`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// Its last lines (`found`), or why there's no verdict (`none`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The files the verifier wrote: the test.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl Verification {
    pub fn found(&self) -> bool {
        self.verdict == "found"
    }
}

/// The verifier's order: the verified order's scope, paths and checks, its goal and context
/// told of, and the change (cut at [`MAX_DIFF_LINES`]).
pub fn verifier_order(order: &Order, diff: &str, role: &str) -> Order {
    let shown = crate::text::first_lines(diff, MAX_DIFF_LINES);
    let mut context = String::new();
    if let Some(given) = order.context.as_deref().filter(|c| !c.trim().is_empty()) {
        context.push_str(&format!("The order's context: {given}\n\n"));
    }
    context.push_str(&format!(
        "The change, against where it started:\n```diff\n{shown}\n```\n\nThe checks that run when \
         you finish (they passed on the change as it is): {}",
        order.checks.join("; ")
    ));
    Order {
        goal: format!(
            "Another model made a change for the order below, and it passed its checks. Find a \
             bug in it: write a test that fails because of the change (in the project's usual \
             place for tests, run by the checks), then call finish with what it shows. If you \
             find none, call finish without changing anything and say in the summary what you \
             tried. Don't change the code under test: only add or extend tests.\n\nThe order: {}",
            order.goal
        ),
        context: Some(context),
        paths: order.paths.clone(),
        write_scope: order.write_scope.clone(),
        checks: order.checks.clone(),
        mode: OrderMode::Write,
        kind: Some("test".into()),
        role: Some(role.to_string()),
        max_repairs: Some(0),
        escalate: false,
        ask: Some(false),
        max_turns: order.max_turns,
        max_minutes: order.max_minutes,
        max_cost: order.max_cost,
        ..Order::default()
    }
}

/// The verifier's role: `wanted`, else the cheapest free role in the pool whose model isn't the
/// verified job's (routing, on the pool without those), else the verified job's own role.
pub async fn pick_role(
    config: &OrkConfig,
    env: &Env,
    wanted: Option<&str>,
    verified: &JobState,
    root: &std::path::Path,
) -> String {
    if let Some(role) = wanted {
        return role.to_string();
    }
    let own = verified.role.clone();
    let own = own.unwrap_or_else(|| config.default_role().into());
    let model = verified.model.clone().unwrap_or_default();
    let mut others = config.clone();
    others.routing.pool.retain(|role| {
        config
            .roles
            .get(role)
            .is_some_and(|r| r.model != model && *role != own)
    });
    if others.routing.pool.is_empty() {
        return own;
    }
    let records = crate::routing::known_records(env, Some(root)).await;
    let decision = crate::routing::decide(&others, env, Some("test"), &records).await;
    decision.pick.map(|pick| pick.role).unwrap_or(own)
}

/// The verdict from the verifier's job, once it has ended.
pub fn verdict(store: &JobStore, verifier: &JobState) -> Verification {
    let report: Option<Report> = store.load_report(&verifier.id).ok().flatten();
    let files: Vec<String> = report
        .as_ref()
        .map(|r| r.files_changed.iter().map(|f| f.path.clone()).collect())
        .unwrap_or_default();
    let mut verification = Verification {
        verdict: "none".into(),
        job: verifier.id.clone(),
        check: None,
        detail: None,
        files,
    };
    match verifier.status {
        JobStatus::Passed => verification.verdict = "held_up".into(),
        JobStatus::FailedChecks => {
            verification.verdict = "found".into();
            if let Some(failed) = report
                .as_ref()
                .and_then(|r| r.checks.iter().rev().find(|c| c.exit != 0))
            {
                verification.check = Some(format!("{} exited {}", failed.cmd, failed.exit));
                verification.detail = Some(failed.tail.clone());
            }
        }
        other => {
            verification.detail = Some(format!(
                "the verifier {}{}",
                other.as_str(),
                verifier
                    .reason
                    .as_ref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ));
        }
    }
    verification
}

/// Puts the verdict in the verified job's report.
pub fn record(store: &JobStore, verified: &str, verification: &Verification) -> anyhow::Result<()> {
    if let Some(mut report) = store.load_report(verified)? {
        report.verification = Some(verification.clone());
        store.write_report(verified, &report)?;
    }
    Ok(())
}
