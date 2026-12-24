//! What an MCP tool says about a plan. The whole state is 16 to 19 KB, and an agent pays for it again
//! on every turn after: so the tools return where things stand, and the findings in full only when
//! asked for them.

use serde_json::{Value, json};

use crate::cli::CommandResult;
use crate::cli::commands::plan::next_command;
use crate::plans::{PlanFinding, PlanState};

/// How much of a finding's `what` the brief keeps.
const WHAT_CHARS: usize = 110;

/// The brief of a plan: what it is, why it waits or failed, and where each order and finding stands.
pub fn brief(state: &PlanState) -> Value {
    let (merged, all) = state.merged();
    let orders = state.orders.iter().map(|order| {
        json!({
            "id": order.id,
            "status": order.status.as_str(),
            "job": order.job,
            "reason": order.reason,
            "detail": order.detail,
        })
    });
    json!({
        "id": state.id,
        "name": state.name,
        "status": state.status.as_str(),
        "reason": state.reason,
        "branch": state.branch,
        "merged": format!("{merged} of {all}"),
        "orders": orders.collect::<Vec<_>>(),
        "findings": findings(state, false),
        "unreviewed": state.unreviewed,
    })
}

/// What the plan's reviews found. In full: all of `what`, the case and the proof; else one line each.
fn findings(state: &PlanState, full: bool) -> Vec<Value> {
    let one = |(i, found): (usize, &PlanFinding)| {
        let what = &found.finding.what;
        let mut one = json!({
            "number": i + 1,
            "order": found.order,
            "path": found.finding.path,
            "line": found.finding.line,
            "what": if full { what } else { crate::text::cut(what, WHAT_CHARS).0 },
            "outcome": found.outcome(),
        });
        if full {
            one["job"] = json!(found.job);
            one["case"] = json!(found.finding.case);
            one["proof"] = json!(found.proof);
        }
        one
    };
    state.findings.iter().enumerate().map(one).collect()
}

/// A plan's status with only its findings in the data, in full.
pub fn findings_result(mut result: CommandResult) -> CommandResult {
    if let Some(state) = plan_of(&result) {
        result.data = Some(json!({ "findings": findings(&state, true) }));
    }
    result
}

/// The whole plan in a result's data, when there is one.
fn plan_of(result: &CommandResult) -> Option<PlanState> {
    serde_json::from_value(result.data.as_ref()?.get("plan")?.clone()).ok()
}

/// A command's result with the whole plan in its data replaced by its [`brief`], and the command to
/// run next beside it. Any other result (a plan's id, a job, an error) is left as it is.
pub fn brief_result(mut result: CommandResult) -> CommandResult {
    if let Some(state) = plan_of(&result)
        && let Some(data) = result.data.as_mut()
    {
        data["plan"] = brief(&state);
        if data.get("next").is_none() {
            data["next"] = json!(next_command(&state, false, None));
        }
    }
    result
}
