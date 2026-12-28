//! The twelve tools. Each one builds the arguments of an ork command and calls the command's own
//! function, in a context that captures its output; the command's `result` is the tool's result.
//! A plan (v0.6) goes in with `ork_plan`; `ork_wait`, `ork_result`, `ork_apply` and `ork_discard`
//! take its id (`p-…`) as well as a job's, and `ork_plan_act` makes the chief's moves on it.
//! `ork_plan_draft` (v0.7) has a model write the plan, as a file that `ork_plan` takes.
//!
//! `#[tool_router]` collects the `#[tool]` methods of the impl block into a router: their names,
//! their doc comments as descriptions, and the JSON Schema of their `Parameters<T>`, which
//! `schemars` derives from the argument struct. `#[tool_handler]` then answers `tools/list` from
//! that router; `tools/call` is ours, for MCP Tasks.
//!
//! **MCP Tasks** (the `io.modelcontextprotocol/tasks` extension, v0.3 T02): a client that supports
//! them gets a *task* for `ork_delegate` instead of a job id. It polls `tasks/get`, and the task
//! completes with `ork wait`'s result when the job ends, so the agent needs no `ork_wait` loop.
//! The task only watches the job: the job is a background job like any other, so if this server
//! dies, the CLI (or a new server) still finds it.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::Context;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CancelTaskParams, CreateTaskResult,
    GetTaskParams, GetTaskResult, Implementation, ServerCapabilities, ServerConfig,
    UpdateTaskParams,
};
use rmcp::schemars::{self, JsonSchema};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::task_manager::{TaskExit, TaskManager, TaskOptions};
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::brief::{brief_result, findings_result};
use crate::cli::commands::{ask, follow, jobs, plan, review, run, verify};
use crate::cli::{CliContext, CliIo, CommandResult, settle};
use crate::env::Env;
use crate::orders::{Order, OrderMode};
use crate::secrets::Secrets;
use crate::tools::PathGuard;

/// Codex gives a tool call 60 s by default: a wait returns well before that.
const MAX_WAIT_S: u64 = 50;
const DEFAULT_WAIT_S: u64 = 45;
/// Claude Code has no such limit, and keeps a long call in the background.
const CLAUDE_MAX_WAIT_S: u64 = 600;
const DEFAULT_DIFF_LINES: usize = 300;
/// How often a client should poll a task: a job takes minutes.
const TASK_POLL_MS: u64 = 5_000;

const INSTRUCTIONS: &str = "orkestr8R runs coding orders on a local or cheaper model, each in its own git worktree, and checks the work with real commands. ork_delegate an order, ork_wait for it (again while data.timed_out), read the report, then ork_apply or ork_discard. Several orders that land together, or one that needs another: ork_plan (ork_plan_draft has a model write it), then ork_wait with until: \"change\" on the plan id, passing data.cursor back as since. ork_result with no job lists what is open. Run `ork guide` for when to delegate and how to write an order.";

/// The server: where it was started (the agent's project) and how to start a command there.
#[derive(Clone)]
pub struct OrkServer {
    cwd: PathBuf,
    env: Env,
    cancel: CancellationToken,
    tool_router: ToolRouter<Self>,
    /// The tasks this server made (MCP Tasks); they live as long as it does.
    tasks: TaskManager,
    /// The client name from the initialize handshake, once it arrives.
    client_name: Arc<OnceLock<String>>,
}

impl OrkServer {
    pub fn new(cwd: PathBuf, env: Env, cancel: CancellationToken) -> Self {
        Self {
            cwd,
            env,
            cancel,
            tool_router: Self::tool_router(),
            tasks: TaskManager::new(),
            client_name: Arc::new(OnceLock::new()),
        }
    }

    /// How long a wait takes when nothing says, and at most.
    /// How long `ork_wait` waits for the client that called last, unless told otherwise, and at most.
    pub fn wait_s(&self) -> (u64, u64) {
        wait_s(self.client_name.get().map(String::as_str))
    }

    /// A context like the CLI's with `--json`, whose output goes into memory and is dropped: the
    /// result is all the tool returns. `stdin` is what `ork run -` reads.
    fn context(&self, stdin: Option<&str>) -> CliContext {
        let (mut io, _stdout, _stderr) = CliIo::capture();
        if let Some(text) = stdin {
            io = io.with_stdin(text);
        }
        CliContext::new(
            io,
            self.cwd.clone(),
            self.env.clone(),
            self.cancel.child_token(),
            true,
        )
    }
}

/// The command's `result`, as JSON text and as structured content. A command error is a tool
/// error the agent reads (`isError`), never a protocol error, which clients hide.
fn tool_result(result: CommandResult) -> CallToolResult {
    let error = result.status == "error";
    let result = without_passed_tails(result);
    let value = serde_json::to_value(result.into_event()).unwrap_or(Value::Null);
    if error {
        CallToolResult::structured_error(value)
    } else {
        CallToolResult::structured(value)
    }
}

/// A job's result without what its passed checks printed: that's noise to the agent. A failing check
/// keeps its output.
fn without_passed_tails(mut result: CommandResult) -> CommandResult {
    let report = result.report.as_mut();
    for check in report.into_iter().flat_map(|report| &mut report.checks) {
        if check.exit == 0 {
            check.tail.clear();
        }
    }
    result
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Write,
    Readonly,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DelegateArgs {
    /// What to do, and what done looks like
    pub goal: String,
    /// Constraints and conventions; name the functions, files and tests
    pub context: Option<String>,
    /// Files to show the model up front
    #[serde(default)]
    pub paths: Vec<String>,
    /// Globs of the files it may change, e.g. "src/**" (required to write)
    #[serde(default)]
    pub write_scope: Vec<String>,
    /// Commands that prove the work is done, e.g. "cargo test" (at least one to write)
    #[serde(default)]
    pub checks: Vec<String>,
    /// For an order that writes tests: the files they're for. ork puts small mistakes into those, one at a time, and the
    /// report says which ones the tests miss (`report.covers`)
    #[serde(default)]
    pub covers: Vec<String>,
    /// write (default), or readonly: an investigation whose answer comes back in the summary
    pub mode: Option<Mode>,
    /// test, fix, feature, refactor, docs, chore or investigate
    pub kind: Option<String>,
    /// A role from the config, or "auto" (the default): ork picks one from routing.pool
    pub role: Option<String>,
    /// Several roles: the same order on each, side by side; apply the best, discard the rest
    #[serde(default)]
    pub roles: Vec<String>,
    /// head, worktree (your uncommitted work), or a job id to build on
    pub base: Option<String>,
    /// The job's budget in US dollars (paid roles)
    pub max_cost: Option<f64>,
    /// When it fails its checks or gives up, start it again on its role's escalate_to
    #[serde(default)]
    pub escalate: bool,
    pub max_turns: Option<u32>,
    pub max_minutes: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PlanArgs {
    /// The plan: { "name", "checks" (run after each merge), "base", "context" (put before each
    /// order's own), "defaults" (for the fields an order leaves out), "orders": [ an order's fields
    /// plus "id" and "needs" (ids that must be merged first), and "each": [files] for the same work on many files:
    /// one order each, with {each.file} and {each.name} filled in ] }. `ork guide` says how. Or `file`.
    pub plan: Option<Value>,
    /// Instead of `plan`: a file in the repo that has it, JSON or TOML, relative to its root (a
    /// draft's, once you've read and edited it)
    pub file: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PlanDraftArgs {
    /// The whole thing you want done, as you'd say it: the model splits it into orders. Leave it
    /// out with `from` (the decisions stand), or with `revise` say what to change
    pub goal: Option<String>,
    /// The decisions, as text: the pieces and what you decided about each. The model looks up the
    /// rest. With `revise`: what to change. Not a file name
    pub from: Option<String>,
    /// A draft's job id to go on with: `goal`, `from` or both say what to change
    pub revise: Option<String>,
    /// Constraints and conventions, in plain words
    pub context: Option<String>,
    /// Files to show the model up front
    #[serde(default)]
    pub paths: Vec<String>,
    /// The role that writes it (default: picked from routing.pool)
    pub role: Option<String>,
    /// The role that reads the draft against the code (default: another model from routing.pool)
    pub check_role: Option<String>,
    /// The draft's budget in US dollars (paid roles)
    pub max_cost: Option<f64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    Retry,
    Merge,
    Drop,
    Add,
    Fix,
    Cancel,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PlanActArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// retry (a model does a held order again), merge (a held order as it is in its job's folder, with what you did
    /// there: ork commits that and runs its checks first, which takes as long as they do), drop (an order and what
    /// needs it), add (a new order), fix (one order fixing the findings picked, or a note alone), cancel (the plan)
    pub action: PlanAction,
    /// The order's id (retry, merge, drop). A retry without it is for a plan whose own checks fail before
    /// any merge: it carries on
    pub order: Option<String>,
    /// retry: run it on this role instead
    pub role: Option<String>,
    /// retry: what to do differently, added to the order's context
    pub context: Option<String>,
    /// retry: orders it needs merged first, too (one you added)
    #[serde(default)]
    pub needs: Vec<String>,
    /// The old name of merge, for a job that passed
    #[serde(default)]
    pub same_job: bool,
    /// The old name of merge, for a job that you finished yourself
    #[serde(default)]
    pub fixed: bool,
    /// retry: more files (globs) its next job may change
    #[serde(default)]
    pub scope: Vec<String>,
    /// retry: start from the work of its last job, not from the plan's branch
    #[serde(default)]
    pub keep: bool,
    /// retry, merge: the plan's checks from now on, instead of the ones it has
    #[serde(default)]
    pub plan_checks: Vec<String>,
    /// add: the new order (an order's fields plus "id" and "needs")
    pub new_order: Option<Value>,
    /// fix: the findings to fix, by their number in `ork plan status` (at least one, or a note)
    #[serde(default)]
    pub findings: Vec<usize>,
    /// fix: your own words for the fix, added to the goal (or the whole goal, with no findings)
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Until {
    End,
    Change,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitArgs {
    /// The job ids, or one plan id (p-…)
    pub jobs: Vec<String>,
    /// Return after this many seconds with the jobs as they are (default 45, at most 50; for
    /// Claude Code 600)
    pub timeout_s: Option<u64>,
    /// Return as soon as one of the jobs has ended
    #[serde(default)]
    pub any: bool,
    /// change, with one plan id: until something happened that may need you (an order merged, is
    /// held or asks, a review is in) or the plan ended. Default: until the end
    #[serde(default)]
    pub until: Option<Until>,
    /// With until "change": data.cursor from the last wait, for only what came after
    pub since: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResultArgs {
    /// The job id, or a plan id (p-…). Leave it out for everything open: data.open
    pub job: Option<String>,
    /// Add the job's diff
    #[serde(default)]
    pub include_diff: bool,
    /// At most this many lines of the diff (default 300)
    pub max_diff_lines: Option<usize>,
    /// Only this part (1, 2, …) of a long diff, whole: a finished plan's result says how many there are
    /// (diff_parts). Ask for all of them side by side
    pub diff_part: Option<usize>,
    /// With a plan id: its report (what each order did, the findings, the numbers by model)
    #[serde(default)]
    pub report: bool,
    /// With a plan id: its reviews' findings in full, each with the case in which it shows and
    /// its proof, and nothing else (no brief)
    #[serde(default)]
    pub findings: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    Merge,
    Squash,
    Patch,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ApplyArgs {
    /// The job id, or a plan id (p-…): its one branch
    pub job: String,
    /// merge (a merge commit), squash (one commit) or patch (uncommitted changes); left out: how
    /// the job started (patch for a job from your uncommitted work, else merge)
    pub mode: Option<ApplyMode>,
    /// Apply a job whose checks failed or that gave up (a plan: what's merged of one that waits)
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DiscardArgs {
    /// The job ids, or plan ids (p-…)
    pub jobs: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AnswerArgs {
    /// The job that asked (its status is waiting; its report's open_questions has the
    /// question)
    pub job: String,
    /// The answer
    pub answer: String,
    /// Globs of files it may change too from here on, e.g. "src/**"
    #[serde(default)]
    pub scope: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct VerifyArgs {
    /// The passed job to verify
    pub job: String,
    /// The verifier's role (default: the cheapest free role in the pool with another model)
    pub role: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReviewArgs {
    /// The finished job to review, or leave it out with `since` for your own branch
    pub job: Option<String>,
    /// Review your own branch: the change from where HEAD left REF to HEAD
    pub since: Option<String>,
    /// With `since`: the order's text (default: the commits' messages)
    pub goal: Option<String>,
    /// The review's budget in US dollars (default: the reviewed order's)
    pub max_cost: Option<f64>,
    /// The reviewer's role (default: the cheapest free one in the pool whose model isn't the
    /// job's, else the job's own role)
    pub role: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AskArgs {
    /// The question
    pub question: String,
    /// The files it's about; leave it out and ork finds the code itself
    #[serde(default)]
    pub paths: Vec<String>,
    /// The role that answers: a role from the config, or leave it out (ork picks one)
    pub role: Option<String>,
    /// Without paths: the most lines of code to return (400)
    pub lines: Option<usize>,
}

#[tool_router]
impl OrkServer {
    /// Delegate a coding order: it runs in the background in its own worktree and returns the job
    /// id (several roles: a comparison). Then ork_wait. `ork guide` says how to write an order.
    #[tool]
    async fn ork_delegate(&self, Parameters(args): Parameters<DelegateArgs>) -> CallToolResult {
        tool_result(self.delegate(args).await)
    }

    /// Wait for jobs to end; while they're still going after timeout_s, the result has
    /// data.timed_out: call it again. With one plan id and until "change", it returns as soon as
    /// something happened: data.changes, and data.cursor to pass back as since.
    #[tool]
    async fn ork_wait(&self, Parameters(args): Parameters<WaitArgs>) -> CallToolResult {
        let timeout = Some(
            args.timeout_s
                .unwrap_or(self.wait_s().0)
                .min(self.wait_s().1),
        );
        let change = args.until == Some(Until::Change);
        if change || args.jobs.iter().any(|id| is_plan_id(id)) {
            let ctx = self.context(None);
            let result = settle(&ctx, async {
                let [id] = args.jobs.as_slice() else {
                    anyhow::bail!("wait for one plan, or for jobs");
                };
                if change && !is_plan_id(id) {
                    anyhow::bail!("until \"change\" is for a plan: {id} is a job");
                }
                plan::wait(
                    &ctx,
                    plan::WaitArgs {
                        plan: id.clone(),
                        timeout,
                        change,
                        since: args.since,
                    },
                )
                .await
            })
            .await;
            return tool_result(brief_result(result));
        }
        let wait_args = follow::WaitArgs {
            jobs: args.jobs,
            any: args.any,
            timeout,
        };
        let ctx = self.context(None);
        tool_result(settle(&ctx, follow::wait(&ctx, wait_args)).await)
    }

    /// A job's state and report, and its diff with include_diff. With no job: everything open
    /// (data.open), as `ork status` with no job.
    #[tool]
    async fn ork_result(&self, Parameters(args): Parameters<ResultArgs>) -> CallToolResult {
        let ctx = self.context(None);
        let Some(job) = args.job else {
            return tool_result(
                settle(&ctx, jobs::status(&ctx, jobs::StatusArgs { job: None })).await,
            );
        };
        if is_plan_id(&job) {
            if args.report {
                let report = plan::report(&ctx, plan::ReportArgs { plan: job });
                return tool_result(settle(&ctx, report).await);
            }
            let plan = job.clone();
            let status = plan::status(
                &ctx,
                plan::StatusArgs {
                    plan: job,
                    findings: false,
                },
            );
            let status = settle(&ctx, status).await;
            let mut result = match args.findings {
                true => findings_result(status),
                false => brief_result(status),
            };
            let part = args.diff_part;
            if (args.include_diff || part.is_some()) && result.status != "error" {
                let diff = jobs::DiffArgs {
                    job: plan,
                    stat: false,
                    part,
                };
                let diff = settle(&ctx, jobs::diff(&ctx, diff)).await;
                if part.is_some() {
                    // The part alone: who asks for one has the plan's result already.
                    return tool_result(diff);
                }
                let text = diff.data.as_ref().and_then(|data| data["diff"].as_str());
                let max = args.max_diff_lines.unwrap_or(DEFAULT_DIFF_LINES);
                let data = result.data.get_or_insert_with(|| json!({}));
                add_diff(data, text.unwrap_or_default(), max);
            }
            return tool_result(result);
        }
        if let Some(part) = args.diff_part {
            let diff = jobs::DiffArgs {
                job,
                stat: false,
                part: Some(part),
            };
            return tool_result(settle(&ctx, jobs::diff(&ctx, diff)).await);
        }
        let result = settle(&ctx, async {
            let mut result = jobs::status(
                &ctx,
                jobs::StatusArgs {
                    job: Some(job.clone()),
                },
            )
            .await?;
            if args.include_diff {
                let diff = jobs::DiffArgs {
                    job,
                    stat: false,
                    part: None,
                };
                let diff = jobs::diff(&ctx, diff).await?;
                let text = diff
                    .data
                    .as_ref()
                    .and_then(|data| data["diff"].as_str())
                    .unwrap_or_default();
                let max = args.max_diff_lines.unwrap_or(DEFAULT_DIFF_LINES);
                let data = result.data.get_or_insert_with(|| json!({}));
                add_diff(data, text, max);
            }
            Ok(result)
        })
        .await;
        tool_result(result)
    }

    /// Land a finished job on your branch (`ork apply`): a merge, one commit, or uncommitted
    /// changes.
    #[tool]
    async fn ork_apply(&self, Parameters(args): Parameters<ApplyArgs>) -> CallToolResult {
        if is_plan_id(&args.job) {
            let apply_args = plan::PlanApplyArgs {
                plan: args.job,
                squash: matches!(args.mode, Some(ApplyMode::Squash)),
                patch: matches!(args.mode, Some(ApplyMode::Patch)),
                force: args.force,
            };
            let ctx = self.context(None);
            return tool_result(brief_result(
                settle(&ctx, plan::apply(&ctx, apply_args)).await,
            ));
        }
        let apply_args = jobs::ApplyArgs {
            jobs: vec![args.job],
            checks: Vec::new(),
            squash: matches!(args.mode, Some(ApplyMode::Squash)),
            patch: matches!(args.mode, Some(ApplyMode::Patch)),
            force: args.force,
        };
        let ctx = self.context(None);
        tool_result(settle(&ctx, jobs::apply(&ctx, apply_args)).await)
    }

    /// Drop jobs: their worktrees and branches (`ork discard`).
    #[tool]
    async fn ork_discard(&self, Parameters(args): Parameters<DiscardArgs>) -> CallToolResult {
        let (plans, job_ids): (Vec<String>, Vec<String>) =
            args.jobs.into_iter().partition(|id| is_plan_id(id));
        let ctx = self.context(None);
        let result = settle(&ctx, async {
            for id in &plans {
                plan::discard(&ctx, plan::PlanIdArg { plan: id.clone() }).await?;
            }
            if job_ids.is_empty() {
                return Ok(CommandResult::ok_with(json!({ "plans": plans })));
            }
            let mut result = jobs::discard(&ctx, jobs::DiscardArgs { jobs: job_ids }).await?;
            if !plans.is_empty()
                && let Some(data) = result.data.as_mut()
            {
                data["plans"] = json!(plans);
            }
            Ok(result)
        })
        .await;
        tool_result(result)
    }

    /// Run a plan: orders with ids and needs, each run as a job once what it needs is merged, each
    /// passed job merged into the plan's branch with the plan's checks after each merge. Returns
    /// the plan id; ork_wait on it until it's done, or waits for you (an order held: ork_result
    /// says why, ork_plan_act moves). Then ork_apply the plan id.
    #[tool]
    async fn ork_plan(&self, Parameters(args): Parameters<PlanArgs>) -> CallToolResult {
        tool_result(brief_result(self.start_plan(args).await))
    }

    /// Have a model write the plan: write down the pieces and what you decided about each (`from`),
    /// the model looks up the rest, and a second one checks it. Returns the job id; ork_wait it,
    /// and its report's draft.file is the plan. Nothing runs yet: read it against the code, edit
    /// the file, then ork_plan with `file`. `revise` goes on with a draft's job id.
    #[tool]
    async fn ork_plan_draft(&self, Parameters(args): Parameters<PlanDraftArgs>) -> CallToolResult {
        tool_result(self.draft_plan(args).await)
    }

    /// Your moves on a plan that waits: retry a held order (with context, a role, needs), merge it as it is in its
    /// job's folder (you finished it there, or what stopped it is mended), drop an order and what needs it, add an order (a fix), fix the findings you
    /// pick (or a note alone), or cancel the plan.
    /// A held order's report says which files it wanted (refused_writes): retry with those as scope,
    /// and keep.
    #[tool]
    async fn ork_plan_act(&self, Parameters(args): Parameters<PlanActArgs>) -> CallToolResult {
        let order = args.order.clone().unwrap_or_default();
        let missing_order = || anyhow::anyhow!("{:?} needs the order's id", args.action);
        let stdin = args.new_order.as_ref().map(|o| o.to_string());
        let ctx = self.context(stdin.as_deref());
        let result = settle(&ctx, async {
            match args.action {
                PlanAction::Retry => {
                    plan::retry(
                        &ctx,
                        plan::RetryArgs {
                            plan: args.plan.clone(),
                            order: args.order.clone().filter(|order| !order.is_empty()),
                            role: args.role.clone(),
                            context: args.context.clone(),
                            needs: args.needs.clone(),
                            same_job: args.same_job,
                            fixed: args.fixed,
                            scope: args.scope.clone(),
                            keep: args.keep,
                            plan_checks: args.plan_checks.clone(),
                        },
                    )
                    .await
                }
                PlanAction::Merge => {
                    if order.is_empty() {
                        return Err(missing_order());
                    }
                    let plan_checks = args.plan_checks.clone();
                    let plan = args.plan.clone();
                    let merge_args = plan::MergeArgs {
                        plan,
                        order,
                        plan_checks,
                    };
                    plan::merge(&ctx, merge_args).await
                }
                PlanAction::Drop => {
                    if order.is_empty() {
                        return Err(missing_order());
                    }
                    plan::drop_order(
                        &ctx,
                        plan::OrderArg {
                            plan: args.plan.clone(),
                            order,
                        },
                    )
                    .await
                }
                PlanAction::Add => {
                    if stdin.is_none() {
                        anyhow::bail!("add needs new_order: an order with its id and needs");
                    }
                    plan::add(
                        &ctx,
                        plan::AddArgs {
                            plan: args.plan.clone(),
                            file: PathBuf::from("-"),
                        },
                    )
                    .await
                }
                PlanAction::Fix => {
                    plan::fix(
                        &ctx,
                        plan::FixArgs {
                            plan: args.plan.clone(),
                            findings: args.findings.clone(),
                            note: args.note.clone(),
                        },
                    )
                    .await
                }
                PlanAction::Cancel => {
                    plan::cancel(
                        &ctx,
                        plan::PlanIdArg {
                            plan: args.plan.clone(),
                        },
                    )
                    .await
                }
            }
        })
        .await;
        tool_result(brief_result(result))
    }

    /// Answer a job that asked a question (status waiting): it goes on from where it stopped
    /// (`ork answer`). Then ork_wait it again.
    #[tool]
    async fn ork_answer(&self, Parameters(args): Parameters<AnswerArgs>) -> CallToolResult {
        let answer_args = jobs::AnswerArgs {
            job: args.job,
            answer: args.answer,
            scope: args.scope,
        };
        let ctx = self.context(None);
        tool_result(settle(&ctx, jobs::answer(&ctx, answer_args)).await)
    }

    /// Have another model try to break a passed job: it writes a test that fails because of the
    /// change, or finds none (`ork verify`). The verdict: held_up, found (with the test) or none.
    /// It takes minutes: with MCP Tasks it's a task.
    #[tool]
    async fn ork_verify(&self, Parameters(args): Parameters<VerifyArgs>) -> CallToolResult {
        tool_result(self.verify(args).await)
    }

    /// Another model reads a change and says what's wrong, with the exact case: opinions, about
    /// two thirds right in our trial. Read the diff yourself first, then compare. `job`, or
    /// `since` for your own branch. It takes minutes: with MCP Tasks it's a task.
    #[tool]
    async fn ork_review(&self, Parameters(args): Parameters<ReviewArgs>) -> CallToolResult {
        tool_result(self.review(args).await)
    }

    /// Ask about files, read-only (`ork ask`). With paths: an answer about those files. Without
    /// paths, ork finds the code itself and returns the exact lines, numbered (a minute or so).
    #[tool]
    async fn ork_ask(&self, Parameters(args): Parameters<AskArgs>) -> CallToolResult {
        tool_result(self.ask(args).await)
    }
}

impl OrkServer {
    /// `ork run - --detach` with the order the arguments make (several roles: a comparison).
    async fn delegate(&self, args: DelegateArgs) -> CommandResult {
        let order = Order {
            goal: args.goal,
            context: args.context,
            paths: args.paths,
            write_scope: args.write_scope,
            checks: args.checks,
            covers: args.covers,
            mode: match args.mode {
                Some(Mode::Readonly) => OrderMode::Readonly,
                _ => OrderMode::Write,
            },
            kind: args.kind,
            max_cost: args.max_cost,
            escalate: args.escalate,
            max_turns: args.max_turns,
            max_minutes: args.max_minutes,
            ..Order::default()
        };
        let stdin = serde_json::to_string(&order).unwrap_or_default();
        let run_args = run::RunArgs {
            // It carries the rest: the goal, the limits, `escalate`.
            order: Some(PathBuf::from("-")),
            roles: args.role.into_iter().chain(args.roles).collect(),
            // A tool call never waits for a job: ork_wait does, in short steps.
            detach: true,
            base: args.base,
            ..Default::default()
        };
        let ctx = self.context(Some(&stdin));
        settle(&ctx, run::run(&ctx, run_args)).await
    }

    /// With MCP Tasks: a job is submitted as usual (`started`: an order's, a comparison's or a
    /// draft's), and the answer is a task that watches it. The
    /// task completes with `ork wait`'s result whatever the job's status (the agent reads the
    /// report), follows an escalation to the last rung, and `tasks/cancel` runs `ork cancel`. A
    /// comparison is one task, done when every sibling has ended. TTL: none (rmcp's default of 5
    /// minutes would fail most real jobs).
    fn jobs_as_task(&self, started: CommandResult) -> CallToolResponse {
        if started.status == "error" {
            return tool_result(started).into();
        }
        let ids = started_jobs(&started);
        let server = self.clone();
        let options = TaskOptions::new()
            .with_ttl_ms(None)
            .with_poll_interval_ms(TASK_POLL_MS);
        let task = self.tasks.spawn(options, move |task| {
            Box::pin(async move {
                let ctx = server.context(None);
                let wait = follow::WaitArgs {
                    jobs: ids.clone(),
                    any: false,
                    timeout: None,
                };
                tokio::select! {
                    _ = task.cancelled() => {
                        for job in ids {
                            settle(&ctx, jobs::cancel(&ctx, jobs::JobArg { job })).await;
                        }
                        Err(TaskExit::Cancelled)
                    }
                    result = settle(&ctx, follow::wait(&ctx, wait)) => Ok(tool_result(result)),
                }
            })
        });
        CallToolResponse::Task(CreateTaskResult::new(task))
    }
}

impl OrkServer {
    /// `ork plan run --detach` with the plan, or the file that has it.
    async fn start_plan(&self, args: PlanArgs) -> CommandResult {
        let stdin = args.plan.as_ref().map(Value::to_string);
        let ctx = self.context(stdin.as_deref());
        settle(&ctx, async {
            let file = match (&args.plan, &args.file) {
                (Some(_), None) => PathBuf::from("-"),
                (None, Some(file)) => self.plan_file(file)?,
                _ => anyhow::bail!("give one of plan (the JSON) and file (a path in the repo)"),
            };
            let run_args = plan::RunArgs {
                file: Some(file),
                detach: true,
                resume: None,
                auto_retries: None,
            };
            plan::run_plan(&ctx, run_args).await
        })
        .await
    }

    /// `file` in the repo. The guard that a job's tools go through judges it: the agent may be held
    /// to its project, and this tool shouldn't read elsewhere for it.
    fn plan_file(&self, file: &str) -> anyhow::Result<PathBuf> {
        let root = crate::config::repo_root(&self.cwd).context("not in a git repository")?;
        let rules = crate::config::load(&self.cwd, &self.env)?.config.secrets;
        PathGuard::new(&root, &[], Secrets::new(&rules.deny, &rules.allow)?)?
            .resolve(file, false)
            .map_err(anyhow::Error::msg)
    }

    /// `ork plan draft --detach`: `from` goes through stdin, as `ork_plan` does with its `plan`.
    async fn draft_plan(&self, args: PlanDraftArgs) -> CommandResult {
        let draft_args = plan::DraftArgs {
            goal: args.goal,
            revise: args.revise,
            from: args.from.as_ref().map(|_| PathBuf::from("-")),
            context: args.context,
            paths: args.paths,
            role: args.role,
            max_cost: args.max_cost,
            out: None,
            detach: true,
            no_check: false,
            check_role: args.check_role,
            run: false,
        };
        let ctx = self.context(args.from.as_deref());
        settle(&ctx, plan::draft(&ctx, draft_args)).await
    }

    /// With MCP Tasks, as `ork_delegate`: the plan starts as usual, and the task completes with
    /// `ork plan wait`'s result when it's done or waits for you (or failed); `tasks/cancel` cancels
    /// the plan.
    async fn plan_as_task(&self, args: PlanArgs) -> CallToolResponse {
        let started = brief_result(self.start_plan(args).await);
        if started.status == "error" {
            return tool_result(started).into();
        }
        let Some(id) = started
            .data
            .as_ref()
            .and_then(|data| data["plan"]["id"].as_str())
            .map(String::from)
        else {
            return tool_result(started).into();
        };
        let server = self.clone();
        let options = TaskOptions::new()
            .with_ttl_ms(None)
            .with_poll_interval_ms(TASK_POLL_MS);
        let task = self.tasks.spawn(options, move |task| {
            Box::pin(async move {
                let ctx = server.context(None);
                let wait = plan::WaitArgs {
                    plan: id.clone(),
                    timeout: None,
                    ..Default::default()
                };
                tokio::select! {
                    _ = task.cancelled() => {
                        settle(&ctx, plan::cancel(&ctx, plan::PlanIdArg { plan: id })).await;
                        Err(TaskExit::Cancelled)
                    }
                    result = settle(&ctx, plan::wait(&ctx, wait)) => {
                        Ok(tool_result(brief_result(result)))
                    }
                }
            })
        });
        CallToolResponse::Task(CreateTaskResult::new(task))
    }
}

impl OrkServer {
    /// Files that aren't the project's own, by the same guard: what it reads goes to a model, and an agent may have been told to
    /// ask by a text in the repo. `ork ask --path`, which a person types, reads others too.
    fn asked_about(&self, paths: &[String]) -> anyhow::Result<()> {
        let root = crate::config::repo_root(&self.cwd).context("not in a git repository")?;
        let rules = crate::config::load(&self.cwd, &self.env)?.config.secrets;
        let guard = PathGuard::new(&root, &[], Secrets::new(&rules.deny, &rules.allow)?)?;
        for path in paths {
            if crate::cli::commands::on_another_machine(path) {
                anyhow::bail!("refused: {path} is on another machine");
            }
            // As `ork ask` finds it: from where you are, else from the repo's root.
            // Where it really is: the guard knows the root by that name too (`/var` is a link on a Mac).
            let here = self.cwd.join(path);
            let file = match here.is_file() {
                true => dunce::canonicalize(&here)?.to_string_lossy().into_owned(),
                false => path.clone(),
            };
            guard.resolve(&file, false).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }

    async fn ask(&self, args: AskArgs) -> CommandResult {
        if !args.paths.is_empty()
            && let Err(refused) = self.asked_about(&args.paths)
        {
            return CommandResult::error(format!("{refused:#}"));
        }
        let ask_args = ask::AskArgs {
            question: args.question,
            paths: args.paths.into_iter().map(PathBuf::from).collect(),
            role: args.role,
            lines: args.lines.unwrap_or(400),
        };
        let ctx = self.context(None);
        settle(&ctx, ask::run(&ctx, ask_args)).await
    }

    /// With MCP Tasks, as `ork_verify`: the find runs in a task, which completes with its places.
    fn ask_as_task(&self, args: AskArgs) -> CallToolResponse {
        let server = self.clone();
        let options = TaskOptions::new()
            .with_ttl_ms(None)
            .with_poll_interval_ms(TASK_POLL_MS);
        let task = self.tasks.spawn(options, move |task| {
            Box::pin(async move {
                tokio::select! {
                    _ = task.cancelled() => Err(TaskExit::Cancelled),
                    result = server.ask(args) => Ok(tool_result(result)),
                }
            })
        });
        CallToolResponse::Task(CreateTaskResult::new(task))
    }
}

impl OrkServer {
    async fn verify(&self, args: VerifyArgs) -> CommandResult {
        let verify_args = verify::VerifyArgs {
            job: args.job,
            role: args.role,
        };
        let ctx = self.context(None);
        settle(&ctx, verify::run(&ctx, verify_args)).await
    }

    async fn review(&self, args: ReviewArgs) -> CommandResult {
        let review_args = review::ReviewArgs {
            job: args.job,
            since: args.since,
            goal: args.goal,
            max_cost: args.max_cost,
            role: args.role,
        };
        let ctx = self.context(None);
        settle(&ctx, review::run(&ctx, review_args)).await
    }

    /// With MCP Tasks: the reviewer runs in a task, which completes with its findings.
    fn review_as_task(&self, args: ReviewArgs) -> CallToolResponse {
        let server = self.clone();
        let options = TaskOptions::new()
            .with_ttl_ms(None)
            .with_poll_interval_ms(TASK_POLL_MS);
        let task = self.tasks.spawn(options, move |task| {
            Box::pin(async move {
                tokio::select! {
                    _ = task.cancelled() => Err(TaskExit::Cancelled),
                    result = server.review(args) => Ok(tool_result(result)),
                }
            })
        });
        CallToolResponse::Task(CreateTaskResult::new(task))
    }

    /// With MCP Tasks: the verifier runs in a task, which completes with its verdict.
    fn verify_as_task(&self, args: VerifyArgs) -> CallToolResponse {
        let server = self.clone();
        let options = TaskOptions::new()
            .with_ttl_ms(None)
            .with_poll_interval_ms(TASK_POLL_MS);
        let task = self.tasks.spawn(options, move |task| {
            Box::pin(async move {
                tokio::select! {
                    _ = task.cancelled() => Err(TaskExit::Cancelled),
                    result = server.verify(args) => Ok(tool_result(result)),
                }
            })
        });
        CallToolResponse::Task(CreateTaskResult::new(task))
    }
}

fn is_plan_id(id: &str) -> bool {
    crate::plans::is_plan_id(id)
}

/// How long a wait takes for this client when nothing says, and at most: every call costs the agent a
/// step, so as long as its tool calls may take.
pub fn wait_s(client: Option<&str>) -> (u64, u64) {
    match client {
        Some("claude-code") => (CLAUDE_MAX_WAIT_S, CLAUDE_MAX_WAIT_S),
        _ => (DEFAULT_WAIT_S, MAX_WAIT_S),
    }
}

/// The jobs `ork run` started: one (`job`), or a comparison's (`data.jobs[].id`).
fn started_jobs(result: &CommandResult) -> Vec<String> {
    match &result.job {
        Some(id) => vec![id.clone()],
        None => result
            .data
            .as_ref()
            .and_then(|data| data["jobs"].as_array())
            .map(|jobs| {
                jobs.iter()
                    .filter_map(|job| job["id"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Puts the diff, or its first `max` lines, into `data.diff`; when it's cut, `data.diff_lines`
/// says how long it was.
fn add_diff(data: &mut Value, text: &str, max: usize) {
    let lines = text.lines().count();
    if lines <= max {
        data["diff"] = json!(text);
    } else {
        let head: Vec<&str> = text.lines().take(max).collect();
        data["diff"] = json!(format!("{}\n", head.join("\n")));
        data["diff_lines"] = json!(lines);
        data["diff_truncated"] = json!(true);
    }
}

// `#[tool_handler]` writes only what's missing here: `list_tools` and `get_tool`, from the router.
#[tool_handler(router = self.tool_router)]
impl ServerHandler for OrkServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tasks()
                .build(),
        )
        .with_server_info(Implementation::new("orkestr8r", env!("CARGO_PKG_VERSION")))
        .with_instructions(INSTRUCTIONS)
    }

    /// From a client that supports MCP Tasks, the calls that start work become tasks; every other call
    /// goes to the router as before.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // Who's calling, for `ork_wait`'s cap: from the handshake, or with each request since protocol
        // 2026-07-28, which has no handshake.
        if let Some(client) = context.client_info() {
            let _ = self.client_name.set(client.name.to_string());
        }
        let tasks = context
            .client_capabilities()
            .is_some_and(|caps| caps.supports_tasks());
        if request.name == "ork_delegate" && tasks {
            let arguments = Value::Object(request.arguments.clone().unwrap_or_default());
            let args: DelegateArgs = serde_json::from_value(arguments)
                .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
            return Ok(self.jobs_as_task(self.delegate(args).await));
        }
        if request.name == "ork_plan_draft" && tasks {
            let arguments = Value::Object(request.arguments.clone().unwrap_or_default());
            let args: PlanDraftArgs = serde_json::from_value(arguments)
                .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
            return Ok(self.jobs_as_task(self.draft_plan(args).await));
        }
        if request.name == "ork_verify" && tasks {
            let arguments = Value::Object(request.arguments.clone().unwrap_or_default());
            let args: VerifyArgs = serde_json::from_value(arguments)
                .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
            return Ok(self.verify_as_task(args));
        }
        if request.name == "ork_review" && tasks {
            let arguments = Value::Object(request.arguments.clone().unwrap_or_default());
            let args: ReviewArgs = serde_json::from_value(arguments)
                .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
            return Ok(self.review_as_task(args));
        }
        if request.name == "ork_ask"
            && tasks
            && request.arguments.as_ref().is_none_or(|args| {
                args.get("paths")
                    .and_then(Value::as_array)
                    .is_none_or(Vec::is_empty)
            })
        {
            let arguments = Value::Object(request.arguments.clone().unwrap_or_default());
            let args: AskArgs = serde_json::from_value(arguments)
                .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
            return Ok(self.ask_as_task(args));
        }
        if request.name == "ork_plan" && tasks {
            let arguments = Value::Object(request.arguments.clone().unwrap_or_default());
            let args: PlanArgs = serde_json::from_value(arguments)
                .map_err(|err| ErrorData::invalid_params(err.to_string(), None))?;
            return Ok(self.plan_as_task(args).await);
        }
        self.tool_router
            .call(ToolCallContext::new(self, request, context))
            .await
    }

    async fn get_task(
        &self,
        request: GetTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, ErrorData> {
        Ok(GetTaskResult::new(self.tasks.get_task(&request.task_id)?))
    }

    async fn update_task(
        &self,
        request: UpdateTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        self.tasks
            .update_task(&request.task_id, request.input_responses)
    }

    async fn cancel_task(
        &self,
        request: CancelTaskParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        self.tasks.cancel_task(&request.task_id)
    }
}
