//! `ork run`: one order, start to end. Validate it, make the job and its worktree (submit), then run
//! it through `work::run_job`, the path background workers take too. Blocks until the job ends.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config;
use crate::events::{CompositeSink, EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::{Base, JobState, JobStore};
use crate::model::ModelClient;
use crate::orders::{self, JobStatus, Order, OrderMode, Report};
use crate::process::detach::{self, Detached};
use crate::process::{CommandPolicy, ProcessRunner};
use crate::work;

#[derive(Debug, Args)]
pub struct RunArgs {
    /// An order file (JSON, see docs/cli.md), or - to read it from stdin; the flags override its
    /// fields
    pub order: Option<PathBuf>,
    /// What to do
    #[arg(long)]
    pub goal: Option<String>,
    /// Constraints and conventions, in plain words
    #[arg(long)]
    pub context: Option<String>,
    /// A file to show the grunt up front, relative to where you are or to the repo root (repeat
    /// for more)
    #[arg(long = "path")]
    pub paths: Vec<String>,
    /// A glob of files the grunt may change, e.g. 'src/**' (repeat for more)
    #[arg(long = "scope")]
    pub scope: Vec<String>,
    /// A command that proves the work is done, e.g. "cargo test" (repeat for more)
    #[arg(long = "check")]
    pub checks: Vec<String>,
    /// An investigation: no writing tools; the answer comes back in the summary
    #[arg(long)]
    pub readonly: bool,
    /// The role that runs it, a name in the config's roles (default: grunt); `ork models` lists
    /// them. Repeat it to run the same order on several roles side by side, one job each, in the
    /// background (a comparison: apply the best, discard the rest)
    #[arg(long = "role")]
    pub roles: Vec<String>,
    /// What kind of work it is, for the scoreboard: test, fix, feature, refactor, docs, chore,
    /// investigate
    #[arg(long)]
    pub kind: Option<String>,
    #[arg(long)]
    pub max_turns: Option<u32>,
    #[arg(long)]
    pub max_repairs: Option<u32>,
    #[arg(long)]
    pub max_minutes: Option<u32>,
    /// The job's token budget: tokens in + out over all its requests
    #[arg(long)]
    pub max_tokens: Option<u64>,
    /// The job's budget in US dollars, from the cost the server reports per request
    #[arg(long)]
    pub max_cost: Option<f64>,
    /// Run it in the background: print the job id and return at once (ork watch, ork wait,
    /// ork cancel)
    #[arg(long)]
    pub detach: bool,
    /// Where it starts: head (the last commit), worktree (a snapshot of your uncommitted work), or
    /// a job id to build on its work; left out: worktree when the checkout has uncommitted
    /// changes, else head
    #[arg(long)]
    pub base: Option<String>,
}

pub async fn run(ctx: &CliContext, args: RunArgs) -> anyhow::Result<CommandResult> {
    // 1. The repo, the config, the model.
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let loaded = config::load(&ctx.cwd, &ctx.env)?;
    let config = &loaded.config;
    let problems = config.validate();
    if !problems.is_empty() {
        bail!("the config has problems:\n  {}", problems.join("\n  "));
    }
    // 2. The order: every problem at once.
    let mut order = build_order(ctx, &args, &root)?;
    if order.kind.is_none() && order.mode == OrderMode::Readonly {
        order.kind = Some("investigate".into());
    }
    let policy = CommandPolicy::new(&config.allow_commands);
    let mut problems = orders::validate(&order, &root, &policy);
    let secrets = crate::secrets::Secrets::new(&config.secrets.deny, &config.secrets.allow)?;
    for path in &order.paths {
        if secrets.is_secret(path) {
            problems.push(format!(
                "paths: {path} is a secret file: ork doesn't show secrets to the model"
            ));
        }
    }
    // One role, or several (`--role A --role B`): the same order on each, side by side (#80).
    let roles: Vec<String> = if args.roles.len() > 1 {
        args.roles.clone()
    } else {
        vec![order.role_name().to_string()]
    };
    for (i, role_name) in roles.iter().enumerate() {
        if roles[..i].contains(role_name) {
            problems.push(format!("role: \"{role_name}\" is given twice"));
        } else if !config.roles.contains_key(role_name) {
            let known: Vec<&str> = config.roles.keys().map(String::as_str).collect();
            problems.push(format!(
                "role: \"{role_name}\" isn't in roles ({})",
                known.join(", ")
            ));
        }
    }
    // A check that can't start would only show up after the whole run: find its program now,
    // the way the run will (PATH, PATHEXT on Windows).
    let runner = ProcessRunner::new(ctx.env.clone());
    for check in &order.checks {
        if let Ok(argv) = policy.check(check)
            && crate::process::find(&argv[0], runner.env(), &root).is_none()
        {
            problems.push(format!("checks: {check}: `{}` isn't on PATH", argv[0]));
        }
    }
    // The setup commands (worktree.setup) are allowed and found the same way, now.
    for cmd in &config.worktree.setup {
        match policy.check(cmd) {
            Err(refused) => problems.push(format!("worktree.setup: {cmd}: {refused}")),
            Ok(argv) if crate::process::find(&argv[0], runner.env(), &root).is_none() => problems
                .push(format!(
                    "worktree.setup: {cmd}: `{}` isn't on PATH",
                    argv[0]
                )),
            Ok(_) => {}
        }
    }
    if !problems.is_empty() {
        bail!("the order has problems:\n  {}", problems.join("\n  "));
    }
    let mut clients = Vec::new();
    for role_name in &roles {
        clients.push(ModelClient::for_role(config, role_name, &ctx.env)?.0);
    }

    // 3. The job and its worktree, from HEAD.
    let mut warnings: Vec<(&str, String)> = loaded
        .warnings
        .iter()
        .map(|w| (config::warning_code(w), w.clone()))
        .collect();
    git.add_exclude(&root, ".ork/").await?;
    let head = git
        .head_sha(&root)
        .await
        .context("the repository has no commits yet")?;
    // Where it starts: by default from your working tree when it has uncommitted changes (tests
    // for code you just wrote), else from HEAD.
    let clean = git.is_clean(&root).await?;
    let wanted = order
        .base
        .clone()
        .unwrap_or_else(|| if clean { "head" } else { "worktree" }.to_string());
    let store = JobStore::new(&root);
    let (base, base_kind, base_job) = match wanted.as_str() {
        "head" => {
            if !clean {
                warnings.push((
                    "dirty_checkout",
                    "your checkout has uncommitted changes; the job starts from HEAD, so they're not in its worktree".into(),
                ));
            }
            (head, Base::Head, None)
        }
        "worktree" => match git.snapshot(&root).await? {
            Some(snapshot) => (snapshot, Base::Worktree, None),
            None => (head, Base::Head, None),
        },
        other => {
            let parent = other.strip_prefix("ork/").unwrap_or(other);
            let tip = parent_tip(&git, &root, &store, parent, &mut warnings).await?;
            (tip, Base::Job, Some(parent.to_string()))
        }
    };
    if roles.len() > 1 {
        let group = Group {
            order: &order,
            roles: &roles,
            clients: &clients,
            base: &base,
            base_kind,
            base_job: base_job.as_deref(),
        };
        return run_group(ctx, &git, &root, &store, group, warnings).await;
    }
    let (role_name, client) = (&roles[0], &clients[0]);
    let job = store.create_on(
        &order,
        &base,
        base_kind,
        base_job.as_deref(),
        Some((client.model(), client.server_name())),
    )?;
    if let Some(dir) = crate::queue::state_dir(&ctx.env) {
        let _ = crate::jobs::remember_repo(&dir, &root);
    }
    if let Err(err) = git
        .worktree_add(&root, &store.worktree_path(&job.id), &job.branch, &base)
        .await
    {
        store.set_status(&job.id, JobStatus::Error, Some(format!("{err:#}")))?;
        return Err(err);
    }

    // 4. Events go to the caller and to the job's events.jsonl. `start` comes first.
    let file: Arc<dyn EventSink> = Arc::new(FileSink::new(store.paths(&job.id).events));
    let events = CompositeSink(vec![ctx.events.clone(), file.clone()]);
    events.emit(&OrkEvent::Start {
        command: "run".into(),
        job: Some(job.id.clone()),
        branch: Some(job.branch.clone()),
        worktree: Some(job.worktree.clone()),
        role: Some(role_name.clone()),
        model: Some(client.model().into()),
        server: Some(client.server_name().into()),
        base: Some(match base_kind {
            Base::Head => "head".to_string(),
            Base::Worktree => "worktree".to_string(),
            Base::Job => base_job.clone().unwrap_or_default(),
        }),
    });
    for (code, message) in warnings {
        events.emit(&OrkEvent::Warning {
            code: code.into(),
            message,
        });
    }

    // 5a. In the background: a worker process runs it (`ork __work`), and this returns now.
    if args.detach {
        return detach(ctx, &store, &job.id, &root);
    }

    // 5b. Here: the same path a background worker takes (src/work.rs), with the events also
    // going to the caller.
    let result = work::run_job(
        &store,
        &job.id,
        config,
        &ctx.env,
        Some(ctx.events.clone()),
        ctx.cancel.clone(),
    )
    .await;
    if let Some(report) = &result.report {
        print_summary(ctx, report, order.mode == OrderMode::Readonly);
    }
    Ok(result)
}

/// The order file (if any), with the flags on top.
/// `--base JOB`: the tip of the job's branch, once the job can be built on. Warns when it didn't
/// pass (the child builds on work whose checks failed).
async fn parent_tip(
    git: &Git,
    root: &Path,
    store: &JobStore,
    parent: &str,
    warnings: &mut Vec<(&'static str, String)>,
) -> anyhow::Result<String> {
    if !crate::jobs::is_job_id(parent) {
        bail!("base: {parent} isn't head, worktree or a job id");
    }
    let state = store
        .load(parent)
        .with_context(|| format!("base: there's no job {parent}"))?;
    if store
        .load_order(parent)
        .is_ok_and(|o| o.mode == OrderMode::Readonly)
    {
        bail!("base: job {parent} was read-only: it has no work to build on");
    }
    match state.status {
        status if status.is_live() => bail!(
            "base: job {parent} is {}; build on it once it has ended (ork status {parent})",
            status.as_str()
        ),
        JobStatus::Applied | JobStatus::Discarded => bail!(
            "base: job {parent} was {}, so its branch is gone{}",
            state.status.as_str(),
            if state.status == JobStatus::Applied {
                "; its work is in your branch now: start from head"
            } else {
                ""
            }
        ),
        JobStatus::Passed => {}
        other => warnings.push((
            "base_not_passed",
            format!(
                "job {parent} is {}: this job builds on work whose checks didn't pass",
                other.as_str()
            ),
        )),
    }
    let tip = git
        .run(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("refs/heads/{}", state.branch),
            ],
        )
        .await
        .map_err(|_| anyhow::anyhow!("base: job {parent}'s branch {} is gone", state.branch))?;
    Ok(tip.trim().to_string())
}

fn build_order(ctx: &CliContext, args: &RunArgs, root: &Path) -> anyhow::Result<Order> {
    let mut order = match &args.order {
        // PowerShell and long goals: an order on stdin needs no quoting and no temp file.
        Some(path) if path.as_os_str() == "-" => {
            let text = ctx
                .stdin
                .read_all()
                .context("reading the order from stdin")?;
            serde_json::from_str(&text).context("stdin is not a valid order")?
        }
        Some(path) => {
            let path = ctx.cwd.join(path);
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            serde_json::from_str(&text)
                .with_context(|| format!("{} is not a valid order", path.display()))?
        }
        None => Order::default(),
    };
    if let Some(goal) = &args.goal {
        order.goal = goal.clone();
    }
    if let Some(context) = &args.context {
        order.context = Some(context.clone());
    }
    if !args.paths.is_empty() {
        order.paths = args
            .paths
            .iter()
            .map(|path| super::repo_relative(path, &ctx.cwd, root).unwrap_or_else(|| path.clone()))
            .collect();
    }
    if !args.scope.is_empty() {
        order.write_scope = args.scope.clone();
    }
    if !args.checks.is_empty() {
        order.checks = args.checks.clone();
    }
    if args.readonly {
        order.mode = OrderMode::Readonly;
    }
    if let [role] = args.roles.as_slice() {
        order.role = Some(role.clone());
    }
    if let Some(kind) = &args.kind {
        order.kind = Some(kind.clone());
    }
    if let Some(base) = &args.base {
        order.base = Some(base.clone());
    }
    order.max_turns = args.max_turns.or(order.max_turns);
    order.max_repairs = args.max_repairs.or(order.max_repairs);
    order.max_minutes = args.max_minutes.or(order.max_minutes);
    order.max_tokens = args.max_tokens.or(order.max_tokens);
    order.max_cost = args.max_cost.or(order.max_cost);
    Ok(order)
}

/// The report for people, on stdout (progress went to stderr as it happened).
fn print_summary(ctx: &CliContext, report: &Report, readonly: bool) {
    let id = &report.job;
    ctx.say(&format!(
        "{} · {id} · {}",
        report.status.as_str(),
        report.branch
    ));
    if !report.summary.is_empty() {
        ctx.say(&report.summary);
    }
    if let Some(reason) = &report.reason {
        ctx.say(&format!("reason: {reason}"));
    }
    for change in &report.files_changed {
        ctx.say(&format!(
            "{}  +{} -{}",
            change.path, change.added, change.removed
        ));
    }
    for check in &report.checks {
        if check.exit == 0 {
            ctx.say(&format!("✓ {}", check.cmd));
        } else if report.failing_before.contains(&check.cmd) {
            ctx.say(&format!(
                "✗ {}  exit {}  (fails on the base commit too)",
                check.cmd, check.exit
            ));
        } else {
            ctx.say(&format!("✗ {}  exit {}", check.cmd, check.exit));
        }
    }
    for question in &report.open_questions {
        ctx.say(&format!("? {question}"));
    }
    if readonly {
        ctx.say(&format!(
            "read-only: nothing to apply; its worktree is gone (ork logs {id} for the transcript)"
        ));
    } else if report.status == JobStatus::Passed {
        ctx.say(&format!(
            "next: ork diff {id} · ork apply {id} · ork discard {id}"
        ));
    } else {
        ctx.say(&format!(
            "next: ork diff {id} · ork logs {id} · ork discard {id}"
        ));
    }
}

/// Starts the worker for job `id` and returns its `queued` result.
fn detach(
    ctx: &CliContext,
    store: &JobStore,
    id: &str,
    root: &Path,
) -> anyhow::Result<CommandResult> {
    start_worker(ctx, store, id, root)?;
    ctx.say(&format!(
        "{id} queued in the background · ork watch {id} · ork wait {id} · ork cancel {id}"
    ));
    let mut result = CommandResult::new(JobStatus::Queued.as_str(), crate::cli::exit::OK)
        .with_data(json!({ "state": store.load(id)? }));
    result.job = Some(id.to_string());
    Ok(result)
}

/// What `ork run` with several roles shares between its jobs: one order, one base.
struct Group<'a> {
    order: &'a Order,
    roles: &'a [String],
    clients: &'a [ModelClient],
    base: &'a str,
    base_kind: Base,
    base_job: Option<&'a str>,
}

/// `ork run` with several roles (#80): one job per role, the same order on the same base, side
/// by side in the background. They share a group, the first job's id: siblings don't warn about
/// each other's files, and the scoreboard counts the ones that lost to an applied sibling as
/// compared, not rejected. Every worktree is made before any worker starts, so a failure leaves
/// no half group running.
async fn run_group(
    ctx: &CliContext,
    git: &Git,
    root: &Path,
    store: &JobStore,
    group: Group<'_>,
    warnings: Vec<(&'static str, String)>,
) -> anyhow::Result<CommandResult> {
    let mut jobs: Vec<JobState> = Vec::new();
    for (role_name, client) in group.roles.iter().zip(group.clients) {
        let mut order = group.order.clone();
        order.role = Some(role_name.clone());
        let job = store.create_on(
            &order,
            group.base,
            group.base_kind,
            group.base_job,
            Some((client.model(), client.server_name())),
        )?;
        let made = git
            .worktree_add(root, &store.worktree_path(&job.id), &job.branch, group.base)
            .await;
        jobs.push(job);
        if let Err(err) = made {
            let reason = format!("{err:#}");
            for job in &jobs {
                store.set_status(&job.id, JobStatus::Error, Some(reason.clone()))?;
            }
            return Err(err);
        }
    }
    let id = jobs[0].id.clone();
    for job in &mut jobs {
        *job = store.set_group(&job.id, &id)?;
    }
    if let Some(dir) = crate::queue::state_dir(&ctx.env) {
        let _ = crate::jobs::remember_repo(&dir, root);
    }

    // `start` for each job, to the caller and to its events.jsonl; the warnings to each file, and
    // once to the caller.
    for ((job, role_name), client) in jobs.iter().zip(group.roles).zip(group.clients) {
        let file = FileSink::new(store.paths(&job.id).events);
        let start = OrkEvent::Start {
            command: "run".into(),
            job: Some(job.id.clone()),
            branch: Some(job.branch.clone()),
            worktree: Some(job.worktree.clone()),
            role: Some(role_name.clone()),
            model: Some(client.model().into()),
            server: Some(client.server_name().into()),
            base: Some(match group.base_kind {
                Base::Head => "head".to_string(),
                Base::Worktree => "worktree".to_string(),
                Base::Job => group.base_job.unwrap_or_default().to_string(),
            }),
        };
        ctx.emit(start.clone());
        file.emit(&start);
        for (code, message) in &warnings {
            file.emit(&OrkEvent::Warning {
                code: (*code).into(),
                message: message.clone(),
            });
        }
    }
    for (code, message) in warnings {
        ctx.emit(OrkEvent::Warning {
            code: code.into(),
            message,
        });
    }

    for job in &jobs {
        start_worker(ctx, store, &job.id, root)?;
    }
    let ids: Vec<&str> = jobs.iter().map(|job| job.id.as_str()).collect();
    ctx.say(&format!(
        "{} jobs side by side, one per role ({}), group {id} · ork wait {}",
        jobs.len(),
        group.roles.join(", "),
        ids.join(" ")
    ));
    let states = jobs
        .iter()
        .map(|job| store.load(&job.id))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(
        CommandResult::new(JobStatus::Queued.as_str(), crate::cli::exit::OK)
            .with_data(json!({ "group": id, "jobs": states })),
    )
}

/// Starts the worker for job `id`: it gets exactly this command's environment (with `ORK_CONFIG`
/// made absolute: it runs from the repo root), and its output goes to the job's `worker.log`.
fn start_worker(ctx: &CliContext, store: &JobStore, id: &str, root: &Path) -> anyhow::Result<()> {
    let mut env = ctx.env.clone();
    if let Some(path) = env.get("ORK_CONFIG").map(PathBuf::from)
        && path.is_relative()
    {
        env.set("ORK_CONFIG", ctx.cwd.join(path).display().to_string());
    }
    let started = detach::ork_exe(&env).and_then(|exe| {
        detach::spawn_detached(
            &exe,
            &["__work".to_string(), id.to_string()],
            root,
            &env,
            &store.paths(id).dir.join("worker.log"),
        )
    });
    match started {
        Ok(Detached::Free) => {}
        Ok(Detached::InCallersJob) => {
            let warning = OrkEvent::Warning {
                code: "worker_in_job".into(),
                message:
                    "the worker couldn't leave this program's job object: if whatever started \
                          ork closes it, the job stops too (then it reads as stopped)"
                        .into(),
            };
            ctx.emit(warning.clone());
            FileSink::new(store.paths(id).events).emit(&warning);
        }
        Err(err) => {
            let reason = format!("couldn't start the worker: {err:#}");
            store.set_status(id, JobStatus::Error, Some(reason.clone()))?;
            bail!(reason);
        }
    }
    Ok(())
}
