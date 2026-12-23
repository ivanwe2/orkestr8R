//! One order, start to finish: the grunt loop in the job's worktree, the checks on every
//! `finish`, a commit of whatever came of it, and the report.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Context;
use chrono::Utc;
use tokio_util::sync::CancellationToken;

use crate::answer::FormJudge;
use crate::checks::{CheckRun, CheckRunner};
use crate::config::{OrkConfig, RoleConfig};
use crate::critic::Critic;
use crate::draft::Drafter;
use crate::env::Env;
use crate::events::{EventLine, EventSink, OrkEvent};
use crate::git::Git;
use crate::grunt::{
    FinishCall, FinishHandler, FinishVerdict, GruntLoop, LoopEnd, LoopSettings, Transcript,
};
use crate::jobs::{JobState, JobStore};
use crate::model::ModelClient;
use crate::orders::{CheckResult, Form, JobStatus, Order, OrderMode, Report, TokenCount};
use crate::places::Finder;
use crate::process::CommandPolicy;
use crate::review::Reviewer;
use crate::stats::JobStats;
use crate::text;
use crate::tools::{ToolContext, ToolRegistry};

/// Appended to a repair message when the failing check fails on the base commit too.
pub const FAILS_ON_BASE: &str = "This check fails the same way on the base commit, before your \
changes. Unless the order asks you to fix it, the check itself may be broken: say so in the \
open_questions of finish.";

pub struct RunService<'a> {
    pub model: &'a ModelClient,
    pub config: &'a OrkConfig,
    pub role: &'a RoleConfig,
    /// The role's name, for the report.
    pub role_name: &'a str,
    pub env: &'a Env,
    pub events: &'a dyn EventSink,
}

impl RunService<'_> {
    /// Runs `order` as `job`, whose worktree must exist. Writes the report and the final status
    /// to the job store and returns the report. An error means the job couldn't run at all.
    pub async fn run(
        &self,
        order: &Order,
        job: &JobState,
        store: &JobStore,
        cancel: CancellationToken,
    ) -> anyhow::Result<Report> {
        let worktree = store.worktree_path(&job.id);
        // Its links and copies (`worktree.link`): never committed, removed before the worktree.
        let links = crate::worktree::load(&store.paths(&job.id).links);
        let leave_out: Vec<String> = links.iter().map(|l| l.path.clone()).collect();
        // The report's counts (tool calls, files read) come from the events as they pass.
        let counted = Counted {
            inner: self.events,
            stats: Mutex::new(JobStats::default()),
        };
        let events: &dyn EventSink = &counted;
        let mut ctx = ToolContext::new(&worktree, order, self.config, self.env, cancel.clone())?;
        // Git in the worktree goes by git's own record of it, never by its `.git` file, which
        // the job's commands can write (Git::in_job).
        ctx.job_git = Some(
            Git::new(ctx.runner.clone())
                .in_job(store.root(), &worktree)
                .await?,
        );
        // The sandbox (v0.5): the model's commands and the checks go through its helper.
        let sandbox = crate::sandbox::prepare(
            self.config,
            self.env,
            store.root(),
            &worktree,
            &store.paths(&job.id).dir,
        )?;
        // Cleans up however the run ends: an error or a cancel below drops it (Finish).
        let finish = sandbox.as_ref().map(|sandbox| {
            let cache = crate::worktree::cargo_target(self.env, &worktree);
            crate::sandbox::Finish::new(sandbox, &worktree, cache)
        });
        if let Some(sandbox) = &sandbox {
            ctx.runner = ctx.runner.clone().with_sandbox(sandbox.clone());
            ctx.sandbox_note = Some(sandbox.note());
            events.emit(&OrkEvent::Sandbox {
                mode: sandbox.mode.as_str().to_string(),
                enforced: sandbox.probe.enforced.clone(),
                missing: sandbox.probe.missing.clone(),
                network: sandbox.policy.network,
            });
            sandbox.say_cold(events);
            if sandbox.probe.enforced != "full" {
                events.emit(&OrkEvent::Warning {
                    code: "sandbox_partial".into(),
                    message: format!(
                        "this machine can't enforce all of the sandbox: {}",
                        sandbox.probe.missing.join(", ")
                    ),
                });
            }
            store.set_sandbox(&job.id, sandbox.mode.as_str())?;
        }
        let checks = CheckRunner::new(
            ctx.policy.clone(),
            ctx.runner.clone(),
            Duration::from_secs(self.config.defaults.check_timeout_seconds),
        );
        let judge = Judge {
            checks: &order.checks,
            runner: checks,
            root: ctx.root.clone(),
            events,
            cancel: cancel.clone(),
            max_repairs: order
                .max_repairs
                .unwrap_or(self.config.defaults.max_repairs),
            repairs_used: 0,
            last: None,
            base: HashMap::new(),
            base_run: BaseRun {
                // Its git calls are in the repo, not in the job's worktree.
                git: Git::new(ctx.runner.clone()),
                root: store.root().to_path_buf(),
                job_id: &job.id,
                base_sha: &job.base_sha,
                config: self.config,
                policy: ctx.policy.clone(),
                env: self.env,
                sandbox: sandbox.clone(),
            },
        };

        let settings = LoopSettings::new(order, self.config, self.role);
        let transcript = Transcript::new(store.paths(&job.id).transcript);
        let mut tools = ToolRegistry::for_mode(order.mode);
        // `ask` (v0.6): a write order's grunt may stop and ask, unless the order says no one
        // will be there to answer.
        if order.mode == OrderMode::Write && order.ask != Some(false) {
            tools = tools.with_ask();
        }
        // An answer in a set form (v0.9): `finish` offers `answer`, an object in that form.
        if let Some(form) = order.answer {
            tools = tools.with_answer(form);
        }
        // A draft (v0.7), places or findings (v0.9): the same loop, but its `finish` hands in an
        // answer in a set form, judged by its form.
        let mut handler = match order.answer {
            Some(Form::Plan) => Handler::Plan(Box::new(PlanJudge {
                judge: FormJudge::new(Drafter {
                    job: &job.id,
                    repo: store.root(),
                    worktree: &ctx.root,
                    policy: ctx.policy.clone(),
                    config: self.config,
                    env: ctx.runner.env(),
                    events,
                    asked: asked(order, store),
                    last: None,
                    checked: None,
                    kept: None,
                    kept_summary: None,
                    kept_questions: Vec::new(),
                }),
                order: order.clone(),
                job: job.clone(),
                store: store.clone(),
                git: ctx.git(),
                env: self.env.clone(),
                config: self.config,
                events,
                cancel: cancel.clone(),
                checked: false,
                after_critic: false,
            })),
            Some(Form::Places) => Handler::Places(Box::new(FormJudge::new(Finder {
                worktree: &ctx.root,
                guard: ctx.guard.clone(),
                places: Vec::new(),
                answer: String::new(),
            }))),
            Some(Form::Findings) => Handler::Findings(Box::new(FormJudge::new(Reviewer {
                guard: ctx.guard.clone(),
                findings: Vec::new(),
                checked: String::new(),
            }))),
            Some(Form::Criticism) => Handler::Criticism(Box::new(FormJudge::new(Critic {
                ids: order
                    .context
                    .as_deref()
                    .map(crate::critic::ids_in)
                    .unwrap_or_default(),
                findings: Vec::new(),
                checked: String::new(),
            }))),
            None => Handler::Checks(Box::new(judge)),
        };
        let mut grunt = GruntLoop::new(self.model, tools, events, transcript, settings);
        // Answered (`ork answer`), or a draft that goes on in another draft's conversation
        // (`ork plan draft --revise`): the conversation goes on from its transcript.
        let earlier = answered(store, order, &job.id)?;
        if let Some((resume, _)) = &earlier {
            grunt = grunt.with_resume(resume.clone());
        }
        let earlier = earlier.and_then(|(_, report)| report);
        let outcome = grunt.run(order, &ctx, &mut handler).await;
        // A revision after the critic's findings that never handed in a valid plan again: the
        // draft that was valid when the critic ran is the one that's kept.
        let mut kept_outcome = None;
        if let Handler::Plan(judge) = &mut handler
            && judge.after_critic
            && !judge.judge.problems.is_empty()
        {
            judge.restore_kept();
            kept_outcome = judge.kept_outcome();
        }
        let bad_answer = handler.failure();
        let Handed {
            judge,
            draft,
            places,
            findings,
            criticism,
            words,
        } = handler.handed();

        // Whatever came of it, keep it on the job branch, so failed work can be inspected too.
        let git = ctx.git();
        let message = format!("ork({}): {}", job.id, first_line(&order.goal));
        match git.restore_git_file() {
            Ok(true) => self.events.emit(&OrkEvent::Warning {
                code: "git_file_changed".into(),
                message: "the worktree's .git file had been changed by a command; ork put it back"
                    .into(),
            }),
            Ok(false) => {}
            Err(err) => self.events.emit(&OrkEvent::Warning {
                code: "git_file_changed".into(),
                message: format!("the worktree's .git file couldn't be put back: {err:#}"),
            }),
        }
        if let Err(err) = git.commit_all(&ctx.root, &message, &leave_out).await {
            self.events.emit(&OrkEvent::Warning {
                code: "commit_failed".into(),
                message: format!("{err:#}"),
            });
        }
        // In the repo, not the worktree.
        let repo_git = git.plain();
        let files_changed = repo_git
            .num_stat(store.root(), &job.base_sha, &job.branch)
            .await
            .unwrap_or_default();

        let failure = judge
            .as_ref()
            .and_then(|judge| judge.last.as_ref())
            .and_then(|run| run.failure.as_ref());
        let (status, reason) = match outcome.end {
            LoopEnd::Finished => match (failure, bad_answer) {
                (Some(failure), _) => (
                    JobStatus::FailedChecks,
                    Some(format!("{} exited {}", failure.cmd, failure.exit)),
                ),
                (None, Some(reason)) => (JobStatus::GaveUp, Some(reason)),
                (None, None) => (JobStatus::Passed, None),
            },
            LoopEnd::GaveUp => (JobStatus::GaveUp, outcome.reason.clone()),
            LoopEnd::Error => (JobStatus::Error, outcome.reason.clone()),
            LoopEnd::Waiting => (JobStatus::Waiting, outcome.reason.clone()),
        };
        // The revision after the critic's findings gave up: the kept draft is the one that's
        // kept, and the job still passes.
        let (status, reason, outcome) = if let Some((summary, questions)) = kept_outcome {
            let mut outcome = outcome;
            outcome.summary = Some(summary);
            outcome.open_questions = questions;
            outcome
                .open_questions
                .push("the plan wasn't changed after the second model's findings".to_string());
            (JobStatus::Passed, None, outcome)
        } else {
            (status, reason, outcome)
        };

        // Failed checks: were they failing before the grunt touched anything? The failing one was
        // already run on the base commit at its first failure; use what was remembered.
        let mut failing_before = Vec::new();
        let mut failing_alike = false;
        if status == JobStatus::FailedChecks
            && let Some(failure) = failure
            && let Some(Some(on_base)) = judge
                .as_ref()
                .and_then(|judge| judge.base.get(&failure.cmd))
        {
            failing_before.push(failure.cmd.clone());
            // Failing as it did on the base though the job changed files: the change made no
            // difference to it (an environment failure, say), and a stronger model's wouldn't
            // either. A job that changed nothing may just not have tried: it still climbs.
            failing_alike = !files_changed.is_empty()
                && judge
                    .as_ref()
                    .and_then(|judge| judge.last.as_ref())
                    .and_then(|run| {
                        run.results
                            .iter()
                            .rev()
                            .find(|r| r.cmd == failure.cmd && r.exit != 0)
                    })
                    .is_some_and(|here| crate::checks::alike(on_base, here));
        }

        let stats = counted.stats.lock().map(|s| s.clone()).unwrap_or_default();
        let readonly = order.mode == OrderMode::Readonly;
        // From when it started: time waiting in the queue isn't the job's.
        let started = job.started_at.unwrap_or(job.created_at);
        let seconds = (Utc::now() - started).num_milliseconds().max(0) as f64 / 1000.0;

        let report = Report {
            job: job.id.clone(),
            status,
            summary: match outcome.summary {
                // The plan is in its file: the report keeps the words around it.
                Some(summary) if order.answer == Some(Form::Plan) => {
                    crate::answer::split(&summary).0
                }
                // Places, findings and criticism are in the report: its summary is the words they
                // came with.
                Some(_)
                    if matches!(
                        order.answer,
                        Some(Form::Places | Form::Findings | Form::Criticism)
                    ) =>
                {
                    words
                }
                summary => summary.unwrap_or_default(),
            },
            files_changed,
            checks: judge
                .as_ref()
                .and_then(|judge| judge.last.as_ref())
                .map(|run| run.results.clone())
                .unwrap_or_default(),
            repairs_used: judge.as_ref().map_or(0, |judge| judge.repairs_used),
            turns: outcome.turns,
            // An answered job's report covers both runs: the turns and tokens go on in the loop,
            // the rest is added here.
            duration_s: ((seconds + earlier.as_ref().map_or(0.0, |r| r.duration_s)) * 10.0).round()
                / 10.0,
            tool_calls: stats.tools + earlier.as_ref().map_or(0, |r| r.tool_calls),
            failed_tool_calls: stats.tool_errors
                + earlier.as_ref().map_or(0, |r| r.failed_tool_calls),
            files_read: if readonly {
                stats.files_read
            } else {
                Vec::new()
            },
            failing_before,
            failing_alike,
            refused_writes: {
                let mut refused = earlier
                    .as_ref()
                    .map(|r| r.refused_writes.clone())
                    .unwrap_or_default();
                for path in ctx.guard.refused_writes() {
                    if !refused.contains(&path) {
                        refused.push(path);
                    }
                }
                refused
            },
            tokens: TokenCount {
                input: outcome.tokens_in,
                output: outcome.tokens_out,
            },
            model: self.model.model().to_string(),
            role: self.role_name.to_string(),
            cost: match (stats.total.cost, earlier.as_ref().and_then(|r| r.cost)) {
                (Some(now), Some(before)) => Some(now + before),
                (now, before) => now.or(before),
            },
            branch: job.branch.clone(),
            open_questions: outcome.open_questions.clone(),
            reason: reason.clone(),
            rechecked: false,
            verification: None,
            draft,
            places,
            findings,
            criticism,
            review: None,
        };
        store.write_report(&job.id, &report)?;
        // The escalation ladder: the next rung exists and is linked before this job's status is
        // final, so whoever sees this job end also sees where it went (`ork wait` follows it).
        if let Err(err) = crate::escalation::climb(
            store,
            job,
            order,
            &report,
            self.config,
            self.env,
            self.events,
        )
        .await
        {
            self.events.emit(&OrkEvent::Warning {
                code: "escalation_failed".into(),
                message: format!("couldn't start the next rung: {err:#}"),
            });
        }
        store.set_status(&job.id, status, reason)?;

        // A read-only job has nothing to apply: its answer is the report. The worktree and the
        // branch go now; the job's files (the report, the logs) stay.
        if readonly {
            let cleaned = async {
                let cache = crate::worktree::cargo_target(self.env, &worktree);
                crate::worktree::remove(&repo_git, store.root(), &worktree, &links, cache).await?;
                repo_git
                    .branch_delete(store.root(), &job.branch, true)
                    .await
            };
            if let Err(err) = cleaned.await {
                self.events.emit(&OrkEvent::Warning {
                    code: "cleanup_failed".into(),
                    message: format!("the read-only job's worktree stays: {err:#}"),
                });
            }
        }
        // What the job's commands could write stops being writable to them (Finish), each
        // failure said apart.
        for message in finish
            .map(crate::sandbox::Finish::close)
            .unwrap_or_default()
        {
            self.events.emit(&OrkEvent::Warning {
                code: "sandbox_cleanup_failed".into(),
                message,
            });
        }
        Ok(report)
    }
}

/// Drops every event: the baseline's check isn't part of the job's track.
struct Quiet;

impl EventSink for Quiet {
    fn emit(&self, _event: &OrkEvent) {}
}

/// Passes the events on, and adds them up.
struct Counted<'a> {
    inner: &'a dyn EventSink,
    stats: Mutex<JobStats>,
}

impl EventSink for Counted<'_> {
    fn emit(&self, event: &OrkEvent) {
        if let Ok(mut stats) = self.stats.lock() {
            stats.push(&EventLine {
                ts: None,
                event: event.clone(),
            });
        }
        self.inner.emit(event);
    }
}

/// Runs one check on the job's base commit, in a throwaway worktree (`.ork/baseline/<id>`), and
/// removes it afterwards. The same links as the job's, and its own build cache, so the check
/// finds what it found in the job's worktree.
struct BaseRun<'a> {
    git: Git,
    root: PathBuf,
    job_id: &'a str,
    base_sha: &'a str,
    config: &'a OrkConfig,
    policy: CommandPolicy,
    env: &'a Env,
    /// The job's sandbox: the base worktree's check runs in it too.
    sandbox: Option<crate::sandbox::Sandbox>,
}

impl BaseRun<'_> {
    /// `Some`: the check fails on the base too, and how; `None`: it passes there.
    async fn run(
        &self,
        cmd: &str,
        cancel: &CancellationToken,
    ) -> anyhow::Result<Option<CheckResult>> {
        let dir = self.root.join(".ork").join("baseline").join(self.job_id);
        self.git
            .worktree_add_detached(&self.root, &dir, self.base_sha)
            .await?;
        // The same links as the job's, so the check finds what it found there.
        let (base_links, _) = crate::worktree::make(&self.root, &dir, &self.config.worktree.link);
        // Its own build cache, not the job's: the base commit's build there would be newer than
        // the job's files, and a later check of the job would reuse it (#83).
        // The same cache its runner is given (this process, this env).
        let cache = crate::worktree::cargo_target(self.env, &dir);
        let run = async {
            let mut process = crate::worktree::job_runner(self.env, &dir, self.config);
            if let Some(sandbox) = &self.sandbox {
                let file = self
                    .root
                    .join(".ork")
                    .join("jobs")
                    .join(self.job_id)
                    .join("sandbox-base.json");
                process =
                    process.with_sandbox(sandbox.for_worktree(&dir, cache.as_deref(), &file)?);
            }
            let runner = CheckRunner::new(
                self.policy.clone(),
                process,
                Duration::from_secs(self.config.defaults.check_timeout_seconds),
            );
            runner
                .run(std::slice::from_ref(&cmd.to_string()), &dir, &Quiet, cancel)
                .await
        }
        .await;
        // Whatever came of the run, the base worktree goes; if it can't, nothing sandboxed may
        // still write it (Windows: back to medium).
        let removed =
            crate::worktree::remove(&self.git, &self.root, &dir, &base_links, cache.clone()).await;
        if removed.is_err() && self.sandbox.is_some() {
            crate::sandbox::unlabel(&dir, cache.as_deref());
        }
        let run = run?;
        Ok(if run.passed() {
            None
        } else {
            run.results.last().cloned()
        })
    }
}

/// The conversation to go on with: a draft that goes on in another draft's conversation
/// (`order.continues`), or a job that was answered (`ork answer` left its `answer` file), and the
/// report of the run that asked; the file is taken.
fn answered(
    store: &JobStore,
    order: &Order,
    id: &str,
) -> anyhow::Result<Option<(crate::grunt::Resume, Option<Report>)>> {
    if let Some(old) = &order.continues {
        let transcript = store.paths(old).transcript;
        if !transcript.exists() {
            anyhow::bail!("job {old}'s transcript is gone: there's no conversation to go on with");
        }
        let (messages, _) = Transcript::read(&transcript)?;
        let file = crate::draft::file_of(store, old);
        let plan = std::fs::read_to_string(store.root().join(&file))
            .with_context(|| format!("reading the draft, {file}"))?;
        let change = order.goal.trim();
        let text = format!(
            "Change the plan. What to change: {change}\n\nThe plan as it is now; someone may have \
             edited it since:\n```toml\n{plan}\n```\nLook up what you still need, then call finish \
             again with the whole plan as JSON."
        );
        let resume = crate::grunt::Resume {
            messages,
            text,
            turn: 0,
            tokens_in: 0,
            tokens_out: 0,
            cost: 0.0,
            carry: true,
        };
        return Ok(Some((resume, None)));
    }
    let path = store.paths(id).answer;
    let Ok(answer) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let (messages, turn) = Transcript::read(&store.paths(id).transcript)?;
    let report = store.load_report(id)?;
    let _ = std::fs::remove_file(&path);
    let resume = crate::grunt::Resume {
        messages,
        text: answer,
        turn,
        tokens_in: report.as_ref().map_or(0, |r| r.tokens.input),
        tokens_out: report.as_ref().map_or(0, |r| r.tokens.output),
        cost: report.as_ref().and_then(|r| r.cost).unwrap_or(0.0),
        carry: false,
    };
    Ok(Some((resume, report)))
}

/// What a draft was asked for, for its file's `notes`: the order's goal, and after an empty line
/// the notes from `--from` (everything between "What's decided:\n" and "\n\nThis stands." of its
/// context), or the whole context when it isn't from `--from`. Nothing when there's none.
fn asked(order: &Order, store: &JobStore) -> String {
    // A revised draft keeps the notes of the draft it goes on from, and the change goes last.
    if let Some(old) = &order.continues {
        let file = crate::draft::file_of(store, old);
        let before = std::fs::read_to_string(store.root().join(&file))
            .ok()
            .and_then(|text| {
                crate::plan_file::PlanFile::parse(&text, crate::plan_file::Format::Toml).ok()
            })
            .and_then(|file| file.notes().map(str::to_string))
            .unwrap_or_default();
        let before = before.trim();
        let change = order.goal.trim();
        return match (before.is_empty(), change.is_empty()) {
            (true, true) => String::new(),
            (true, false) => format!("Then: {change}"),
            (false, true) => before.to_string(),
            (false, false) => format!("{before}\nThen: {change}"),
        };
    }
    let notes = match order.context.as_deref() {
        Some(context) => match context
            .find("What's decided:\n")
            .and_then(|at| context[at + "What's decided:\n".len()..].split_once("\n\nThis stands."))
        {
            Some((notes, _)) => Some(notes),
            None => Some(context),
        },
        None => None,
    };
    match (order.goal.trim(), notes) {
        ("", None) => String::new(),
        ("", Some(notes)) => notes.trim().to_string(),
        (goal, None) => goal.to_string(),
        (goal, Some(notes)) => format!("{goal}\n\n{}", notes.trim()),
    }
}

/// The `on_finish` a job runs with: the checks' [`Judge`], or a form's [`FormJudge`] (a plan's
/// [`Drafter`], places' [`Finder`], findings' [`Reviewer`], criticism's [`Critic`]), chosen by
/// `order.answer`.
enum Handler<'a> {
    Checks(Box<Judge<'a>>),
    Plan(Box<PlanJudge<'a>>),
    Places(Box<FormJudge<Finder<'a>>>),
    Findings(Box<FormJudge<Reviewer>>),
    Criticism(Box<FormJudge<Critic>>),
}

/// What a handler leaves behind for the report.
#[derive(Default)]
struct Handed<'a> {
    judge: Option<Judge<'a>>,
    draft: Option<crate::draft::Draft>,
    places: Vec<crate::places::Place>,
    findings: Vec<crate::review::Finding>,
    criticism: Vec<crate::critic::DraftFinding>,
    /// The words that came with places, findings or criticism: the answer, or what was checked.
    words: String,
}

impl<'a> Handler<'a> {
    fn handed(self) -> Handed<'a> {
        match self {
            Handler::Checks(judge) => Handed {
                judge: Some(*judge),
                ..Default::default()
            },
            Handler::Plan(judge) => Handed {
                draft: judge.judge.form.last,
                ..Default::default()
            },
            Handler::Places(judge) => Handed {
                places: judge.form.places,
                words: judge.form.answer,
                ..Default::default()
            },
            Handler::Findings(judge) => Handed {
                findings: judge.form.findings,
                words: judge.form.checked,
                ..Default::default()
            },
            Handler::Criticism(judge) => Handed {
                criticism: judge.form.findings,
                words: judge.form.checked,
                ..Default::default()
            },
        }
    }

    /// Why the job gave up, when its last answer still had problems.
    fn failure(&self) -> Option<String> {
        match self {
            Handler::Checks(_) => None,
            Handler::Plan(judge) => judge.failure(),
            Handler::Places(judge) => judge.failure(),
            Handler::Findings(judge) => judge.failure(),
            Handler::Criticism(judge) => judge.failure(),
        }
    }
}

impl FinishHandler for Handler<'_> {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        match self {
            Handler::Checks(judge) => judge.on_finish(call).await,
            Handler::Plan(judge) => judge.on_finish(call).await,
            Handler::Places(judge) => judge.on_finish(call).await,
            Handler::Findings(judge) => judge.on_finish(call).await,
            Handler::Criticism(judge) => judge.on_finish(call).await,
        }
    }
}

/// The `on_finish` of a draft job: the [`Drafter`] judges the plan, and once a draft is valid a
/// second model checks it against the code (v0.9 T06). Findings go back once, in the same
/// conversation; a revision that never hands in a valid plan again falls back to the draft that
/// was valid, so a check never loses a draft.
struct PlanJudge<'a> {
    judge: FormJudge<Drafter<'a>>,
    order: Order,
    job: JobState,
    store: JobStore,
    git: Git,
    env: crate::env::Env,
    config: &'a OrkConfig,
    events: &'a dyn EventSink,
    cancel: CancellationToken,
    /// The critic has run (or been skipped) for this job.
    checked: bool,
    /// The findings went back once: the next valid draft is accepted as it is.
    after_critic: bool,
}

impl PlanJudge<'_> {
    fn failure(&self) -> Option<String> {
        self.judge.failure()
    }

    /// The draft that was valid when the critic ran, written back when the revision after its
    /// findings never hands in a valid plan again.
    fn restore_kept(&mut self) {
        self.judge.form.restore_kept();
    }

    /// The kept draft's summary and questions, for the report when the revision gave up.
    fn kept_outcome(&self) -> Option<(String, Vec<String>)> {
        self.judge
            .form
            .kept_summary
            .clone()
            .map(|summary| (summary, self.judge.form.kept_questions.clone()))
    }

    /// The critic's findings, or why there was no check. `Ok(None)`: no findings.
    async fn check(
        &mut self,
        plan_toml: &str,
    ) -> Result<Option<Vec<crate::critic::DraftFinding>>, String> {
        if self.order.critic == Some(false) {
            self.judge.form.checked = Some(crate::draft::Checked {
                job: String::new(),
                model: String::new(),
                findings: Vec::new(),
                unchecked: Some("--no-check".into()),
            });
            return Ok(None);
        }
        let role =
            crate::verify::pick_role(self.config, &self.env, None, &self.job, self.store.root())
                .await;
        let client = match crate::model::ModelClient::for_role(self.config, &role, &self.env) {
            Ok((client, _)) => client,
            Err(err) => {
                self.judge.form.checked = Some(crate::draft::Checked {
                    job: String::new(),
                    model: String::new(),
                    findings: Vec::new(),
                    unchecked: Some(format!("couldn't pick a critic: {err:#}")),
                });
                return Err(format!("couldn't pick a critic: {err:#}"));
            }
        };
        if client.model() == self.job.model.as_deref().unwrap_or_default() {
            self.judge.form.checked = Some(crate::draft::Checked {
                job: String::new(),
                model: client.model().to_string(),
                findings: Vec::new(),
                unchecked: Some("no other model in the pool".into()),
            });
            return Ok(None);
        }
        let mut order = crate::critic::critic_order(plan_toml, &role);
        order.max_cost = self.order.max_cost;
        let critic = match self.store.create_on(
            &order,
            &self.job.base_sha,
            crate::jobs::Base::Head,
            None,
            Some((client.model(), client.server_name())),
        ) {
            Ok(critic) => critic,
            Err(err) => {
                self.judge.form.checked = Some(crate::draft::Checked {
                    job: String::new(),
                    model: client.model().to_string(),
                    findings: Vec::new(),
                    unchecked: Some(format!("couldn't start the critic: {err:#}")),
                });
                return Err(format!("couldn't start the critic: {err:#}"));
            }
        };
        let worktree = self.store.worktree_path(&critic.id);
        if let Err(err) = self
            .git
            .worktree_add(
                self.store.root(),
                &worktree,
                &critic.branch,
                &self.job.base_sha,
            )
            .await
        {
            let _ = self
                .store
                .set_status(&critic.id, JobStatus::Error, Some(format!("{err:#}")));
            self.judge.form.checked = Some(crate::draft::Checked {
                job: critic.id.clone(),
                model: client.model().to_string(),
                findings: Vec::new(),
                unchecked: Some(format!("couldn't start the critic: {err:#}")),
            });
            return Err(format!("couldn't start the critic: {err:#}"));
        }
        let file = crate::events::FileSink::new(self.store.paths(&critic.id).events);
        file.emit(&OrkEvent::Start {
            command: "run".into(),
            job: Some(critic.id.clone()),
            branch: Some(critic.branch.clone()),
            worktree: Some(critic.worktree.clone()),
            role: Some(role.clone()),
            model: Some(client.model().into()),
            server: Some(client.server_name().into()),
            base: Some("head".into()),
        });
        if let Err(err) = crate::work::start_worker(&self.store, &critic.id, &self.env) {
            self.judge.form.checked = Some(crate::draft::Checked {
                job: critic.id.clone(),
                model: client.model().to_string(),
                findings: Vec::new(),
                unchecked: Some(format!("couldn't start the critic: {err:#}")),
            });
            return Err(format!("couldn't start the critic: {err:#}"));
        }
        let state = match crate::critic::wait_for(&self.store, &critic.id, &self.cancel).await {
            Ok(state) => state,
            Err(err) => {
                self.judge.form.checked = Some(crate::draft::Checked {
                    job: critic.id.clone(),
                    model: client.model().to_string(),
                    findings: Vec::new(),
                    unchecked: Some(format!("the second model {err:#}")),
                });
                return Err(format!("the critic didn't finish: {err:#}"));
            }
        };
        if state.status != JobStatus::Passed {
            let why = format!(
                "the second model {}: {}",
                state.status.as_str(),
                state.reason.as_deref().unwrap_or("no reason")
            );
            self.judge.form.checked = Some(crate::draft::Checked {
                job: critic.id.clone(),
                model: client.model().to_string(),
                findings: Vec::new(),
                unchecked: Some(why.clone()),
            });
            return Err(why);
        }
        let report = self.store.load_report(&critic.id).ok().flatten();
        let findings = report
            .as_ref()
            .map(|r| r.criticism.clone())
            .unwrap_or_default();
        self.judge.form.checked = Some(crate::draft::Checked {
            job: critic.id.clone(),
            model: client.model().to_string(),
            findings: findings.clone(),
            unchecked: None,
        });
        self.events.emit(&OrkEvent::DraftCheck {
            job: self.job.id.clone(),
            critic: critic.id,
            findings: findings.len(),
        });
        Ok(if findings.is_empty() {
            None
        } else {
            Some(findings)
        })
    }
}

impl FinishHandler for PlanJudge<'_> {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        let verdict = self.judge.on_finish(call.clone()).await;
        if !matches!(verdict, FinishVerdict::Accept) || self.checked || self.after_critic {
            return verdict;
        }
        self.checked = true;
        let Some(draft) = self.judge.form.last.clone() else {
            return verdict;
        };
        let Some(file) = draft.file else {
            return verdict;
        };
        let Ok(plan_toml) = std::fs::read_to_string(self.store.root().join(&file)) else {
            return verdict;
        };
        let (_, given) = crate::answer::split(&call.summary);
        self.judge.form.kept = given;
        self.judge.form.kept_summary = Some(call.summary.clone());
        self.judge.form.kept_questions = call.open_questions.clone();
        let checked = self.check(&plan_toml).await;
        // `last` was made before the check ran: put the check into it, or a draft accepted at
        // once has no trace of it.
        if let Some(last) = &mut self.judge.form.last {
            last.checked = self.judge.form.checked.clone();
        }
        match checked {
            Ok(Some(findings)) => {
                self.after_critic = true;
                self.judge.tries = 0;
                let mut message =
                    "The plan is valid. A second model read it against the code and says:\n"
                        .to_string();
                for (i, finding) in findings.iter().enumerate() {
                    message.push_str(&format!(
                        "{}. order {}: {}\n   fix: {}\n",
                        i + 1,
                        finding.order,
                        finding.what,
                        finding.fix
                    ));
                }
                message.push_str(
                    "Fix the ones that are right. Leave the ones that aren't, and say in the summary which and why. Then call finish again with the whole plan.",
                );
                FinishVerdict::RejectWithExtra(message, 10)
            }
            Ok(None) => verdict,
            Err(why) => {
                self.events.emit(&OrkEvent::Warning {
                    code: "draft_unchecked".into(),
                    message: format!("the draft wasn't checked: {why}"),
                });
                verdict
            }
        }
    }
}

/// The `on_finish` that runs the checks. Passing checks accept; failing ones reject with their
/// output while repairs are left, which is all a repair turn is: a rejected `finish`. With no
/// repairs left it accepts, and the failure goes into the report.
struct Judge<'a> {
    checks: &'a [String],
    runner: CheckRunner,
    root: PathBuf,
    events: &'a dyn EventSink,
    cancel: CancellationToken,
    max_repairs: u32,
    repairs_used: u32,
    /// The latest round of checks.
    last: Option<CheckRun>,
    /// What the base-commit run found, per command: how it fails there too (`None`: it passes).
    /// A command is run on the base at most once per job.
    base: HashMap<String, Option<CheckResult>>,
    base_run: BaseRun<'a>,
}

impl FinishHandler for Judge<'_> {
    async fn on_finish(&mut self, _call: FinishCall) -> FinishVerdict {
        // A readonly investigation without checks: its answer is the summary.
        if self.checks.is_empty() {
            return FinishVerdict::Accept;
        }
        let run = match self
            .runner
            .run(self.checks, &self.root, self.events, &self.cancel)
            .await
        {
            Ok(run) => run,
            // Cancelled: the loop sees the token and ends the run itself.
            Err(_) => return FinishVerdict::Accept,
        };
        // The first time a command fails: run it on the base commit, right then, so a broken check
        // shows at once. It's run at most once per job, and the result is remembered for the
        // report.
        let fails_on_base = if let Some(failure) = run.failure.as_ref() {
            if let Some(found) = self.base.get(&failure.cmd) {
                Some(found.is_some())
            } else {
                let found = match self.base_run.run(&failure.cmd, &self.cancel).await {
                    Ok(found) => found,
                    Err(err) => {
                        self.events.emit(&OrkEvent::Warning {
                            code: "baseline_failed".into(),
                            message: format!("couldn't run the check on the base commit: {err:#}"),
                        });
                        None
                    }
                };
                let fails = found.is_some();
                self.base.insert(failure.cmd.clone(), found);
                if fails {
                    self.events.emit(&OrkEvent::Warning {
                        code: "already_failing".into(),
                        message: format!(
                            "`{}` fails on the base commit too: the grunt didn't break it",
                            failure.cmd
                        ),
                    });
                }
                Some(fails)
            }
        } else {
            None
        };
        let verdict = match &run.failure {
            None => FinishVerdict::Accept,
            Some(failure) if self.repairs_used < self.max_repairs => {
                self.repairs_used += 1;
                self.events.emit(&OrkEvent::Repair {
                    attempt: self.repairs_used,
                });
                let mut message = format!(
                    "Checks failed. {} exited {}:\n{}\nFix the problem, then call finish again.",
                    failure.cmd, failure.exit, failure.output
                );
                if fails_on_base == Some(true) {
                    message.push_str(&format!("\n\n{FAILS_ON_BASE}"));
                }
                FinishVerdict::Reject(message)
            }
            Some(_) => FinishVerdict::Accept,
        };
        self.last = Some(run);
        verdict
    }
}

/// The goal's first line, for the commit message (at most 72 characters).
fn first_line(goal: &str) -> String {
    let line = goal.lines().next().unwrap_or_default().trim();
    text::ellipsize(line, 72)
}
