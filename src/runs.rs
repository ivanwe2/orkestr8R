//! One order, start to finish: the grunt loop in the job's worktree, the checks on every
//! `finish`, a commit of whatever came of it, and the report.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::Context;
use chrono::Utc;
use tokio_util::sync::CancellationToken;

use crate::answer::{AnswerForm, FormJudge};
use crate::checks::{CheckFailure, CheckRun, CheckRunner};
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
use crate::mistakes;
use crate::model::ModelClient;
use crate::orders::{CheckResult, Form, JobStatus, Order, OrderMode, Report, TokenCount};
use crate::places::Finder;
use crate::process::CommandPolicy;
use crate::review::Reviewer;
use crate::stats::JobStats;
use crate::text;
use crate::tools::guard::outside_scope;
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
    /// What the role's model costs per token, for a job with a budget on OpenRouter; its price list is asked
    /// for once a day.
    async fn token_price(&self, settings: &LoopSettings) -> Option<crate::openrouter::TokenPrice> {
        settings.cost_budget?;
        let server = self.config.servers.get(&self.role.server)?;
        if !crate::openrouter::is_openrouter(&server.url) {
            return None;
        }
        let loaded = crate::openrouter::Catalog::load(self.env, self.config, false).await;
        loaded.catalog.token_price(&self.role.model)
    }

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
        ctx.base = job.base_sha.clone();
        // Git in the worktree goes by git's own record of it, never by its `.git` file, which
        // the job's commands can write (Git::in_job).
        ctx.job_git = Some(
            Git::new(ctx.runner.clone())
                .in_job(store.root(), &worktree)
                .await?,
        );
        // The sandbox (v0.5): the model's commands and the checks go through its helper.
        let sandbox = if order.only_reads_code() {
            None // no command of the model's runs, so there's nothing to contain (and no container to wait for)
        } else {
            crate::sandbox::prepare(
                self.config,
                self.env,
                store.root(),
                &worktree,
                &store.paths(&job.id).dir,
            )?
        };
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
        let message = format!("ork({}): {}", job.id, first_line(&order.goal));
        // A second handle for the checks run once, after a give-up at a limit (below): the judge's
        // copy is moved into the handler, and that run is not a repair turn.
        let at_limit_runner = checks.clone();
        let judge = Judge {
            checks: &order.checks,
            runner: checks,
            root: ctx.root.clone(),
            events,
            cancel: cancel.clone(),
            guard: ctx.guard.clone(),
            elsewhere: Vec::new(),
            max_repairs: order
                .max_repairs
                .unwrap_or(self.config.defaults.max_repairs),
            repairs_used: 0,
            last: None,
            unrun: None,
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
            covers: &order.covers,
            covered: None,
            kept: None,
            git: ctx.git(),
            message: message.clone(),
            leave_out: leave_out.clone(),
        };

        let mut judge = judge;
        if order.mode == OrderMode::Write && order.answer.is_none() && !order.checks.is_empty() {
            self.first_job(store, job, order, &mut judge, &ctx.git(), &links)
                .await?;
        }

        let mut settings = LoopSettings::new(order, self.config, self.role);
        settings.price = self.token_price(&settings).await;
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
                    reminder: None,
                    whole: plan_before(order, store),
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
            Some(Form::Proof) => {
                // The order the code was made for is in the context. The goal has the finding: a
                // reviewer's own words quoted back would prove anything.
                let order_text = order.context.clone().unwrap_or_default();
                Handler::Proof(Box::new(ProofJudge {
                    judge,
                    prover: crate::prove::Prover::new(ctx.guard.clone(), order_text),
                    words: String::new(),
                }))
            }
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
        let mut outcome = grunt.run(order, &ctx, &mut handler).await;
        // Nothing of the job's runs any more when ork, which isn't in the sandbox, works in its folder.
        ctx.runner
            .settled()
            .await
            .context("the job's folder is left as it is")?;
        // It passed, was sent back for better tests, and that came to nothing: what passed is the work.
        if let Handler::Checks(judge) = &mut handler
            && let Some(kept) = judge.better_before(outcome.end, outcome.reason.as_deref())
        {
            ctx.git().undo_all(&ctx.root, &kept.sha, &links).await?;
            self.events.emit(&OrkEvent::Warning {
                code: "covers_kept".into(),
                message:
                    "better tests didn't work out: the work is as it was when its checks passed"
                        .into(),
            });
            judge.last = Some(kept.run);
            judge.unrun = None;
            judge.elsewhere.clear();
            outcome.end = LoopEnd::Finished;
            outcome.reason = None;
            outcome.summary = Some(kept.call.summary);
            outcome.open_questions = kept.call.open_questions;
        }
        // The findings went back and no valid plan came after them, whatever stopped it (three bad
        // tries, no turns or money left): the draft that was valid when the critic ran is kept.
        let mut kept_outcome = None;
        if let Handler::Plan(judge) = &mut handler
            && judge.after_critic
            && outcome.reason.as_deref() != Some("cancelled")
            && (outcome.end != LoopEnd::Finished || !judge.judge.problems.is_empty())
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
            proof,
        } = handler.handed();

        // Whatever came of it, keep it on the job branch, so failed work can be inspected too.
        let git = ctx.git();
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

        // Gave up at a limit with changes behind: run the checks once on what it left, so the
        // report says whether the work is usable. Not a repair turn (no `finish` was rejected),
        // and the status stays GaveUp either way.
        let mut at_limit: Option<CheckRun> = None;
        if outcome.end == LoopEnd::GaveUp
            && at_limit_reason(outcome.reason.as_deref())
            && !files_changed.is_empty()
            && !order.checks.is_empty()
            // A proof's checks are to fail: passing, they'd say nothing about it.
            && order.answer.is_none()
            && let Ok(run) = at_limit_runner
                .run(&order.checks, &ctx.root, events, &cancel)
                .await
        {
            at_limit = Some(run);
        }

        // A proof job that answered has done its work, whichever way: its failing check is what it
        // was asked for, and no fault of the model's.
        let failure = judge
            .as_ref()
            .filter(|_| proof.is_none())
            .and_then(|judge| judge.last.as_ref())
            .and_then(|run| run.failure.as_ref());
        let unjudged = judge
            .as_ref()
            .filter(|_| proof.is_none())
            .and_then(Judge::unjudged);
        let (status, reason) = match outcome.end {
            LoopEnd::Finished => match (failure, bad_answer, unjudged) {
                // Before all else: a job passes by its checks, not because nothing speaks against it.
                (_, _, Some(why)) => (JobStatus::Error, Some(why)),
                (Some(failure), _, _) => (
                    JobStatus::FailedChecks,
                    Some(format!("{} exited {}", failure.cmd, failure.exit)),
                ),
                (None, Some(reason), _) => (JobStatus::GaveUp, Some(reason)),
                (None, None, None) => (JobStatus::Passed, None),
            },
            LoopEnd::GaveUp => (JobStatus::GaveUp, outcome.reason.clone()),
            LoopEnd::Error => (JobStatus::Error, outcome.reason.clone()),
            LoopEnd::Waiting => (JobStatus::Waiting, outcome.reason.clone()),
        };
        // Nothing that this order may write could have helped: the reason says what could.
        let elsewhere = judge.as_ref().map(|judge| judge.elsewhere.join(", "));
        let reason = match (reason, elsewhere) {
            (Some(reason), Some(files))
                if status == JobStatus::FailedChecks && !files.is_empty() =>
            {
                Some(format!(
                    "{reason}: every error is in files the order may not write: {files}"
                ))
            }
            (reason, _) => reason,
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

        let summary = match outcome.summary {
            // The plan is in its file: the report keeps the words around it.
            Some(summary) if order.answer == Some(Form::Plan) => crate::answer::split(&summary).0,
            // Places, findings and criticism are in the report: its summary is the words they
            // came with.
            Some(_)
                if matches!(
                    order.answer,
                    Some(Form::Places | Form::Findings | Form::Criticism | Form::Proof)
                ) =>
            {
                words
            }
            summary => summary.unwrap_or_default(),
        };
        let summary_unbacked = if order.mode == OrderMode::Write {
            let changed: Vec<String> = files_changed.iter().map(|file| file.path.clone()).collect();
            crate::claims::unbacked(&summary, &order.write_scope, &changed)
        } else {
            Vec::new()
        };
        let report = Report {
            job: job.id.clone(),
            status,
            summary,
            summary_unbacked,
            covers: judge
                .as_ref()
                .and_then(|judge| judge.covered.as_ref())
                .map(|covered| covered.tally.covers()),
            outside_scope: outside_scope(&order.write_scope, &files_changed),
            files_changed,
            checks: at_limit
                .as_ref()
                .map(|run| run.results.clone())
                .or_else(|| {
                    judge
                        .as_ref()
                        .and_then(|judge| judge.last.as_ref())
                        .map(|run| run.results.clone())
                })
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
            checks_pass: at_limit.as_ref().is_some_and(CheckRun::passed),
            verification: None,
            draft,
            places,
            findings,
            criticism,
            review: None,
            proof,
        };
        store.write_report(&job.id, &report)?;
        crate::ready::note_job(store.root(), self.config, &report.checks);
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

impl RunService<'_> {
    /// A repo where no check is known to have passed in a job's folder: the order's checks, then the project's own tests, on
    /// the code as it is, until one passes. None does: the job ends here, and nobody has paid for work that can't be
    /// checked. Only once, by one of the jobs that begin together (src/ready.rs), and not where ork knows no tests of the
    /// project: an order's own check is often about something that isn't there yet.
    async fn first_job(
        &self,
        store: &JobStore,
        job: &JobState,
        order: &Order,
        judge: &mut Judge<'_>,
        git: &Git,
        links: &[crate::worktree::Link],
    ) -> anyhow::Result<()> {
        use crate::ready::{self, Next, Tried};
        use crate::sandbox::trial::{self, Here};
        let root = store.root();
        let began = chrono::Utc::now();
        let next = || {
            let before = || store.list().unwrap_or_default();
            let can_build = trial::build_allowed(root, self.config)
                .is_some_and(|build| !order.checks.contains(&build));
            let beside = |tried: &Tried| ready::beside(tried, job, began, before);
            ready::next(
                &ready::state(root, self.config),
                &order.checks,
                beside,
                can_build,
            )
        };
        if next() == Next::Go || ready::from_old_jobs(root, self.config) {
            return Ok(());
        }
        let tests = trial::checks_of(root, self.config, self.env);
        let Some(test) = tests.first() else {
            return Ok(());
        };
        // Work that's there already (a job that goes on after an answer) isn't touched.
        let linked = |path: &String| crate::worktree::under_a_link(path, links);
        if !git.dirty_paths(&judge.root).await?.iter().all(linked) {
            return Ok(());
        }
        // That a linter passes says nothing about whether tests can run here.
        let mut checks = order.checks.clone();
        checks.retain(|check| trial::is_test(check));
        if !checks.contains(test) {
            checks.push(test.clone());
        }
        // Twelve orders of one plan ran a suite of three minutes twelve times, all at once.
        let _alone = ready::alone(root, &judge.cancel).await;
        match next() {
            Next::Go => return Ok(()),
            Next::GoOn(before) => {
                self.events.emit(&OrkEvent::Warning {
                    code: "unproven".into(),
                    message: format!(
                        "`{}` failed in a job's folder on the code as it was; going on, as asked",
                        before.check
                    ),
                });
                return Ok(());
            }
            Next::Stop(just_now) => match &just_now.after {
                Some(build) => anyhow::bail!(ready::needs_a_build(&just_now.check, build)),
                None => anyhow::bail!(self.no_test_passes(root, order, &just_now.result())),
            },
            Next::Try => {}
        }
        self.events.emit(&OrkEvent::Warning {
            code: "first_job".into(),
            message: format!(
                "no check has passed in a job's folder here yet, so before a model is asked, on the code as it is: {}",
                checks.join(", ")
            ),
        });
        let build = trial::build_allowed(root, self.config);
        let mut last = None;
        for check in checks {
            let process = judge.runner.process().clone();
            let at = &judge.root;
            let mut here =
                trial::try_one(root, self.config, process, &check, at, &judge.cancel).await?;
            // The order builds the project before this one: then what counts is how it does after that.
            let mut before = order.checks.iter().take_while(|other| **other != check);
            let built_first = before.any(|other| Some(other) == build.as_ref());
            if built_first && let Some(again) = here.again.take() {
                here.result = again;
            }
            let passed = here.result.exit == 0;
            // The same as on the base commit: this is what's there.
            if here.after.is_none() || built_first {
                let failed = (!passed).then(|| here.result.clone());
                judge.base.insert(check, failed);
            }
            // A check of the order's that doesn't end won't after a change either.
            let hangs = order.checks.contains(&here.result.cmd) && trial::timed_out(&here.result);
            last = Some(here);
            if passed || hangs {
                break;
            }
        }
        // What the tests wrote over isn't the job's work.
        git.undo_all(&judge.root, "HEAD", links).await?;
        let Some(Here {
            result: last,
            after,
            built,
            ..
        }) = last
        else {
            return Ok(());
        };
        let mut tried = Tried::new(self.config, &last);
        tried.built = built;
        if let Some(build) = after.filter(|build| !order.checks.contains(build)) {
            // It would fail whatever the model writes, and pass on an old build if ork built it once.
            tried.passed = false;
            tried.after = Some(build.clone());
            ready::note(root, tried)?;
            anyhow::bail!(ready::needs_a_build(&last.cmd, &build));
        }
        let its_own = order.checks.contains(&last.cmd);
        // All the project's tests may take longer than one check should: that says nothing about the order.
        if tried.passed || (trial::timed_out(&last) && !its_own) {
            return ready::note(root, tried);
        }
        if let Some(few) = tried.a_few_red().filter(|_| !its_own) {
            self.events.emit(&OrkEvent::Warning {
                code: "partly_red".into(),
                message: format!(
                    "{few} tests that `{}` runs fail in a job's folder on the code as it is, so they aren't this \
                     order's; going on.{}",
                    last.cmd,
                    trial::build_not_allowed(root, self.config)
                        .map(|build| format!(" {}", ready::if_built(&last.cmd, &build)))
                        .unwrap_or_default()
                ),
            });
            return ready::note(root, tried);
        }
        tried.stopped = true;
        tried.not_the_projects = last.cmd != *test;
        tried.plan = job.plan.clone();
        ready::note(root, tried)?;
        anyhow::bail!(self.no_test_passes(root, order, &last))
    }

    /// Why a job of `order` ended before a model was asked.
    fn no_test_passes(&self, root: &Path, order: &Order, last: &CheckResult) -> String {
        let build = crate::sandbox::trial::build_not_allowed(root, self.config);
        let build = build.filter(|build| !order.checks.contains(build));
        crate::ready::stopped(last, self.config, build.as_deref())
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

/// Makes what runs checks in a folder, with a timeout of its own or the config's.
type MakesRunner<'a> = dyn Fn(Option<Duration>) -> CheckRunner + Sync + 'a;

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
    /// `Some`: the check fails on the base too, and how; `None`: it passes there. What `checks`, the order's, build before it
    /// is built there as well: without that, tests that need it fail there whatever the model did.
    async fn run(
        &self,
        cmd: &str,
        checks: &[String],
        cancel: &CancellationToken,
    ) -> anyhow::Result<Option<CheckResult>> {
        let before = checks.iter().take_while(|check| *check != cmd);
        let builds = before.filter(|check| crate::sandbox::trial::is_build(check));
        let run = self
            .in_a_folder(self.base_sha, cancel, async |dir, runner| {
                let runner = runner(None);
                for build in builds {
                    let build = std::slice::from_ref(build);
                    runner.run(build, dir, &Quiet, cancel).await?;
                }
                runner.run(&[cmd.to_string()], dir, &Quiet, cancel).await
            })
            .await?;
        Ok(if run.passed() {
            None
        } else {
            run.results.last().cloned()
        })
    }

    /// `work` in a throwaway worktree of `sha`, made as the job's was. It gets the folder, and what makes a runner for checks
    /// there, with a timeout of its own or the config's.
    async fn in_a_folder<T>(
        &self,
        sha: &str,
        cancel: &CancellationToken,
        work: impl AsyncFnOnce(&Path, &MakesRunner) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let throwaway = crate::worktree::Throwaway::of(&self.root, self.job_id, self.env)?;
        let dir = throwaway.dir.clone();
        throwaway.clear(&self.git, &self.root).await?;
        self.git
            .worktree_add_detached(&self.root, &dir, sha)
            .await?;
        // The same links as the job's, so the check finds what it found there.
        let (base_links, _) = crate::worktree::make(&self.root, &dir, &self.config.worktree.link);
        // Its own build cache, not the job's: the base commit's build there would be newer than
        // the job's files, and a later check of the job would reuse it (#83).
        // The same cache its runner is given (this process, this env).
        let cache = throwaway.cache.clone();
        let job_dir = self.root.join(".ork").join("jobs").join(self.job_id);
        let run = async {
            // What the job's folder needed first, this one needs too.
            crate::work::set_up(
                &self.root,
                &dir,
                &job_dir,
                self.config,
                self.env,
                &Quiet,
                cancel,
            )
            .await?;
            let mut process = crate::worktree::job_runner(self.env, &dir, self.config);
            if let Some(sandbox) = &self.sandbox {
                let file = job_dir.join("sandbox-base.json");
                process =
                    process.with_sandbox(sandbox.for_worktree(&dir, cache.as_deref(), &file)?);
            }
            let usual = Duration::from_secs(self.config.defaults.check_timeout_seconds);
            let runner = |timeout: Option<Duration>| {
                let timeout = timeout.unwrap_or(usual).min(usual);
                CheckRunner::new(self.policy.clone(), process.clone(), timeout)
            };
            work(&dir, &runner).await
        }
        .await;
        // Whatever came of the run, the base worktree goes; if it can't, nothing sandboxed may
        // still write it (Windows: back to medium).
        let removed =
            crate::worktree::remove(&self.git, &self.root, &dir, &base_links, cache.clone()).await;
        if removed.is_err() && self.sandbox.is_some() {
            crate::sandbox::unlabel(&dir, cache.as_deref());
        }
        run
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
             edited it since ({file}):\n```\n{plan}\n```\nLook up what you still need, then {}.",
            crate::draft::HOW_TO_CHANGE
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

/// The plan a revised draft goes on from, as it stands in its file now: what its `changes` are laid over. Its
/// notes stay out, they're put in when it's written.
fn plan_before(order: &Order, store: &JobStore) -> Option<serde_json::Value> {
    let file = crate::draft::file_of(store, order.continues.as_ref()?);
    let text = std::fs::read_to_string(store.root().join(&file)).ok()?;
    let format = crate::plan_file::Format::of(std::path::Path::new(&file), &text);
    let mut plan = crate::plan_file::PlanFile::parse(&text, format)
        .ok()?
        .to_json();
    plan.as_object_mut()?.remove("notes");
    Some(plan)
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
                let format = crate::plan_file::Format::of(std::path::Path::new(&file), &text);
                crate::plan_file::PlanFile::parse(&text, format).ok()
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
    let context = order
        .context
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    let notes = context.map(|context| crate::draft::notes_in(context).unwrap_or(context));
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
    Proof(Box<ProofJudge<'a>>),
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
    proof: Option<crate::prove::Proof>,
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
            Handler::Proof(judge) => Handed {
                judge: Some(judge.judge),
                proof: judge.prover.proof(),
                words: judge.words,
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
            Handler::Proof(judge) => judge.failure(),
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
            Handler::Proof(judge) => judge.on_finish(call).await,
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

    /// Has a second model read the plan against the code. What came of it is in `form.checked`.
    async fn check(&mut self, plan_toml: &str) {
        let mut checked = crate::draft::Checked::default();
        if let Err(why) = self.run_critics(plan_toml, &mut checked).await {
            checked.unchecked = Some(why);
        }
        self.judge.form.checked = Some(checked);
    }

    /// Has the plan read, by several side by side where the model's server takes them (src/critic.rs), and waits
    /// for them. `Err`: why there's no answer at all, for people.
    async fn run_critics(
        &self,
        plan_toml: &str,
        checked: &mut crate::draft::Checked,
    ) -> Result<(), String> {
        if self.order.critic == Some(false) {
            return Err("--no-check".into());
        }
        let root = self.store.root();
        let named = self.order.critic_role.as_deref();
        let role = crate::verify::pick_role(self.config, &self.env, named, &self.job, root).await;
        let client = crate::model::ModelClient::for_role(self.config, &role, &self.env)
            .map_err(|err| format!("no second model: {err:#}"))?
            .0;
        checked.model = client.model().to_string();
        if named.is_none() && self.job.model.as_deref() == Some(client.model()) {
            return Err("no other model in the pool".into());
        }
        let budget = (self.order.max_cost).or_else(|| self.config.roles.get(&role)?.max_cost);
        let readers = self.readers(client.server_name(), budget);
        let parts = crate::critic::parts(&crate::critic::ids_of(plan_toml), readers);
        let here = self.store.worktree_path(&self.job.id);
        let mut started = Vec::new();
        for part in &parts {
            let files = crate::critic::files_of(plan_toml, part, |path| {
                let meta = here.join(path).metadata().ok()?;
                meta.is_file().then_some(meta.len())
            });
            let order = Order {
                max_cost: budget.map(|budget| budget / parts.len() as f64),
                ..crate::critic::critic_order(plan_toml, &role, part, files)
            };
            started.push(self.start_critic(&order, &client).await);
        }
        let ids: Vec<String> = started.iter().flatten().cloned().collect();
        checked.job = ids.first().cloned().unwrap_or_default();
        let answers = started.into_iter().map(|started| async {
            match started {
                Ok(id) => self.answer_of(&id).await,
                Err(why) => Err(why),
            }
        });
        let answers = futures::future::join_all(answers).await;
        if parts.len() > 1 {
            checked.jobs = ids;
        }
        let mut answered = false;
        for (part, answer) in parts.iter().zip(answers) {
            match answer {
                Ok((id, findings)) => {
                    if !answered {
                        checked.job = id;
                    }
                    answered = true;
                    checked.findings.extend(findings);
                }
                // The only reader, or the last hope: why is the whole story.
                Err(why) if parts.len() == 1 => return Err(why),
                Err(why) => checked.missed.push(format!("{}: {why}", part.name())),
            }
        }
        if !answered {
            return Err(std::mem::take(&mut checked.missed).join("; "));
        }
        Ok(())
    }

    /// How many may read the draft at once: what the server has free (the drafter holds a slot of its own while
    /// it waits), and where it costs something no more than the budget is enough for.
    fn readers(&self, server: &str, budget: Option<f64>) -> usize {
        let Some(server) = self.config.servers.get(server) else {
            return 1;
        };
        let max = crate::queue::limit(server);
        let free = match (max, crate::queue::state_dir(&self.env)) {
            (Some(max), Some(state_dir)) => {
                let now = crate::queue::Queue::new(&state_dir, &server.url).is_free(max);
                max.saturating_sub(now.running + now.waiting) as usize
            }
            (Some(max), None) => max as usize,
            (None, _) => crate::critic::MAX_READERS,
        };
        let costs = crate::stats::Place::of_url(&server.url) != Some(crate::stats::Place::Local);
        let paid_for = budget
            .filter(|_| costs)
            .map_or(crate::critic::MAX_READERS, |budget| {
                (budget / crate::critic::LEAST_COST) as usize
            });
        free.min(paid_for).max(1)
    }

    /// Starts a reader's job on what the drafter read: its id, or why it didn't start.
    async fn start_critic(&self, order: &Order, client: &ModelClient) -> Result<String, String> {
        let not_started = |err: anyhow::Error| format!("couldn't start a second model: {err:#}");
        let root = self.store.root();
        let of = Some((client.model(), client.server_name()));
        let base = crate::jobs::Base::Head;
        let critic = self
            .store
            .create_on(order, &self.job.base_sha, base, None, of)
            .map_err(not_started)?;
        let worktree = self.store.worktree_path(&critic.id);
        let base_sha = &self.job.base_sha;
        if let Err(err) = self
            .git
            .worktree_add(root, &worktree, &critic.branch, base_sha)
            .await
        {
            let why = Some(format!("{err:#}"));
            let _ = self.store.set_status(&critic.id, JobStatus::Error, why);
            return Err(not_started(err));
        }
        let file = crate::events::FileSink::new(self.store.paths(&critic.id).events);
        file.emit(&OrkEvent::Start {
            command: "run".into(),
            job: Some(critic.id.clone()),
            branch: Some(critic.branch.clone()),
            worktree: Some(critic.worktree.clone()),
            role: order.role.clone(),
            model: Some(client.model().into()),
            server: Some(client.server_name().into()),
            base: Some("head".into()),
        });
        crate::work::start_worker(&self.store, &critic.id, &self.env).map_err(not_started)?;
        Ok(critic.id)
    }

    /// Waits for a reader: the job that answered (another one, when it was moved), and what it found.
    async fn answer_of(
        &self,
        id: &str,
    ) -> Result<(String, Vec<crate::critic::DraftFinding>), String> {
        let state = crate::critic::wait_for(&self.store, id, &self.cancel)
            .await
            .map_err(|err| format!("{err:#}"))?;
        if state.status != JobStatus::Passed {
            let reason = state.reason.as_deref().unwrap_or("no reason given");
            let status = state.status.as_str();
            return Err(format!("the second model {status}: {reason}"));
        }
        let answered = state.id;
        let report = self.store.load_report(&answered).ok().flatten();
        let findings = report
            .ok_or("the second model's report can't be read")?
            .criticism;
        // It answered: nothing of it is needed any more, as with `ork review`'s own job. (A read-only
        // job's worktree and branch go when it ends.)
        let _ = self.store.set_status(&answered, JobStatus::Discarded, None);
        self.events.emit(&OrkEvent::DraftCheck {
            job: self.job.id.clone(),
            critic: answered.clone(),
            findings: findings.len(),
        });
        Ok((answered, findings))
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
        self.check(&plan_toml).await;
        let checked = self.judge.form.checked.clone().unwrap_or_default();
        // `last` was made before the check: a draft that's accepted at once has it too.
        if let Some(last) = &mut self.judge.form.last {
            last.checked = Some(checked.clone());
        }
        if let Some(why) = checked.unchecked {
            if self.order.critic != Some(false) {
                self.events.emit(&OrkEvent::Warning {
                    code: "draft_unchecked".into(),
                    message: format!("no second model read the draft: {why}"),
                });
            }
            return verdict;
        }
        for missed in &checked.missed {
            self.events.emit(&OrkEvent::Warning {
                code: "draft_unchecked".into(),
                message: format!("not read by a second model: {missed}"),
            });
        }
        if checked.findings.is_empty() {
            return verdict;
        }
        let (words, _) = crate::answer::split(&call.summary);
        self.judge.form.kept = self.judge.form.handed_in();
        self.judge.form.kept_summary = Some(words);
        self.judge.form.kept_questions = call.open_questions.clone();
        self.after_critic = true;
        self.judge.tries = 0;
        let more = crate::draft::TURNS_AFTER_FINDINGS;
        FinishVerdict::RejectWithExtra(crate::critic::sent_back(&checked.findings), more)
    }
}

/// The `on_finish` that runs the checks. Passing checks accept; failing ones reject with their
/// output while repairs are left, which is all a repair turn is: a rejected `finish`. With no
/// repairs left it accepts, and the failure goes into the report.
/// Turns on top of the order's, for better tests.
const MORE_TURNS: u32 = 8;

struct Judge<'a> {
    checks: &'a [String],
    runner: CheckRunner,
    root: PathBuf,
    events: &'a dyn EventSink,
    cancel: CancellationToken,
    guard: crate::tools::PathGuard,
    /// The files that the last failure's errors are in, when the order may write none of them.
    elsewhere: Vec<String>,
    max_repairs: u32,
    repairs_used: u32,
    /// The latest round of checks.
    last: Option<CheckRun>,
    /// Why the latest round didn't get to its end: there's no `last` then.
    unrun: Option<String>,
    /// What the base-commit run found, per command: how it fails there too (`None`: it passes).
    /// A command is run on the base at most once per job.
    base: HashMap<String, Option<CheckResult>>,
    base_run: BaseRun<'a>,
    /// The code that the tests are for (v1.0, src/mistakes.rs).
    covers: &'a [String],
    /// What came of the mistakes in it.
    covered: Option<Covered>,
    /// What passed before the model was sent back for better tests.
    kept: Option<Kept>,
    git: Git,
    message: String,
    leave_out: Vec<String>,
}

/// The mistakes that ork put into the code the tests are for, and the texts it chose them in.
#[derive(Clone)]
struct Covered {
    files: Vec<(String, String)>,
    tally: mistakes::Tally,
}

/// A job's work that passed its checks, committed: asking for better tests can't lose it.
struct Kept {
    sha: String,
    run: CheckRun,
    call: FinishCall,
}

impl Judge<'_> {
    /// Whether the tests notice small mistakes in the code they're for. The first time some aren't noticed, what the model is
    /// told; else nothing, and what came of it is in `covered`. Trouble on the way is a warning: the checks have passed.
    async fn unnoticed(&mut self, run: &CheckRun, call: FinishCall) -> Option<String> {
        let tests = mistakes::tests_among(self.checks);
        if self.covers.is_empty() || tests.is_empty() {
            return None;
        }
        // As the model's tools read: a link may not lead ork out of the worktree, nor to a secret file.
        let read = |path: &String| {
            let file = self.guard.resolve(path, false).ok()?;
            Some((path.clone(), std::fs::read_to_string(file).ok()?))
        };
        let files: Vec<(String, String)> = self.covers.iter().filter_map(read).collect();
        // It stays until there's something newer: the second look may come to nothing.
        let before = self.covered.clone();
        let first = before.is_none();
        // The second time, those that weren't noticed; unless the code is another by now.
        let (noticed, todo) = match before.filter(|before| before.files == files) {
            Some(before) => (before.tally.noticed, before.tally.unnoticed),
            None => (0, mistakes::choose(&files)),
        };
        if todo.is_empty() {
            let tally = mistakes::Tally {
                noticed,
                unnoticed: todo,
            };
            self.covered = Some(Covered { files, tally });
            return None;
        }
        self.events.emit(&OrkEvent::Warning {
            code: "covers".into(),
            message: format!(
                "the checks pass; now {} small mistake{} in {}, one at a time, to see whether the tests notice",
                todo.len(),
                if todo.len() == 1 { "" } else { "s" },
                self.covers.join(", ")
            ),
        });
        let tried = async {
            let sha = self.commit().await?;
            let cancel = &self.cancel;
            let tally = self
                .base_run
                .in_a_folder(&sha, cancel, async |dir, runner| {
                    let secrets = crate::secrets::Secrets::built_in();
                    let guard = crate::tools::PathGuard::new(dir, &[], secrets)?;
                    mistakes::try_out(&guard, &files, &todo, &tests, runner, cancel).await
                })
                .await?;
            anyhow::Ok((sha, tally))
        };
        let (sha, mut tally) = match tried.await {
            Ok(done) => done,
            Err(err) => {
                self.events.emit(&OrkEvent::Warning {
                    code: "covers_failed".into(),
                    message: format!("couldn't see whether the tests notice mistakes: {err:#}"),
                });
                return None;
            }
        };
        tally.noticed += noticed;
        let told = (first && !tally.unnoticed.is_empty()).then(|| mistakes::message(&tally));
        self.covered = Some(Covered { files, tally });
        if told.is_some() {
            let run = run.clone();
            self.kept = Some(Kept { sha, run, call });
        }
        told
    }

    /// The job's work as it is, on its branch.
    async fn commit(&self) -> anyhow::Result<String> {
        let made = self
            .git
            .commit_all(&self.root, &self.message, &self.leave_out)
            .await?;
        match made {
            Some(sha) => Ok(sha),
            None => self.git.head_sha(&self.root).await,
        }
    }

    /// The work that passed, when what came after it doesn't: the model ran out of turns over better tests, or broke
    /// something.
    fn better_before(&mut self, end: LoopEnd, reason: Option<&str>) -> Option<Kept> {
        let kept = self.kept.take()?;
        let passes = self.last.as_ref().is_some_and(CheckRun::passed);
        // A question isn't nothing: the job waits, with its work as it is.
        let asks = end == LoopEnd::Waiting;
        let lost = !asks && (end != LoopEnd::Finished || !passes);
        (lost && reason != Some("cancelled")).then_some(kept)
    }

    /// Why nobody can say whether the work is right: the order has checks, and the latest round of them didn't get to its end.
    fn unjudged(&self) -> Option<String> {
        if self.checks.is_empty() || self.last.is_some() {
            return None;
        }
        let why = self.unrun.clone();
        Some(why.unwrap_or_else(|| "the checks didn't run".into()))
    }

    /// Runs the checks, remembering the latest round and what the base commit does. `None` when it didn't get to its end,
    /// with the reason in `unrun`: the run was cancelled, or the checks' folder couldn't be made (a full disk).
    async fn run_checks(&mut self) -> Option<CheckRun> {
        // A readonly investigation without checks: its answer is the summary.
        if self.checks.is_empty() {
            return None;
        }
        let run = match self
            .runner
            .run(self.checks, &self.root, self.events, &self.cancel)
            .await
        {
            Ok(run) => run,
            Err(err) => {
                self.last = None;
                self.unrun = Some(match self.cancel.is_cancelled() {
                    true => "cancelled".into(),
                    false => format!("the checks couldn't run: {err:#}"),
                });
                return None;
            }
        };
        // The first time a command fails: run it on the base commit, right then, so a broken check
        // shows at once. It's run at most once per job, and the result is remembered for the
        // report.
        if let Some(failure) = run.failure.as_ref()
            && !self.base.contains_key(&failure.cmd)
        {
            let tried = self.base_run.run(&failure.cmd, self.checks, &self.cancel);
            let found = match tried.await {
                Ok(found) => found,
                Err(err) => {
                    self.events.emit(&OrkEvent::Warning {
                        code: "baseline_failed".into(),
                        message: format!("couldn't run the check on the base commit: {err:#}"),
                    });
                    None
                }
            };
            if found.is_some() {
                self.events.emit(&OrkEvent::Warning {
                    code: "already_failing".into(),
                    message: format!(
                        "`{}` fails on the base commit too: the model didn't break it",
                        failure.cmd
                    ),
                });
            }
            self.base.insert(failure.cmd.clone(), found);
        }
        self.last = Some(run.clone());
        Some(run)
    }
}

impl FinishHandler for Judge<'_> {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        // Nothing to run, or it couldn't: another try by the model wouldn't help. It's no pass (`unjudged`).
        let Some(run) = self.run_checks().await else {
            return FinishVerdict::Accept;
        };
        let fails_on_base = run
            .failure
            .as_ref()
            .and_then(|failure| self.base.get(&failure.cmd))
            .is_some_and(Option::is_some);
        let before = std::mem::take(&mut self.elsewhere);
        let Some(failure) = &run.failure else {
            return match self.unnoticed(&run, call).await {
                Some(message) => FinishVerdict::RejectWithExtra(message, MORE_TURNS),
                None => FinishVerdict::Accept,
            };
        };
        self.elsewhere = self.off_limits(failure);
        let stuck = !self.elsewhere.is_empty();
        // It was told, and it's still so: more tries would only cost.
        let told = stuck && !before.is_empty();
        if told || self.repairs_used >= self.max_repairs {
            self.guard.needs(&self.elsewhere);
            return FinishVerdict::Accept;
        }
        self.repairs_used += 1;
        self.events.emit(&OrkEvent::Repair {
            attempt: self.repairs_used,
        });
        let mut message = format!(
            "Checks failed. {} exited {}:\n{}\nFix the problem, then call finish again.",
            failure.cmd, failure.exit, failure.output
        );
        if fails_on_base {
            message.push_str(&format!("\n\n{FAILS_ON_BASE}"));
        }
        if stuck {
            message.push_str(&format!(
                "\n\nEvery error is in files that this order may not change: {}. If your own change can be made so \
                 that they still compile, do that. If not, call finish again at once: the job then ends, and whoever \
                 gave the order is told which files it needs.",
                self.elsewhere.join(", ")
            ));
        }
        FinishVerdict::Reject(message)
    }
}

impl Judge<'_> {
    /// The files that a check's compile errors are in, when the order may write none of them; else nothing.
    fn off_limits(&self, failure: &CheckFailure) -> Vec<String> {
        let whole = crate::checks::is_whole(&failure.output);
        let files = crate::blame::compile_errors(&failure.output, whole);
        let known: Option<Vec<String>> = files
            .iter()
            .map(|file| self.guard.off_limits(file))
            .collect();
        known.unwrap_or_default()
    }
}

/// The `on_finish` of a proof job (v0.9 T09): the form first, then the checks. `proved: false`
/// with a valid form accepts without running checks. Otherwise the checks must fail, with the
/// test's name and its message in the failure's output, and no compile error: a test that
/// doesn't compile proves nothing. Any other outcome rejects while repairs are left, else
/// accepts with `proved: false` and the problems as the reason.
struct ProofJudge<'a> {
    judge: Judge<'a>,
    prover: crate::prove::Prover,
    /// The words that came with the last `finish`: the report's summary.
    words: String,
}

impl ProofJudge<'_> {
    /// Why the job gave up, when its last answer still had problems.
    fn failure(&self) -> Option<String> {
        self.prover
            .proof()
            .is_none()
            .then(|| "no valid proof".to_string())
    }

    /// The problem with a quote from a file that didn't have it when the job started: the prover
    /// may write files, and a sentence it wrote itself asks for nothing.
    async fn written_by_itself(&self) -> Option<String> {
        let proof = self.prover.proof()?;
        let (sentence, source) = (proof.sentence.as_deref()?, proof.source.as_deref()?);
        if source == "order" {
            return None;
        }
        let path = source.replace('\\', "/");
        let at_start = format!(
            "{}:{}",
            self.judge.base_run.base_sha,
            path.trim_start_matches("./")
        );
        let base = &self.judge.base_run;
        let before = base
            .git
            .run(&base.root, &["show", "--end-of-options", &at_start])
            .await
            .unwrap_or_default();
        (!crate::prove::contains_word_for_word(&before, sentence)).then(|| {
            format!("source: {source} didn't have that sentence when you started: quote one that was there")
        })
    }
}

impl FinishHandler for ProofJudge<'_> {
    async fn on_finish(&mut self, call: FinishCall) -> FinishVerdict {
        let (words, given) = crate::answer::split(&call.summary);
        self.words = words;
        let problems = self.prover.problems(given.as_deref());
        if problems.is_empty()
            && let Some(proof) = self.prover.proof()
            && !proof.proved
        {
            return FinishVerdict::Accept;
        }
        let Some(run) = self.judge.run_checks().await else {
            // Nobody has seen the test fail.
            self.prover.withdraw();
            return FinishVerdict::Accept;
        };
        let mut problems = problems;
        let proved = self.prover.proof().is_some_and(|proof| proof.proved);
        if proved {
            problems.extend(self.written_by_itself().await);
            match &run.failure {
                None => problems.push(
                    "the checks passed: a test that passes proves nothing; the test must fail \
                     because of the finding"
                        .into(),
                ),
                Some(failure) => {
                    let proof = self.prover.proof().unwrap();
                    let output = &failure.output;
                    if let Some(test) = &proof.test
                        && !output.contains(test.as_str())
                    {
                        problems.push(format!("the check's output doesn't name the test: {test}"));
                    }
                    if let Some(message) = &proof.message
                        && !output.contains(message.as_str())
                    {
                        problems.push(format!(
                            "the check's output doesn't have the message: {message}"
                        ));
                    }
                    // It failed before the job wrote anything: that's no proof of this finding.
                    let before = self.judge.base.get(&failure.cmd).and_then(Option::as_ref);
                    if let Some(test) = &proof.test
                        && before.is_some_and(|run| run.tail.contains(test.as_str()))
                    {
                        problems.push(format!("{test} failed before your change too"));
                    }
                    if output.contains("could not compile") || output.contains("error[") {
                        problems.push(
                            "the check's output has a compile error: a test that doesn't compile \
                             proves nothing"
                                .into(),
                        );
                    }
                }
            }
        }
        if problems.is_empty() {
            return FinishVerdict::Accept;
        }
        if self.judge.repairs_used < self.judge.max_repairs {
            self.judge.repairs_used += 1;
            self.judge.events.emit(&OrkEvent::Repair {
                attempt: self.judge.repairs_used,
            });
            self.prover.withdraw();
            return FinishVerdict::Reject(format!(
                "The proof isn't proved yet:\n- {}\nFix all of them, then call finish again.",
                problems.join("\n- ")
            ));
        }
        self.prover.set_proof(crate::prove::Proof {
            proved: false,
            test: None,
            message: None,
            sentence: None,
            source: None,
            reason: Some(problems.join("; ")),
        });
        FinishVerdict::Accept
    }
}

/// Whether a give-up reason is a limit the checks-at-limit run applies to: the turn, minute,
/// token and cost budgets, and the repeating/circling guards. Other give-ups (a streak of text
/// replies, malformed calls, …) leave nothing the checks would judge.
fn at_limit_reason(reason: Option<&str>) -> bool {
    matches!(
        reason,
        Some("max_turns" | "max_minutes" | "max_total_tokens" | "max_cost" | "repeating")
    ) || reason.is_some_and(|reason| reason.starts_with("circling"))
}

/// The goal's first line, for the commit message (at most 72 characters).
fn first_line(goal: &str) -> String {
    let line = goal.lines().next().unwrap_or_default().trim();
    text::ellipsize(line, 72)
}
