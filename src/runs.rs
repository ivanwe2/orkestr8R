//! One order, start to finish: the grunt loop in the job's worktree, the checks on every
//! `finish`, a commit of whatever came of it, and the report.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use chrono::Utc;
use tokio_util::sync::CancellationToken;

use crate::answer::FormJudge;
use crate::checks::{CheckRun, CheckRunner};
use crate::config::{OrkConfig, RoleConfig};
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
        // A draft (v0.7), places or findings (v0.9): the same loop, but its `finish` hands in an
        // answer in a set form, judged by its form.
        let mut handler = match order.answer {
            Some(Form::Plan) => Handler::Plan(Box::new(FormJudge::new(Drafter {
                job: &job.id,
                repo: store.root(),
                worktree: &ctx.root,
                policy: ctx.policy.clone(),
                config: self.config,
                env: ctx.runner.env(),
                events,
                last: None,
            }))),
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
            None => Handler::Checks(Box::new(judge)),
        };
        let mut grunt = GruntLoop::new(self.model, tools, events, transcript, settings);
        // Answered (`ork answer`): the conversation goes on from its transcript.
        let earlier = answered(store, &job.id)?;
        if let Some((resume, _)) = &earlier {
            grunt = grunt.with_resume(resume.clone());
        }
        let earlier = earlier.and_then(|(_, report)| report);
        let outcome = grunt.run(order, &ctx, &mut handler).await;
        let bad_answer = handler.failure();
        let Handed {
            judge,
            draft,
            places,
            findings,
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
                // Places and findings are in the report: its summary is the words they came with.
                Some(_) if matches!(order.answer, Some(Form::Places | Form::Findings)) => words,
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

/// The conversation to go on with when the job was answered (`ork answer` left its `answer`
/// file), and the report of the run that asked; the file is taken.
fn answered(
    store: &JobStore,
    id: &str,
) -> anyhow::Result<Option<(crate::grunt::Resume, Option<Report>)>> {
    let path = store.paths(id).answer;
    let Ok(answer) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let (messages, turn) = Transcript::read(&store.paths(id).transcript)?;
    let report = store.load_report(id)?;
    let _ = std::fs::remove_file(&path);
    let resume = crate::grunt::Resume {
        messages,
        answer,
        turn,
        tokens_in: report.as_ref().map_or(0, |r| r.tokens.input),
        tokens_out: report.as_ref().map_or(0, |r| r.tokens.output),
        cost: report.as_ref().and_then(|r| r.cost).unwrap_or(0.0),
    };
    Ok(Some((resume, report)))
}

/// The `on_finish` a job runs with: the checks' [`Judge`], or a form's [`FormJudge`] (a plan's
/// [`Drafter`], places' [`Finder`], findings' [`Reviewer`]), chosen by `order.answer`.
enum Handler<'a> {
    Checks(Box<Judge<'a>>),
    Plan(Box<FormJudge<Drafter<'a>>>),
    Places(Box<FormJudge<Finder<'a>>>),
    Findings(Box<FormJudge<Reviewer>>),
}

/// What a handler leaves behind for the report.
#[derive(Default)]
struct Handed<'a> {
    judge: Option<Judge<'a>>,
    draft: Option<crate::draft::Draft>,
    places: Vec<crate::places::Place>,
    findings: Vec<crate::review::Finding>,
    /// The words that came with places or findings: the answer, or what was checked.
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
                draft: judge.form.last,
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
        }
    }

    /// Why the job gave up, when its last answer still had problems.
    fn failure(&self) -> Option<String> {
        match self {
            Handler::Checks(_) => None,
            Handler::Plan(judge) => judge.failure(),
            Handler::Places(judge) => judge.failure(),
            Handler::Findings(judge) => judge.failure(),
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
