//! `ork plan report` (v0.9 T09): a plan as Markdown for a pull request or a log. What each order did, what
//! the reviews found and what came of it, what's still open, and what it took, by model. All of it is on
//! disk already; without this, the chief reads the pieces and writes them down again.

use serde::Serialize;

use crate::mistakes::Covers;
use crate::orders::{JobStatus, Report, TokenCount};
use crate::plans::{FindingProof, OrderState, OrderStatus, Plan, PlanState, PlanWidth};
use crate::review::Finding;
use crate::text::{ellipsize, squash};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanReport {
    pub plan: String,
    pub name: Option<String>,
    pub status: String,
    pub branch: String,
    pub orders: Vec<OrderReport>,
    /// Whether the tests notice small mistakes in the code they're for, over the orders that landed (v1.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covers: Option<Covers>,
    pub findings: Vec<FindingReport>,
    /// Orders whose review gave no answer.
    pub unreviewed: Vec<String>,
    /// What the drafter settled itself (v0.9.5 T02), when a model drafted the plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumed: Vec<String>,
    /// The plan's checks that failed after a merge and passed when they ran again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flaky: Vec<String>,
    /// From the jobs that landed: what the others asked went with them.
    pub open_questions: Vec<String>,
    pub width: Option<PlanWidth>,
    pub by_model: Vec<ModelReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrderReport {
    pub id: String,
    pub status: String,
    /// The job that landed, or its last one.
    pub job: Option<String>,
    /// The first line of what was asked: it landed, so that's what it does now. A model's own summary
    /// tends to open with "Implemented it:".
    pub goal: String,
    /// What the job said it did.
    pub summary: String,
    pub model: Option<String>,
    /// It landed from its first job, which passed without a repair.
    pub first_try: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FindingReport {
    pub number: usize,
    pub order: String,
    #[serde(flatten)]
    pub finding: Finding,
    /// [`crate::plans::PlanFinding::outcome`].
    pub outcome: Option<String>,
    pub proof: Option<FindingProof>,
}

/// What a model did in the plan, over every job: those that didn't land, reviews and proofs too.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModelReport {
    pub model: String,
    pub jobs: usize,
    pub work_s: f64,
    /// Of the orders it was given first, how many landed at the first try.
    pub first_try: usize,
    pub orders: usize,
    pub tokens: TokenCount,
    pub cost: Option<f64>,
}

/// `report_of` gives a job's report, when it has one; `ladder` a job and those it climbed to.
pub fn build(
    plan: &Plan,
    state: &PlanState,
    report_of: impl Fn(&str) -> Option<Report>,
    ladder: impl Fn(&str) -> Vec<String>,
) -> PlanReport {
    let last = |order: &OrderState| ladder(order.job.as_deref()?).pop();
    let first_try = |order: &OrderState| {
        order.status == OrderStatus::Merged
            && order.jobs.len() == 1
            && ladder(&order.jobs[0]).len() == 1
            && report_of(&order.jobs[0])
                .is_some_and(|r| r.status == JobStatus::Passed && r.repairs_used == 0)
    };
    let mut open_questions: Vec<String> = Vec::new();
    let mut covers = Covers::default();
    let mut orders = Vec::new();
    for order in &state.orders {
        let job = last(order);
        let report = job.as_deref().and_then(&report_of);
        if order.status == OrderStatus::Merged {
            for question in report.iter().flat_map(|r| &r.open_questions) {
                if !open_questions.contains(question) {
                    open_questions.push(question.clone());
                }
            }
            if let Some(tests) = report.as_ref().and_then(|report| report.covers.clone()) {
                covers.add(tests);
            }
        }
        let planned = plan.orders.iter().find(|o| o.id == order.id);
        let goal = planned.map(|o| o.order.goal.as_str()).unwrap_or_default();
        let goal = goal.lines().find(|line| !line.trim().is_empty());
        let goal = goal.unwrap_or_default().trim().trim_start_matches("- ");
        orders.push(OrderReport {
            id: order.id.clone(),
            status: order.status.as_str().to_string(),
            job,
            goal: ellipsize(goal, 300),
            model: report.as_ref().map(|r| r.model.clone()),
            summary: report.map(|r| r.summary).unwrap_or_default(),
            first_try: first_try(order),
        });
    }
    let found = |(i, found): (usize, &crate::plans::PlanFinding)| FindingReport {
        number: i + 1,
        order: found.order.clone(),
        finding: found.finding.clone(),
        outcome: found.outcome().map(str::to_string),
        proof: found.proof.clone(),
    };
    let mut by_model: Vec<ModelReport> = Vec::new();
    for order in &state.orders {
        let started = [&order.jobs, &order.verifiers, &order.reviews, &order.proofs];
        for (i, job) in started
            .into_iter()
            .flatten()
            .flat_map(|j| ladder(j))
            .enumerate()
        {
            let Some(report) = report_of(&job) else {
                continue;
            };
            let at = by_model.iter().position(|row| row.model == report.model);
            let at = at.unwrap_or_else(|| {
                by_model.push(ModelReport {
                    model: report.model.clone(),
                    ..Default::default()
                });
                by_model.len() - 1
            });
            let row = &mut by_model[at];
            row.jobs += 1;
            row.work_s += report.duration_s;
            row.tokens.input += report.tokens.input;
            row.tokens.output += report.tokens.output;
            if let Some(cost) = report.cost {
                *row.cost.get_or_insert(0.0) += cost;
            }
            if i == 0 && !order.jobs.is_empty() {
                row.orders += 1;
                row.first_try += usize::from(first_try(order));
            }
        }
    }
    PlanReport {
        plan: state.id.clone(),
        name: state.name.clone(),
        status: state.status.as_str().to_string(),
        branch: state.branch.clone(),
        orders,
        covers: (covers.tried > 0).then_some(covers),
        findings: state.findings.iter().enumerate().map(found).collect(),
        unreviewed: state.unreviewed.clone(),
        assumed: Vec::new(),
        flaky: state.flaky.clone(),
        open_questions,
        width: state.width,
        by_model,
    }
}

/// The report for people. What a model wrote goes on one line, so it can't break the list it's in.
pub fn markdown(report: &PlanReport) -> String {
    let mut out = vec!["## What it does".to_string(), String::new()];
    let landed = |order: &&OrderReport| order.status == OrderStatus::Merged.as_str();
    for order in report.orders.iter().filter(landed) {
        out.push(format!("- **{}**: {}", order.id, squash(&order.goal)));
    }
    let not = report.orders.iter().filter(|order| !landed(order));
    let not: Vec<String> = not.map(|o| format!("{} ({})", o.id, o.status)).collect();
    if !not.is_empty() {
        out.extend([String::new(), format!("Not in it: {}.", not.join(", "))]);
    }
    if let Some(covers) = &report.covers {
        out.extend([
            String::new(),
            format!(
                "Do the tests notice a mistake? {} small ones were put into the code they're for, one at a time: {} made a test \
                 fail.{}",
                covers.tried,
                covers.noticed,
                if covers.unnoticed.is_empty() { "" } else { " Not noticed:" }
            ),
        ]);
        let unnoticed = covers.unnoticed.iter();
        out.extend(unnoticed.map(|one| format!("- {}", squash(one))));
    }
    if !report.findings.is_empty() || !report.unreviewed.is_empty() {
        out.extend(["", "## What the reviews found", ""].map(String::from));
    }
    for found in &report.findings {
        let Finding {
            path, line, what, ..
        } = &found.finding;
        out.push(format!(
            "{}. `{path}:{line}` ({}): {}",
            found.number,
            found.order,
            squash(what)
        ));
        if let Some(proof) = &found.proof {
            out.push(format!("   - {}", squash(&proof.line())));
        }
    }
    if !report.unreviewed.is_empty() {
        out.extend([
            String::new(),
            format!(
                "No answer from the review of: {}.",
                report.unreviewed.join(", ")
            ),
        ]);
    }
    if !report.assumed.is_empty() {
        out.extend(["", "## Settled along the way", ""].map(String::from));
        let assumed = report.assumed.iter();
        out.extend(assumed.map(|line| format!("- {}", squash(line))));
    }
    if !report.flaky.is_empty() {
        out.extend([
            String::new(),
            format!(
                "Failed once after a merge, and passed when it ran again (a test that isn't steady, maybe a new one): `{}`.",
                report.flaky.join("`, `")
            ),
        ]);
    }
    if !report.open_questions.is_empty() {
        out.extend(["", "## Still open", ""].map(String::from));
        let questions = report.open_questions.iter();
        out.extend(questions.map(|question| format!("- {}", squash(question))));
    }
    out.extend(["", "## What it took", ""].map(String::from));
    if let Some(width) = &report.width {
        out.extend([
            format!(
                "{:.0} minutes, {:.0} of work, {:.1} jobs at once on average.",
                width.wall_s / 60.0,
                width.job_s / 60.0,
                width.average
            ),
            String::new(),
        ]);
    }
    out.push("| Model | Jobs | Work | Orders at the first try | Tokens | Cost |".to_string());
    out.push("|---|---|---|---|---|---|".to_string());
    let mut all = ModelReport {
        model: "All".to_string(),
        ..Default::default()
    };
    for row in &report.by_model {
        out.push(table_row(row));
        all.jobs += row.jobs;
        all.work_s += row.work_s;
        all.first_try += row.first_try;
        all.orders += row.orders;
        all.tokens.input += row.tokens.input;
        all.tokens.output += row.tokens.output;
        if let Some(cost) = row.cost {
            *all.cost.get_or_insert(0.0) += cost;
        }
    }
    if report.by_model.len() > 1 {
        out.push(table_row(&all));
    }
    out.join("\n") + "\n"
}

fn table_row(row: &ModelReport) -> String {
    let first_try = match row.orders {
        0 => "–".to_string(),
        orders => format!("{} of {orders}", row.first_try),
    };
    format!(
        "| {} | {} | {:.0} min | {first_try} | {} in, {} out | {} |",
        row.model.replace('|', "\\|"),
        row.jobs,
        row.work_s / 60.0,
        crate::events::short_count(row.tokens.input),
        crate::events::short_count(row.tokens.output),
        row.cost.map_or("–".to_string(), crate::stats::money)
    )
}
