//! `src/web/view.rs`.

use chrono::{Duration, Utc};
use orkestr8r::config::OrkConfig;
use orkestr8r::events::OrkEvent;
use orkestr8r::jobs::{Base, JobStore};
use orkestr8r::orders::{CheckResult, FileChange, JobStatus, Order, Report, TokenCount};
use orkestr8r::plans::{
    FindingProof, OrderStatus, Plan, PlanFinding, PlanOrder, PlanStatus, PlanStore, ProofStatus,
};
use orkestr8r::review::{Finding, Review};
use orkestr8r::web::view::Live;
use serde_json::{Value, json};

use crate::support::temp_repo::TempRepo;

fn config() -> OrkConfig {
    serde_json::from_value(json!({
        "servers": {
            "box": { "url": "http://192.168.0.10:9876/v1" },
            "router": { "url": "https://openrouter.ai/api/v1" }
        },
        "roles": {
            "grunt": { "server": "box", "model": "qwen-27b", "context_tokens": 65536 },
            "chief": { "server": "router", "model": "big", "context_tokens": 131072 }
        }
    }))
    .unwrap()
}

fn call(
    turn: u32,
    model: &str,
    server: &str,
    tokens_out: u64,
    tps: Option<f64>,
    cost: Option<f64>,
) -> OrkEvent {
    OrkEvent::Call {
        turn,
        model: model.into(),
        server: server.into(),
        tokens_in: 6000 * u64::from(turn),
        tokens_out,
        seconds: 4.0,
        tokens_per_second: tps,
        cost,
    }
}

fn tool(turn: u32, ok: bool) -> OrkEvent {
    OrkEvent::Tool {
        turn,
        name: "read_file".into(),
        args: Some(json!({ "path": "src/text.rs" })),
        ok,
        ms: 3,
        error: (!ok).then(|| "no such file".into()),
    }
}

fn check(exit: i32) -> OrkEvent {
    OrkEvent::Check {
        cmd: "cargo test".into(),
        exit,
        seconds: 12.0,
        tail: String::new(),
    }
}

fn write_events(store: &JobStore, id: &str, events: &[OrkEvent]) {
    let lines: String = events.iter().map(|e| e.to_line() + "\n").collect();
    std::fs::write(store.paths(id).events, lines).unwrap();
}

fn make_job(store: &JobStore, goal: &str, role: &str, model: &str, server: &str) -> String {
    store
        .create_on(
            &Order {
                goal: goal.into(),
                role: Some(role.into()),
                max_turns: Some(30),
                ..Default::default()
            },
            "abc123",
            Base::Head,
            None,
            Some((model, server)),
        )
        .unwrap()
        .id
}

fn report(job: &str, status: JobStatus, summary: &str, questions: &[&str]) -> Report {
    Report {
        job: job.into(),
        status,
        summary: summary.into(),
        files_changed: vec![FileChange {
            path: "src/text.rs".into(),
            added: 10,
            removed: 2,
        }],
        checks: vec![CheckResult {
            cmd: "cargo test".into(),
            exit: 0,
            seconds: 12.0,
            tail: String::new(),
        }],
        repairs_used: 0,
        turns: 1,
        duration_s: 0.0,
        tool_calls: 1,
        failed_tool_calls: 0,
        files_read: vec![],
        failing_before: vec![],
        failing_alike: false,
        refused_writes: vec![],
        covers: None,
        outside_scope: vec![],
        summary_unbacked: vec![],
        tokens: TokenCount {
            input: 6000,
            output: 200,
        },
        model: "qwen-27b".into(),
        role: "grunt".into(),
        cost: None,
        branch: format!("ork/{job}"),
        open_questions: questions.iter().map(|q| q.to_string()).collect(),
        reason: None,
        rechecked: false,
        checks_pass: false,
        verification: None,
        draft: None,
        places: vec![],
        findings: vec![],
        criticism: vec![],
        review: None,
        proof: None,
    }
}

fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    names.sort();
    names
}

#[test]
fn state_shows_a_running_local_job_and_a_finished_cloud_one() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let cfg = config();

    let running = make_job(
        &store,
        "Add Sum to calc\n\nMore detail.",
        "grunt",
        "qwen-27b",
        "box",
    );
    let started = store.start(&running).unwrap();
    write_events(
        &store,
        &running,
        &[
            call(1, "qwen-27b", "box", 200, Some(47.0), None),
            tool(1, true),
            call(2, "qwen-27b", "box", 200, Some(47.0), None),
        ],
    );

    let passed = make_job(&store, "Refactor the grep tool", "chief", "big", "router");
    write_events(
        &store,
        &passed,
        &[call(1, "big", "router", 200, Some(30.0), Some(0.0021))],
    );
    store.set_status(&passed, JobStatus::Passed, None).unwrap();
    store
        .write_report(&passed, &report(&passed, JobStatus::Passed, "Done", &[]))
        .unwrap();

    let now = started.started_at.unwrap() + Duration::seconds(222);
    let live = Live::new(&repo.path, &cfg);
    let state = live.state(now, Some("main".into())).unwrap();

    assert_eq!(state.repo, "repo");
    assert_eq!(state.branch.as_deref(), Some("main"));
    assert_eq!(state.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(state.now, now.to_rfc3339());
    assert_eq!(state.jobs.len(), 2);

    let run = state.jobs.iter().find(|j| j.id == running).unwrap();
    assert_eq!(run.status, "running");
    assert_eq!(run.goal, "Add Sum to calc");
    assert_eq!(run.role.as_deref(), Some("grunt"));
    assert_eq!(run.model.as_deref(), Some("qwen-27b"));
    assert_eq!(run.server.as_deref(), Some("box"));
    assert_eq!(run.place, Some("local"));
    assert_eq!(run.seconds, 222.0);
    assert_eq!(run.turns, 2);
    assert_eq!(run.max_turns, 30);
    assert_eq!(run.tokens_in, 18_000);
    assert_eq!(run.tokens_out, 400);
    assert_eq!(run.cost, None);
    assert_eq!(run.speed, Some(47.0));
    assert_eq!(run.reason, None);
    assert!(!run.readonly);
    assert_eq!(run.plan, None);
    assert_eq!(run.order, None);
    assert_eq!(run.note, None);

    let done = state.jobs.iter().find(|j| j.id == passed).unwrap();
    assert_eq!(done.status, "passed");
    assert_eq!(done.place, Some("cloud"));
    assert_eq!(done.speed, None);
    assert_eq!(done.cost, Some(0.0021));
    assert_eq!(done.tokens_out, 200);
    assert_eq!(done.turns, 1);
}

#[test]
fn a_waiting_job_detail_asks_its_question() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let cfg = config();

    let waiting = make_job(
        &store,
        "Rename the settings file",
        "grunt",
        "qwen-27b",
        "box",
    );
    write_events(
        &store,
        &waiting,
        &[
            call(1, "qwen-27b", "box", 200, Some(47.0), None),
            tool(1, true),
            OrkEvent::Finish {
                turn: 1,
                summary: "Asked".into(),
            },
            check(0),
        ],
    );
    store
        .set_status(&waiting, JobStatus::Waiting, Some("asks".into()))
        .unwrap();
    store
        .write_report(
            &waiting,
            &report(
                &waiting,
                JobStatus::Waiting,
                "Waiting on you",
                &["Should the old name still be read?"],
            ),
        )
        .unwrap();

    let live = Live::new(&repo.path, &cfg);
    let detail = live.job(&waiting, Utc::now()).unwrap().unwrap();
    assert_eq!(detail.job.status, "waiting");
    assert_eq!(detail.job.speed, None);
    assert_eq!(detail.goal, "Rename the settings file");
    assert_eq!(detail.branch, format!("ork/{waiting}"));
    assert_eq!(detail.summary, "Waiting on you");
    assert_eq!(
        detail.open_questions,
        vec!["Should the old name still be read?".to_string()]
    );
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].path, "src/text.rs");
    assert_eq!(detail.checks.len(), 1);
    assert_eq!(detail.checks[0].cmd, "cargo test");
    assert_eq!(detail.track.len(), 3);
    assert_eq!(detail.context, vec![6000]);
    assert_eq!(detail.context_tokens, Some(65536));
    assert!(!detail.lines.is_empty());
    assert!(detail.lines.iter().any(|l| l.contains("cargo test")));
}

#[test]
fn models_are_running_first_then_by_tokens_out_with_live_speed() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let cfg = config();

    let running = make_job(&store, "Running one", "grunt", "qwen-27b", "box");
    store.start(&running).unwrap();
    write_events(
        &store,
        &running,
        &[
            call(1, "qwen-27b", "box", 200, Some(47.0), None),
            call(2, "qwen-27b", "box", 200, Some(47.0), None),
        ],
    );

    let big = make_job(&store, "Cloud one", "chief", "big", "router");
    write_events(
        &store,
        &big,
        &[call(1, "big", "router", 200, Some(30.0), Some(0.0021))],
    );
    store.set_status(&big, JobStatus::Passed, None).unwrap();

    let small = make_job(&store, "Small one", "grunt", "small", "box");
    write_events(&store, &small, &[call(1, "small", "box", 100, None, None)]);
    store.set_status(&small, JobStatus::Passed, None).unwrap();

    let live = Live::new(&repo.path, &cfg);
    let state = live.state(Utc::now(), None).unwrap();
    assert_eq!(state.models.len(), 3);

    let qwen = &state.models[0];
    assert_eq!(qwen.model, "qwen-27b");
    assert_eq!(qwen.server, "box");
    assert_eq!(qwen.place, Some("local"));
    assert_eq!(qwen.calls, 2);
    assert_eq!(qwen.tokens_in, 18_000);
    assert_eq!(qwen.tokens_out, 400);
    assert_eq!(qwen.speed, Some(47.0));
    assert_eq!(qwen.cost, None);
    assert_eq!(qwen.running, 1);
    assert_eq!(qwen.live_speed, Some(47.0));

    let cloud = &state.models[1];
    assert_eq!(cloud.model, "big");
    assert_eq!(cloud.place, Some("cloud"));
    assert_eq!(cloud.tokens_out, 200);
    assert_eq!(cloud.speed, Some(30.0));
    assert_eq!(cloud.cost, Some(0.0021));
    assert_eq!(cloud.running, 0);
    assert_eq!(cloud.live_speed, None);

    let other = &state.models[2];
    assert_eq!(other.model, "small");
    assert_eq!(other.tokens_out, 100);
    assert_eq!(other.speed, Some(25.0));
    assert_eq!(other.running, 0);
    assert_eq!(other.live_speed, None);
}

fn plan_order(id: &str, goal: &str, needs: &[&str]) -> PlanOrder {
    PlanOrder {
        id: id.into(),
        needs: needs.iter().map(|n| n.to_string()).collect(),
        verify: None,
        review: None,
        fixes: Vec::new(),
        order: Order {
            goal: goal.into(),
            ..Default::default()
        },
    }
}

#[test]
fn a_plan_detail_shows_a_held_order_and_needs() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let cfg = config();

    let first = make_job(&store, "The record types", "grunt", "qwen-27b", "box");
    store.set_status(&first, JobStatus::Passed, None).unwrap();
    let held_first = make_job(&store, "Use the parser", "grunt", "qwen-27b", "box");
    let held_last = make_job(&store, "Use the parser", "chief", "big", "router");
    store.link_escalation(&held_first, &held_last).unwrap();
    store
        .set_status(&held_last, JobStatus::Passed, None)
        .unwrap();
    let mut held_report = report(&held_last, JobStatus::Passed, "Done", &[]);
    held_report.refused_writes = vec!["src/stats.rs".into()];
    store.write_report(&held_last, &held_report).unwrap();

    let plans = PlanStore::new(&repo.path);
    let plan = Plan {
        name: Some("csv-import".into()),
        checks: vec!["cargo test".into()],
        base: None,
        verify: None,
        review: None,
        auto_retries: 0,
        max_parallel: None,
        orders: vec![
            plan_order("types", "The record types", &[]),
            plan_order("import", "Use the parser in the import command", &["types"]),
            plan_order("docs", "Write the docs", &["types", "import"]),
        ],
    };
    let created = plans.create(&plan, "head", "abc123").unwrap();
    let mut state = plans.load(&created.id).unwrap();
    state.status = PlanStatus::Waiting;
    state.orders[0].status = OrderStatus::Merged;
    state.orders[0].job = Some(first.clone());
    state.orders[1].status = OrderStatus::Held;
    state.orders[1].job = Some(held_first.clone());
    state.orders[1].reason = Some("conflict".into());
    state.orders[1].detail = Some("src/import.rs conflicts".into());
    state.orders[1].recovered = 1;
    plans.save(&mut state).unwrap();

    let live = Live::new(&repo.path, &cfg);
    let detail = live.plan(&created.id).unwrap().unwrap();
    assert_eq!(detail.plan.id, created.id);
    assert_eq!(detail.plan.name.as_deref(), Some("csv-import"));
    assert_eq!(detail.plan.status, "waiting");
    assert_eq!(detail.plan.merged, 1);
    assert_eq!(detail.plan.total, 3);
    assert_eq!(detail.branch, format!("ork/{}", created.id));
    assert_eq!(detail.checks, vec!["cargo test".to_string()]);
    assert_eq!(detail.width, None);
    assert_eq!(detail.orders.len(), 3);

    let held = &detail.orders[1];
    assert_eq!(held.id, "import");
    assert_eq!(held.goal, "Use the parser in the import command");
    assert_eq!(held.needs, vec!["types".to_string()]);
    assert_eq!(held.status, "held");
    assert_eq!(held.job.as_deref(), Some(held_last.as_str()));
    assert_eq!(held.role.as_deref(), Some("chief"));
    assert_eq!(held.reason.as_deref(), Some("conflict"));
    assert_eq!(held.detail.as_deref(), Some("src/import.rs conflicts"));
    assert_eq!(held.recovered, 1);
    assert_eq!(held.refused_writes, vec!["src/stats.rs".to_string()]);

    let pending = &detail.orders[2];
    assert_eq!(
        pending.needs,
        vec!["types".to_string(), "import".to_string()]
    );
    assert_eq!(pending.job, None);
    assert_eq!(pending.status, "pending");
}

#[test]
fn a_stale_plan_is_stopped() {
    let repo = TempRepo::new();
    let cfg = config();
    let plans = PlanStore::new(&repo.path);
    let created = plans
        .create(
            &Plan {
                orders: vec![plan_order("only", "Do it", &[])],
                ..Default::default()
            },
            "head",
            "abc123",
        )
        .unwrap();
    let mut state = plans.load(&created.id).unwrap();
    state.status = PlanStatus::Running;
    plans.save(&mut state).unwrap();
    std::fs::write(
        plans.paths(&created.id).heartbeat,
        (Utc::now() - Duration::minutes(10)).to_rfc3339(),
    )
    .unwrap();

    let live = Live::new(&repo.path, &cfg);
    let state = live.state(Utc::now(), None).unwrap();
    assert_eq!(state.plans.len(), 1);
    assert_eq!(state.plans[0].status, "stopped");
}

#[test]
fn the_json_keys_match_types_ts() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let cfg = config();

    let job = make_job(&store, "Add Sum to calc", "grunt", "qwen-27b", "box");
    write_events(
        &store,
        &job,
        &[
            call(1, "qwen-27b", "box", 200, Some(47.0), None),
            tool(1, true),
            OrkEvent::Finish {
                turn: 1,
                summary: "Done".into(),
            },
            check(0),
        ],
    );
    store.set_status(&job, JobStatus::Passed, None).unwrap();
    store
        .write_report(&job, &report(&job, JobStatus::Passed, "Done", &[]))
        .unwrap();

    let plans = PlanStore::new(&repo.path);
    let created = plans
        .create(
            &Plan {
                orders: vec![plan_order("only", "Do it", &[])],
                ..Default::default()
            },
            "head",
            "abc123",
        )
        .unwrap();

    let live = Live::new(&repo.path, &cfg);
    let state = live.state(Utc::now(), None).unwrap();
    let state_json = serde_json::to_value(&state).unwrap();
    assert_eq!(
        keys(&state_json),
        sorted(&[
            "repo", "branch", "version", "now", "jobs", "plans", "models", "servers"
        ])
    );
    assert!(state_json["branch"].is_null());

    let row_json = serde_json::to_value(&state.jobs[0]).unwrap();
    assert_eq!(
        keys(&row_json),
        sorted(&[
            "id",
            "status",
            "goal",
            "role",
            "model",
            "server",
            "place",
            "created_at",
            "seconds",
            "turns",
            "max_turns",
            "tokens_in",
            "tokens_out",
            "cost",
            "speed",
            "reason",
            "readonly",
            "plan",
            "order",
            "note",
        ])
    );
    assert!(row_json["cost"].is_null());
    assert!(row_json["speed"].is_null());
    assert!(row_json["plan"].is_null());

    let detail = live.job(&job, Utc::now()).unwrap().unwrap();
    let detail_json = serde_json::to_value(&detail).unwrap();
    assert_eq!(
        keys(&detail_json),
        sorted(&[
            "job",
            "goal",
            "branch",
            "summary",
            "open_questions",
            "files",
            "checks",
            "track",
            "context",
            "context_tokens",
            "lines",
            "review",
            "review_no_answer",
            "checks_pass",
        ])
    );
    let track = detail_json["track"].as_array().unwrap();
    assert_eq!(
        keys(&track[0]),
        sorted(&["kind", "turn", "tools", "failed"])
    );
    assert_eq!(track[0]["kind"], "turn");
    assert_eq!(keys(&track[1]), sorted(&["kind"]));
    assert_eq!(track[1]["kind"], "finish");
    assert_eq!(keys(&track[2]), sorted(&["kind", "passed"]));
    assert_eq!(track[2]["kind"], "check");

    let plan_detail = live.plan(&created.id).unwrap().unwrap();
    let plan_json = serde_json::to_value(&plan_detail).unwrap();
    assert_eq!(
        keys(&plan_json),
        sorted(&[
            "plan",
            "branch",
            "checks",
            "orders",
            "width",
            "findings",
            "unreviewed",
            "reviewed",
        ])
    );
    assert!(plan_json["width"].is_null());
    assert_eq!(
        keys(&plan_json["plan"]),
        sorted(&[
            "id",
            "name",
            "status",
            "reason",
            "merged",
            "total",
            "created_at"
        ])
    );
    assert_eq!(
        keys(&plan_json["orders"][0]),
        sorted(&[
            "id",
            "goal",
            "needs",
            "status",
            "job",
            "role",
            "reason",
            "detail",
            "recovered",
            "refused_writes",
        ])
    );
    assert!(plan_json["orders"][0]["job"].is_null());
    assert_eq!(plan_json["orders"][0]["refused_writes"], json!([]));

    let model_json = serde_json::to_value(&state.models[0]).unwrap();
    assert_eq!(
        keys(&model_json),
        sorted(&[
            "model",
            "server",
            "place",
            "calls",
            "tokens_in",
            "tokens_out",
            "speed",
            "cost",
            "running",
            "live_speed",
        ])
    );
}

#[test]
fn bad_ids_are_none() {
    let repo = TempRepo::new();
    let live = Live::new(&repo.path, &config());
    for id in ["../x", "", "p-..", "UPPER", "no such"] {
        assert!(live.job(id, Utc::now()).unwrap().is_none(), "job {id:?}");
    }
    for id in ["../x", "", "p-..", "abcd", "p-UPPER"] {
        assert!(live.plan(id).unwrap().is_none(), "plan {id:?}");
    }
    assert!(live.job("zzzz", Utc::now()).unwrap().is_none());
    assert!(live.plan("p-zzzz").unwrap().is_none());
}

fn plan_finding(order: &str, path: &str, line: usize, proof: Option<FindingProof>) -> PlanFinding {
    PlanFinding {
        order: order.into(),
        job: "review-job".into(),
        finding: Finding {
            path: path.into(),
            line,
            what: "off by one".into(),
            case: "empty input".into(),
        },
        proof,
    }
}

#[test]
fn a_plan_detail_carries_findings_unreviewed_and_reviewed() {
    let repo = TempRepo::new();
    let cfg = config();
    let plans = PlanStore::new(&repo.path);
    let created = plans
        .create(
            &Plan {
                orders: vec![
                    plan_order("types", "The record types", &[]),
                    plan_order("import", "Use the parser", &["types"]),
                ],
                ..Default::default()
            },
            "head",
            "abc123",
        )
        .unwrap();
    let mut state = plans.load(&created.id).unwrap();
    state.orders[0].reviews = vec!["rev1".into()];
    state.orders[1].reviews = vec!["rev2".into()];
    state.unreviewed = vec!["import".into()];
    let mut fixed = FindingProof::of(ProofStatus::Proved, Some("proof1"));
    fixed.commit = Some("abc1234".into());
    let mut failed = FindingProof::of(ProofStatus::Proved, Some("proof2"));
    failed.reason = Some("the fix broke a test".into());
    state.findings = vec![
        plan_finding("types", "src/text.rs", 12, Some(fixed)),
        plan_finding("import", "src/import.rs", 3, Some(failed)),
        plan_finding(
            "import",
            "src/import.rs",
            9,
            Some(FindingProof::of(ProofStatus::Proved, Some("proof3"))),
        ),
        plan_finding(
            "types",
            "src/text.rs",
            20,
            Some(FindingProof::unproved(
                Some("proof4"),
                "no test showed it".into(),
            )),
        ),
        plan_finding("types", "src/text.rs", 30, None),
    ];
    plans.save(&mut state).unwrap();

    let live = Live::new(&repo.path, &cfg);
    let detail = live.plan(&created.id).unwrap().unwrap();
    assert_eq!(detail.unreviewed, vec!["import".to_string()]);
    assert!(detail.reviewed);
    assert_eq!(detail.findings.len(), 5);
    let first = &detail.findings[0];
    assert_eq!(first.number, 1);
    assert_eq!(first.order, "types");
    assert_eq!(first.path, "src/text.rs");
    assert_eq!(first.line, 12);
    assert_eq!(first.what, "off by one");
    assert_eq!(first.case, "empty input");
    assert_eq!(first.outcome.as_deref(), Some("fixed"));
    assert_eq!(detail.findings[1].number, 2);
    assert_eq!(detail.findings[1].outcome.as_deref(), Some("not_fixed"));
    assert_eq!(detail.findings[2].outcome.as_deref(), Some("fixing"));
    assert_eq!(detail.findings[3].outcome.as_deref(), Some("unproved"));
    assert_eq!(detail.findings[4].outcome, None);
}

#[test]
fn a_job_detail_carries_review_findings_and_checks_pass() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let job = make_job(&store, "Review the change", "grunt", "qwen-27b", "box");
    store
        .set_status(&job, JobStatus::GaveUp, Some("max_turns".into()))
        .unwrap();
    let mut rep = report(&job, JobStatus::GaveUp, "Gave up", &[]);
    rep.checks_pass = true;
    rep.findings = vec![Finding {
        path: "src/text.rs".into(),
        line: 42,
        what: "off by one".into(),
        case: "empty input".into(),
    }];
    rep.review = Some(Review {
        job: "reviewer".into(),
        findings: vec![Finding {
            path: "src/other.rs".into(),
            line: 1,
            what: "from the review".into(),
            case: "other case".into(),
        }],
        no_answer: Some("gave_up: max_turns".into()),
    });
    store.write_report(&job, &rep).unwrap();

    let live = Live::new(&repo.path, &config());
    let detail = live.job(&job, Utc::now()).unwrap().unwrap();
    assert!(detail.checks_pass);
    assert_eq!(detail.review.len(), 1);
    assert_eq!(detail.review[0].path, "src/text.rs");
    assert_eq!(detail.review[0].line, 42);
    assert_eq!(detail.review[0].what, "off by one");
    assert_eq!(detail.review[0].case, "empty input");
    assert_eq!(
        detail.review_no_answer.as_deref(),
        Some("gave_up: max_turns")
    );
}

#[test]
fn a_job_without_a_report_has_empty_detail_fields() {
    let repo = TempRepo::new();
    let store = JobStore::new(&repo.path);
    let job = make_job(&store, "No report yet", "grunt", "qwen-27b", "box");
    let live = Live::new(&repo.path, &config());
    let detail = live.job(&job, Utc::now()).unwrap().unwrap();
    assert_eq!(detail.summary, "");
    assert!(detail.open_questions.is_empty());
    assert!(detail.files.is_empty());
    assert!(detail.checks.is_empty());
    assert!(detail.track.is_empty());
    assert!(detail.context.is_empty());
    assert_eq!(detail.context_tokens, Some(65536));
}
