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
use crate::orders::{self, Form, JobStatus, Order, OrderMode, Report};
use crate::process::{CommandPolicy, ProcessRunner};
use crate::work;

#[derive(Debug, Default, Args)]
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
    /// A file to show the model up front, relative to where you are or to the repo root (repeat
    /// for more)
    #[arg(long = "path")]
    pub paths: Vec<String>,
    /// A glob of files the model may change, e.g. 'src/**' (repeat for more)
    #[arg(long = "scope")]
    pub scope: Vec<String>,
    /// A command that proves the work is done, e.g. "cargo test" (repeat for more)
    #[arg(long = "check")]
    pub checks: Vec<String>,
    /// For an order that writes tests: a file they're for. ork puts small mistakes into it, one at a time, to see whether the
    /// tests notice (repeat for more)
    #[arg(long = "covers", value_name = "FILE")]
    pub covers: Vec<String>,
    /// An investigation: no writing tools; the answer comes back in the summary
    #[arg(long)]
    pub readonly: bool,
    /// The role that runs it, a name in the config's roles (`ork models` lists them), or `auto`:
    /// with no --role, ork picks one (`ork route`). Repeat it to run the same order on several roles side by side, one job each, in the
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
    #[arg(long, alias = "max-tokens")]
    pub max_total_tokens: Option<u64>,
    /// The job's budget in US dollars, from the cost the server reports per request
    #[arg(long)]
    pub max_cost: Option<f64>,
    /// When the job fails its checks or gives up, run it again on its role's escalate_to (see
    /// ork guide)
    #[arg(long)]
    pub escalate: bool,
    /// Run it in the background: print the job id and return at once (ork watch, ork wait,
    /// ork cancel)
    #[arg(long)]
    pub detach: bool,
    /// With several roles: wait for every job of the comparison and end with ork wait's result
    #[arg(long)]
    pub wait: bool,
    /// With --wait: give up after this many seconds and return the current state
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<u64>,
    /// Where it starts: head (the last commit), worktree (a snapshot of your uncommitted work), or
    /// a job id to build on its work; left out: worktree when the checkout has uncommitted
    /// changes, else head
    #[arg(long)]
    pub base: Option<String>,
    /// `ork plan draft` or `ork ask`: the answer is in a set form, which that command shows (no
    /// summary here).
    #[arg(skip)]
    pub answer: Option<Form>,
    /// `ork plan draft --no-check`: no second model reads the draft.
    #[arg(skip)]
    pub no_check: bool,
    /// `ork plan draft --check-role`: the role that reads the draft.
    #[arg(skip)]
    pub check_role: Option<String>,
    /// `ork plan draft --revise`: the draft job whose conversation this one goes on in.
    #[arg(skip)]
    pub continues: Option<String>,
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
    // Routed (v0.4): no role, or `auto`, and a pool in the config: ork picks the role, once the
    // order itself is sound. With no pool, `auto` is the default role, as before.
    let routing_wanted =
        args.roles.len() <= 1 && crate::routing::wants_routing(order.role.as_deref());
    if routing_wanted && config.routing.pool.is_empty() {
        order.role = Some(config.default_role().to_string());
    }
    let mut routed = None;
    let mut routing_warnings = Vec::new();
    if routing_wanted && !config.routing.pool.is_empty() && problems.is_empty() {
        let decision = crate::routing::decide(
            config,
            &ctx.env,
            order.kind.as_deref(),
            &crate::routing::known_records(&ctx.env, Some(&root)).await,
        )
        .await;
        routing_warnings = decision.warnings;
        match decision.pick {
            Some(pick) => {
                order.role = Some(pick.role.clone());
                routed = Some(pick);
            }
            None => bail!(
                "{}; name a role (--role) or try again later",
                decision.error.unwrap_or_default()
            ),
        }
    }
    // One role, or several (`--role A --role B`): the same order on each, side by side (#80).
    let roles: Vec<String> = if args.roles.len() > 1 {
        args.roles.clone()
    } else {
        // Not routed when the order has other problems: the role isn't one of them.
        let role = order.role.clone();
        vec![role.unwrap_or_else(|| config.default_role().to_string())]
    };
    for (i, role_name) in roles.iter().enumerate() {
        if role_name == crate::routing::AUTO {
            // Not routed yet: the order has other problems, reported below.
        } else if roles[..i].contains(role_name) {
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
    // the way the run will (PATH, PATHEXT on Windows). Not in docker mode: there the programs are
    // the image's, found in it.
    let env = crate::packages::with_programs_of(&ctx.env, &root, &config.worktree.link);
    let runner = ProcessRunner::new(env);
    let here = config.sandbox.mode != crate::config::SandboxMode::Docker;
    for check in &order.checks {
        if let Ok(argv) = policy.check(check)
            && here
            && crate::process::find(&argv[0], runner.env(), &root).is_none()
        {
            problems.push(format!("checks: {check}: `{}` isn't on PATH", argv[0]));
        }
    }
    // The setup and warm commands are allowed and found the same way, now.
    let wanted = &config.worktree;
    let setup = wanted.setup.iter().map(|cmd| ("setup", cmd));
    for (what, cmd) in setup.chain(wanted.warm.iter().map(|cmd| ("warm", cmd))) {
        match policy.check(cmd) {
            Err(refused) => {
                let refused = if policy.unlisted(cmd) {
                    format!("{refused}; {}", crate::process::policy::how_to_allow(cmd))
                } else {
                    refused
                };
                problems.push(format!("worktree.{what}: {cmd}: {refused}"))
            }
            Ok(argv) if here && crate::process::find(&argv[0], runner.env(), &root).is_none() => {
                problems.push(format!(
                    "worktree.{what}: {cmd}: `{}` isn't on PATH",
                    argv[0]
                ))
            }
            Ok(_) => {}
        }
    }
    if args.wait && args.roles.len() <= 1 {
        problems.push(
            "--wait is for several roles (--role A --role B): with one role, ork run already waits unless --detach"
                .to_string(),
        );
    }
    // A form's answer is checked by ork, not by checks: a check would only run on a finish that
    // already passed, and a write order has no form to hand in.
    if order.answer.is_some_and(|form| !form.has_checks()) && !order.checks.is_empty() {
        problems.push(
            "checks: an order whose answer is in a set form has no checks (its form is its check)"
                .to_string(),
        );
    }
    if args.timeout.is_some() && !args.wait {
        problems.push("--timeout goes with --wait".to_string());
    }
    if !problems.is_empty() {
        bail!("the order has problems:\n  {}", problems.join("\n  "));
    }
    // A sandbox this machine can't run is refused here, before a job is made (v0.5).
    crate::sandbox::check(&config.sandbox, &ctx.env)?;
    let mut clients = Vec::new();
    for role_name in &roles {
        // Said now, with the ways out, and not by a job that ends at once.
        crate::drain::refuse_if_drained(config, &ctx.env, role_name)?;
        clients.push(ModelClient::for_role(config, role_name, &ctx.env)?.0);
    }

    // 3. The job and its worktree, from HEAD.
    let mut warnings: Vec<(&str, String)> = loaded
        .warnings
        .iter()
        .map(|w| (config::warning_code(w), w.clone()))
        .collect();
    warnings.extend(routing_warnings);
    let redefined = roles.iter().filter_map(|role| loaded.redefined.get(role));
    warnings.extend(redefined.map(|message| ("role_changed", message.clone())));
    // A Node folder with no node_modules in your checkout fails in a job, which has only
    // tracked files: say so before the job starts, not after the check fails.
    if let Some(message) = not_installed_warning(&root, config, &order.checks) {
        warnings.push(("not_installed", message));
    }
    git.claim_ork_dir(&root).await?;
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
            wait: args.wait,
            timeout: args.timeout,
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
    // The throwaway repos of `ork eval` stay out of the list `ork stats --all` reads.
    if let Some(dir) =
        crate::queue::state_dir(&ctx.env).filter(|_| ctx.env.get("ORK_EVAL").is_none())
    {
        let _ = crate::jobs::remember_repo(&dir, &root);
    }
    // Routed: the reason goes in the job's state, and a claim marks the server as taken until
    // the job's worker has its slot, so the next order routed now doesn't pick it too.
    if let Some(pick) = &routed {
        store.set_routed(&job.id, &pick.reason)?;
        if let Err(err) = crate::routing::claim(config, role_name, &ctx.env, &root, &job.id) {
            warnings.push(("claim_failed", format!("{err:#}")));
        }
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
    if let Some(pick) = routed {
        events.emit(&OrkEvent::Routed {
            role: pick.role,
            reason: pick.reason,
            skipped: pick.skipped,
        });
    }
    for (code, message) in warnings {
        events.emit(&OrkEvent::Warning {
            code: code.into(),
            message,
        });
    }

    // 5a. In the background: a worker process runs it (`ork __work`), and this returns now.
    if args.detach {
        return detach(ctx, &store, &job.id);
    }

    // 5b. Here: the same path a background worker takes (src/work.rs), with the events also
    // going to the caller.
    let result = work::run_job(
        &store,
        &job.id,
        config,
        &worker_env(ctx),
        Some(ctx.events.clone()),
        ctx.cancel.clone(),
    )
    .await;
    // It failed and climbed the escalation ladder: the next rung runs in the background; wait
    // for the last one, as `ork wait` on this job would.
    let result = if store.load(&job.id)?.escalated_to.is_some() {
        let args = super::follow::WaitArgs {
            jobs: vec![job.id.clone()],
            any: false,
            timeout: None,
        };
        super::follow::wait(ctx, args).await?
    } else {
        result
    };
    if let Some(report) = &result.report
        && args.answer.is_none()
    {
        print_summary(ctx, report, order.mode == OrderMode::Readonly);
    }
    Ok(result)
}

/// The folder a Node command runs in, from its own flag for it (`--prefix web`, `-C web`), else the
/// repo's root.
fn node_folder<'a>(tokens: &[&'a str]) -> &'a str {
    let flags = ["--prefix", "-C", "--dir", "--cwd", "--root"];
    tokens
        .iter()
        .enumerate()
        .find_map(|(i, token)| match token.split_once('=') {
            Some((flag, folder)) if flags.contains(&flag) => Some(folder),
            None if flags.contains(token) => tokens.get(i + 1).copied(),
            _ => None,
        })
        .map(|folder| folder.trim_start_matches("./").trim_end_matches('/'))
        .filter(|folder| !folder.is_empty())
        .unwrap_or(".")
}

/// The `not_installed` warning for a check that needs Node packages which aren't in your checkout: its
/// program is npm, npx, pnpm, yarn or bun, and the folder it runs in has a `package.json` with
/// dependencies and no `node_modules`. `None` in a container (it has its own) and with a
/// `worktree.setup`.
pub fn not_installed_warning(
    root: &Path,
    config: &config::OrkConfig,
    checks: &[String],
) -> Option<String> {
    if config.sandbox.mode == config::SandboxMode::Docker || !config.worktree.setup.is_empty() {
        return None;
    }
    for check in checks {
        let tokens: Vec<&str> = check.split_whitespace().collect();
        if !matches!(
            tokens.first(),
            Some(&"npm" | &"npx" | &"pnpm" | &"yarn" | &"bun")
        ) {
            continue;
        }
        let name = node_folder(&tokens);
        // A folder of this repo, by a plain name: on Windows only looking at `\\server\share`
        // connects to that machine.
        let plain = Path::new(name).components().all(|part| {
            use std::path::Component;
            matches!(part, Component::Normal(_) | Component::CurDir)
        });
        if !plain || super::on_another_machine(name) {
            continue;
        }
        let path = root.join(name);
        let package = path.join("package.json");
        if !package.is_file() || path.join("node_modules").exists() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&package) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let has_deps = ["dependencies", "devDependencies"].iter().any(|key| {
            json.get(*key).is_some_and(|deps| {
                deps.is_object() && !deps.as_object().is_none_or(|deps| deps.is_empty())
            })
        });
        if !has_deps {
            continue;
        }
        let folder = match name {
            "." => "this repo".to_string(),
            name => format!("{name}/"),
        };
        return Some(format!(
            "{folder} has a package.json and no node_modules, so `{check}` will probably fail in \
             a job: install its packages first (npm ci), or have each job do it (worktree.setup in \
             ork.json)"
        ));
    }
    None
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
        // Named twice, by whoever drafts a plan and in their notes: once is enough.
        let mut seen = std::collections::HashSet::new();
        order.paths.retain(|path| seen.insert(path.clone()));
    }
    if !args.scope.is_empty() {
        order.write_scope = args.scope.clone();
    }
    if !args.checks.is_empty() {
        order.checks = args.checks.clone();
    }
    if !args.covers.is_empty() {
        order.covers = args
            .covers
            .iter()
            .map(|path| super::repo_relative(path, &ctx.cwd, root).unwrap_or_else(|| path.clone()))
            .collect();
    }
    if args.readonly {
        order.mode = OrderMode::Readonly;
    }
    order.answer = args.answer.or(order.answer);
    if args.continues.is_some() {
        order.continues = args.continues.clone();
    }
    if args.no_check {
        order.critic = Some(false);
    }
    if args.check_role.is_some() {
        order.critic_role = args.check_role.clone();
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
    order.max_total_tokens = args.max_total_tokens.or(order.max_total_tokens);
    order.max_cost = args.max_cost.or(order.max_cost);
    order.escalate = args.escalate || order.escalate;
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
    if !report.outside_scope.is_empty() {
        ctx.say(&super::jobs::outside_line(&report.outside_scope));
    }
    if let Some(covers) = &report.covers {
        ctx.say(&super::jobs::covers_line(covers));
    }
    for entry in &report.summary_unbacked {
        ctx.say(&format!("the summary names {entry}, which didn't change"));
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
fn detach(ctx: &CliContext, store: &JobStore, id: &str) -> anyhow::Result<CommandResult> {
    start_worker(ctx, store, id)?;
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
    wait: bool,
    timeout: Option<u64>,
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
    // The throwaway repos of `ork eval` stay out of the list `ork stats --all` reads.
    if let Some(dir) =
        crate::queue::state_dir(&ctx.env).filter(|_| ctx.env.get("ORK_EVAL").is_none())
    {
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
        start_worker(ctx, store, &job.id)?;
    }
    let ids: Vec<&str> = jobs.iter().map(|job| job.id.as_str()).collect();
    ctx.say(&format!(
        "{} jobs side by side, one per role ({}), group {id} · ork wait {}",
        jobs.len(),
        group.roles.join(", "),
        ids.join(" ")
    ));
    if group.wait {
        let args = super::follow::WaitArgs {
            jobs: ids.iter().map(|id| id.to_string()).collect(),
            any: false,
            timeout: group.timeout,
        };
        return super::follow::wait(ctx, args).await;
    }
    let states = jobs
        .iter()
        .map(|job| store.load(&job.id))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(
        CommandResult::new(JobStatus::Queued.as_str(), crate::cli::exit::OK)
            .with_data(json!({ "group": id, "jobs": states })),
    )
}

/// Starts the worker for job `id` (see [`work::start_worker`]), with this command's environment.
fn start_worker(ctx: &CliContext, store: &JobStore, id: &str) -> anyhow::Result<()> {
    if let Some(warning) = work::start_worker(store, id, &worker_env(ctx))? {
        ctx.emit(warning);
    }
    Ok(())
}

/// This command's environment, with `ORK_CONFIG` made absolute: a worker runs from the repo root.
pub(crate) fn worker_env(ctx: &CliContext) -> crate::env::Env {
    let mut env = ctx.env.clone();
    if let Some(path) = env.get("ORK_CONFIG").map(PathBuf::from)
        && path.is_relative()
    {
        env.set("ORK_CONFIG", ctx.cwd.join(path).display().to_string());
    }
    env
}
