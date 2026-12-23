//! The scheduler's `ready`: which pending orders may start now, given what has merged and
//! which scopes are busy. Pure: plans and states are built from JSON, no git or server (and no files but
//! `measured_width`'s jobs).

use orkestr8r::jobs::JobStore;
use orkestr8r::orders::Order;
use orkestr8r::plans::{
    OrderStatus, Plan, PlanState, Request, widest, with_dependents, with_requests,
};
use orkestr8r::scheduler::{measured_width, ready};
use serde_json::{Value, json};

use crate::support::temp_repo::TempRepo;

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
fn an_order_that_broke_the_merge_takes_the_files_the_others_changed_too() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
        { "id": "b", "goal": "g", "needs": [], "write_scope": ["src/b.rs"] },
    ]));
    let mut state = state(&[("a", "running"), ("b", "pending")]);
    assert_eq!(ready_ids(&plan, &state), ["b"]);

    state.orders[0].also_scope = vec!["src/b.rs".into()];

    assert!(ready_ids(&plan, &state).is_empty());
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

/// A chain `a ← b ← c` (c needs b, b needs a) and an unrelated `x`.
fn chain_plan() -> Plan {
    plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
        { "id": "b", "goal": "g", "needs": ["a"], "write_scope": ["src/b.rs"] },
        { "id": "c", "goal": "g", "needs": ["b"], "write_scope": ["src/c.rs"] },
        { "id": "x", "goal": "g", "needs": [], "write_scope": ["docs/x.md"] },
    ]))
}

#[test]
fn dependents_are_the_order_itself_then_what_needs_it_directly_or_through_others() {
    let plan = chain_plan();

    assert_eq!(with_dependents(&plan, "a"), ["a", "b", "c"]);
    assert_eq!(with_dependents(&plan, "b"), ["b", "c"]);
    assert_eq!(with_dependents(&plan, "c"), ["c"]);
    // Unrelated orders are left out.
    assert_eq!(with_dependents(&plan, "x"), ["x"]);
}

#[test]
fn retry_puts_a_held_order_back_to_pending_appends_its_needs_and_replaces_its_role() {
    let mut plan = chain_plan();
    let mut state = state(&[("a", "held"), ("b", "pending"), ("c", "pending")]);

    with_requests(
        &mut plan,
        &mut state,
        vec![Request::Retry {
            order: "a".into(),
            role: Some("merc".into()),
            context: None,
            needs: vec!["fix".into()],
            same_job: false,
            fixed: false,
            scope: vec![],
            keep: false,
        }],
    );

    assert_eq!(state.order("a").unwrap().status, OrderStatus::Pending);
    assert_eq!(plan.orders[0].order.role.as_deref(), Some("merc"));
    assert_eq!(plan.orders[0].needs, ["fix"]);
    // The others are untouched.
    assert_eq!(state.order("b").unwrap().status, OrderStatus::Pending);
    assert_eq!(plan.orders[1].order.role, None);
    assert_eq!(plan.orders[1].needs, ["a"]);
    assert_eq!(plan.orders[3].needs, Vec::<String>::new());
}

#[test]
fn a_retry_with_the_same_job_leaves_it_to_be_merged_and_plan_checks_replace_the_plans() {
    let mut plan = chain_plan();
    plan.checks = vec!["old".into()];
    let mut state = state(&[("a", "held"), ("b", "pending"), ("x", "pending")]);

    with_requests(
        &mut plan,
        &mut state,
        vec![
            Request::PlanChecks {
                checks: vec!["new".into()],
            },
            Request::Retry {
                order: "a".into(),
                role: None,
                context: None,
                needs: vec![],
                same_job: true,
                fixed: false,
                scope: vec![],
                keep: false,
            },
        ],
    );

    assert_eq!(plan.checks, ["new"]);
    // Running, not pending: no new job starts for it.
    assert_eq!(state.order("a").unwrap().status, OrderStatus::Running);
    assert_eq!(ready_ids(&plan, &state), ["x"]);
}

#[test]
fn a_retry_adds_its_scope_to_the_orders_write_scope_each_once() {
    let mut plan = chain_plan();
    let mut state = state(&[("a", "held"), ("b", "pending"), ("c", "pending")]);

    with_requests(
        &mut plan,
        &mut state,
        vec![Request::Retry {
            order: "a".into(),
            role: None,
            context: None,
            needs: vec![],
            same_job: false,
            fixed: false,
            scope: vec!["src/a.rs".into(), "src/b.rs".into(), "src/b.rs".into()],
            keep: false,
        }],
    );

    assert_eq!(
        plan.orders[0].order.write_scope,
        ["src/a.rs", "src/b.rs"],
        "its own scope, then the new globs once each"
    );
    assert_eq!(state.order("a").unwrap().status, OrderStatus::Pending);
}

#[test]
fn drop_marks_the_order_and_everything_that_needs_it_dropped_but_leaves_a_merged_one() {
    let mut plan = chain_plan();
    let mut state = state(&[
        ("a", "merged"),
        ("b", "running"),
        ("c", "pending"),
        ("x", "ready"),
    ]);

    with_requests(
        &mut plan,
        &mut state,
        vec![Request::Drop { order: "a".into() }],
    );

    assert_eq!(state.order("a").unwrap().status, OrderStatus::Merged);
    assert_eq!(state.order("b").unwrap().status, OrderStatus::Dropped);
    assert_eq!(state.order("c").unwrap().status, OrderStatus::Dropped);
    assert_eq!(state.order("x").unwrap().status, OrderStatus::Ready);
}

#[test]
fn add_appends_a_new_order_to_the_plan_and_the_state_as_pending() {
    let mut plan = chain_plan();
    let mut state = state(&[("a", "merged")]);
    let added: orkestr8r::plans::PlanOrder = serde_json::from_value(json!({
        "id": "d", "goal": "g", "needs": ["a"], "write_scope": ["src/d.rs"],
    }))
    .unwrap();

    with_requests(
        &mut plan,
        &mut state,
        vec![Request::Add {
            order: Box::new(added),
        }],
    );

    assert_eq!(
        plan.orders
            .iter()
            .map(|o| o.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "c", "x", "d"]
    );
    let d = state.order("d").expect("the new order is in the state");
    assert_eq!(d.status, OrderStatus::Pending);
    assert_eq!(state.merged(), (1, 2));
}

#[test]
fn add_ignores_an_id_the_plan_already_has() {
    let mut plan = chain_plan();
    let mut state = state(&[("a", "merged"), ("b", "pending")]);
    let clash: orkestr8r::plans::PlanOrder = serde_json::from_value(json!({
        "id": "a", "goal": "other", "needs": [], "write_scope": ["src/zz.rs"],
    }))
    .unwrap();

    with_requests(
        &mut plan,
        &mut state,
        vec![Request::Add {
            order: Box::new(clash),
        }],
    );

    assert_eq!(plan.orders.len(), 4);
    assert_eq!(plan.orders[0].order.goal, "g");
    assert_eq!(state.orders.len(), 2);
    assert_eq!(state.order("a").unwrap().status, OrderStatus::Merged);
}

// --- `widest` (v0.7 T03) ------------------------------------------------------------------------

#[test]
fn a_chain_of_needs_runs_one_order_at_a_time() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
        { "id": "b", "goal": "g", "needs": ["a"], "write_scope": ["src/b.rs"] },
        { "id": "c", "goal": "g", "needs": ["b"], "write_scope": ["src/c.rs"] },
    ]));

    assert_eq!(widest(&plan), 1);
}

#[test]
fn three_independent_orders_run_three_at_a_time() {
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/a.rs"] },
        { "id": "b", "goal": "g", "needs": [], "write_scope": ["src/b.rs"] },
        { "id": "c", "goal": "g", "needs": [], "write_scope": ["docs/c.md"] },
    ]));

    assert_eq!(widest(&plan), 3);
}

#[test]
fn two_orders_whose_scopes_may_overlap_wait_for_each_other() {
    // a and b write the same folder, so they never run side by side; c is free.
    let plan = plan(json!([
        { "id": "a", "goal": "g", "needs": [], "write_scope": ["src/**"] },
        { "id": "b", "goal": "g", "needs": [], "write_scope": ["src/b.rs"] },
        { "id": "c", "goal": "g", "needs": [], "write_scope": ["docs/c.md"] },
    ]));

    assert_eq!(widest(&plan), 2);
}

#[test]
fn a_plan_with_no_orders_is_no_wider_than_zero() {
    assert_eq!(widest(&plan(json!([]))), 0);
}

// --- `measured_width` ----------------------------------------------------------------------------

#[test]
fn every_job_a_plan_started_counts_in_its_width() {
    let repo = TempRepo::new();
    let jobs = JobStore::new(&repo.path);
    // A job that ran from minute `from` to minute `to`; its id.
    let start = chrono::Utc::now();
    let job = |from: i64, to: i64| {
        let id = jobs.create(&Order::default(), "abc").unwrap().id;
        let mut state = jobs.load_raw(&id).unwrap();
        state.started_at = Some(start + chrono::Duration::minutes(from));
        state.finished_at = Some(start + chrono::Duration::minutes(to));
        let json = serde_json::to_vec(&state).unwrap();
        std::fs::write(jobs.paths(&id).state, json).unwrap();
        id
    };
    // `a`: a first try, a retry that climbed to a stronger role, and that job's verifier.
    let (first, retry, climbed, verifier) = (job(0, 10), job(10, 20), job(20, 30), job(30, 40));
    jobs.link_escalation(&retry, &climbed).unwrap();
    assert_eq!(jobs.ladder(&retry), [retry.clone(), climbed]);
    // A state file someone edited: nothing outside the jobs is looked at.
    assert!(jobs.ladder("../../elsewhere").is_empty());
    // `b`: one job all the way, and one that never started.
    let (whole, queued) = (
        job(0, 40),
        jobs.create(&Order::default(), "abc").unwrap().id,
    );
    let mut state = state(&[("a", "merged"), ("b", "merged")]);
    let a = state.order_mut("a").unwrap();
    a.jobs = vec![first, retry];
    a.verifiers = vec![verifier];
    state.order_mut("b").unwrap().jobs = vec![whole, queued];

    let width = measured_width(&jobs, &state);

    assert_eq!((width.wall_s, width.job_s), (2400.0, 4800.0));
    assert_eq!((width.average, width.share_3), (2.0, 0.0));
}
