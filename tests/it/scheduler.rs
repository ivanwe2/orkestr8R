//! The scheduler's `ready`: which pending orders may start now, given what has merged and
//! which scopes are busy. Pure: plans and states are built from JSON, no files, git or server.

use orkestr8r::plans::{Plan, PlanState};
use orkestr8r::scheduler::ready;
use serde_json::{json, Value};

/// A plan from its orders array: each `{ "id", "goal", "needs", "write_scope" }`.
fn plan(orders: Value) -> Plan {
    serde_json::from_value(json!({ "orders": orders })).unwrap()
}

/// A plan state from `(id, status)` pairs, in the plan's order.
fn state(orders: &[(&str, &str)]) -> PlanState {
    serde_json::from_value(json!({
        "id": "p-test",
        "status": "running",
        "branch": "ork/p-test",
        "base": "head",
        "base_sha": "abc123",
        "orders": orders
            .iter()
            .map(|(id, status)| json!({ "id": id, "status": status }))
            .collect::<Vec<_>>(),
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
    }))
    .unwrap()
}

fn ready_ids<'a>(plan: &'a Plan, state: &PlanState) -> Vec<&'a str> {
    ready(plan, state)
        .iter()
        .map(|o| o.id.as_str())
        .collect::<Vec<_>>()
}

#[test]
fn pending_orders_with_no_needs_and_disjoint_scopes_all_come_back_in_plan_order() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
        { "id": "b", "goal": "g", "needs": [], "write_scope": ["src/b.rs"] },
        { "id": "c", "goal": "g", "needs": [], "write_scope": ["docs/c.md"] },
    ]));
    let state = state(&[("a", "pending"), ("b", "pending"), ("c", "pending")]);

    assert_eq!(ready_ids(&plan, &state), ["a", "b", "c"]);
}

#[test]
fn an_order_whose_need_is_not_merged_does_not_come_back_until_it_is() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
        { "id": "b", "goal": "g", "needs": ["a"], "write_scope": ["src/b.rs"] },
    ]));

    let pending = state(&[("a", "pending"), ("b", "pending")]);
    assert_eq!(ready_ids(&plan, &pending), ["a"]);

    let merged = state(&[("a", "merged"), ("b", "pending")]);
    assert_eq!(ready_ids(&plan, &merged), ["b"]);
}

#[test]
fn of_two_pending_orders_whose_scopes_may_overlap_only_the_first_comes_back() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/**"] },
        { "id": "b", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
    ]));
    let state = state(&[("a", "pending"), ("b", "pending")]);

    assert_eq!(ready_ids(&plan, &state), ["a"]);
}

#[test]
fn a_busy_order_keeps_an_overlapping_pending_order_out() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/**"] },
        { "id": "b", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
    ]));

    for busy in ["running", "waiting", "verifying", "merging"] {
        let state = state(&[("a", busy), ("b", "pending")]);
        assert_eq!(ready_ids(&plan, &state), Vec::<&str>::new(), "{busy}");
    }
}

#[test]
fn held_dropped_and_merged_orders_never_come_back() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
    ]));

    for status in ["held", "dropped", "merged"] {
        let state = state(&[("a", status)]);
        assert_eq!(ready_ids(&plan, &state), Vec::<&str>::new(), "{status}");
    }
}
