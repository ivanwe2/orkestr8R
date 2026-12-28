//! `ork plan …` (v0.6): check a plan, run it (src/scheduler.rs does the work), and the hidden
//! `ork __plan ID`, the plan's background process.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config::{self, OrkConfig};
use crate::events::{CompositeSink, EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::JobStore;
use crate::plan_file::{Format, PlanFile};
use crate::plans::{
    self, OrderStatus, Plan, PlanFinding, PlanOrder, PlanState, PlanStatus, PlanStore, PlanWidth,
    Request,
};
use crate::process::detach::{self, Detached};
use crate::process::{CommandPolicy, ProcessRunner};
use crate::review::Finding;
use crate::scheduler::{ended_hold, hold};

#[derive(Debug, Args)]
pub struct PlanArgs {
    #[command(subcommand)]
    pub command: PlanCommand,
}

#[derive(Debug, Subcommand)]
pub enum PlanCommand {
    /// Have a model write the plan: it reads the code and hands in a plan that validates
    Draft(DraftArgs),
    /// Validate a plan: its orders, what they need, what may not run side by side
    Check(CheckArgs),
    /// Show a plan as text: its checks, the shared context once, then each order in running order
    Show(ShowArgs),
    /// Run a plan: its branch, its orders as what they need merges, the merge queue
    Run(RunArgs),
    /// One plan: each order's status and job, what's held and why, what you can do
    Status(StatusArgs),
    /// Wait until a plan is done (0), waiting for you (3) or failed (1)
    Wait(WaitArgs),
    /// Carry on with a plan whose process stopped (or that waits, once you've seen to it)
    Resume(ResumeArgs),
    /// Have a model do a held order again, from the plan's branch as it is now
    Retry(RetryArgs),
    /// Merge a held order as it is in its job's folder, with what you did there: its checks run first
    Merge(MergeArgs),
    /// Drop an order, and the orders that need it
    Drop(OrderArg),
    /// Add an order to a plan (a fix), with its id and needs
    Add(AddArgs),
    /// Add one order fixing the findings you pick (by number), or your note alone
    Fix(FixArgs),
    /// Stop a plan and its running jobs; their work stays
    Cancel(PlanIdArg),
    /// Land a done plan's branch on yours, the way a job lands
    Apply(PlanApplyArgs),
    /// Drop a plan: its branch, its worktrees and its jobs
    Discard(PlanIdArg),
    /// Every plan, newest first
    List,
    /// Markdown for a pull request: what each order did, the findings and what came of each,
    /// open questions, and the numbers by model
    Report(ReportArgs),
}

#[derive(Debug, Args)]
pub struct DraftArgs {
    /// What you want done, as you'd say it: the whole thing, not one order
    #[arg(required_unless_present = "from")]
    pub goal: Option<String>,
    /// Go on in a draft's own conversation: a draft's job id, or its file under .ork/drafts
    #[arg(long, value_name = "DRAFT", conflicts_with_all = ["context", "paths"])]
    pub revise: Option<String>,
    /// Your notes: the pieces and what's decided about each; with --revise, what to change (`-` reads
    /// stdin)
    #[arg(long, value_name = "FILE")]
    pub from: Option<PathBuf>,
    /// Constraints and conventions, in plain words
    #[arg(long)]
    pub context: Option<String>,
    /// A file to show the model up front, relative to where you are or to the repo root (repeat for
    /// more)
    #[arg(long = "path")]
    pub paths: Vec<String>,
    /// The role that writes it (default: ork picks one, `ork route`)
    #[arg(long, value_name = "NAME")]
    pub role: Option<String>,
    /// The draft's budget in US dollars (paid roles)
    #[arg(long, value_name = "USD")]
    pub max_cost: Option<f64>,
    /// Where the plan goes, relative to where you are (default: .ork/drafts/JOB.toml)
    #[arg(long, value_name = "FILE", conflicts_with = "detach")]
    pub out: Option<PathBuf>,
    /// Write it in the background: print the job id and return at once (ork wait JOB: its report
    /// names the plan's file)
    #[arg(long)]
    pub detach: bool,
    /// Don't have a second model read the draft against the code
    #[arg(long)]
    pub no_check: bool,
    /// The role that reads the draft against the code (default: another model from routing.pool)
    #[arg(long, value_name = "NAME", conflicts_with = "no_check")]
    pub check_role: Option<String>,
    /// Start the draft at once, in the background, when it passed, was checked by a second model
    /// (its findings sent back to the drafter), has no open questions, and has every role your notes
    /// name. Otherwise it says what's in the way. Nothing lands before `ork plan apply` either way.
    #[arg(long, conflicts_with_all = ["detach", "out"])]
    pub run: bool,
}

#[derive(Debug, Args)]
pub struct PlanApplyArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// One commit instead of a merge commit
    #[arg(long)]
    pub squash: bool,
    /// Lay its changes onto your working tree as uncommitted changes, no commit
    #[arg(long, conflicts_with = "squash")]
    pub patch: bool,
    /// Apply what's merged of a plan that isn't done (it waits, or was cancelled)
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct PlanIdArg {
    /// The plan id (p-…)
    pub plan: String,
}

#[derive(Debug, Args)]
pub struct ReportArgs {
    /// The plan id (p-…)
    pub plan: String,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// The reviews' findings in full, each with the case in which it shows
    #[arg(long)]
    pub findings: bool,
}

#[derive(Debug, Default, Args)]
pub struct WaitArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// Give up after this many seconds: the plan as it is, marked timed_out (exit 0)
    #[arg(long, value_name = "S")]
    pub timeout: Option<u64>,
    /// Return as soon as something happened that may need you: an order merged, is held or asks, a
    /// review is in, or the plan ended. The result has every change and a cursor for the next wait
    #[arg(long)]
    pub change: bool,
    /// With --change: only what happened after this cursor, from the last wait's result
    #[arg(long, value_name = "CURSOR", requires = "change")]
    pub since: Option<usize>,
}

#[derive(Debug, Args)]
pub struct RetryArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// The held order's id. Left out: the plan itself, when it waits because its checks fail
    /// before any merge
    pub order: Option<String>,
    /// Run it on this role instead
    #[arg(long, value_name = "NAME")]
    pub role: Option<String>,
    /// Add this to the order's context: what to do differently
    #[arg(long, value_name = "TEXT")]
    pub context: Option<String>,
    /// It needs this order merged first, too (one you added, say)
    #[arg(long = "needs", value_name = "ORDER")]
    pub needs: Vec<String>,
    /// What `ork plan merge` was until v0.9.10, for a job that passed: merge it with no new one
    #[arg(long, hide = true)]
    pub same_job: bool,
    /// What `ork plan merge` was until v0.9.10, for one that you finished yourself
    #[arg(long, hide = true)]
    pub fixed: bool,
    /// The plan's checks from now on, instead of the ones it has (repeat for more)
    #[arg(long = "plan-check", value_name = "CMD")]
    pub plan_checks: Vec<String>,
    /// It may change this file (or glob) too (repeat for more)
    #[arg(long = "scope", value_name = "GLOB")]
    pub scope: Vec<String>,
    /// Start from the work of its last job, instead of from the plan's branch
    #[arg(long)]
    pub keep: bool,
}

#[derive(Debug, Args)]
pub struct MergeArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// The held order's id
    pub order: String,
    /// The plan's checks from now on, instead of the ones it has (repeat for more)
    #[arg(long = "plan-check", value_name = "CMD")]
    pub plan_checks: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ResumeArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// Carry on in the background: this returns at once
    #[arg(long)]
    pub detach: bool,
}

#[derive(Debug, Args)]
pub struct OrderArg {
    /// The plan id (p-…)
    pub plan: String,
    /// The order's id
    pub order: String,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// The order (JSON or TOML: an order with its `id` and `needs`, as in a plan); `-` reads stdin
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct FixArgs {
    /// The plan id (p-…)
    pub plan: String,
    /// The findings to fix, by their number in `ork plan status` (repeat for more)
    pub findings: Vec<usize>,
    /// Your own words for the fix, added to the goal (or the whole goal, with no findings)
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// The plan file (JSON or TOML, see docs/cli.md); `-` reads stdin
    #[arg(required_unless_present = "resume", conflicts_with = "resume")]
    pub file: Option<PathBuf>,
    /// Run it in the background: this returns its id at once
    #[arg(long)]
    pub detach: bool,
    /// What `ork plan resume` was until v0.9.10
    #[arg(long, value_name = "ID", hide = true)]
    pub resume: Option<String>,
    /// How many times an order may run again by itself after its merge broke something (0 to 2),
    /// instead of the plan's own "auto_retries"
    #[arg(long, value_name = "N", alias = "recover", conflicts_with = "resume",
          value_parser = clap::value_parser!(u32).range(0..=2))]
    pub auto_retries: Option<u32>,
}

/// `ork __plan ID` (hidden): the plan's background process, started by `ork plan run --detach`.
#[derive(Debug, Args)]
pub struct WorkArgs {
    pub plan: String,
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// The plan file (JSON or TOML, see docs/cli.md); `-` reads stdin
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// The plan file (JSON or TOML), `-` for stdin, or a plan id (p-…)
    pub target: String,
}

pub async fn run(ctx: &CliContext, args: PlanArgs) -> anyhow::Result<CommandResult> {
    match args.command {
        PlanCommand::Draft(args) => draft(ctx, args).await,
        PlanCommand::Check(args) => check(ctx, args).await,
        PlanCommand::Show(args) => show(ctx, args).await,
        PlanCommand::Run(args) => run_plan(ctx, args).await,
        PlanCommand::Status(args) => status(ctx, args).await,
        PlanCommand::Wait(args) => wait(ctx, args).await,
        PlanCommand::Resume(args) => resume(ctx, args).await,
        PlanCommand::Retry(args) => retry(ctx, args).await,
        PlanCommand::Merge(args) => merge(ctx, args).await,
        PlanCommand::Drop(args) => drop_order(ctx, args).await,
        PlanCommand::Add(args) => add(ctx, args).await,
        PlanCommand::Fix(args) => fix(ctx, args).await,
        PlanCommand::Cancel(args) => cancel(ctx, args).await,
        PlanCommand::Apply(args) => apply(ctx, args).await,
        PlanCommand::Discard(args) => discard(ctx, args).await,
        PlanCommand::List => list(ctx).await,
        PlanCommand::Report(args) => report(ctx, args).await,
    }
}

/// A file's text, from where the command runs, or stdin for `-` (no quoting, no temp file: what
/// the MCP tools and PowerShell need).
fn read_input(ctx: &CliContext, file: &Path, what: &str) -> anyhow::Result<String> {
    if file.as_os_str() == "-" {
        return ctx
            .stdin
            .read_all()
            .with_context(|| format!("reading {what} from stdin"));
    }
    let path = ctx.cwd.join(file);
    std::fs::read_to_string(&path).with_context(|| format!("{}: can't read {what}", path.display()))
}

/// The plan file in `file`, read: JSON or TOML, its shared parts still in it.
fn read_file(ctx: &CliContext, file: &Path) -> anyhow::Result<PlanFile> {
    let text = read_input(ctx, file, "the plan")?;
    let format = Format::of(file, &text);
    PlanFile::parse(&text, format)
        .map_err(|err| anyhow::anyhow!("{}: the plan {err}", file.display()))
}

/// The plan in `file`, checked: every problem at once, as `ork plan check` says them. The file
/// comes back too, for `run` to keep as it was given.
fn read_checked(
    ctx: &CliContext,
    file: &Path,
    root: &Path,
    config: &OrkConfig,
) -> anyhow::Result<(Plan, PlanFile)> {
    let given = read_file(ctx, file)?;
    let plan = given.plan().map_err(|problems| {
        anyhow::anyhow!("the plan has problems:\n  {}", problems.join("\n  "))
    })?;
    let policy = CommandPolicy::new(&config.allow_commands);
    let runner = ProcessRunner::new(ctx.env.clone());
    let problems = plans::validate(&plan, root, &policy, config, runner.env());
    if !problems.is_empty() {
        bail!("the plan has problems:\n  {}", problems.join("\n  "));
    }
    Ok((plan, given))
}

/// A draft named by its job id or by its file under `.ork/drafts`: the job id.
fn draft_job_id(draft: &str) -> &str {
    let name = draft.rsplit(['/', '\\']).next().unwrap_or(draft);
    let name = name.strip_prefix("ork/").unwrap_or(name);
    name.strip_suffix(".toml")
        .or_else(|| name.strip_suffix(".json"))
        .unwrap_or(name)
}

/// `ork plan draft`: a read-only job whose answer is a plan (src/draft.rs). It runs here, like
/// `ork run`; the plan it hands in is a file to read, edit and start with `ork plan run`, or with
/// `--run` it starts at once when it passed, was checked and has no open questions.
pub async fn draft(ctx: &CliContext, args: DraftArgs) -> anyhow::Result<CommandResult> {
    // Said now: when the draft is done and paid for, it would only be a warning.
    if let Some(role) = &args.check_role {
        let config = config::load(&ctx.cwd, &ctx.env)?.config;
        crate::model::ModelClient::for_role(&config, role, &ctx.env)
            .with_context(|| format!("--check-role {role}"))?;
        crate::drain::refuse_if_drained(&config, &ctx.env, role)
            .with_context(|| format!("--check-role {role}"))?;
    }
    let mut continues = None;
    let mut old_role = None;
    let mut old_context = None;
    if let Some(draft) = &args.revise {
        let git = Git::new(ProcessRunner::new(ctx.env.clone()));
        let root = git.repo_root(&ctx.cwd).await?;
        let store = JobStore::new(&root);
        let old = draft_job_id(draft);
        let state = store
            .load(old)
            .with_context(|| format!("no draft {draft}"))?;
        if state.status.is_live() {
            bail!(
                "job {old} is {}: wait for it to end before revising it",
                state.status.as_str()
            );
        }
        if !store.paths(old).transcript.exists() {
            bail!("job {old}'s transcript is gone: there's no conversation to go on with");
        }
        let order = store.load_order(old)?;
        if order.answer != Some(crate::orders::Form::Plan) {
            bail!("job {old} isn't a draft: only a draft can be revised");
        }
        // Before anything is made: a draft that gave up may never have had a file.
        let file = crate::draft::file_of(&store, old);
        if !root.join(&file).is_file() {
            bail!("draft {old} has no plan to change ({file} isn't there)");
        }
        old_role = order.role.clone();
        old_context = order.context.clone();
        continues = Some(old.to_string());
    }
    let notes = match &args.from {
        Some(from) => {
            let notes = read_input(ctx, from, "the notes")?;
            if notes.trim().is_empty() {
                bail!("the notes are empty");
            }
            Some(notes)
        }
        None => None,
    };
    let (goal, context) = match notes {
        // What to change: the goal, the notes, or both.
        Some(notes) if continues.is_some() => {
            let notes = notes.trim();
            let change = match args.goal.as_deref().map(str::trim) {
                Some(goal) if !goal.is_empty() => format!("{goal}\n\n{notes}"),
                _ => notes.to_string(),
            };
            (change, old_context)
        }
        Some(notes) => {
            let goal = args
                .goal
                .clone()
                .unwrap_or_else(|| "Write the plan for what's decided in the context.".to_string());
            let context = crate::draft::context_of(&notes, args.context.as_deref());
            (goal, Some(context))
        }
        None if continues.is_some() => {
            let change = args
                .goal
                .clone()
                .filter(|goal| !goal.trim().is_empty())
                .context(
                    "--revise needs what to change: ork plan draft --revise DRAFT \"…\", or --from FILE",
                )?;
            (change, old_context)
        }
        None => {
            let goal = args.goal.filter(|goal| !goal.trim().is_empty());
            let goal = goal.context("what should the plan do? A goal, or your notes (--from)")?;
            (goal, args.context)
        }
    };
    let role = args.role.or(old_role);
    let mut paths = args.paths;
    if continues.is_none() {
        let asked = format!("{goal}\n{}", context.as_deref().unwrap_or_default());
        paths.extend(files_up_front(ctx, &asked).await);
    }
    let run_args = super::run::RunArgs {
        goal: Some(goal),
        context,
        paths,
        roles: role.into_iter().collect(),
        max_cost: args.max_cost,
        readonly: true,
        max_turns: Some(crate::draft::MAX_TURNS),
        // Where a plan starts too, unless it says otherwise: the model reads what its orders get.
        base: Some("head".into()),
        answer: Some(crate::orders::Form::Plan),
        continues,
        detach: args.detach,
        no_check: args.no_check,
        check_role: args.check_role,
        ..Default::default()
    };
    let mut result = super::run::run(ctx, run_args).await?;
    let Some(report) = &result.report else {
        return Ok(result); // in the background
    };
    let root = Git::new(ProcessRunner::new(ctx.env.clone()))
        .repo_root(&ctx.cwd)
        .await?;
    let drafted = report.draft.clone().unwrap_or_default();
    let text = match &drafted.file {
        Some(file) => Some(
            std::fs::read_to_string(root.join(file))
                .with_context(|| format!("reading the draft, {file}"))?,
        ),
        None => None,
    };
    let given = text.as_deref().and_then(|text| {
        let format = Format::of(Path::new(drafted.file.as_deref().unwrap_or_default()), text);
        PlanFile::parse(text, format).ok()
    });
    // `--out`: the plan goes there as well, as JSON for a `.json` file, else as TOML.
    let file = match (&args.out, &given) {
        (Some(out), Some(given)) => {
            let path = ctx.cwd.join(out);
            let body = if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                format!("{}\n", serde_json::to_string_pretty(&given.to_json())?)
            } else {
                given.to_toml()
            };
            std::fs::write(&path, body).with_context(|| format!("writing {}", path.display()))?;
            Some(out.display().to_string())
        }
        _ => drafted.file.clone(),
    };
    let plan: Option<Plan> = given.as_ref().and_then(|given| given.plan().ok());
    let passed = result.exit_code == crate::cli::exit::OK;
    let mut notes = Vec::new();

    ctx.say(&format!("{} · {}", report.status.as_str(), report.job));
    if !report.summary.is_empty() {
        ctx.say(&report.summary);
    }
    if let Some(reason) = &report.reason {
        ctx.say(&format!("reason: {reason}"));
    }
    if let (Some(plan), true) = (&plan, passed) {
        for o in plans::in_order(plan) {
            say_order(ctx, o);
        }
        notes = plans::notes(plan);
        // With `--run` the start says it.
        notes.extend(ask_the_keys(ctx, plan, !args.run).await);
        for note in &notes {
            ctx.say(note);
        }
        say_checked(ctx, &drafted);
    }
    for problem in &drafted.problems {
        ctx.say(&format!("✗ {problem}"));
    }
    for role in &drafted.left_out {
        ctx.say(&format!(
            "! the notes name `{role}`, and the plan has it in no field: is that who does the work?"
        ));
    }
    let assumed: Vec<&str> = given.as_ref().map(PlanFile::assumed).unwrap_or_default();
    for line in &assumed {
        ctx.say(&format!("~ assumed: {line}"));
    }
    for question in &report.open_questions {
        ctx.say(&format!("? {question}"));
    }
    let mut started = None;
    match &file {
        Some(file) if passed => {
            let next = format!(
                "next: read {file} against the code, change what's wrong, then ork plan run {file}"
            );
            match why_not_started(&drafted, &report.open_questions) {
                // Read while it works: a wrong order costs cents, and can be retried or dropped.
                None if args.run => {
                    // From the root: the command may have been called in a folder below it.
                    let run_args = RunArgs {
                        file: Some(root.join(file)),
                        detach: true,
                        resume: None,
                        auto_retries: None,
                    };
                    // The draft is there and valid whatever comes of starting it.
                    match run_plan(ctx, run_args).await {
                        Ok(plan) => started = plan.data.map(|data| data["plan"]["id"].clone()),
                        Err(err) => {
                            ctx.say(&format!("not started: {err:#}"));
                            ctx.say(&next);
                        }
                    }
                }
                Some(why) if args.run => {
                    ctx.say(&format!("not started: {why}"));
                    ctx.say(&next);
                }
                _ => ctx.say(&next),
            }
        }
        Some(file) => ctx.say(&format!(
            "the last draft: {file} · once it's fixed: ork plan check {file}"
        )),
        None => ctx.say(&format!(
            "no draft · ork logs {} says how it went",
            report.job
        )),
    }

    result.data = Some(json!({
        "job": report.job,
        "file": file,
        // As it was written, not as it was read: with the fields it left out left out.
        "plan": given.as_ref().map(PlanFile::to_json),
        "notes": notes,
        // What the drafter settled itself: to look over, nothing waits for it.
        "assumed": assumed,
        "problems": drafted.problems,
        "checked": drafted.checked,
        "left_out": drafted.left_out,
        // With `--run`: the id of the plan that runs now; null when something was in the way.
        "started": started,
    }));
    Ok(result)
}

/// What the drafter gets to see without asking: the project's rules and the files that `asked` names, as HEAD has
/// them, since that's what it reads. None that are secret, and none at all when git or the config can't say: the
/// job itself says what's wrong then.
async fn files_up_front(ctx: &CliContext, asked: &str) -> Vec<String> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let Ok(root) = git.repo_root(&ctx.cwd).await else {
        return Vec::new();
    };
    let secrets = config::load(&ctx.cwd, &ctx.env).and_then(|loaded| {
        let ours = &loaded.config.secrets;
        crate::secrets::Secrets::new(&ours.deny, &ours.allow)
    });
    let (Ok(files), Ok(secrets)) = (git.files_at(&root, "HEAD").await, secrets) else {
        return Vec::new();
    };
    let sizes: std::collections::HashMap<String, u64> = files.into_iter().collect();
    let mut names: Vec<String> = sizes
        .keys()
        .filter(|path| !secrets.is_secret(path))
        .cloned()
        .collect();
    names.sort();
    crate::draft::named_files(asked, &names, |path| sizes.get(path).copied())
}

/// What keeps `--run` from starting a valid draft: a role your notes name and it has in no field, a question only
/// you can answer, or that nobody has read it. Findings don't: they went back to the drafter.
fn why_not_started(drafted: &crate::draft::Draft, questions: &[String]) -> Option<String> {
    if !drafted.left_out.is_empty() {
        return Some(format!(
            "the notes name {}, and the plan has it in no field",
            crate::draft::in_words(&drafted.left_out)
        ));
    }
    if !questions.is_empty() {
        return Some("open questions".into());
    }
    match &drafted.checked {
        None => Some("nobody checked it".into()),
        Some(checked) => checked
            .unchecked
            .as_ref()
            .map(|why| format!("nobody checked it ({why})")),
    }
}

/// What the keys that a plan spends from have left (src/key_left.rs): lines for whoever reads the plan,
/// and with `warn` a warning when it's less than such jobs usually cost.
async fn ask_the_keys(ctx: &CliContext, plan: &Plan, warn: bool) -> Vec<String> {
    let Ok(loaded) = config::load(&ctx.cwd, &ctx.env) else {
        return Vec::new();
    };
    let found = crate::key_left::for_plan(plan, &loaded.config, &ctx.env).await;
    for message in found.warnings.into_iter().filter(|_| warn) {
        ctx.emit(OrkEvent::Warning {
            code: "low_budget".into(),
            message,
        });
    }
    found.notes
}

/// The second model's check, after the orders: nothing found, the findings (they went back to the
/// drafter), or why there was no check.
fn say_checked(ctx: &CliContext, drafted: &crate::draft::Draft) {
    let Some(checked) = &drafted.checked else {
        return;
    };
    if let Some(why) = &checked.unchecked {
        ctx.say(&format!("not checked: {why}"));
        return;
    }
    for missed in &checked.missed {
        ctx.say(&format!("not checked: {missed}"));
    }
    if checked.findings.is_empty() {
        ctx.say(&format!("checked by {}: nothing found", checked.model));
        return;
    }
    // The drafter has them in full, and so does --json.
    for (i, finding) in checked.findings.iter().enumerate() {
        let what = crate::text::ellipsize(&finding.what.replace('\n', " "), 200);
        ctx.say(&format!("{}  {}  {what}", i + 1, finding.order));
    }
    ctx.say("sent back to the drafter");
}

/// One order of a draft, for people: its id, what it needs, what it may change, its goal's start.
fn say_order(ctx: &CliContext, o: &PlanOrder) {
    let needs = if o.needs.is_empty() {
        String::new()
    } else {
        format!(" · needs {}", o.needs.join(", "))
    };
    ctx.say(&format!("{}{needs}", o.id));
    let goal = o.order.goal.trim().lines().next().unwrap_or_default();
    ctx.say(&format!("  {}", crate::text::ellipsize(goal, 100)));
    ctx.say(&format!("  changes {}", o.order.write_scope.join(", ")));
}

async fn check(ctx: &CliContext, args: CheckArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let loaded = config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let (plan, _) = read_checked(ctx, &args.file, &root, config)?;

    let orders = plans::in_order(&plan);
    for o in &orders {
        ctx.say(&o.id);
        if !o.needs.is_empty() {
            ctx.say(&format!("  needs {}", o.needs.join(", ")));
        }
    }
    let mut notes = plans::notes(&plan);
    notes.extend(ask_the_keys(ctx, &plan, true).await);
    for note in &notes {
        ctx.say(note);
    }
    let mut may_overlap: Vec<Vec<String>> = vec![Vec::new(); orders.len()];
    for (i, j) in plans::overlaps(&orders) {
        may_overlap[i].push(orders[j].id.clone());
        may_overlap[j].push(orders[i].id.clone());
    }

    let data = json!({
        "orders": orders.iter().enumerate().map(|(i, o)| json!({
            "id": o.id,
            "needs": o.needs,
            "may_overlap": may_overlap[i],
        })).collect::<Vec<_>>(),
        "width": plans::widest(&plan),
    });
    Ok(CommandResult::ok_with(data))
}

/// `ork plan show`: a plan as text to read before it runs. A file (JSON or TOML, `-` for stdin)
/// or a plan id.
pub async fn show(ctx: &CliContext, args: ShowArgs) -> anyhow::Result<CommandResult> {
    let (plan, file) = if plans::is_plan_id(&args.target) {
        let (_, _, store) = open(ctx).await?;
        (
            store.load_plan(&args.target)?,
            store.load_file(&args.target),
        )
    } else {
        let given = read_file(ctx, Path::new(&args.target))?;
        let plan = given.plan().map_err(|problems| {
            anyhow::anyhow!("the plan has problems:\n  {}", problems.join("\n  "))
        })?;
        (plan, Some(given))
    };
    let shared = file.as_ref().and_then(PlanFile::context);
    if let Some(name) = &plan.name {
        ctx.say(name);
    }
    if let Some(notes) = file.as_ref().and_then(PlanFile::notes) {
        ctx.say("notes:");
        for line in notes.lines() {
            ctx.say(&format!("  {line}"));
        }
    }
    let assumed = file.as_ref().map(PlanFile::assumed).unwrap_or_default();
    if !assumed.is_empty() {
        ctx.say("assumed, by whoever drafted it:");
        for line in assumed {
            ctx.say(&format!("  {line}"));
        }
    }
    if !plan.checks.is_empty() {
        ctx.say("checks:");
        for check in &plan.checks {
            ctx.say(&format!("  {check}"));
        }
    }
    if let Some(max_parallel) = plan.max_parallel {
        ctx.say(&format!("at most {max_parallel} at once (max_parallel)"));
    }
    if let Some(shared) = shared {
        ctx.say("context:");
        for line in shared.lines() {
            ctx.say(&format!("  {line}"));
        }
    }
    // What an order runs when it says nothing: said here once, and not again below.
    let default_checks = file.as_ref().and_then(|file| file.default("checks"));
    let listed = default_checks.and_then(serde_json::Value::as_array);
    if let Some(checks) = listed.filter(|checks| !checks.is_empty()) {
        ctx.say("checks of an order that has none of its own:");
        for check in checks {
            ctx.say(&format!("  {}", check.as_str().unwrap_or_default()));
        }
    }
    for o in plans::in_order(&plan) {
        ctx.say("");
        let mut head = o.id.clone();
        if !o.needs.is_empty() {
            head.push_str(&format!(" · needs {}", o.needs.join(", ")));
        }
        if let Some(role) = &o.order.role {
            head.push_str(&format!(" · role {role}"));
        }
        if let Some(kind) = &o.order.kind {
            head.push_str(&format!(" · kind {kind}"));
        }
        ctx.say(&head);
        if !o.order.write_scope.is_empty() {
            ctx.say(&format!("  may change: {}", o.order.write_scope.join(", ")));
        }
        if !o.order.paths.is_empty() {
            ctx.say(&format!("  reads: {}", o.order.paths.join(", ")));
        }
        let checks = serde_json::to_value(&o.order.checks).ok();
        if !o.order.checks.is_empty() && checks.as_ref() != default_checks {
            ctx.say("  checks:");
            for check in &o.order.checks {
                ctx.say(&format!("    {check}"));
            }
        }
        let goal = o.order.goal.trim_end();
        if !goal.is_empty() {
            let mut lines = goal.lines();
            ctx.say(&format!("  goal: {}", lines.next().unwrap_or_default()));
            for line in lines {
                ctx.say(&format!("    {line}"));
            }
        }
        if let Some(own) = own_context(o.order.context.as_deref(), shared) {
            ctx.say("  context:");
            for line in own.lines() {
                ctx.say(&format!("    {line}"));
            }
        }
    }
    Ok(CommandResult::ok_with(json!({ "plan": plan })))
}

/// An order's own context: the shared text at its start taken off.
fn own_context<'a>(context: Option<&'a str>, shared: Option<&str>) -> Option<&'a str> {
    let text = context?.trim_end();
    let own = match shared {
        Some(shared) => text
            .strip_prefix(shared)
            .map(|rest| rest.trim_start_matches('\n'))
            .unwrap_or(text),
        None => text,
    };
    let own = own.trim();
    (!own.is_empty()).then_some(own)
}

/// `ork plan resume`: carry on with a plan that's there, here or in the background.
async fn resume(ctx: &CliContext, args: ResumeArgs) -> anyhow::Result<CommandResult> {
    let args = RunArgs {
        file: None,
        detach: args.detach,
        resume: Some(args.plan),
        auto_retries: None,
    };
    run_plan(ctx, args).await
}

/// `ork plan run`: a new plan from a file (checked first), or one to carry on with (`resume`); here (it waits, like
/// `ork run`) or in its own background process (`--detach`).
pub async fn run_plan(ctx: &CliContext, args: RunArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let loaded = config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let problems = config.validate();
    if !problems.is_empty() {
        bail!("the config has problems:\n  {}", problems.join("\n  "));
    }
    let plans = PlanStore::new(&root);
    let env = super::run::worker_env(ctx);
    let id = match (&args.resume, &args.file) {
        (Some(id), _) => {
            let state = plans.load(id)?;
            if matches!(
                state.status,
                PlanStatus::Done | PlanStatus::Applied | PlanStatus::Discarded
            ) {
                bail!(
                    "plan {id} is {}: there's nothing to carry on with",
                    state.status.as_str()
                );
            }
            id.clone()
        }
        (None, Some(file)) => {
            let (mut plan, given) = read_checked(ctx, file, &root, config)?;
            // Same warning as `ork run`: a Node folder with no node_modules in your checkout
            // fails in a job, which has only tracked files.
            let mut checks: Vec<String> = plan.checks.clone();
            for order in &plan.orders {
                checks.extend(order.order.checks.iter().cloned());
            }
            if let Some(message) = super::run::not_installed_warning(&root, config, &checks) {
                ctx.emit(OrkEvent::Warning {
                    code: "not_installed".into(),
                    message,
                });
            }
            ask_the_keys(ctx, &plan, true).await;
            for (role, message) in &loaded.redefined {
                // An order without a role goes to one of the pool, or to the default one.
                let pool = &config.routing.pool;
                let picked =
                    pool.contains(role) || (pool.is_empty() && role == config.default_role());
                let uses = |order: &plans::PlanOrder| match order.order.role.as_deref() {
                    open if crate::routing::wants_routing(open) => picked,
                    named => named == Some(role.as_str()),
                };
                if plan.orders.iter().any(uses) {
                    ctx.emit(OrkEvent::Warning {
                        code: "role_changed".into(),
                        message: message.clone(),
                    });
                }
            }
            if let Some(times) = args.auto_retries {
                plan.auto_retries = times;
            }
            crate::sandbox::check(&config.sandbox, &ctx.env)?;
            git.claim_ork_dir(&root).await?;
            let head = git
                .head_sha(&root)
                .await
                .context("the repository has no commits yet")?;
            let base = plan.base.clone().unwrap_or_else(|| "head".to_string());
            let base_sha = if base == "worktree" {
                git.snapshot(&root).await?.unwrap_or(head)
            } else {
                if !git.is_clean(&root).await? {
                    ctx.emit(OrkEvent::Warning {
                        code: "dirty_checkout".into(),
                        message: "your checkout has uncommitted changes; the plan starts from \
                                  HEAD, so they're not in it (\"base\": \"worktree\" takes them)"
                            .into(),
                    });
                }
                head
            };
            let state = plans.create(&plan, &base, &base_sha)?;
            plans.save_file(&state.id, &given)?;
            let started = OrkEvent::Plan {
                plan: state.id.clone(),
                name: state.name.clone(),
                orders: state.orders.iter().map(|o| o.id.clone()).collect(),
                branch: state.branch.clone(),
                base: state.base.clone(),
            };
            ctx.emit(started.clone());
            FileSink::new(plans.paths(&state.id).events).emit(&started);
            if let Some(dir) =
                crate::queue::state_dir(&ctx.env).filter(|_| ctx.env.get("ORK_EVAL").is_none())
            {
                let _ = crate::jobs::remember_repo(&dir, &root);
            }
            state.id
        }
        (None, None) => bail!("name a plan file"),
    };

    if args.detach {
        let exe = detach::ork_exe(&env)?;
        let started = detach::spawn_detached(
            &exe,
            &["__plan".to_string(), id.clone()],
            &root,
            &env,
            &plans.paths(&id).log,
        )?;
        if let Detached::InCallersJob = started {
            ctx.emit(OrkEvent::Warning {
                code: "worker_in_job".into(),
                message: "the plan's process couldn't leave this program's job object: if \
                          whatever started ork closes it, the plan stops too (ork plan \
                          resume carries on)"
                    .into(),
            });
        }
        ctx.say(&format!(
            "plan {id} runs in the background; its state: .ork/plans/{id}/state.json"
        ));
        let state = plans.load(&id)?;
        return Ok(
            CommandResult::new(PlanStatus::Running.as_str(), crate::cli::exit::OK)
                .with_data(json!({ "plan": state })),
        );
    }

    let _lock = plans.lock(&id)?;
    let file: Arc<dyn EventSink> = Arc::new(FileSink::new(plans.paths(&id).events));
    let events = CompositeSink(vec![ctx.events.clone(), file]);
    let state = crate::scheduler::run(&root, &id, config, &env, &events, &ctx.cancel).await?;
    Ok(ended(ctx, &git, &root, &state).await)
}

/// `ork __plan ID`: runs the plan to where it stops, its events going only to its events.jsonl
/// (its own output is worker.log).
pub async fn work(ctx: &CliContext, args: WorkArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let plans = PlanStore::new(&root);
    let id = args.plan.as_str();
    plans.load(id)?;
    let lock = plans.lock(id)?;
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let events = FileSink::new(plans.paths(id).events);
    let ran = crate::scheduler::run(&root, id, &config, &ctx.env, &events, &ctx.cancel).await;
    // Nobody waits for the message: a retry may start the plan's next process meanwhile.
    drop(lock);
    let ended = match &ran {
        Ok(state) => Some(state.clone()),
        // Its process stops here and the plan stands still: that's worth a call too. The state on
        // disk stays as it is, for `ork plan resume`.
        Err(_) => plans.load(id).ok().map(|state| PlanState {
            status: PlanStatus::Error,
            ..state
        }),
    };
    if let Some(ended) = ended {
        crate::notify::notify_plan(&config, &ctx.env, &ended, &events).await;
    }
    Ok(finished(ctx, &ran?, false))
}

/// The end of a plan for whoever waited for it: all that the next move needs, so nobody has to look again
/// (v0.9.5 T02). What each stuck order asks or why it's held, with its commands; the findings in full;
/// and a finished plan's diff in parts that an agent's shell shows whole, to read side by side.
async fn ended(ctx: &CliContext, git: &Git, root: &Path, state: &PlanState) -> CommandResult {
    let mut result = finished(ctx, state, true);
    let jobs = JobStore::new(root);
    say_environment(ctx, state);
    for o in &state.orders {
        if !matches!(o.status, OrderStatus::Held | OrderStatus::Waiting) {
            continue;
        }
        let last = o.job.as_ref().and_then(|job| jobs.last_rung(job).ok());
        let last = last.map(|(last, _)| last);
        let job = last.as_ref().map(|job| format!(" job {job}"));
        ctx.say(&format!(
            "  {} {}{}: {}",
            o.id,
            o.status.as_str(),
            job.unwrap_or_default(),
            o.reason.as_deref().unwrap_or("no reason given")
        ));
        say_stuck(ctx, root, &jobs, state, o, last.as_deref());
    }
    // What the orders' commands left outside their scopes is on the plan's branch: said here, before someone applies it.
    let mut outside = serde_json::Map::new();
    // And whether their tests notice mistakes: what's not noticed is worth more of someone's time than the tests are.
    let mut covers = crate::mistakes::Covers::default();
    let mut missed = serde_json::Map::new();
    for o in state
        .orders
        .iter()
        .filter(|o| o.status == OrderStatus::Merged)
    {
        let last = o.job.as_ref().and_then(|job| jobs.last_rung(job).ok());
        let report = last.and_then(|(last, _)| jobs.load_report(&last).ok().flatten());
        let Some(report) = report else { continue };
        let files = report.outside_scope;
        if !files.is_empty() {
            ctx.say(&format!("  {} {}", o.id, super::jobs::outside_line(&files)));
            outside.insert(o.id.clone(), json!(files));
        }
        if let Some(tests) = report.covers {
            if !tests.unnoticed.is_empty() {
                missed.insert(o.id.clone(), json!(tests.unnoticed));
            }
            covers.add(tests);
        }
    }
    if covers.tried > 0 {
        ctx.say(&super::jobs::covers_line(&covers));
    }
    let mut parts = None;
    if state.status == PlanStatus::Done {
        // A diff that can't be read now doesn't undo a plan that's done.
        let split = super::jobs::diff_parts(git, root, &state.base_sha, &state.branch).await;
        if let Ok(split) = split
            && !split.parts.is_empty()
        {
            let all = split.parts.len();
            let commands: Vec<String> = (1..=all)
                .map(|n| format!("ork diff {} --part {n}", state.id))
                .collect();
            let files = split.files();
            ctx.say(&format!(
                "read it{}: {} · {files} file{}{}",
                if all == 1 { "" } else { ", all at once" },
                commands.join(" · "),
                if files == 1 { "" } else { "s" },
                super::jobs::left_out(&split)
            ));
            parts = Some(all);
        }
        let fix = match state.findings.is_empty() {
            true => String::new(),
            false => format!("ork plan fix {} NUMBERS · ", state.id),
        };
        ctx.say(&format!(
            "then: {fix}ork plan report {id} (for the pull request) · ork plan apply {id}",
            id = state.id
        ));
    }
    let next = next_command(state, false, asked_by(state, &jobs).as_deref());
    if state.status == PlanStatus::Error {
        ctx.say(&format!("next: {next}"));
    }
    if let Some(data) = result.data.as_mut().and_then(|data| data.as_object_mut()) {
        data.insert("next".into(), json!(next));
        if let Some(parts) = parts {
            data.insert("diff_parts".into(), json!(parts));
        }
        if !outside.is_empty() {
            data.insert("outside_scope".into(), json!(outside));
        }
        if covers.tried > 0 {
            data.insert(
                "covers".into(),
                json!({ "tried": covers.tried, "noticed": covers.noticed, "unnoticed": missed }),
            );
        }
    }
    result
}

/// The plan's result: its state, and a few lines for people; its findings `in_full` or a line each.
fn finished(ctx: &CliContext, state: &PlanState, in_full: bool) -> CommandResult {
    let (merged, all) = state.merged();
    ctx.say(&match state.status {
        PlanStatus::Done => format!(
            "plan {} done: {merged} of {all} orders merged on {}",
            state.id, state.branch
        ),
        PlanStatus::Waiting => format!(
            "plan {} waits for you ({}): {merged} of {all} orders merged on {}",
            state.id,
            state.reason.as_deref().unwrap_or("held"),
            state.branch
        ),
        other => format!(
            "plan {} {}{}",
            state.id,
            other.as_str(),
            state
                .reason
                .as_ref()
                .map(|r| format!(": {r}"))
                .unwrap_or_default()
        ),
    });
    if let Some(width) = &state.width {
        ctx.say(&width_line(state, width));
    }
    say_flaky(ctx, state);
    say_findings(ctx, state, in_full);
    CommandResult::new(state.status.as_str(), state.status.exit_code())
        .with_data(json!({ "plan": state }))
}

/// How much of a finding a status shows: a chief asks for it again and again, and reads one in full
/// when it's time to judge it.
const FINDING_CHARS: usize = 110;

/// The reviews' findings, after the orders: each numbered by its place in the plan's state, in
/// full with the case under it when that's asked for. A review that gave no answer is said by name, not counted as finding nothing;
/// `reviews: nothing found` only when every one that was asked for has answered clean.
fn say_findings(ctx: &CliContext, state: &PlanState, in_full: bool) {
    if !state.findings.is_empty() {
        ctx.say("findings:");
        for (i, found) in state.findings.iter().enumerate() {
            let what = match in_full {
                true => found.finding.what.clone(),
                false => crate::text::ellipsize(&found.finding.what, FINDING_CHARS),
            };
            ctx.say(&format!(
                "  {}  {}  {}:{}  {what}",
                i + 1,
                found.order,
                found.finding.path,
                found.finding.line,
            ));
            if in_full && !found.finding.case.is_empty() {
                ctx.say(&format!("      {}", found.finding.case));
            }
            if let Some(proof) = &found.proof {
                ctx.say(&format!("      {}", proof.line()));
            }
        }
        if !in_full {
            ctx.say(&format!(
                "  in full: ork plan status {} --findings",
                state.id
            ));
        }
    }
    for order in &state.unreviewed {
        ctx.say(&format!("no review of {order}: it gave no answer"));
    }
    let running: Vec<&str> = state
        .orders
        .iter()
        .filter(|o| o.review.is_some())
        .map(|o| o.id.as_str())
        .collect();
    if !running.is_empty() {
        ctx.say(&format!("being reviewed: {}", running.join(", ")));
    } else if state.findings.is_empty()
        && state.unreviewed.is_empty() // one that couldn't start is in there too
        && state.orders.iter().any(|o| !o.reviews.is_empty())
    {
        ctx.say("reviews: nothing found");
    }
}

/// The repo and its plans, from wherever in it `ork` runs.
async fn open(ctx: &CliContext) -> anyhow::Result<(Git, PathBuf, PlanStore)> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let plans = PlanStore::new(&root);
    Ok((git, root, plans))
}

/// The hint for a plan whose process is gone.
fn stale_hint(id: &str) -> String {
    format!("plan {id}'s process is gone (its heartbeat stopped): ork plan resume {id}")
}

/// A plan check that fails on the plan's branch as it is, when the plan waits for that.
fn say_environment(ctx: &CliContext, state: &PlanState) {
    if state.waits_for_environment()
        && let Some(check) = state.failing_check()
    {
        let output = format!("{} exited {}:\n{}", check.cmd, check.exit, check.tail);
        for line in plans::detail_excerpt(&output, 6) {
            ctx.say(&format!("      {line}"));
        }
        ctx.say(&format!(
            "      next: fix it, then ork plan retry {id} (it goes on even if the check still fails) \
             · another check: ork plan retry {id} --plan-check \"CMD\"",
            id = state.id
        ));
    }
}

/// The plan's checks that failed once and passed when they ran again.
fn say_flaky(ctx: &CliContext, state: &PlanState) {
    for check in &state.flaky {
        ctx.say(&format!(
            "  `{check}` failed once after a merge and passed when it ran again: a test in it isn't steady, maybe a new one"
        ));
    }
}

/// What an order that waits for someone needs: its question, or why it's held, and the commands that move
/// it on. Nothing for any other.
fn say_stuck(
    ctx: &CliContext,
    root: &Path,
    jobs: &JobStore,
    state: &PlanState,
    o: &plans::OrderState,
    last: Option<&str>,
) {
    if o.status == OrderStatus::Waiting {
        if let Some(question) = &o.detail {
            ctx.say(&format!("      asks: {question}"));
        }
        if let Some(job) = last {
            let refused = jobs
                .load_report(job)
                .ok()
                .flatten()
                .map(|report| report.refused_writes)
                .unwrap_or_default();
            if !refused.is_empty() {
                ctx.say(&format!(
                    "      wanted to change, outside its scope: {}",
                    refused.join(", ")
                ));
            }
            let scopes = scope_flags(&refused);
            ctx.say(&format!("      next: ork answer {job} \"…\"{scopes}"));
        }
    }
    if o.status == OrderStatus::Held {
        if let Some(detail) = &o.detail {
            for detail_line in plans::detail_excerpt(detail, 6) {
                ctx.say(&format!("      {detail_line}"));
            }
        }
        let report = last.and_then(|job| jobs.load_report(job).ok().flatten());
        let refused = report
            .as_ref()
            .map(|r| r.refused_writes.clone())
            .unwrap_or_default();
        if !refused.is_empty() {
            ctx.say(&format!(
                "      wanted to change, outside its scope: {}",
                refused.join(", ")
            ));
            let scopes = scope_flags(&refused);
            let keep = if last
                .and_then(|job| jobs.load(job).ok())
                .is_some_and(|j| j.status != crate::orders::JobStatus::Passed)
            {
                " --keep"
            } else {
                ""
            };
            ctx.say(&format!(
                "      next: ork plan retry {id} {order}{scopes}{keep}",
                id = state.id,
                order = o.id,
            ));
        }
        let (id, order) = (&state.id, &o.id);
        let again =
            format!("ork plan retry {id} {order} [--context \"…\"] [--role R] [--needs ORDER]");
        let moves = if o.reason.as_deref() == Some(plans::ENVIRONMENT) {
            format!(
                "ork plan merge {id} {order}, once what the check needs is there (or with --plan-check \"CMD\")"
            )
        } else if same_job(jobs, o).is_ok() {
            format!("{again} · ork plan merge {id} {order} as it is")
        } else {
            again
        };
        ctx.say(&format!(
            "      next: {moves} · ork plan drop {id} {order}{diff}",
            diff = last.map(|j| format!(" · ork diff {j}")).unwrap_or_default()
        ));
        let worktree = last.and_then(|job| jobs.load(job).ok());
        let worktree = worktree.map(|job| job.worktree);
        if let Some(worktree) =
            worktree.filter(|w| root.join(w).exists() && same_job(jobs, o).is_err())
        {
            let first = match report.is_some_and(|r| r.checks_pass) {
                true => "it ran out, but its checks pass: read the diff, then".to_string(),
                false => format!("or finish it in {worktree}, then"),
            };
            ctx.say(&format!(
                "      {first} ork plan merge {} {}",
                state.id, o.id
            ));
        }
    }
}

/// Holds the running orders whose jobs ended without passing since the plan's process went, as the scheduler would
/// when the plan goes on; the state as it is then. With a process running nothing changes: it does that itself.
fn take_in_ended(plans: &PlanStore, jobs: &JobStore, id: &str) -> anyhow::Result<PlanState> {
    let ended = |state: &PlanState| -> Vec<_> {
        let orders = state.orders.iter();
        let held = orders.filter_map(|o| Some((o.id.clone(), ended_hold(state, &o.id, jobs)?)));
        held.collect()
    };
    let state = plans.load(id)?;
    // The lock only when there's something to do: a plan that starts just now needs it.
    if ended(&state).is_empty() {
        return Ok(state);
    }
    let Ok(_lock) = plans.lock(id) else {
        return Ok(state);
    };
    let mut state = plans.load(id)?;
    for (order, (reason, detail)) in ended(&state) {
        hold(&mut state, &order, &reason, detail);
    }
    plans.save(&mut state)?;
    Ok(state)
}

/// `ork plan status`: the plan, each order (its last job, minutes, cost), and for each held order
/// why and what to do.
pub async fn status(ctx: &CliContext, args: StatusArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let jobs = JobStore::new(&root);
    let state = take_in_ended(&plans, &jobs, &args.plan)?;
    let plan = plans.load_plan(&args.plan)?;
    // Loaded once, for every running order's progress below.
    let config = super::jobs::config_for_status(ctx);
    let stale = plans.is_stale(&state);
    let (merged, all) = state.merged();
    ctx.say(&format!(
        "plan {}{} {}{} · {merged} of {all} merged on {}",
        state.id,
        state
            .name
            .as_ref()
            .map(|n| format!(" ({n})"))
            .unwrap_or_default(),
        state.status.as_str(),
        state
            .reason
            .as_ref()
            .map(|r| format!(": {r}"))
            .unwrap_or_default(),
        state.branch
    ));
    if stale {
        ctx.say(&format!("  {}", stale_hint(&state.id)));
    }
    if state.status == PlanStatus::Running
        && !stale
        && let Some(preparing) = &state.preparing
    {
        ctx.say(&format!("  preparing {preparing}"));
    }
    say_environment(ctx, &state);
    for o in &state.orders {
        let mut line = format!("  {:<12} {:<8}", o.id, o.status.as_str());
        let last = o
            .job
            .as_ref()
            .and_then(|job| jobs.last_rung(job).ok())
            .map(|(last, _)| last);
        if let Some(last) = &last {
            line.push_str(&format!(" job {last}"));
            if let Ok(Some(report)) = jobs.load_report(last) {
                line.push_str(&format!(" · {:.1} min", report.duration_s / 60.0));
                if let Some(cost) = report.cost.filter(|c| *c > 0.0) {
                    line.push_str(&format!(" · {}", crate::stats::money(cost)));
                }
            }
        }
        if o.status == OrderStatus::Pending
            && let Some(p) = plan.orders.iter().find(|p| p.id == o.id)
            && !p.needs.is_empty()
        {
            line.push_str(&format!(" · needs {}", p.needs.join(", ")));
        }
        if let Some(reason) = &o.reason {
            line.push_str(&format!(": {reason}"));
        }
        if o.recovered > 0 {
            // The job it has, unless its next one hasn't started yet; the ones before it.
            let before = match o.jobs.split_last() {
                Some((_, before)) if o.recovery.is_none() => before,
                _ => &o.jobs[..],
            };
            line.push_str(&format!(
                " · tried again by itself {} (before: job {})",
                if o.recovered == 1 {
                    "once".to_string()
                } else {
                    format!("{} times", o.recovered)
                },
                before.join(", ")
            ));
        }
        ctx.say(&line);
        if o.status == OrderStatus::Running
            && let Some(last) = &last
            && let Ok(job) = jobs.load(last)
            && job.status.is_live()
        {
            let progress = super::jobs::job_progress(&jobs, last, &job, &config);
            ctx.say(&format!("      {}", progress.line()));
        }
        if o.status == OrderStatus::Running
            && let Some(last) = &last
            && let Ok(job) = jobs.load(last)
            && job.status == crate::orders::JobStatus::Passed
        {
            ctx.say("      passed, merges when the plan goes on");
        }
        say_stuck(ctx, &root, &jobs, &state, o, last.as_deref());
    }
    if let Some(width) = &state.width {
        ctx.say(&width_line(&state, width));
    }
    say_flaky(ctx, &state);
    say_findings(ctx, &state, args.findings);
    // For a session that didn't start the plan: where to read what it's about, in a line, since a
    // chief asks for this status again and again.
    let file = plans.load_file(&args.plan);
    if file.is_some_and(|f| f.notes().is_some() || f.context().is_some()) {
        ctx.say(&format!("what was decided: ork plan show {}", state.id));
    }
    let next = next_command(&state, stale, asked_by(&state, &jobs).as_deref());
    ctx.say(&format!("next: {next}"));
    Ok(
        CommandResult::new(state.status.as_str(), state.status.exit_code())
            .with_data(json!({ "plan": state, "stale": stale, "next": next })),
    )
}

/// `--scope FILE` for each file a job was refused, for the command ork suggests. A model wrote those
/// paths and an agent runs the command: one with anything but plain characters is left out (the line
/// above names it).
pub fn scope_flags(refused: &[String]) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-".contains(c);
    refused
        .iter()
        .filter(|file| file.chars().all(plain) && !file.starts_with('-'))
        .map(|file| format!(" --scope {file}"))
        .collect()
}

/// What someone can do at once, as a command: answer the first order that asks (its last rung, when
/// it climbed), else take the one that ran out with its checks passing.
fn asked_by(state: &PlanState, jobs: &JobStore) -> Option<String> {
    let waiting = state
        .orders
        .iter()
        .find(|o| o.status == OrderStatus::Waiting);
    let Some(waiting) = waiting else {
        // One that ran out with its checks passing has its work done, as far as they can tell.
        let done = state.orders.iter().find(|o| {
            let last = super::open::asking(jobs, o.job.as_deref());
            let report = last.and_then(|job| jobs.load_report(&job).ok().flatten());
            o.status == OrderStatus::Held && report.is_some_and(|r| r.checks_pass)
        })?;
        return Some(format!("ork plan merge {} {}", state.id, done.id));
    };
    let job = super::open::asking(jobs, waiting.job.as_deref())?;
    // Refused files go along, as under the order itself.
    let refused = jobs.load_report(&job).ok().flatten();
    let scopes = scope_flags(&refused.map(|r| r.refused_writes).unwrap_or_default());
    Some(format!("ork answer {job} \"…\"{scopes}"))
}

/// The one move to make next: what the plan waits for, or where it goes from here. `asks`: what
/// someone can do at once ([`asked_by`]). A question comes before a held order: its job has its work open.
pub fn next_command(state: &PlanState, stale: bool, asks: Option<&str>) -> String {
    if stale {
        return format!("ork plan resume {}", state.id);
    }
    match state.status {
        PlanStatus::Running => format!("ork plan wait {}", state.id),
        PlanStatus::Waiting => {
            let held = state.orders.iter().find(|o| o.status == OrderStatus::Held);
            match (asks, held) {
                (Some(answer), _) => answer.to_string(),
                (None, Some(order)) => format!("ork plan retry {} {}", state.id, order.id),
                // Its checks fail before any merge.
                (None, None) => format!("ork plan retry {}", state.id),
            }
        }
        PlanStatus::Done => format!("ork plan apply {}", state.id),
        PlanStatus::Error => format!("ork plan resume {}", state.id),
        PlanStatus::Applied | PlanStatus::Discarded => "nothing to do".to_string(),
    }
}

/// How wide a plan ran, one line for people (`ork plan status`): `5 orders in 14.0 min · 31.2 min of
/// work · 2.2 at once · 3 or more for 52%`.
fn width_line(state: &PlanState, width: &PlanWidth) -> String {
    let ran = state.orders.iter().filter(|o| !o.jobs.is_empty()).count();
    format!(
        "  {ran} order{} in {:.1} min · {:.1} min of work · {:.1} at once · 3 or more for {:.0}%",
        if ran == 1 { "" } else { "s" },
        width.wall_s / 60.0,
        width.job_s / 60.0,
        width.average,
        width.share_3 * 100.0
    )
}

/// `ork plan wait`: until the plan isn't running any more. A plan whose process is gone is an
/// error, with the way to carry on. With `--change`, until the first actionable change in its
/// events (or the plan ends), with a cursor for the next wait.
pub async fn wait(ctx: &CliContext, args: WaitArgs) -> anyhow::Result<CommandResult> {
    let (git, root, plans) = open(ctx).await?;
    let deadline = args
        .timeout
        .map(|s| tokio::time::Instant::now() + std::time::Duration::from_secs(s));
    let mut cursor = args.since.unwrap_or(0);
    loop {
        let state = plans.load(&args.plan)?;
        let over = state.status != PlanStatus::Running;
        if args.change {
            // The log after the state: once the plan has ended, all of it is there.
            let log = std::fs::read(plans.paths(&args.plan).events).unwrap_or_default();
            let (changes, seen) = plans::changes_in(&log, cursor);
            cursor = seen;
            if over || !changes.is_empty() {
                let jobs = JobStore::new(&root);
                return Ok(changed(ctx, &jobs, &state, changes, cursor));
            }
        } else if over {
            return Ok(ended(ctx, &git, &root, &state).await);
        }
        if plans.is_stale(&state) {
            bail!("{}", stale_hint(&state.id));
        }
        if deadline.is_some_and(|d| tokio::time::Instant::now() >= d) || ctx.cancel.is_cancelled() {
            if args.change {
                let data = json!({
                    "plan": state.id,
                    "timed_out": true,
                    "changes": [],
                    "cursor": cursor,
                    "next": format!("ork plan wait {} --change --since {cursor}", state.id),
                });
                return Ok(
                    CommandResult::new(state.status.as_str(), crate::cli::exit::OK).with_data(data),
                );
            }
            return Ok(
                CommandResult::new(state.status.as_str(), crate::cli::exit::OK)
                    .with_data(json!({ "plan": state, "timed_out": true })),
            );
        }
        tokio::select! {
            _ = ctx.cancel.cancelled() => {}
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
    }
}

/// What a `--change` wait hands over: what happened, how far the plan is, and the next command. Not
/// the plan's whole state: whoever waits reads this after every change.
fn changed(
    ctx: &CliContext,
    jobs: &JobStore,
    state: &PlanState,
    mut changes: Vec<plans::PlanChange>,
    cursor: usize,
) -> CommandResult {
    for change in &mut changes {
        // A review's event names its jobs, not the order.
        if change.order.is_none()
            && let Some(job) = &change.job
        {
            change.order = state
                .orders
                .iter()
                .find(|o| o.reviews.contains(job))
                .map(|o| o.id.clone());
        }
        say_change(ctx, change);
    }
    let (merged, all) = state.merged();
    let next = match state.status {
        PlanStatus::Running => format!("ork plan wait {} --change --since {cursor}", state.id),
        _ => next_command(state, false, asked_by(state, jobs).as_deref()),
    };
    ctx.say(&format!(
        "plan {} {}: {merged} of {all} merged",
        state.id,
        state.status.as_str()
    ));
    ctx.say(&format!("next: {next}"));
    CommandResult::new(state.status.as_str(), state.status.exit_code()).with_data(json!({
        "plan": state.id,
        "changes": changes,
        "cursor": cursor,
        "merged": merged,
        "orders": all,
        "next": next,
    }))
}

/// A change in a line: `merged   critic`, `review   critic: 4 findings`.
fn say_change(ctx: &CliContext, change: &plans::PlanChange) {
    let order = change.order.as_deref().unwrap_or_default();
    let detail = change.detail.as_deref();
    let detail = detail.map(|d| format!(": {d}")).unwrap_or_default();
    ctx.say(&format!("{:<8} {order}{detail}", change.kind));
}

/// Leaves `request` for the plan's process, and starts one when none runs (a plan that waits has
/// none): marked `running` first, under its lock, so a `wait` right after doesn't see it waiting.
fn send(
    ctx: &CliContext,
    root: &Path,
    plans: &PlanStore,
    id: &str,
    request: &Request,
) -> anyhow::Result<()> {
    plans.request(id, request)?;
    wake(ctx, root, plans, id)
}

/// Starts the plan's process when none runs (a plan that waits has none): marked `running` first,
/// under its lock, so a `wait` right after doesn't see it waiting. With a process running, nothing:
/// it sees what changed at its next look.
pub fn wake(ctx: &CliContext, root: &Path, plans: &PlanStore, id: &str) -> anyhow::Result<()> {
    let Ok(lock) = plans.lock(id) else {
        // Its process holds the lock: it applies the request within a second.
        return Ok(());
    };
    let mut state = plans.load(id)?;
    state.status = PlanStatus::Running;
    state.reason = None;
    state.finished_at = None;
    plans.save(&mut state)?;
    plans.beat(id)?;
    drop(lock);
    let env = super::run::worker_env(ctx);
    let exe = detach::ork_exe(&env)?;
    detach::spawn_detached(
        &exe,
        &["__plan".to_string(), id.to_string()],
        root,
        &env,
        &plans.paths(id).log,
    )?;
    Ok(())
}

/// The plan and its state, for a move on one of its orders: refused once the plan has landed or
/// gone.
fn for_a_move(plans: &PlanStore, id: &str) -> anyhow::Result<(Plan, PlanState)> {
    let state = plans.load(id)?;
    if matches!(state.status, PlanStatus::Applied | PlanStatus::Discarded) {
        bail!("plan {id} is {}", state.status.as_str());
    }
    let mut plan = plans.load_plan(id)?;
    let mut state = state;
    plans::with_requests(&mut plan, &mut state, plans.pending_requests(id));
    Ok((plan, state))
}

/// `plan` with a change, checked as a whole as `ork plan check` would.
pub(crate) fn check_changed(ctx: &CliContext, root: &Path, plan: &Plan) -> anyhow::Result<()> {
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let policy = CommandPolicy::new(&config.allow_commands);
    let runner = ProcessRunner::new(ctx.env.clone());
    let problems = plans::validate(plan, root, &policy, &config, runner.env());
    if !problems.is_empty() {
        bail!(
            "that would give the plan problems:\n  {}",
            problems.join("\n  ")
        );
    }
    Ok(())
}

/// Whether a held order's job can be merged as it is: it passed its own checks, and what stopped it came
/// after. The error says why not.
fn same_job(jobs: &JobStore, order: &plans::OrderState) -> anyhow::Result<()> {
    let Some(first) = &order.job else {
        bail!("order {} has no job to merge", order.id);
    };
    let (last, _) = jobs.last_rung(first)?;
    let status = jobs.load(&last)?.status;
    if status != crate::orders::JobStatus::Passed {
        bail!(
            "order {}'s job {last} is {}: only a job that passed can be merged as it is; ork plan retry \
             has a model do it again",
            order.id,
            status.as_str()
        );
    }
    // By the verdict its report keeps, not by why the order is held now: a later attempt that never
    // started may have changed that.
    let verdict = jobs.load_report(&last)?.and_then(|r| r.verification);
    if verdict.is_some_and(|v| v.found()) {
        bail!(
            "a verifier's test fails on order {}'s job {last}: mend that in its folder first, or have a model do \
             it again with ork plan retry",
            order.id
        );
    }
    Ok(())
}

/// Whether a held order's next job can start from its last job's work (`--keep`): that job didn't
/// pass, so what stopped it isn't on the plan's branch, and its branch is still there.
async fn keep_job(
    git: &Git,
    root: &Path,
    jobs: &JobStore,
    order: &plans::OrderState,
) -> anyhow::Result<()> {
    let Some(first) = &order.job else {
        bail!("order {} has no job to keep", order.id);
    };
    let (last, _) = jobs.last_rung(first)?;
    let job = jobs.load(&last)?;
    if job.status == crate::orders::JobStatus::Passed {
        bail!(
            "order {}'s job {last} passed: what stopped it is on the plan's branch, which its work \
             doesn't have; leave out --keep",
            order.id
        );
    }
    if !matches!(
        job.status,
        crate::orders::JobStatus::FailedChecks
            | crate::orders::JobStatus::GaveUp
            | crate::orders::JobStatus::Error
    ) {
        bail!(
            "order {}'s job {last} is {}: only a job that didn't pass can be kept; leave out --keep",
            order.id,
            job.status.as_str()
        );
    }
    let branch = format!("refs/heads/{}", job.branch);
    if git
        .run(
            root,
            &["rev-parse", "--verify", "--end-of-options", &branch],
        )
        .await
        .is_err()
    {
        bail!(
            "order {}'s job {last} has no branch ({}) any more: there's no work to keep; leave out \
             --keep",
            order.id,
            job.branch
        );
    }
    Ok(())
}

/// `ork plan merge`: a held order as it is in its job's folder. What someone did there is committed, and its checks
/// decide, as they did for the model. A job that passed, with nothing done there since, is merged as it is.
pub async fn merge(ctx: &CliContext, args: MergeArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let jobs = JobStore::new(&root);
    let state = take_in_ended(&plans, &jobs, &args.plan)?;
    let order = state.order(&args.order);
    let order = order.with_context(|| format!("plan {} has no order {}", args.plan, args.order))?;
    // One that passed and that nobody touched has nothing to be checked again. `retry` refuses it all the same when a
    // verifier's test stands against it, and any order that isn't held.
    let first = order.job.as_deref();
    let last = first.map(|first| jobs.last_rung(first)).transpose()?;
    let passed = match &last {
        Some((last, _)) => jobs.load(last)?.status == crate::orders::JobStatus::Passed,
        None => false,
    };
    let as_it_is = passed && !super::jobs::worked_on(ctx, first).await?;
    let args = RetryArgs {
        plan: args.plan,
        order: Some(args.order),
        role: None,
        context: None,
        needs: Vec::new(),
        same_job: as_it_is,
        fixed: !as_it_is,
        plan_checks: args.plan_checks,
        scope: Vec::new(),
        keep: false,
    };
    retry(ctx, args).await
}

/// `ork plan retry`: a held order runs again, or its job is merged (`same_job`, `fixed`: [`merge`]). With
/// `--plan-check` the plan's checks are replaced first. With no order, the plan itself carries on
/// after its checks failed before any merge.
pub async fn retry(ctx: &CliContext, mut args: RetryArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    take_in_ended(&plans, &JobStore::new(&root), &args.plan)?;
    let (mut plan, state) = for_a_move(&plans, &args.plan)?;
    if let Some(file) = plans.load_file(&args.plan) {
        args.needs = all_thats_left(&file, &state, &args.needs);
    }
    let changes_job = args.role.is_some()
        || args.context.is_some()
        || !args.needs.is_empty()
        || !args.scope.is_empty()
        || args.keep;
    if args.same_job && changes_job {
        bail!(
            "--same-job merges the job as it is: it takes no --role, --context, --needs, --scope or \
             --keep"
        );
    }
    if args.fixed && (changes_job || args.same_job) {
        bail!(
            "--fixed merges what you finished: it takes no --role, --context, --needs, --scope, \
             --keep or --same-job"
        );
    }
    if !args.plan_checks.is_empty() {
        plan.checks = args.plan_checks.clone();
    }
    let Some(order) = args.order.clone() else {
        if changes_job || args.same_job || args.fixed {
            bail!("name the held order: ork plan retry {} ORDER", args.plan);
        }
        if args.plan_checks.is_empty() && !state.waits_for_environment() {
            let held: Vec<&str> = state
                .orders
                .iter()
                .filter(|o| o.status == OrderStatus::Held)
                .map(|o| o.id.as_str())
                .collect();
            bail!(
                "name the order to retry ({})",
                if held.is_empty() {
                    "none is held".to_string()
                } else {
                    format!("held: {}", held.join(", "))
                }
            );
        }
        check_changed(ctx, &root, &plan)?;
        if !args.plan_checks.is_empty() {
            let checks = args.plan_checks.clone();
            plans.request(&args.plan, &Request::PlanChecks { checks })?;
        }
        wake(ctx, &root, &plans, &args.plan)?;
        ctx.say(&format!(
            "plan {} carries on · ork plan wait {}",
            args.plan, args.plan
        ));
        return Ok(CommandResult::ok_with(json!({ "plan": args.plan })));
    };
    let held = state
        .order(&order)
        .with_context(|| format!("plan {} has no order {order}", args.plan))?;
    if held.status != OrderStatus::Held {
        bail!(
            "order {order} is {}: only a held order {}",
            held.status.as_str(),
            match args.same_job || args.fixed {
                true => "can be merged",
                false => "is retried",
            }
        );
    }
    if args.fixed {
        let first = held.job.as_deref();
        let first = first.with_context(|| format!("order {order} has no job to finish"))?;
        let (last, _) = JobStore::new(&root).last_rung(first)?;
        let planned = plan.orders.iter().find(|o| o.id == order);
        let planned = planned.with_context(|| format!("no order {order} in the plan"))?;
        let result = super::jobs::take_fixed(ctx, &last, &planned.order).await?;
        if result.exit_code != crate::cli::exit::OK {
            ctx.say(&format!(
                "{order} stays held; what you did is on ork/{last}"
            ));
            return Ok(result);
        }
    }
    // What was finished by hand passed its checks: from here on it's a job to merge.
    let merge_it = args.same_job || args.fixed;
    if merge_it {
        same_job(&JobStore::new(&root), held)?;
    }
    if args.keep {
        keep_job(
            &Git::new(ProcessRunner::new(ctx.env.clone())),
            &root,
            &JobStore::new(&root),
            held,
        )
        .await?;
    }
    for need in &args.needs {
        if state.order(need).map(|o| o.status) == Some(OrderStatus::Dropped) {
            bail!("order {need} was dropped: it can't be needed");
        }
    }
    // The order as it will run, checked with the rest.
    if let Some(o) = plan.orders.iter_mut().find(|o| o.id == order) {
        if let Some(role) = &args.role {
            o.order.role = Some(role.clone());
        }
        o.needs.extend(args.needs.iter().cloned());
        o.order.widen(&args.scope);
    }
    check_changed(ctx, &root, &plan)?;
    // The checks first: the requests are applied in the order they came.
    if !args.plan_checks.is_empty() {
        let checks = args.plan_checks;
        plans.request(&args.plan, &Request::PlanChecks { checks })?;
    }
    send(
        ctx,
        &root,
        &plans,
        &args.plan,
        &Request::Retry {
            order: order.clone(),
            role: args.role,
            context: args.context,
            needs: args.needs,
            same_job: merge_it,
            fixed: args.fixed,
            scope: args.scope,
            keep: args.keep,
        },
    )?;
    let what = if merge_it { "is merged" } else { "runs again" };
    ctx.say(&format!(
        "{order} {what} in plan {} · ork plan wait {}",
        args.plan, args.plan
    ));
    Ok(CommandResult::ok_with(
        json!({ "plan": args.plan, "order": order }),
    ))
}

pub async fn drop_order(ctx: &CliContext, args: OrderArg) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let (plan, state) = for_a_move(&plans, &args.plan)?;
    match state.order(&args.order).map(|o| o.status) {
        None => bail!("plan {} has no order {}", args.plan, args.order),
        Some(OrderStatus::Merged) => bail!(
            "order {} is merged on the plan's branch already",
            args.order
        ),
        Some(_) => {}
    }
    let dropped: Vec<String> = plans::with_dependents(&plan, &args.order)
        .into_iter()
        .filter(|o| state.order(o).map(|s| s.status) != Some(OrderStatus::Merged))
        .collect();
    send(
        ctx,
        &root,
        &plans,
        &args.plan,
        &Request::Drop {
            order: args.order.clone(),
        },
    )?;
    ctx.say(&format!(
        "dropped from plan {}: {}",
        args.plan,
        dropped.join(", ")
    ));
    Ok(CommandResult::ok_with(
        json!({ "plan": args.plan, "dropped": dropped }),
    ))
}

/// `needs` with each name that stands for an `each` meaning all of its orders, but for those that were dropped.
fn all_thats_left(file: &PlanFile, state: &PlanState, needs: &[String]) -> Vec<String> {
    let dropped = |id: &str| state.order(id).map(|o| o.status) == Some(OrderStatus::Dropped);
    let mut all = file.all_of(needs);
    all.retain(|id| needs.contains(id) || !dropped(id));
    all
}

pub async fn add(ctx: &CliContext, args: AddArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let (mut plan, state) = for_a_move(&plans, &args.plan)?;
    let text = read_input(ctx, &args.file, "the order")?;
    let format = Format::of(&args.file, &text);
    let value = crate::plan_file::parse_value(&text, format)
        .map_err(|err| anyhow::anyhow!("{}: the order {err}", args.file.display()))?;
    // The plan's own file, when it has one: the new order gets the same shared context and
    // defaults, once.
    let file = plans.load_file(&args.plan);
    let value = match &file {
        Some(file) => file.fold(value),
        None => value,
    };
    if value.get("each").is_some() {
        bail!(
            "{}: each: only in a plan's own file. Add one order for each file, or run these as a plan of their own",
            args.file.display()
        );
    }
    let unknown = plans::unknown_fields(&json!({ "orders": [&value] }));
    if !unknown.is_empty() {
        bail!("{}: {}", args.file.display(), unknown.join("; "));
    }
    let mut order: PlanOrder = serde_json::from_value(value)
        .with_context(|| format!("{}: not an order", args.file.display()))?;
    if let Some(file) = &file {
        order.needs = all_thats_left(file, &state, &order.needs);
    }
    for need in &order.needs {
        if state.order(need).map(|o| o.status) == Some(OrderStatus::Dropped) {
            bail!("order {need} was dropped: it can't be needed");
        }
    }
    plan.orders.push(order.clone());
    check_changed(ctx, &root, &plan)?;
    let id = order.id.clone();
    send(
        ctx,
        &root,
        &plans,
        &args.plan,
        &Request::Add {
            order: Box::new(order),
        },
    )?;
    ctx.say(&format!(
        "{id} added to plan {} · ork plan wait {}",
        args.plan, args.plan
    ));
    Ok(CommandResult::ok_with(
        json!({ "plan": args.plan, "order": id }),
    ))
}

/// The order `ork plan fix` adds: it fixes the findings `numbers` (from 1, as the status has them),
/// with the goals, scopes and checks of the orders they're about; or, without numbers, does what the
/// note says, anywhere the plan's orders may write.
pub fn build_fix_order(
    plan: &Plan,
    state: &PlanState,
    numbers: &[usize],
    note: Option<&str>,
) -> anyhow::Result<PlanOrder> {
    let note = note.map(str::trim).filter(|note| !note.is_empty());
    let mut picked: Vec<usize> = Vec::new();
    for number in numbers {
        if !(1..=state.findings.len()).contains(number) {
            bail!("no finding {number}: the plan has {}", state.findings.len());
        }
        if !picked.contains(number) {
            picked.push(*number);
        }
    }
    for number in &picked {
        if let Some(fix) = fix_of(plan, state, *number) {
            bail!("finding {number} has a fix already: {fix}");
        }
    }
    if picked.is_empty() && note.is_none() {
        bail!("name the findings to fix by their numbers, or say what to do with --note");
    }
    let found: Vec<&PlanFinding> = picked.iter().map(|n| &state.findings[n - 1]).collect();
    // What it's about: the findings' orders, or all of them.
    let about: Vec<&PlanOrder> = plan
        .orders
        .iter()
        .filter(|o| found.is_empty() || found.iter().any(|f| f.order == o.id))
        .collect();
    let union = |of: fn(&crate::orders::Order) -> &Vec<String>| {
        let mut all: Vec<String> = Vec::new();
        for item in about.iter().flat_map(|o| of(&o.order)) {
            if !all.contains(item) {
                all.push(item.clone());
            }
        }
        all
    };
    let mut goal: Vec<String> = Vec::new();
    for (number, PlanFinding { finding, .. }) in picked.iter().zip(&found) {
        let Finding {
            path,
            line,
            what,
            case,
        } = finding;
        goal.push(format!("{number}. {path}:{line}: {what}\n   Case: {case}"));
    }
    if !goal.is_empty() {
        goal.insert(0, "Fix what a review found, each at its cause:".to_string());
    }
    goal.extend(note.map(str::to_string));
    // For findings all that their orders were told; for a note only what the plan has done.
    let told = about.iter().map(|o| match (&o.order.context, found.len()) {
        (_, 0) => format!("- {}", o.order.goal.lines().next().unwrap_or_default()),
        (Some(context), _) => format!("{}\n\n{context}", o.order.goal),
        (None, _) => o.order.goal.clone(),
    });
    let told: Vec<String> = told.collect();
    let mut paths = match found.is_empty() {
        true => Vec::new(),
        false => union(|o| &o.paths),
    };
    for found in &found {
        if !paths.contains(&found.finding.path) {
            paths.push(found.finding.path.clone());
        }
    }
    let checks = match found.is_empty() && !plan.checks.is_empty() {
        true => plan.checks.clone(),
        false => union(|o| &o.checks),
    };
    // The role their orders were given, when it's the same one: routing may pick a weaker model.
    let role = about.first().and_then(|o| o.order.role.clone());
    let role = role.filter(|role| about.iter().all(|o| o.order.role.as_ref() == Some(role)));
    Ok(PlanOrder {
        id: plans::next_fix_id(plan),
        needs: found.iter().fold(Vec::new(), |mut needs, found| {
            if !needs.contains(&found.order) {
                needs.push(found.order.clone());
            }
            needs
        }),
        fixes: picked,
        order: crate::orders::Order {
            goal: goal.join("\n"),
            context: Some(format!("What the code was made for:\n{}", told.join("\n"))),
            paths,
            write_scope: union(|o| &o.write_scope),
            checks,
            kind: Some("fix".into()),
            role,
            max_turns: about.iter().filter_map(|o| o.order.max_turns).max(),
            max_minutes: about.iter().filter_map(|o| o.order.max_minutes).max(),
            max_cost: about
                .iter()
                .filter_map(|o| o.order.max_cost)
                .reduce(f64::max),
            ..Default::default()
        },
        ..Default::default()
    })
}

/// The order that fixes finding `number`, or is to: not one that was dropped.
pub fn fix_of<'a>(plan: &'a Plan, state: &PlanState, number: usize) -> Option<&'a str> {
    let stands = |id: &str| state.order(id).map(|o| o.status) != Some(OrderStatus::Dropped);
    plan.orders
        .iter()
        .find(|o| o.fixes.contains(&number) && stands(&o.id))
        .map(|o| o.id.as_str())
}

/// `ork plan fix`: one order for the findings picked, or for the note alone. Works on a done plan:
/// the request wakes its process, which goes on.
pub async fn fix(ctx: &CliContext, args: FixArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let (mut plan, state) = for_a_move(&plans, &args.plan)?;
    let order = build_fix_order(&plan, &state, &args.findings, args.note.as_deref())?;
    plan.orders.push(order.clone());
    check_changed(ctx, &root, &plan)?;
    let id = order.id.clone();
    plans.request(
        &args.plan,
        &Request::Add {
            order: Box::new(order),
        },
    )?;
    wake(ctx, &root, &plans, &args.plan)?;
    ctx.say(&format!(
        "{id} added to plan {} · ork plan wait {}",
        args.plan, args.plan
    ));
    Ok(CommandResult::ok_with(
        json!({ "plan": args.plan, "order": id, "findings": args.findings }),
    ))
}

/// `ork plan cancel`: its process stops it (its running jobs too); with no process, it's marked
/// here.
pub async fn cancel(ctx: &CliContext, args: PlanIdArg) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let state = plans.load(&args.plan)?;
    if !matches!(state.status, PlanStatus::Running | PlanStatus::Waiting) {
        bail!(
            "plan {} is {}: nothing to cancel",
            args.plan,
            state.status.as_str()
        );
    }
    if let Ok(_lock) = plans.lock(&args.plan) {
        // No process: its jobs may still run (it died); they stop too.
        let mut state = plans.load(&args.plan)?;
        let jobs = JobStore::new(&root);
        for o in &state.orders {
            if o.status == OrderStatus::Running
                && let Some(job) = &o.job
                && let Ok((last, _)) = jobs.last_rung(job)
            {
                let _ = jobs.request_cancel(&last);
            }
        }
        state.status = PlanStatus::Error;
        state.reason = Some("cancelled".into());
        state.finished_at = Some(chrono::Utc::now());
        plans.save(&mut state)?;
        return Ok(finished(ctx, &state, false));
    }
    plans.request_cancel(&args.plan)?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let state = plans.load(&args.plan)?;
        if state.status != PlanStatus::Running {
            return Ok(finished(ctx, &state, false));
        }
        if tokio::time::Instant::now() >= deadline {
            bail!(
                "plan {} didn't stop within 30 s; ork plan status {}",
                args.plan,
                args.plan
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// `ork plan apply`: the plan's branch lands on yours as a job's would (a merge, `--squash`, or
/// `--patch`; from a `worktree` base, as uncommitted changes). Then the plan and the jobs whose work
/// it carries are `applied`, the other attempts `discarded`, and every worktree and branch goes.
pub async fn apply(ctx: &CliContext, args: PlanApplyArgs) -> anyhow::Result<CommandResult> {
    let (git, root, plans) = open(ctx).await?;
    let id = args.plan.as_str();
    let mut state = plans.load(id)?;
    let (merged, all) = state.merged();
    match state.status {
        PlanStatus::Done => {}
        PlanStatus::Waiting | PlanStatus::Error if args.force => {}
        PlanStatus::Waiting | PlanStatus::Error => bail!(
            "plan {id} is {}: {merged} of {all} orders merged; look at it (ork plan status {id}), \
             then apply what's merged with --force",
            state.status.as_str()
        ),
        PlanStatus::Running => {
            bail!("plan {id} is running: ork plan wait {id} (or ork plan cancel {id})")
        }
        other => bail!("plan {id} was {} already", other.as_str()),
    }
    // Its lock, for the whole landing: no `resume` or move starts it meanwhile.
    let _lock = plans.lock(id)?;
    let current = git.current_branch(&root).await?;
    if current == state.branch {
        bail!("you're on the plan's branch ({current}); switch to the branch to apply it to");
    }
    let base = state.base_sha.clone();
    let branch_ref = format!("refs/heads/{}", state.branch);
    let tip = git
        .run(
            &root,
            &["rev-parse", "--verify", "--end-of-options", &branch_ref],
        )
        .await?
        .trim()
        .to_string();
    if tip == base {
        bail!("plan {id} has nothing merged to apply; ork plan discard {id} drops it");
    }
    let changed = git.changed_paths(&root, &base, &tip).await?;
    let watched = super::say_watched(ctx, &format!("plan {id}"), &changed);

    // As a job lands: from your working tree → uncommitted changes (its base holds your
    // uncommitted work); from a commit → a merge or one commit, unless --patch.
    let from_worktree = state.base == "worktree";
    if from_worktree && args.squash {
        bail!(
            "plan {id} started from your working tree, so it lands as uncommitted changes: \
             ork plan apply {id} (--squash is for plans that started from a commit)"
        );
    }
    let (mode, commit) = if from_worktree || args.patch {
        let mut moved = Vec::new();
        for path in &changed {
            if git.blob_at(&root, &base, path).await? != git.blob_of_file(&root, path).await? {
                moved.push(path.as_str());
            }
        }
        if !moved.is_empty() {
            bail!(
                "these files changed since plan {id} started, so its changes can't be laid on \
                 cleanly: {}; commit or stash yours first",
                moved.join(", ")
            );
        }
        let patch = git.patch(&root, &base, &tip).await?;
        let patch_file = plans.paths(id).dir.join("apply.patch");
        std::fs::write(&patch_file, &patch)
            .with_context(|| format!("writing {}", patch_file.display()))?;
        if !patch.trim().is_empty() {
            git.apply_patch(&root, &patch_file).await?;
        }
        ("patch", tip.clone())
    } else {
        if git.has_staged(&root).await? {
            bail!(
                "you have staged changes; commit them, or unstage them (git restore --staged .), first"
            );
        }
        let dirty = git.dirty_paths(&root).await?;
        let overlap: Vec<&str> = changed
            .iter()
            .filter(|path| dirty.contains(path))
            .map(String::as_str)
            .collect();
        if !overlap.is_empty() {
            bail!(
                "you have uncommitted changes in files plan {id} changed: {}; commit or stash \
                 them, or lay its changes on with ork plan apply {id} --patch",
                overlap.join(", ")
            );
        }
        let message = format!(
            "ork plan {id}: {}",
            state
                .name
                .clone()
                .unwrap_or_else(|| format!("{merged} orders"))
        );
        let squash = if git.is_ancestor(&root, &base, "HEAD").await? {
            if let Err(err) = git.merge(&root, &state.branch, args.squash, &message).await {
                return Err(by_hand(id, &state.branch, &current, err));
            }
            args.squash
        } else {
            ctx.note(&format!(
                "plan {id} started from a commit that isn't in {current}'s history: its changes applied as one commit"
            ));
            git.pick(&root, &base, &tip, &message).await?;
            true
        };
        (
            if squash { "squash" } else { "merge" },
            git.head_sha(&root).await?,
        )
    };

    // Landed: the plan's jobs, its merge worktree and its branch have done their job.
    retire(ctx, &git, &root, &plans, &state, true).await?;
    crate::worktree::delete_branch_or_warn(&git, &root, &state.branch, &*ctx.events).await;
    state.status = PlanStatus::Applied;
    plans.save(&mut state)?;
    match mode {
        "patch" => ctx.say(&format!(
            "plan {id} laid onto your working tree as uncommitted changes ({} files); review them, then commit",
            changed.len()
        )),
        _ => ctx.say(&format!(
            "plan {id} {} into {current} ({})",
            if mode == "squash" { "squashed" } else { "merged" },
            &commit[..commit.len().min(10)]
        )),
    }
    Ok(CommandResult::ok_with(json!({
        "plan": id,
        "branch": current,
        "mode": mode,
        "commit": if mode == "patch" { serde_json::Value::Null } else { json!(commit) },
        "landed": if mode == "patch" { "uncommitted" } else { "commit" },
        "files": changed,
        "watched": watched,
    })))
}

/// A plan's branch that conflicts with yours: what to do, since a new job wouldn't help (its orders
/// are merged and checked). Any other error as it is.
fn by_hand(id: &str, branch: &str, current: &str, err: anyhow::Error) -> anyhow::Error {
    let Some(conflict) = err.downcast_ref::<crate::git::MergeConflict>() else {
        return err;
    };
    let files = if conflict.files.is_empty() {
        conflict.output.clone()
    } else {
        conflict.files.join(", ")
    };
    anyhow::anyhow!(
        "plan {id} conflicts with {current} in {files}; nothing changed. Merge it by hand: git \
         merge {branch}, settle the conflicts and commit; then ork plan apply {id} again (without \
         --squash) closes the plan"
    )
}

/// `ork plan discard`: stopped if it runs, then its jobs, its merge worktree and its branch go.
pub async fn discard(ctx: &CliContext, args: PlanIdArg) -> anyhow::Result<CommandResult> {
    let (git, root, plans) = open(ctx).await?;
    let id = args.plan.as_str();
    let state = plans.load(id)?;
    if matches!(state.status, PlanStatus::Applied | PlanStatus::Discarded) {
        bail!("plan {id} was {} already", state.status.as_str());
    }
    if state.status == PlanStatus::Running && !plans.is_stale(&state) {
        cancel(
            ctx,
            PlanIdArg {
                plan: id.to_string(),
            },
        )
        .await?;
    }
    let _lock = plans.lock(id)?;
    let mut state = plans.load(id)?;
    retire(ctx, &git, &root, &plans, &state, false).await?;
    let _ = git.branch_delete(&root, &state.branch, true).await;
    state.status = PlanStatus::Discarded;
    plans.save(&mut state)?;
    ctx.say(&format!("plan {id} discarded"));
    Ok(CommandResult::ok_with(json!({ "plan": id })))
}

/// After a plan landed (`applied`) or went (`!applied`): each order's jobs are applied (the one
/// whose work was merged) or discarded (the rest), their worktrees and branches removed, and the
/// merge worktree too (its links first).
async fn retire(
    ctx: &CliContext,
    git: &Git,
    root: &Path,
    plans: &PlanStore,
    state: &PlanState,
    applied: bool,
) -> anyhow::Result<()> {
    let jobs = JobStore::new(root);
    for o in &state.orders {
        for first in &o.jobs {
            let (last, climbed) = jobs.last_rung(first)?;
            let landed = applied
                && o.status == OrderStatus::Merged
                && o.job.as_deref() == Some(first.as_str());
            for job in std::iter::once(first.clone()).chain(climbed) {
                let Ok(job_state) = jobs.load(&job) else {
                    continue;
                };
                if matches!(
                    job_state.status,
                    crate::orders::JobStatus::Applied | crate::orders::JobStatus::Discarded
                ) {
                    continue;
                }
                if landed && job == last {
                    let worktree = jobs.worktree_path(&job);
                    if worktree.exists() {
                        let links = crate::worktree::load(&jobs.paths(&job).links);
                        let cache =
                            crate::worktree::recorded_cache(&jobs.paths(&job).cache, &worktree);
                        crate::worktree::remove_or_warn(
                            git,
                            root,
                            &worktree,
                            &links,
                            cache,
                            &*ctx.events,
                        )
                        .await;
                    }
                    let _ = git.branch_delete(root, &job_state.branch, true).await;
                    jobs.set_status(&job, crate::orders::JobStatus::Applied, None)?;
                } else {
                    super::jobs::discard_one(ctx, git, root, &jobs, &job).await?;
                }
            }
        }
    }
    // The verifiers: nothing of theirs lands.
    for verifier in state.orders.iter().flat_map(|o| o.verifiers.iter()) {
        if let Ok(v) = jobs.load(verifier)
            && !matches!(
                v.status,
                crate::orders::JobStatus::Applied | crate::orders::JobStatus::Discarded
            )
        {
            super::jobs::discard_one(ctx, git, root, &jobs, verifier).await?;
        }
    }
    // The reviews too: they're read-only, and nothing of theirs lands either.
    for review in state.orders.iter().flat_map(|o| o.reviews.iter()) {
        if let Ok(r) = jobs.load(review)
            && !matches!(
                r.status,
                crate::orders::JobStatus::Applied | crate::orders::JobStatus::Discarded
            )
        {
            super::jobs::discard_one(ctx, git, root, &jobs, review).await?;
        }
    }
    // The proofs too: their tests land only through a fix order.
    for proof in state.orders.iter().flat_map(|o| o.proofs.iter()) {
        if let Ok(p) = jobs.load(proof)
            && !matches!(
                p.status,
                crate::orders::JobStatus::Applied | crate::orders::JobStatus::Discarded
            )
        {
            super::jobs::discard_one(ctx, git, root, &jobs, proof).await?;
        }
    }
    let paths = plans.paths(&state.id);
    if paths.merge.exists() {
        let links = crate::worktree::load(&paths.links);
        let cache = crate::worktree::recorded_cache(&paths.cache, &paths.merge);
        crate::worktree::remove_or_warn(git, root, &paths.merge, &links, cache, &*ctx.events).await;
    }
    Ok(())
}

/// `ork plan list`: every plan, newest first.
async fn list(ctx: &CliContext) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let jobs = JobStore::new(&root);
    let all = plans.list()?;
    let mut rows = Vec::new();
    for state in &all {
        let (merged, count) = state.merged();
        // What its jobs cost, every attempt and rung.
        let cost: f64 = state
            .orders
            .iter()
            .flat_map(|o| o.jobs.iter())
            .flat_map(|first| jobs.ladder(first))
            .filter_map(|job| jobs.load_report(&job).ok().flatten())
            .filter_map(|report| report.cost)
            .sum();
        let status = if plans.is_stale(state) {
            "stopped".to_string()
        } else {
            state.status.as_str().to_string()
        };
        ctx.say(&format!(
            "{:<8} {:<10} {merged}/{count} merged  {}  {}",
            state.id,
            status,
            if cost > 0.0 {
                format!("{:<7}", crate::stats::money(cost))
            } else {
                " ".repeat(7)
            },
            state.name.as_deref().unwrap_or("")
        ));
        rows.push(json!({
            "id": state.id,
            "name": state.name,
            "status": status,
            "merged": merged,
            "orders": count,
            "cost": cost,
            "created_at": state.created_at,
        }));
    }
    if all.is_empty() {
        ctx.say("no plans yet: ork plan run PLAN.json");
    }
    Ok(CommandResult::ok_with(json!({ "plans": rows })))
}

/// `ork plan report`: the plan as Markdown for a pull request; `--json` has the numbers.
pub async fn report(ctx: &CliContext, args: ReportArgs) -> anyhow::Result<CommandResult> {
    let (_, root, plans) = open(ctx).await?;
    let state = plans.load(&args.plan)?;
    let plan = plans.load_plan(&args.plan)?;
    let jobs = JobStore::new(&root);
    let mut report = crate::plan_report::build(
        &plan,
        &state,
        |job| jobs.load_report(job).ok().flatten(),
        |job| jobs.ladder(job),
    );
    let file = plans.load_file(&args.plan);
    let assumed = file.as_ref().map(PlanFile::assumed).unwrap_or_default();
    report.assumed = assumed.into_iter().map(String::from).collect();
    if !ctx.json {
        for line in crate::plan_report::markdown(&report).lines() {
            ctx.say(line);
        }
    }
    Ok(CommandResult::ok_with(json!(report)))
}
