//! `ork status` with no job (v0.9 T07): everything that's open in this repo, each with its next
//! command. An agent asks it first in a new session, so there's one line for each thing that waits
//! for someone, and nothing about what's closed.

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config::OrkConfig;
use crate::jobs::{JobState, JobStore};
use crate::orders::{JobStatus, OrderMode, Report};
use crate::plan_file::{Format, PlanFile};
use crate::plans::{OrderStatus, PlanState, PlanStatus, PlanStore};

/// How many days after its end a job nobody decided about counts as left behind.
const LEFT_BEHIND_DAYS: i64 = 7;
/// How many days a draft nobody ran is offered: one that was edited and run under another name can't
/// be told from it.
const DRAFT_DAYS: i64 = 2;
/// A goal or a question is cut at this many characters: the line says which one, not all of it.
const TEXT_CHARS: usize = 90;

/// One thing that's open.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Open {
    /// `asks`, `stuck`, `apply`, `draft`, `running` or `left_behind`, listed in that order.
    pub kind: &'static str,
    /// The job's id, or the plan's.
    pub id: String,
    pub detail: String,
    /// The command that comes next.
    pub next: String,
}

pub async fn status(ctx: &CliContext) -> anyhow::Result<CommandResult> {
    let git = crate::git::Git::new(crate::process::ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let config = super::jobs::config_for_status(ctx);
    let open = everything(
        &JobStore::new(&root),
        &PlanStore::new(&root),
        &config,
        Utc::now(),
    )?;
    // First, so that nobody forgets a server they gave back.
    let drained = crate::drain::drained_servers(&config, &ctx.env);
    for server in &drained {
        ctx.say(&format!(
            "drained      {server}  nothing new starts there  → ork drain {server} --off"
        ));
    }
    if open.is_empty() {
        ctx.say("nothing open");
    }
    for one in &open {
        ctx.say(&format!(
            "{:<11}  {:<8}  {}  → {}",
            one.kind.replace('_', " "),
            one.id,
            one.detail,
            one.next
        ));
    }
    Ok(CommandResult::ok_with(
        json!({ "open": open, "drained": drained }),
    ))
}

/// Everything that's open: what waits for someone first, then what runs, then what was left behind.
/// A plan speaks for its jobs, so those aren't listed on their own.
pub fn everything(
    jobs: &JobStore,
    plans: &PlanStore,
    config: &OrkConfig,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<Open>> {
    let mut open = Vec::new();
    let mut add = |kind, id: &str, detail: String, next: String| {
        open.push(Open {
            kind,
            id: id.to_string(),
            detail,
            next,
        });
    };
    let every_plan = plans.list()?;
    let live: Vec<&PlanState> = every_plan
        .iter()
        .filter(|p| !matches!(p.status, PlanStatus::Applied | PlanStatus::Discarded))
        .collect();
    // On their own: neither a plan's, nor one a second try took over from.
    let alone: Vec<JobState> = jobs
        .list()?
        .into_iter()
        .filter(|job| job.plan.is_none() && job.escalated_to.is_none())
        .collect();
    let report = |job: &JobState| jobs.load_report(&job.id).ok().flatten();
    let writes = |job: &JobState| {
        jobs.load_order(&job.id)
            .is_ok_and(|order| order.mode == OrderMode::Write)
    };
    let within = |job: &JobState, days: i64| {
        job.finished_at
            .is_none_or(|end| now - end <= Duration::days(days))
    };
    let recent = |job: &JobState| within(job, LEFT_BEHIND_DAYS);

    for plan in &live {
        for order in &plan.orders {
            if order.status == OrderStatus::Waiting
                && let Some(job) = asking(jobs, order.job.as_deref())
            {
                let question = short(order.detail.as_deref().unwrap_or_default());
                let detail = format!("{} · {}: {question}", plan.id, order.id);
                add("asks", &job, detail, format!("ork answer {job} \"…\""));
            }
        }
    }
    for job in alone.iter().filter(|j| j.status == JobStatus::Waiting) {
        let question = report(job).and_then(|r| r.open_questions.into_iter().next());
        let detail = short(question.as_deref().unwrap_or(&job.goal));
        let next = format!("ork answer {} \"…\"", job.id);
        add("asks", &job.id, detail, next);
    }

    for plan in &live {
        let held: Vec<String> = plan
            .orders
            .iter()
            .filter(|o| o.status == OrderStatus::Held)
            .map(|o| format!("{} ({})", o.id, o.reason.as_deref().unwrap_or("held")))
            .collect();
        let gone = plan.status == PlanStatus::Error || plans.is_stale(plan);
        if gone {
            let detail = format!("{}its process is gone", named(plan));
            let next = format!("ork plan run --resume {}", plan.id);
            add("stuck", &plan.id, detail, next);
        } else if !held.is_empty() {
            let detail = format!("{}{}", named(plan), held.join(", "));
            add("stuck", &plan.id, detail, status_of(plan));
        } else if plan.status == PlanStatus::Waiting
            && plan.orders.iter().all(|o| o.status != OrderStatus::Waiting)
        {
            let why = short(plan.reason.as_deref().unwrap_or("it waits for you"));
            add(
                "stuck",
                &plan.id,
                format!("{}{why}", named(plan)),
                status_of(plan),
            );
        }
    }
    let failed = |job: &&JobState| {
        matches!(
            job.status,
            JobStatus::FailedChecks | JobStatus::GaveUp | JobStatus::Error
        ) && recent(job)
            && writes(job)
    };
    for job in alone.iter().filter(failed) {
        let detail = format!("{}: {}", job.status.as_str(), short(&job.goal));
        add("stuck", &job.id, detail, format!("ork status {}", job.id));
    }

    for plan in live.iter().filter(|p| p.status == PlanStatus::Done) {
        let (merged, _) = plan.merged();
        let mut detail = format!("{}{merged} merged", named(plan));
        if !plan.findings.is_empty() {
            detail += &format!(", {} findings to read", plan.findings.len());
        }
        let next = format!("ork plan apply {}", plan.id);
        add("apply", &plan.id, detail, next);
    }
    for job in &alone {
        if job.status == JobStatus::Passed && writes(job) {
            let next = format!("ork apply {}", job.id);
            add("apply", &job.id, short(&job.goal), next);
        }
    }

    // A revised draft took the place of the one it goes on from.
    let revised: Vec<String> = alone
        .iter()
        .filter(|job| within(job, DRAFT_DAYS))
        .filter_map(|job| jobs.load_order(&job.id).ok()?.continues)
        .collect();
    let latest = |job: &&JobState| within(job, DRAFT_DAYS) && !revised.contains(&job.id);
    for job in alone.iter().filter(latest) {
        let draft = report(job).and_then(|r| draft_to_run(jobs, &every_plan, job, &r));
        if let Some((file, name)) = draft {
            let what = short(name.as_deref().unwrap_or(&job.goal));
            add("draft", &job.id, what, format!("ork plan run {file}"));
        }
    }

    for plan in &live {
        if plan.status == PlanStatus::Running && !plans.is_stale(plan) {
            let (merged, all) = plan.merged();
            let now_running: Vec<&str> = plan
                .orders
                .iter()
                .filter(|o| o.status == OrderStatus::Running)
                .map(|o| o.id.as_str())
                .collect();
            let mut detail = format!("{}{merged} of {all} merged", named(plan));
            if !now_running.is_empty() {
                detail += &format!(", now {}", now_running.join(", "));
            }
            if let Some(preparing) = &plan.preparing {
                detail += &format!(", preparing {preparing}");
            }
            let next = format!("ork plan wait {}", plan.id);
            add("running", &plan.id, detail, next);
        }
    }
    for job in alone.iter().filter(|job| job.status.is_live()) {
        let progress = super::jobs::job_progress(jobs, &job.id, job, config);
        let detail = format!("{} · {}", short(&job.goal), progress.line());
        add("running", &job.id, detail, format!("ork wait {}", job.id));
    }

    for job in &alone {
        let decided = matches!(
            job.status,
            JobStatus::Applied | JobStatus::Discarded | JobStatus::Passed | JobStatus::Waiting
        );
        if !decided && !recent(job) && jobs.root().join(&job.worktree).exists() {
            let days = job.finished_at.map_or(0, |end| (now - end).num_days());
            let detail = format!("{} · ended {days} days ago", short(&job.goal));
            add(
                "left_behind",
                &job.id,
                detail,
                format!("ork discard {}", job.id),
            );
        }
    }
    Ok(open)
}

/// The job of a waiting order that asks: the last rung, when it climbed.
pub fn asking(jobs: &JobStore, first: Option<&str>) -> Option<String> {
    let first = first?;
    Some(match jobs.last_rung(first) {
        Ok((last, _)) => last,
        Err(_) => first.to_string(),
    })
}

/// The file of a valid draft nobody ran, and its plan's name. Nothing links a plan to the file it came from, which may
/// have been edited since: a plan of the same name that's younger than the draft is taken for it.
fn draft_to_run(
    jobs: &JobStore,
    plans: &[PlanState],
    job: &JobState,
    report: &Report,
) -> Option<(String, Option<String>)> {
    let draft = report.draft.as_ref()?;
    let file = draft.file.clone()?;
    // Its own file, where ork writes it: the path goes into a command an agent runs.
    let own = ["toml", "json"].map(|ext| format!(".ork/drafts/{}.{ext}", job.id));
    if job.status != JobStatus::Passed || !draft.problems.is_empty() || !own.contains(&file) {
        return None;
    }
    let path = jobs.root().join(&file);
    let text = std::fs::read_to_string(&path).ok()?;
    let name = PlanFile::parse(&text, Format::of(&path, &text))
        .ok()
        .and_then(|file| file.plan().ok())
        .and_then(|plan| plan.name);
    let ran = plans
        .iter()
        .any(|plan| plan.name.is_some() && plan.name == name && plan.created_at > job.created_at);
    (!ran).then_some((file, name))
}

fn named(plan: &PlanState) -> String {
    match &plan.name {
        Some(name) => format!("{}: ", short(name)),
        None => String::new(),
    }
}

fn status_of(plan: &PlanState) -> String {
    format!("ork plan status {}", plan.id)
}

/// The first line of a text, cut.
fn short(text: &str) -> String {
    let first = text.trim().lines().next().unwrap_or_default();
    crate::text::ellipsize(first, TEXT_CHARS)
}
