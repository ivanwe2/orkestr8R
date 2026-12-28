use chrono::{DateTime, Duration, Utc};
use orkestr8r::config::ChiefConfig;
use orkestr8r::events::OrkEvent;
use orkestr8r::jobs::{AskRecord, JobState};
use orkestr8r::orders::{CheckResult, JobStatus, Order, OrderMode, Report, TokenCount};
use orkestr8r::stats::{
    GroupBy, JobRecord, JobStats, Ledger, Mark, ModelKey, Place, Saved, Scoreboard, TokenTotals,
    money, saved,
};
use serde_json::json;

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

fn at(seconds: i64) -> DateTime<Utc> {
    "2026-11-26T16:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::seconds(seconds)
}

fn call(turn: u32, model: &str, out: u64, tps: Option<f64>, cost: Option<f64>) -> OrkEvent {
    OrkEvent::Call {
        turn,
        model: model.into(),
        server: if cost.is_some() { "router" } else { "box" }.into(),
        tokens_in: 1000 * u64::from(turn),
        tokens_out: out,
        seconds: 4.0,
        tokens_per_second: tps,
        cost,
    }
}

fn tool(turn: u32, ok: bool) -> OrkEvent {
    OrkEvent::Tool {
        turn,
        name: "read_file".into(),
        args: None,
        ok,
        ms: 500,
        error: (!ok).then(|| "no such file".into()),
    }
}

fn check(exit: i32) -> OrkEvent {
    OrkEvent::Check {
        cmd: "cargo test".into(),
        exit,
        seconds: 10.0,
        tail: String::new(),
    }
}

#[test]
fn places_come_from_the_server_url() {
    for url in [
        "http://127.0.0.1:8080/v1",
        "http://localhost:9876/v1",
        "http://192.168.0.10:9876/v1",
        "http://10.1.2.3/v1",
        "http://172.20.0.1/v1",
        "http://100.89.99.13:9876/v1", // Tailscale
        "http://box:9876/v1",
        "http://gpu.local/v1",
        "http://gpu.lan:8080/v1",
        "https://box.tail1234.ts.net/v1",
        "http://[::1]:8080/v1",
        "http://[fd12::1]/v1",
    ] {
        assert_eq!(Place::of_url(url), Some(Place::Local), "{url}");
    }
    for url in [
        "https://openrouter.ai/api/v1",
        "https://api.openai.com/v1",
        "http://172.32.0.1/v1",  // just past 172.16/12
        "http://100.128.0.1/v1", // just past 100.64/10
        "https://8.8.8.8/v1",
        "http://[2001:db8::1]/v1",
    ] {
        assert_eq!(Place::of_url(url), Some(Place::Cloud), "{url}");
    }
    assert_eq!(Place::of_url("not a url"), None);
}

#[test]
fn a_log_adds_up_to_the_job_stats() {
    let events = [
        (
            at(0),
            OrkEvent::Start {
                command: "run".into(),
                job: Some("k7f2".into()),
                branch: None,
                worktree: None,
                role: None,
                model: None,
                server: None,
                base: None,
            },
        ),
        // 100 tokens at 50 t/s: 2 s writing
        (at(4), call(1, "qwen", 100, Some(50.0), None)),
        (at(5), tool(1, true)),
        (at(5), tool(1, false)),
        // a text-only reply: no tools
        (at(9), call(2, "qwen", 20, Some(20.0), None)),
        // 300 tokens at 100 t/s: 3 s writing
        (at(13), call(3, "qwen", 300, Some(100.0), None)),
        (
            at(13),
            OrkEvent::Finish {
                turn: 3,
                summary: "done".into(),
            },
        ),
        (at(23), check(1)),
        (at(23), OrkEvent::Repair { attempt: 1 }),
        // no speed figure from a cloud server: the wall time counts
        (at(27), call(4, "big", 80, None, Some(0.0021))),
        (at(27), tool(4, true)),
        (at(37), check(0)),
        (
            at(38),
            OrkEvent::Result {
                status: "passed".into(),
                exit_code: 0,
                job: Some("k7f2".into()),
                report: None,
                data: None,
                error: None,
            },
        ),
    ];
    let mut log: String = events
        .iter()
        .map(|(ts, event)| event.to_line_at(*ts) + "\n")
        .collect();
    log += "{\"event\":\"tool\",\"tu"; // the job was killed mid-line

    let stats = JobStats::from_log(&log);

    assert_eq!(stats.turns, 4);
    assert_eq!((stats.tools, stats.tool_errors), (3, 1));
    assert_eq!((stats.checks_passed, stats.checks_failed), (1, 1));
    assert_eq!(stats.repairs, 1);
    assert_eq!(stats.result.as_deref(), Some("passed"));
    assert_eq!((stats.first_ts, stats.last_ts), (Some(at(0)), Some(at(38))));
    assert_eq!(stats.context, [1000, 2000, 3000, 4000]);
    assert_eq!(
        stats.track,
        [
            Mark::Turn {
                turn: 1,
                tools: 2,
                failed: 1
            },
            Mark::Turn {
                turn: 2,
                tools: 0,
                failed: 0
            },
            Mark::Turn {
                turn: 3,
                tools: 1,
                failed: 0
            },
            Mark::Finish,
            Mark::Check { passed: false },
            Mark::Repair,
            Mark::Turn {
                turn: 4,
                tools: 1,
                failed: 0
            },
            Mark::Check { passed: true },
        ]
    );

    let qwen = &stats.models[&ModelKey {
        model: "qwen".into(),
        server: "box".into(),
    }];
    assert_eq!((qwen.calls, qwen.tokens_out), (3, 420));
    assert_eq!(qwen.cost, None, "local: no cost");
    // 420 tokens over 2 + 1 + 3 s of writing: long replies weigh more than a short one
    assert_eq!(qwen.tokens_per_second(), Some(70.0));

    let big = &stats.models[&ModelKey {
        model: "big".into(),
        server: "router".into(),
    }];
    assert_eq!(big.tokens_per_second(), Some(20.0), "80 tokens in 4 s");
    assert_eq!(big.cost, Some(0.0021));

    assert_eq!(stats.total.calls, 4);
    assert_eq!(stats.total.tokens_in, 10_000);
    assert_eq!(stats.total.cost, Some(0.0021));
    assert_eq!(stats.busy_seconds(), 16.0 + 1.5 + 20.0);
    let last = stats.last_call.unwrap();
    assert_eq!((last.model.as_str(), last.ts), ("big", Some(at(27))));
}

#[test]
fn the_ledger_adds_up_jobs_by_model() {
    let one = JobStats::from_log(&(call(1, "qwen", 100, Some(50.0), None).to_line() + "\n"));
    let two = JobStats::from_log(
        &[
            call(1, "qwen", 300, Some(100.0), None).to_line(),
            call(2, "big", 10, None, Some(0.5)).to_line(),
        ]
        .join("\n"),
    );

    let mut ledger = Ledger::default();
    ledger.add(&one);
    ledger.add(&two);

    assert_eq!(ledger.models.len(), 2);
    let qwen = &ledger.models[&ModelKey {
        model: "qwen".into(),
        server: "box".into(),
    }];
    assert_eq!((qwen.calls, qwen.tokens_out), (2, 400));
    assert_eq!(qwen.tokens_per_second(), Some(80.0));
    let total = ledger.total();
    assert_eq!((total.calls, total.cost), (3, Some(0.5)));
}

#[test]
fn logs_from_before_times_still_add_up() {
    let log = "{\"event\":\"call\",\"turn\":1,\"model\":\"qwen\",\"server\":\"box\",\"tokens_in\":5,\"tokens_out\":5,\"seconds\":1.0}\n";
    let stats = JobStats::from_log(log);
    assert_eq!(stats.total.calls, 1);
    assert_eq!(stats.first_ts, None);
    assert_eq!(stats.total.tokens_per_second(), Some(5.0));
}

/// A job on `model` at `box`: the order's `kind`, the report's `status` and `repairs`, and the
/// state's `status`. Queued and running jobs have no report.
pub(crate) fn job(
    model: &str,
    kind: Option<&str>,
    status: JobStatus,
    repairs: u32,
    state_status: JobStatus,
) -> JobRecord {
    let now = at(0);
    let state = JobState {
        id: "k7f2".into(),
        status: state_status,
        goal: "g".into(),
        base_sha: "b".into(),
        branch: "ork/k7f2".into(),
        worktree: ".ork/worktrees/k7f2".into(),
        created_at: now,
        updated_at: now,
        finished_at: None,
        reason: None,
        role: None,
        model: Some(model.into()),
        server: Some("box".into()),
        started_at: None,
        base: None,
        base_job: None,
        group: None,
        escalated_from: None,
        escalated_to: None,
        routed: None,
        sandbox: None,
        ork_config: None,
        plan: None,
        plan_order: None,
    };
    let order = Some(Order {
        kind: kind.map(str::to_string),
        mode: if kind == Some("investigate") {
            OrderMode::Readonly
        } else {
            OrderMode::Write
        },
        ..Default::default()
    });
    let report = matches!(
        status,
        JobStatus::Passed | JobStatus::FailedChecks | JobStatus::GaveUp | JobStatus::Error
    )
    .then(|| Report {
        job: "k7f2".into(),
        status,
        summary: String::new(),
        files_changed: vec![],
        checks: vec![],
        repairs_used: repairs,
        turns: 1,
        duration_s: 600.0,
        tool_calls: 0,
        failed_tool_calls: 0,
        files_read: vec![],
        failing_before: vec![],
        failing_alike: false,
        refused_writes: vec![],
        covers: None,
        outside_scope: vec![],
        summary_unbacked: vec![],
        tokens: TokenCount {
            input: 100,
            output: 50,
        },
        model: model.into(),
        role: String::new(),
        cost: None,
        branch: "ork/k7f2".into(),
        open_questions: vec![],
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
    });
    JobRecord {
        state,
        order,
        report,
    }
}

#[test]
fn the_scoreboard_counts_only_finished_jobs() {
    let jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job(
            "qwen",
            Some("test"),
            JobStatus::Queued,
            0,
            JobStatus::Queued,
        ),
        job(
            "qwen",
            Some("test"),
            JobStatus::Running,
            0,
            JobStatus::Running,
        ),
        job("qwen", Some("test"), JobStatus::Error, 0, JobStatus::Error),
    ];
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    let all = &board.rows[0];
    assert_eq!(all.key, "qwen @ box");
    assert_eq!(all.kind, None);
    assert_eq!(all.n, 1, "queued, running and errored jobs don't count");
    assert_eq!(all.errors, 1);
    assert_eq!(all.avg_minutes, Some(10.0));
    assert_eq!(all.avg_tokens, Some(150.0));
    assert_eq!(all.cost, None);
}

#[test]
fn first_try_counts_only_the_unrepaired_passes() {
    let jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            2,
            JobStatus::Passed,
        ),
        job(
            "qwen",
            Some("test"),
            JobStatus::FailedChecks,
            1,
            JobStatus::FailedChecks,
        ),
    ];
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    let all = &board.rows[0];
    assert_eq!(all.n, 3);
    assert_eq!(all.passed, Some(2.0 / 3.0));
    assert_eq!(all.first_try, Some(1.0 / 3.0));
}

#[test]
fn applied_is_over_applied_and_discarded_only() {
    let jobs = [
        job(
            "qwen",
            Some("fix"),
            JobStatus::Passed,
            0,
            JobStatus::Applied,
        ),
        job(
            "qwen",
            Some("fix"),
            JobStatus::Passed,
            0,
            JobStatus::Discarded,
        ),
        job("qwen", Some("fix"), JobStatus::Passed, 0, JobStatus::Passed),
    ];
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    let all = &board.rows[0];
    assert_eq!(all.applied, Some(0.5));
}

#[test]
fn a_rechecked_report_is_not_the_models_first_try() {
    let mut rechecked = job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Passed,
    );
    rechecked.report.as_mut().unwrap().rechecked = true;
    rechecked.report.as_mut().unwrap().cost = Some(0.5);
    let jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        rechecked,
    ];
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    let all = &board.rows[0];
    assert_eq!(all.n, 1, "the rechecked one isn't the model's first try");
    assert_eq!(all.passed, Some(1.0));
    assert_eq!(all.first_try, Some(1.0));
    assert_eq!(all.avg_minutes, Some(10.0));
    assert_eq!(all.avg_tokens, Some(150.0));
    assert_eq!(all.cost, Some(0.5), "its cost still counts");
}

#[test]
fn a_readonly_order_is_investigate_and_not_counted_in_applied() {
    let mut jobs = vec![
        job(
            "qwen",
            Some("fix"),
            JobStatus::Passed,
            0,
            JobStatus::Applied,
        ),
        job(
            "qwen",
            Some("fix"),
            JobStatus::Passed,
            0,
            JobStatus::Discarded,
        ),
    ];
    let mut probe = job("qwen", None, JobStatus::Passed, 0, JobStatus::Applied);
    probe.order.as_mut().unwrap().mode = OrderMode::Readonly;
    jobs.push(probe);
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    let all = &board.rows[0];
    assert_eq!(
        all.applied,
        Some(0.5),
        "the readonly job doesn't count in applied"
    );
    let investigate = board
        .rows
        .iter()
        .find(|r| r.kind.as_deref() == Some("investigate"))
        .unwrap();
    assert_eq!(investigate.n, 1);
}

#[test]
fn few_marks_groups_with_under_ten_jobs() {
    let mut jobs = (0..9)
        .map(|_| {
            job(
                "qwen",
                Some("test"),
                JobStatus::Passed,
                0,
                JobStatus::Passed,
            )
        })
        .collect::<Vec<_>>();
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    assert!(board.rows[0].few);
    jobs.push(job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Passed,
    ));
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    assert!(!board.rows[0].few);
}

#[test]
fn the_scoreboard_can_group_by_role() {
    let mut jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job("big", Some("test"), JobStatus::Passed, 0, JobStatus::Passed),
    ];
    jobs[1].state.role = Some("reviewer".into());
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Role, None);
    assert_eq!(board.rows[0].key, "grunt");
    assert_eq!(board.rows[2].key, "reviewer");
    assert_eq!(board.rows[0].n, 1);
    assert_eq!(board.rows[2].n, 1);
}

#[test]
fn the_all_kinds_row_comes_first() {
    let jobs = [
        job("qwen", Some("fix"), JobStatus::Passed, 0, JobStatus::Passed),
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
    ];
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);
    assert_eq!(board.rows.len(), 3);
    assert_eq!(board.rows[0].kind, None);
    assert_eq!(board.rows[0].n, 2);
    assert_eq!(board.rows[1].kind.as_deref(), Some("fix"));
    assert_eq!(board.rows[2].kind.as_deref(), Some("test"));
}

#[test]
fn the_kind_filter_keeps_only_that_kind() {
    let jobs = [
        job("qwen", Some("fix"), JobStatus::Passed, 0, JobStatus::Passed),
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
    ];
    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, Some("test"));
    assert_eq!(board.rows.len(), 2);
    assert_eq!(board.rows[0].kind, None);
    assert_eq!(board.rows[0].n, 1);
    assert_eq!(board.rows[1].kind.as_deref(), Some("test"));
}

#[test]
fn a_job_from_before_v0_2_with_no_model_and_no_report_doesnt_break_it() {
    let mut old = job("m", Some("test"), JobStatus::Running, 0, JobStatus::Running);
    old.state.model = None;
    old.state.server = None;
    old.report = None;

    let board = Scoreboard::from_jobs(&[old], GroupBy::Model, None);

    assert_eq!(board.rows[0].key, "? @ ?");
    assert_eq!(board.rows[0].n, 0, "still running: it counts nowhere");
}

#[test]
fn money_spent_counts_even_when_the_job_ended_in_an_error() {
    let mut failed = job("m", Some("fix"), JobStatus::Error, 0, JobStatus::Error);
    failed.report.as_mut().unwrap().cost = Some(0.25);
    let mut passed = job("m", Some("fix"), JobStatus::Passed, 0, JobStatus::Passed);
    passed.report.as_mut().unwrap().cost = Some(0.5);

    let board = Scoreboard::from_jobs(&[failed, passed], GroupBy::Model, None);

    let all = &board.rows[0];
    assert_eq!((all.n, all.errors), (1, 1));
    assert_eq!(all.cost, Some(0.75));
}

#[test]
fn token_totals_count_every_job_with_a_report() {
    let jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job("qwen", Some("test"), JobStatus::Error, 0, JobStatus::Error),
        job(
            "qwen",
            Some("test"),
            JobStatus::Running,
            0,
            JobStatus::Running,
        ),
    ];

    let totals = TokenTotals::from_jobs(&jobs, GroupBy::Model, None);

    assert_eq!(totals.rows.len(), 1);
    let row = &totals.rows[0];
    assert_eq!(row.key, "qwen @ box");
    assert_eq!((row.jobs, row.input, row.output), (2, 200, 100));
    assert_eq!(row.cost, None);
    assert_eq!(totals.total.key, "all");
    assert_eq!(totals.total.jobs, 2);
}

#[test]
fn token_totals_have_a_row_per_model_and_a_total() {
    let jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job(
            "llama",
            Some("test"),
            JobStatus::FailedChecks,
            0,
            JobStatus::FailedChecks,
        ),
    ];

    let totals = TokenTotals::from_jobs(&jobs, GroupBy::Model, None);

    assert_eq!(totals.rows.len(), 2);
    assert_eq!(totals.rows[0].key, "llama @ box");
    assert_eq!((totals.rows[0].jobs, totals.rows[0].input), (1, 100));
    assert_eq!(totals.rows[1].key, "qwen @ box");
    assert_eq!((totals.rows[1].jobs, totals.rows[1].input), (2, 200));
    assert_eq!(
        (totals.total.jobs, totals.total.input, totals.total.output),
        (3, 300, 150)
    );
}

#[test]
fn token_totals_add_up_the_cost() {
    let mut one = job("m", Some("test"), JobStatus::Passed, 0, JobStatus::Passed);
    one.report.as_mut().unwrap().cost = Some(0.25);
    let mut two = job("m", Some("test"), JobStatus::Passed, 0, JobStatus::Passed);
    two.report.as_mut().unwrap().cost = Some(0.5);

    let totals = TokenTotals::from_jobs(&[one, two], GroupBy::Model, None);

    assert_eq!(totals.rows[0].cost, Some(0.75));
    assert_eq!(totals.total.cost, Some(0.75));
}

#[test]
fn token_totals_follow_the_kind_filter() {
    let jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job(
            "qwen",
            Some("docs"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
    ];

    let totals = TokenTotals::from_jobs(&jobs, GroupBy::Model, Some("docs"));

    assert_eq!(totals.total.jobs, 1);
}

#[test]
fn token_totals_can_group_by_role() {
    let mut second = job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Passed,
    );
    second.state.role = Some("reviewer".into());
    let first = job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Passed,
    );

    let totals = TokenTotals::from_jobs(&[first, second], GroupBy::Role, None);

    assert_eq!(totals.rows.len(), 2);
    assert_eq!(totals.rows[0].key, "grunt");
    assert_eq!(totals.rows[0].jobs, 1);
    assert_eq!(totals.rows[1].key, "reviewer");
    assert_eq!(totals.rows[1].jobs, 1);
}

fn ask(role: &str, model: &str, server: &str) -> AskRecord {
    AskRecord {
        at: at(0),
        role: role.into(),
        model: model.into(),
        server: server.into(),
        tokens_in: 1000,
        tokens_out: 10,
        cost: None,
    }
}

#[test]
fn token_totals_add_the_asks() {
    let jobs = [job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Passed,
    )];
    let asks = [ask("grunt", "qwen", "box"), ask("big", "max", "openrouter")];

    let totals =
        TokenTotals::from_jobs(&jobs, GroupBy::Model, None).with_asks(&asks, GroupBy::Model);

    assert_eq!(totals.rows.len(), 2);
    let max = &totals.rows[0];
    assert_eq!(max.key, "max @ openrouter");
    assert_eq!((max.jobs, max.asks, max.input), (0, 1, 1000));
    let qwen = &totals.rows[1];
    assert_eq!(qwen.key, "qwen @ box");
    assert_eq!(
        (qwen.jobs, qwen.asks, qwen.input, qwen.output),
        (1, 1, 1100, 60)
    );
    assert_eq!(
        (totals.total.jobs, totals.total.asks, totals.total.input),
        (1, 2, 2100)
    );
}

#[test]
fn token_totals_add_the_asks_by_role() {
    let asks = [ask("grunt", "qwen", "box"), ask("grunt", "qwen", "box")];

    let totals = TokenTotals::default().with_asks(&asks, GroupBy::Role);

    assert_eq!(totals.rows.len(), 1);
    assert_eq!(
        (totals.rows[0].key.as_str(), totals.rows[0].asks),
        ("grunt", 2)
    );
}

fn box_local_openrouter_cloud(server: &str) -> Option<Place> {
    match server {
        "box" => Some(Place::Local),
        "openrouter" => Some(Place::Cloud),
        _ => None,
    }
}

#[test]
fn token_totals_add_up_by_place() {
    let jobs = [job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Passed,
    )];
    let asks = [
        ask("big", "max", "openrouter"),
        ask("old", "gone", "nowhere"),
    ];
    let mut totals =
        TokenTotals::from_jobs(&jobs, GroupBy::Model, None).with_asks(&asks, GroupBy::Model);

    totals.place(box_local_openrouter_cloud);

    let keys: Vec<_> = totals.rows.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, ["gone @ nowhere", "max @ openrouter", "qwen @ box"]);
    assert_eq!(
        totals.rows[0].place, None,
        "a server the config doesn't have"
    );
    assert_eq!(totals.rows[1].place, Some("cloud"));
    assert_eq!(totals.rows[2].place, Some("local"));
    assert_eq!(totals.places.len(), 2);
    assert_eq!(
        (totals.places[0].key.as_str(), totals.places[0].input),
        ("local", 100)
    );
    assert_eq!(
        (totals.places[1].key.as_str(), totals.places[1].input),
        ("cloud", 1000)
    );
    assert_eq!(totals.total.input, 2100, "the total counts every row");
}

#[test]
fn a_role_on_two_servers_has_no_one_place() {
    let mut jobs = [
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
        job(
            "qwen",
            Some("test"),
            JobStatus::Passed,
            0,
            JobStatus::Passed,
        ),
    ];
    jobs[1].state.server = Some("openrouter".into());
    let mut totals = TokenTotals::from_jobs(&jobs, GroupBy::Role, None);

    totals.place(box_local_openrouter_cloud);

    assert_eq!(totals.rows[0].key, "grunt");
    assert_eq!(
        (totals.rows[0].server.as_deref(), totals.rows[0].place),
        (None, None)
    );
    assert!(totals.places.is_empty());
}

// `ork stats`, end to end.

fn passing_script() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "ok" }))
}

/// A repo with one commit and one passing `ork run --kind feature` in it.
async fn one_passing_run() -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(passing_script()).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("initial");
    let out = run_cli(
        &[
            "run",
            "--goal",
            "Add Sum",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q Sum -- src/calc.rs",
            "--kind",
            "feature",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    (ws, server)
}

#[tokio::test]
async fn stats_scores_the_finished_jobs() {
    let (ws, _server) = one_passing_run().await;

    let out = run_cli(&["stats", "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines = json_lines(&out.stdout);
    let result = lines.last().unwrap();
    let rows = &result["data"]["rows"];
    assert_eq!(rows[0]["key"], "fake-model @ box");
    assert!(rows[0]["kind"].is_null());
    assert_eq!(rows[0]["n"], 1);
    assert_eq!(rows[0]["passed"], 1.0);
    assert_eq!(rows[0]["few"], true);
    assert_eq!(rows[1]["kind"], "feature");

    let out = run_cli(&["stats"], &ws.repo, ws.env.clone()).await;
    assert!(out.stdout.contains("fake-model @ box"), "{}", out.stdout);
    assert!(
        out.stdout.contains("~ fewer than 10 jobs: too few to rank"),
        "{}",
        out.stdout
    );
}

#[tokio::test]
async fn stats_can_group_by_role() {
    let (ws, _server) = one_passing_run().await;

    let out = run_cli(
        &["stats", "--by", "role", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines = json_lines(&out.stdout);
    let result = lines.last().unwrap();
    assert_eq!(result["data"]["by"], "role");
    assert_eq!(result["data"]["rows"][0]["key"], "grunt");
}

#[tokio::test]
async fn stats_rejects_a_kind_that_is_not_one_of_the_kinds() {
    let (ws, _server) = one_passing_run().await;

    let out = run_cli(
        &["stats", "--kind", "nope", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 1);
}

#[tokio::test]
async fn stats_of_a_repo_with_no_jobs() {
    let server = FakeModelServer::start(passing_script()).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("initial");

    let out = run_cli(&["stats"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.contains("no finished jobs yet"),
        "{}",
        out.stdout
    );

    let out = run_cli(&["stats", "--json"], &ws.repo, ws.env.clone()).await;
    let lines = json_lines(&out.stdout);
    let result = lines.last().unwrap();
    assert!(result["data"]["rows"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn stats_all_reads_every_repo_that_ran_a_job() {
    let (ws1, _server1) = one_passing_run().await;
    let state_dir = ws1.env.get("ORK_STATE_DIR").unwrap().to_string();

    let server2 = FakeModelServer::start(passing_script()).await;
    let ws2 = Workspace::with_config(json!({
        "servers": { "box": { "url": server2.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git grep"],
    }));
    let env2 = ws2.env.clone().with("ORK_STATE_DIR", &state_dir);
    ws2.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws2.commit("initial");
    let out = run_cli(
        &[
            "run",
            "--goal",
            "Add Sum",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q Sum -- src/calc.rs",
            "--kind",
            "feature",
            "--json",
        ],
        &ws2.repo,
        env2,
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);

    let out = run_cli(&["stats", "--all", "--json"], &ws1.repo, ws1.env.clone()).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines = json_lines(&out.stdout);
    let result = lines.last().unwrap();
    assert_eq!(result["data"]["repos"], 2);
    assert_eq!(result["data"]["rows"][0]["n"], 2);

    let repos =
        std::fs::read_to_string(std::path::Path::new(&state_dir).join("repos.txt")).unwrap();
    let lines: Vec<&str> = repos.lines().collect();
    assert_eq!(lines.len(), 2, "{repos}");
}

#[test]
fn reports_with_no_duration_are_left_out_of_the_average() {
    // From before reports had `duration_s`: 0, not an instant job.
    let mut old = job("m", Some("fix"), JobStatus::Passed, 0, JobStatus::Applied);
    old.report.as_mut().unwrap().duration_s = 0.0;
    let timed = job("m", Some("fix"), JobStatus::Passed, 0, JobStatus::Applied);

    let board = Scoreboard::from_jobs(&[old, timed], GroupBy::Model, None);

    assert_eq!(board.rows[0].n, 2);
    assert_eq!(board.rows[0].avg_minutes, Some(10.0));
}

#[test]
fn the_checks_time_is_averaged_apart() {
    // Jobs queue behind one cargo lock: the job's minutes mix the model's time with the checks'.
    let mut a = job("m", Some("fix"), JobStatus::Passed, 0, JobStatus::Applied);
    a.report.as_mut().unwrap().checks = vec![CheckResult {
        cmd: "cargo test".into(),
        exit: 0,
        seconds: 120.0,
        tail: String::new(),
    }];
    let mut b = job("m", Some("fix"), JobStatus::Passed, 0, JobStatus::Applied);
    b.report.as_mut().unwrap().checks = vec![CheckResult {
        cmd: "cargo test".into(),
        exit: 0,
        seconds: 60.0,
        tail: String::new(),
    }];

    let board = Scoreboard::from_jobs(&[a, b], GroupBy::Model, None);

    assert_eq!(board.rows[0].avg_check_minutes, Some(1.5));
    assert_eq!(board.rows[0].avg_minutes, Some(10.0));
}

#[test]
fn a_cost_under_a_cent_still_shows() {
    // A cheap cloud model's job often costs a fraction of a cent (dogfooding v0.2: $0.0033); two
    // decimals showed it as $0.00 in `ork stats`.
    assert_eq!(money(0.0033), "$0.0033");
    assert_eq!(money(0.0195), "$0.02");
    assert_eq!(money(1.234), "$1.23");
}

#[test]
fn a_sibling_that_lost_to_an_applied_one_isnt_a_rejection() {
    // A comparison (#80): only one of the group lands, so the others' discard isn't a verdict.
    let in_group = |mut job: JobRecord, group: &str| {
        job.state.group = Some(group.into());
        job
    };
    let jobs = [
        in_group(
            job("qwen", None, JobStatus::Passed, 0, JobStatus::Applied),
            "g1",
        ),
        in_group(
            job("deepseek", None, JobStatus::Passed, 0, JobStatus::Discarded),
            "g1",
        ),
        job("deepseek", None, JobStatus::Passed, 0, JobStatus::Applied),
        // A group nobody won: its discards are rejections, as before.
        in_group(
            job("glm", None, JobStatus::Passed, 0, JobStatus::Discarded),
            "g2",
        ),
    ];

    let board = Scoreboard::from_jobs(&jobs, GroupBy::Model, None);

    let applied = |model: &str| {
        board
            .rows
            .iter()
            .find(|row| row.key.starts_with(model) && row.kind.is_none())
            .unwrap()
            .applied
    };
    assert_eq!(applied("qwen"), Some(1.0));
    assert_eq!(
        applied("deepseek"),
        Some(1.0),
        "the lost sibling is left out"
    );
    assert_eq!(applied("glm"), Some(0.0));
}

#[test]
fn saved_counts_applied_jobs_only() {
    let applied = job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Applied,
    );
    let discarded = job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Discarded,
    );
    let mut jobs = vec![applied, discarded];
    for (job, (input, output)) in jobs.iter_mut().zip([(1000, 200), (5000, 500)]) {
        job.report.as_mut().unwrap().tokens = TokenCount { input, output };
    }

    let saved = saved(&jobs, None);

    assert_eq!(saved.jobs, 1);
    assert_eq!(saved.tokens_in, 1000);
    assert_eq!(saved.tokens_out, 200);
    assert!(saved.chief_tokens > 0);
    assert_eq!(saved.dollars, None);
}

#[test]
fn saved_in_dollars_at_the_chiefs_prices() {
    let mut job = job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Applied,
    );
    job.report.as_mut().unwrap().tokens = TokenCount {
        input: 1000,
        output: 200,
    };
    let jobs = [job];
    let chief = ChiefConfig {
        price_in: 5.0,
        price_out: 25.0,
    };

    let saved = saved(&jobs, Some(&chief));

    let expected = (1000.0 * 5.0 + 200.0 * 25.0 - saved.chief_tokens as f64 * 5.0) / 1e6;
    assert!((saved.dollars.unwrap() - expected).abs() < 1e-12);
}

#[test]
fn no_applied_jobs_saved_nothing() {
    let jobs = [job(
        "qwen",
        Some("test"),
        JobStatus::Passed,
        0,
        JobStatus::Discarded,
    )];

    assert_eq!(saved(&jobs, None), Saved::default());
}

#[tokio::test]
async fn stats_totals_the_tokens_of_jobs_and_asks() {
    let server = FakeModelServer::start(passing_script().text("Line 1.")).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("initial");
    let out = run_cli(
        &[
            "run",
            "--goal",
            "Add Sum",
            "--scope",
            "src/**",
            "--check",
            "git grep --untracked -q Sum -- src/calc.rs",
            "--kind",
            "feature",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let out = run_cli(
        &["ask", "Where is one?", "--path", "src/calc.rs"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);

    let out = run_cli(&["stats", "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let lines = json_lines(&out.stdout);
    let tokens = &lines.last().unwrap()["data"]["tokens"];
    let row = &tokens["rows"][0];
    assert_eq!(row["key"], "fake-model @ box");
    assert_eq!(row["place"], "local", "the fake server is on loopback");
    assert_eq!(
        (row["jobs"].as_u64(), row["asks"].as_u64()),
        (Some(1), Some(1))
    );
    // Two requests in the run and one for the ask, 100 tokens in each.
    assert_eq!(tokens["total"]["input"], 300);

    // An ask has no kind: with --kind, only the jobs count.
    let out = run_cli(
        &["stats", "--kind", "feature", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let lines = json_lines(&out.stdout);
    let total = &lines.last().unwrap()["data"]["tokens"]["total"];
    assert_eq!(
        (total["jobs"].as_u64(), total["asks"].as_u64()),
        (Some(1), Some(0))
    );

    let out = run_cli(&["stats"], &ws.repo, ws.env.clone()).await;
    assert!(out.stdout.contains("tokens by model"), "{}", out.stdout);
    assert!(out.stdout.contains("local"), "{}", out.stdout);
}
