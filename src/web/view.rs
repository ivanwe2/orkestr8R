//! What the page shows, as the types in `web/src/types.ts`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::config::OrkConfig;
use crate::jobs::{JobStore, is_job_id};
use crate::orders::{CheckResult, FileChange, JobStatus};
use crate::plans::{PlanStore, PlanWidth, is_plan_id};
use crate::stats::{ModelKey, Place};
use crate::tui::app::{App, JobView, Setup};
use crate::tui::theme::ThemeName;

/// The war room's view of one repo: the TUI's [`App`] behind a lock, plus the root and config
/// the page's details need.
pub struct Live {
    app: Mutex<App>,
    root: PathBuf,
    config: OrkConfig,
}

impl Live {
    pub fn new(root: &Path, config: &OrkConfig) -> Live {
        Live {
            app: Mutex::new(App::new(
                JobStore::new(root),
                Setup::from_config(config),
                ThemeName::Plain,
            )),
            root: root.to_path_buf(),
            config: config.clone(),
        }
    }

    /// The jobs as they are now. (A panic while someone else held the lock changes nothing: every
    /// refresh reads what's new again.)
    fn fresh(&self, now: DateTime<Utc>) -> anyhow::Result<MutexGuard<'_, App>> {
        let mut app = self.app.lock().unwrap_or_else(PoisonError::into_inner);
        app.refresh(now);
        if let Some(error) = &app.load_error {
            anyhow::bail!("{error}");
        }
        Ok(app)
    }

    pub fn state(&self, now: DateTime<Utc>, branch: Option<String>) -> anyhow::Result<State> {
        let app = self.fresh(now)?;
        let jobs = app.jobs.iter().map(|job| job_row(&app, job, now)).collect();
        let plans = app
            .plans
            .iter()
            .map(|plan| plan_row(&self.root, plan))
            .collect();
        let models = model_rows(&app);
        let servers = self.server_rows(&app);
        Ok(State {
            repo: self
                .root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            branch,
            version: env!("CARGO_PKG_VERSION").to_string(),
            now: now.to_rfc3339(),
            jobs,
            plans,
            models,
            servers,
        })
    }

    /// The config's servers, by name. Whether one is drained is the API's to say: it has the environment.
    fn server_rows(&self, app: &App) -> Vec<ServerRow> {
        let runs_on = |name: &str| {
            let on = |job: &&JobView| {
                job.state.status == JobStatus::Running && job.state.server.as_deref() == Some(name)
            };
            app.jobs.iter().filter(on).count()
        };
        let servers = self.config.servers.iter();
        servers
            .map(|(name, server)| ServerRow {
                name: name.clone(),
                place: crate::stats::Place::of_url(&server.url)
                    .map(|place| place.as_str().to_string()),
                running: runs_on(name),
                drained: false,
            })
            .collect()
    }

    pub fn job(&self, id: &str, now: DateTime<Utc>) -> anyhow::Result<Option<JobDetail>> {
        if !is_job_id(id) {
            return Ok(None);
        }
        let app = self.fresh(now)?;
        let Some(job) = app.jobs.iter().find(|job| job.state.id == id) else {
            return Ok(None);
        };
        let row = job_row(&app, job, now);
        // The job view in hand only carries a trimmed `ReportView`, so the full report (findings,
        // review, checks_pass) always comes from the store.
        let report = JobStore::new(&self.root).load_report(id).ok().flatten();
        let report = report.as_ref();
        let review_no_answer = report
            .and_then(|r| r.review.as_ref())
            .and_then(|review| review.no_answer.clone());
        let found = report.map(|r| r.found()).unwrap_or_default();
        let review = found.iter().map(|finding| ReviewFinding {
            path: finding.path.clone(),
            line: finding.line,
            what: finding.what.clone(),
            case: finding.case.clone(),
        });
        let review = review.collect();
        let summary = report.map(|r| r.summary.clone()).unwrap_or_default();
        let open_questions = report.map(|r| r.open_questions.clone());
        let open_questions = open_questions.unwrap_or_default();
        let files = report.map(|r| r.files_changed.clone()).unwrap_or_default();
        let checks = report.map(|r| r.checks.clone()).unwrap_or_default();
        let checks_pass = report.is_some_and(|r| r.checks_pass);
        let context_tokens = job
            .state
            .role
            .as_deref()
            .and_then(|role| self.config.roles.get(role))
            .map(|role| role.context_tokens);
        let lines = job
            .lines
            .iter()
            .skip(job.lines.len().saturating_sub(200))
            .cloned()
            .collect();
        Ok(Some(JobDetail {
            job: row,
            goal: job.state.goal.clone(),
            branch: job.state.branch.clone(),
            summary,
            open_questions,
            files,
            checks,
            track: job.stats.track.iter().map(mark).collect(),
            context: job.stats.context.clone(),
            context_tokens,
            lines,
            review,
            review_no_answer,
            checks_pass,
        }))
    }

    pub fn plan(&self, id: &str) -> anyhow::Result<Option<PlanDetail>> {
        if !is_plan_id(id) {
            return Ok(None);
        }
        let store = PlanStore::new(&self.root);
        let Ok(state) = store.load(id) else {
            return Ok(None);
        };
        let plan = store.load_plan(id)?;
        let jobs = JobStore::new(&self.root);
        let mut orders = Vec::with_capacity(state.orders.len());
        for order in &state.orders {
            let plan_order = plan.orders.iter().find(|o| o.id == order.id);
            let (job, role) = match &order.job {
                Some(first) => match jobs.last_rung(first) {
                    Ok((last, _)) => {
                        let role = jobs
                            .load_raw(&last)
                            .ok()
                            .and_then(|state| state.role)
                            .or_else(|| plan_order.and_then(|o| o.order.role.clone()));
                        (Some(last), role)
                    }
                    Err(_) => (None, plan_order.and_then(|o| o.order.role.clone())),
                },
                None => (None, plan_order.and_then(|o| o.order.role.clone())),
            };
            let refused_writes = job
                .as_deref()
                .and_then(|last| jobs.load_report(last).ok().flatten())
                .map(|report| report.refused_writes)
                .unwrap_or_default();
            orders.push(OrderNode {
                id: order.id.clone(),
                goal: plan_order.map(|o| o.order.goal.clone()).unwrap_or_default(),
                needs: plan_order.map(|o| o.needs.clone()).unwrap_or_default(),
                status: order.status.as_str().to_string(),
                job,
                role,
                reason: order.reason.clone(),
                detail: order.detail.clone(),
                recovered: order.recovered,
                refused_writes,
            });
        }
        let findings = state
            .findings
            .iter()
            .enumerate()
            .map(|(i, found)| PlanFindingView {
                number: i + 1,
                order: found.order.clone(),
                path: found.finding.path.clone(),
                line: found.finding.line,
                what: found.finding.what.clone(),
                case: found.finding.case.clone(),
                outcome: found.outcome().map(str::to_string),
            })
            .collect();
        let reviewed = state.orders.iter().any(|order| !order.reviews.is_empty())
            && state.orders.iter().all(|order| order.review.is_none());
        Ok(Some(PlanDetail {
            plan: plan_row(&self.root, &state),
            branch: state.branch.clone(),
            checks: plan.checks.clone(),
            orders,
            width: state.width,
            findings,
            unreviewed: state.unreviewed.clone(),
            reviewed,
        }))
    }
}

fn job_row(app: &App, job: &JobView, now: DateTime<Utc>) -> JobRow {
    let in_plan = app.in_plan(job);
    let speed = (job.state.status == JobStatus::Running)
        .then(|| {
            job.stats
                .last_call
                .as_ref()
                .and_then(|call| call.tokens_per_second)
        })
        .flatten();
    JobRow {
        id: job.state.id.clone(),
        status: job.state.status.as_str().to_string(),
        goal: job
            .state
            .goal
            .lines()
            .next()
            .unwrap_or_default()
            .to_string(),
        role: job.state.role.clone(),
        model: job.state.model.clone(),
        server: job.state.server.clone(),
        place: job
            .state
            .server
            .as_deref()
            .and_then(|server| app.setup.place(server))
            .map(Place::as_str),
        created_at: job.state.created_at.to_rfc3339(),
        seconds: job.seconds(now),
        turns: job.stats.turns,
        max_turns: job.max_turns,
        tokens_in: job.stats.total.tokens_in,
        tokens_out: job.stats.total.tokens_out,
        cost: job.stats.total.cost,
        speed,
        reason: job.state.reason.clone(),
        readonly: job.readonly,
        plan: app.plan_of(job).map(str::to_string),
        order: in_plan.as_ref().map(|in_plan| in_plan.order.clone()),
        note: in_plan.and_then(|in_plan| in_plan.note),
    }
}

fn plan_row(root: &Path, plan: &crate::plans::PlanState) -> PlanRow {
    let (merged, total) = plan.merged();
    PlanRow {
        id: plan.id.clone(),
        name: plan.name.clone(),
        status: if PlanStore::new(root).is_stale(plan) {
            "stopped".to_string()
        } else {
            plan.status.as_str().to_string()
        },
        reason: plan.reason.clone(),
        merged,
        total,
        created_at: plan.created_at.to_rfc3339(),
    }
}

fn model_rows(app: &App) -> Vec<ModelRow> {
    let mut rows: Vec<(ModelKey, &crate::stats::ModelStats, u32, Option<f64>)> = app
        .ledger
        .models
        .iter()
        .map(|(key, stats)| {
            let mut running = 0u32;
            let mut live_speed = 0.0f64;
            let mut has_live = false;
            for job in &app.jobs {
                if job.state.status != JobStatus::Running {
                    continue;
                }
                let Some(call) = &job.stats.last_call else {
                    continue;
                };
                if call.model == key.model && call.server == key.server {
                    running += 1;
                    if let Some(speed) = call.tokens_per_second {
                        live_speed += speed;
                        has_live = true;
                    }
                }
            }
            (key.clone(), stats, running, has_live.then_some(live_speed))
        })
        .collect();
    rows.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.1.tokens_out.cmp(&a.1.tokens_out))
            .then_with(|| a.0.cmp(&b.0))
    });
    rows.into_iter()
        .map(|(key, stats, running, live_speed)| ModelRow {
            place: app.setup.place(&key.server).map(Place::as_str),
            model: key.model,
            server: key.server,
            calls: stats.calls,
            tokens_in: stats.tokens_in,
            tokens_out: stats.tokens_out,
            speed: stats.tokens_per_second(),
            cost: stats.cost,
            running,
            live_speed,
        })
        .collect()
}

fn mark(mark: &crate::stats::Mark) -> Mark {
    match mark {
        crate::stats::Mark::Turn {
            turn,
            tools,
            failed,
        } => Mark::Turn {
            turn: *turn,
            tools: *tools,
            failed: *failed,
        },
        crate::stats::Mark::Finish => Mark::Finish,
        crate::stats::Mark::Check { passed } => Mark::Check { passed: *passed },
        crate::stats::Mark::Repair => Mark::Repair,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct State {
    pub repo: String,
    pub branch: Option<String>,
    pub version: String,
    pub now: String,
    pub jobs: Vec<JobRow>,
    pub plans: Vec<PlanRow>,
    pub models: Vec<ModelRow>,
    pub servers: Vec<ServerRow>,
}

/// A server of the config: your own machine's card has the button that gives it back (v0.9.5 T06).
#[derive(Debug, Clone, Serialize)]
pub struct ServerRow {
    pub name: String,
    /// `local` or `cloud`.
    pub place: Option<String>,
    /// This repo's jobs that run there.
    pub running: usize,
    /// Nothing new starts there until it's taken back (`ork drain`).
    pub drained: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobRow {
    pub id: String,
    pub status: String,
    pub goal: String,
    pub role: Option<String>,
    pub model: Option<String>,
    pub server: Option<String>,
    pub place: Option<&'static str>,
    pub created_at: String,
    pub seconds: f64,
    pub turns: u32,
    pub max_turns: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost: Option<f64>,
    pub speed: Option<f64>,
    pub reason: Option<String>,
    pub readonly: bool,
    pub plan: Option<String>,
    pub order: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobDetail {
    pub job: JobRow,
    pub goal: String,
    pub branch: String,
    pub summary: String,
    pub open_questions: Vec<String>,
    pub files: Vec<FileChange>,
    pub checks: Vec<CheckResult>,
    pub track: Vec<Mark>,
    pub context: Vec<u64>,
    pub context_tokens: Option<u32>,
    pub lines: Vec<String>,
    pub review: Vec<ReviewFinding>,
    pub review_no_answer: Option<String>,
    pub checks_pass: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewFinding {
    pub path: String,
    pub line: usize,
    pub what: String,
    pub case: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mark {
    Turn { turn: u32, tools: u32, failed: u32 },
    Finish,
    Check { passed: bool },
    Repair,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanRow {
    pub id: String,
    pub name: Option<String>,
    pub status: String,
    pub reason: Option<String>,
    pub merged: usize,
    pub total: usize,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanDetail {
    pub plan: PlanRow,
    pub branch: String,
    pub checks: Vec<String>,
    pub orders: Vec<OrderNode>,
    pub width: Option<PlanWidth>,
    pub findings: Vec<PlanFindingView>,
    pub unreviewed: Vec<String>,
    pub reviewed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanFindingView {
    pub number: usize,
    pub order: String,
    pub path: String,
    pub line: usize,
    pub what: String,
    pub case: String,
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrderNode {
    pub id: String,
    pub goal: String,
    pub needs: Vec<String>,
    pub status: String,
    pub job: Option<String>,
    pub role: Option<String>,
    pub reason: Option<String>,
    pub detail: Option<String>,
    pub recovered: u32,
    pub refused_writes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelRow {
    pub model: String,
    pub server: String,
    pub place: Option<&'static str>,
    pub calls: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub speed: Option<f64>,
    pub cost: Option<f64>,
    pub running: u32,
    pub live_speed: Option<f64>,
}
