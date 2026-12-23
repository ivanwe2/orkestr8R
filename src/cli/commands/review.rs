//! `ork review JOB [--role R]` and `ork review --since REF`: another model reads a change before
//! the chief does (src/review.rs). A review is a read-only job built on the reviewed one, run here
//! like `ork run`; its findings go into the reviewed job's report.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult, exit};
use crate::config;
use crate::events::{EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::JobStore;
use crate::orders::Order;
use crate::process::ProcessRunner;

#[derive(Debug, Args)]
pub struct ReviewArgs {
    /// The job to review
    pub job: Option<String>,
    /// Review your own branch: the change from where HEAD left REF to HEAD
    #[arg(long, value_name = "REF")]
    pub since: Option<String>,
    /// With --since: the order's text (default: the commits' messages)
    #[arg(long)]
    pub goal: Option<String>,
    /// The review's budget in US dollars (default: the reviewed order's)
    #[arg(long, value_name = "USD")]
    pub max_cost: Option<f64>,
    /// The reviewer's role (default: the cheapest free one in the pool whose model isn't the
    /// job's, else the job's own role)
    #[arg(long, value_name = "NAME")]
    pub role: Option<String>,
}

pub async fn run(ctx: &CliContext, args: ReviewArgs) -> anyhow::Result<CommandResult> {
    match (&args.job, &args.since) {
        (None, None) => bail!("what to review: a job, or --since REF for your own branch"),
        (Some(_), Some(_)) => bail!("a job or --since REF, not both"),
        _ => {}
    }
    if args.goal.is_some() && args.since.is_none() {
        bail!("--goal goes with --since: a job's review is told the job's own order");
    }
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    // Before anything under `.ork/` is read or written: a repo could bring one of its own.
    git.claim_ork_dir(&root).await?;
    let store = JobStore::new(&root);
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let secrets = crate::secrets::Secrets::new(&config.secrets.deny, &config.secrets.allow)?;

    // What's reviewed: a job's branch, or your own branch since a ref.
    let (reviewed, base, order_text, diff, author, budget) = match (&args.job, &args.since) {
        (Some(job), _) => {
            let id = job.strip_prefix("ork/").unwrap_or(job);
            let state = store.load(id)?;
            if state.status.is_live() {
                bail!(
                    "job {id} is {}: a review reads a change that has ended (ork wait {id})",
                    state.status.as_str()
                );
            }
            let tip = git
                .run(
                    &root,
                    &[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("refs/heads/{}", state.branch),
                    ],
                )
                .await
                .with_context(|| format!("job {id}'s branch {} is gone", state.branch))?
                .trim()
                .to_string();
            let order = store.load_order(id)?;
            let mut text = order.goal.clone();
            if let Some(context) = order.context.as_deref().filter(|c| !c.trim().is_empty()) {
                text.push_str(&format!("\n\n{context}"));
            }
            let diff = git
                .diff_for_model(&root, &state.base_sha, &tip, &secrets)
                .await?;
            (
                Some(id.to_string()),
                id.to_string(),
                text,
                diff,
                Some(state),
                order.max_cost,
            )
        }
        (_, Some(since)) if since.starts_with('-') => bail!("--since {since}: not a commit"),
        (_, Some(since)) => {
            let head = git
                .head_sha(&root)
                .await
                .context("the repository has no commits yet")?;
            let from = git
                .run(&root, &["merge-base", since, "HEAD"])
                .await
                .with_context(|| format!("--since {since}: no common commit with HEAD"))?
                .trim()
                .to_string();
            let diff = git.diff_for_model(&root, &from, &head, &secrets).await?;
            let text = match &args.goal {
                Some(goal) => goal.clone(),
                None => git
                    .run(&root, &["log", "--format=%B", &format!("{since}..HEAD")])
                    .await?
                    .trim()
                    .to_string(),
            };
            (None, "head".to_string(), text, diff, None, None)
        }
        _ => unreachable!("checked above"),
    };

    let role = crate::review::pick_role(
        &config,
        &ctx.env,
        args.role.as_deref(),
        author.as_ref(),
        &root,
    )
    .await;
    let window = config::window_of(&config, &role);
    let review_order = Order {
        max_cost: args.max_cost.or(budget),
        ..crate::review::review_order(&order_text, &diff, &role, window, &[])
    };
    // Two reviews may start at once: each has a file of its own, and it goes once it's read.
    let mut file = tempfile_in(&root.join(".ork"))?;
    serde_json::to_writer_pretty(&mut file.1, &review_order)
        .with_context(|| format!("writing {}", file.0.display()))?;
    let file = file.0;
    ctx.say(&format!(
        "a reviewer on {}, as role {role}",
        reviewed.as_deref().unwrap_or("your branch")
    ));

    // The reviewer is a job like any other, built on what it reviews; it runs here.
    let run_args = super::run::RunArgs {
        order: Some(file.clone()),
        base: Some(base),
        // Its answer is the findings, which this command prints: no summary of its own.
        answer: Some(crate::orders::Form::Findings),
        ..Default::default()
    };
    let ran = super::run::run(ctx, run_args).await;
    let _ = std::fs::remove_file(&file);
    let ran = ran?;
    let review_job = ran.job.clone().context("the reviewer's job didn't start")?;
    let reviewer = store.load(&review_job)?;
    let (review, checked) = crate::review::outcome(&store, &reviewer);
    if let Some(id) = &reviewed {
        crate::review::record(&store, id, &review)?;
    }
    let event = OrkEvent::Review {
        job: reviewed.clone().unwrap_or_else(|| "head".to_string()),
        review_job: review_job.clone(),
        findings: review.findings.len(),
        no_answer: review.no_answer.is_some(),
    };
    ctx.emit(event.clone());
    // Into the reviewed job's events; for `--since` there's no job, so the reviewer's own.
    let events_of = reviewed.as_deref().unwrap_or(&review_job);
    FileSink::new(store.paths(events_of).events).emit(&event);

    let code = match &review.no_answer {
        None => {
            // Nothing to keep: the reviewer's job goes.
            super::jobs::discard_one(ctx, &git, &root, &store, &review_job).await?;
            if review.findings.is_empty() {
                ctx.say("nothing found");
            } else {
                for (i, finding) in review.findings.iter().enumerate() {
                    ctx.say(&format!(
                        "{}  {}:{}  {}",
                        i + 1,
                        finding.path,
                        finding.line,
                        finding.what
                    ));
                    ctx.say(&format!("   {}", finding.case));
                }
            }
            ctx.say(&format!("checked: {checked}"));
            exit::OK
        }
        Some(reason) => {
            ctx.say(&format!("no answer: {reason}"));
            exit::ERROR
        }
    };
    let status = if review.no_answer.is_some() {
        "no_answer"
    } else {
        "ok"
    };
    let mut result =
        CommandResult::new(status, code).with_data(json!({ "review": review, "checked": checked }));
    result.job = reviewed;
    Ok(result)
}

/// A new file in `dir`, by a name nobody has: one that's there already, a link too, is never
/// written to.
fn tempfile_in(dir: &Path) -> anyhow::Result<(PathBuf, std::fs::File)> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    for _ in 0..20 {
        let path = dir.join(format!("review-{:08x}.json", fastrand::u32(..)));
        match std::fs::File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err).with_context(|| format!("creating {}", path.display())),
        }
    }
    bail!("no free name for a file in {}", dir.display())
}
