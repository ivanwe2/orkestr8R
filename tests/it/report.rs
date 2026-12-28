//! `ork plan report` (v0.9 T09): what it says about a plan's orders, findings and models.

use orkestr8r::orders::{JobStatus, Report, TokenCount};
use orkestr8r::plan_report::{PlanReport, build, markdown};
use orkestr8r::plans::{
    FindingProof, OrderState, OrderStatus, PlanFinding, PlanState, PlanStatus, ProofStatus,
};
use orkestr8r::review::Finding;

fn report(job: &str, model: &str, status: JobStatus, minutes: f64) -> Report {
    Report {
        job: job.to_string(),
        status,
        summary: format!("{job}: implemented it:"),
        files_changed: Vec::new(),
        duration_s: minutes * 60.0,
        repairs_used: 0,
        turns: 0,
        tool_calls: 0,
        failed_tool_calls: 0,
        files_read: Vec::new(),
        failing_before: Vec::new(),
        checks: Vec::new(),
        checks_pass: false,
        tokens: TokenCount {
            input: 1000,
            output: 50,
        },
        model: model.to_string(),
        role: "grunt".to_string(),
        cost: (model != "local").then_some(0.5),
        branch: "ork/x".to_string(),
        open_questions: vec![format!("{job} asks")],
        reason: None,
        rechecked: false,
        failing_alike: false,
        refused_writes: Vec::new(),
        covers: None,
        outside_scope: vec![],
        summary_unbacked: Vec::new(),
        verification: None,
        draft: None,
        places: Vec::new(),
        findings: Vec::new(),
        criticism: Vec::new(),
        review: None,
        proof: None,
    }
}

fn order(id: &str, status: OrderStatus, jobs: &[&str]) -> OrderState {
    OrderState {
        status,
        job: jobs.last().map(|j| j.to_string()),
        jobs: jobs.iter().map(|j| j.to_string()).collect(),
        ..OrderState::pending(id)
    }
}

fn found(what: &str, proof: Option<FindingProof>) -> PlanFinding {
    PlanFinding {
        order: "once".to_string(),
        job: "rev1".to_string(),
        finding: Finding {
            path: "src/a.rs".to_string(),
            line: 3,
            what: what.to_string(),
            case: "it shows".to_string(),
        },
        proof,
    }
}

/// A plan with an order that landed at once and was reviewed, one that needed a second job, and one
/// that was dropped; its findings were fixed, not fixed, not proved and not tried.
fn plan() -> PlanReport {
    let mut once = order("once", OrderStatus::Merged, &["aaaa"]);
    once.reviews = vec!["rev1".to_string()];
    let proved = |commit: Option<&str>, reason: Option<&str>| FindingProof {
        test: Some("test_a".to_string()),
        fix: Some("fix-1".to_string()),
        commit: commit.map(str::to_string),
        sentence: Some("a must not\npanic".to_string()),
        source: Some("order".to_string()),
        reason: reason.map(str::to_string),
        ..FindingProof::of(ProofStatus::Proved, Some("prov"))
    };
    let now = chrono::Utc::now();
    let state = PlanState {
        id: "p-abcd".to_string(),
        name: None,
        status: PlanStatus::Done,
        branch: "ork/p-abcd".to_string(),
        base: "head".to_string(),
        base_sha: "a".repeat(40),
        orders: vec![
            once,
            order("twice", OrderStatus::Merged, &["bbbb", "cccc"]),
            order("never", OrderStatus::Dropped, &["dddd"]),
        ],
        created_at: now,
        updated_at: now,
        finished_at: None,
        reason: None,
        start_checks: None,
        width: None,
        findings: vec![
            found("a is\nwrong", Some(proved(Some("abcdef123456"), None))),
            found("b is wrong", Some(proved(None, Some("failed_checks")))),
            found(
                "c is wrong",
                Some(FindingProof::unproved(
                    Some("prov"),
                    "a matter of taste".to_string(),
                )),
            ),
            found("d is wrong", None),
        ],
        unreviewed: vec!["twice".to_string()],
        flaky: Vec::new(),
        preparing: None,
    };
    let reports = [
        report("aaaa", "local", JobStatus::Passed, 1.0),
        report("bbbb", "local", JobStatus::FailedChecks, 2.0),
        report("cccc", "a|b", JobStatus::Passed, 3.0),
        report("dddd", "local", JobStatus::GaveUp, 4.0),
        report("rev1", "a|b", JobStatus::Passed, 5.0),
    ];
    let plan = serde_json::from_value(serde_json::json!({ "orders": [
        { "id": "once", "goal": "- Add a.\nIn src/a.rs.", "checks": ["x"] },
        { "id": "twice", "goal": "Add b.", "checks": ["x"] },
        { "id": "never", "goal": "Add c.", "checks": ["x"] },
    ]}));
    build(
        &plan.unwrap(),
        &state,
        |job| reports.iter().find(|r| r.job == job).cloned(),
        |job| vec![job.to_string()],
    )
}

#[test]
fn the_report_counts_every_job_and_lands_only_what_landed() {
    let report = plan();

    let first: Vec<bool> = report.orders.iter().map(|o| o.first_try).collect();
    assert_eq!(first, [true, false, false]);
    assert_eq!(report.orders[0].goal, "Add a.");
    let outcomes: Vec<Option<&str>> = report
        .findings
        .iter()
        .map(|f| f.outcome.as_deref())
        .collect();
    assert_eq!(
        outcomes,
        [Some("fixed"), Some("not_fixed"), Some("unproved"), None]
    );
    // What a job that didn't land asked isn't open any more.
    assert_eq!(report.open_questions, ["aaaa asks", "cccc asks"]);
    let local = &report.by_model[0];
    assert_eq!((local.jobs, local.orders, local.first_try), (3, 3, 1));
    assert_eq!((local.work_s, local.cost), (420.0, None));
    let other = &report.by_model[1];
    assert_eq!((other.jobs, other.orders, other.cost), (2, 0, Some(1.0)));
}

#[test]
fn the_markdown_says_what_came_of_each_finding() {
    let text = markdown(&plan());

    for line in [
        "- **once**: Add a.",
        "Not in it: never (dropped).",
        "1. `src/a.rs:3` (once): a is wrong",
        "   - proved by test_a: \"a must not panic\" (order) · fixed by fix-1 (abcdef1)",
        "   - proved by test_a: \"a must not panic\" (order) · fix-1 couldn't fix it: failed_checks",
        "   - not proved: a matter of taste",
        "No answer from the review of: twice.",
        "- cccc asks",
        "| local | 3 | 7 min | 1 of 3 | 3.0k in, 150 out | – |",
        "| a\\|b | 2 | 8 min | – | 2.0k in, 100 out | $1.00 |",
        "| All | 5 | 15 min | 1 of 3 | 5.0k in, 250 out | $1.00 |",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}\nnot in:\n{text}");
    }
}
