//! `ork stats`: the scoreboard of finished jobs, per model (or role) and per kind of order.

use std::path::PathBuf;

use anyhow::bail;
use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::git::Git;
use crate::jobs::{JobStore, known_repos};
use crate::orders::KINDS;
use crate::process::ProcessRunner;
use crate::stats::{GroupBy, JobRecord, Scoreboard, money};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum By {
    Model,
    Role,
}

#[derive(Debug, Args)]
pub struct StatsArgs {
    /// Group by model (on its server) or by role
    #[arg(long, value_enum, default_value_t = By::Model)]
    pub by: By,
    /// Only this kind of order
    #[arg(long)]
    pub kind: Option<String>,
    /// Every repo on this machine that ran a job, not only this one
    #[arg(long)]
    pub all: bool,
}

/// `ork stats`: how often each model (or role) passes and lands each kind of order.
pub async fn run(ctx: &CliContext, args: StatsArgs) -> anyhow::Result<CommandResult> {
    if let Some(kind) = &args.kind
        && !KINDS.contains(&kind.as_str())
        && kind != "other"
    {
        bail!("--kind: {kind} isn't one of {}, other", KINDS.join(", "));
    }
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;

    // This repo, plus with --all every repo that has run a job on this machine.
    let mut repos: Vec<PathBuf> = vec![root.clone()];
    if args.all
        && let Some(dir) = crate::queue::state_dir(&ctx.env)
    {
        for repo in known_repos(&dir) {
            if repo.is_dir() && !repos.iter().any(|r| r == &repo) {
                repos.push(repo);
            }
        }
    }

    let mut records: Vec<JobRecord> = Vec::new();
    for repo in &repos {
        let store = JobStore::new(repo);
        for job in store.list()? {
            records.push(JobRecord {
                order: store.load_order(&job.id).ok(),
                report: store.load_report(&job.id).ok().flatten(),
                state: job,
            });
        }
    }

    let by = match args.by {
        By::Model => GroupBy::Model,
        By::Role => GroupBy::Role,
    };
    let board = Scoreboard::from_jobs(&records, by, args.kind.as_deref());

    // The config only gives the chief's prices; a config that fails to load means no prices, not
    // an error.
    let saved = crate::stats::saved(
        &records,
        crate::config::load(&ctx.cwd, &ctx.env)
            .ok()
            .as_ref()
            .and_then(|loaded| loaded.config.chief.as_ref()),
    );

    if board.rows.is_empty() {
        ctx.say("no finished jobs yet");
    } else {
        // Wide enough for the header too.
        let key_width = board
            .rows
            .iter()
            .map(|r| r.key.chars().count())
            .max()
            .unwrap_or(0)
            .max("model @ server".len());
        ctx.say(&format!(
            "{:<w$}  {:<11}  {:>4}  {:>8}  {:>7}  {:>8}  {:>8}  {:>7}  {:>7}  {:>4}",
            match args.by {
                By::Model => "model @ server",
                By::Role => "role",
            },
            "kind",
            "n",
            "1st try",
            "passed",
            "applied",
            "avg min",
            "tokens",
            "cost",
            "err",
            w = key_width
        ));
        for row in &board.rows {
            // The key is printed on its all-kinds row; the kind rows under it get spaces.
            let key = if row.kind.is_none() {
                row.key.clone()
            } else {
                " ".repeat(key_width)
            };
            ctx.say(&format!(
                "{key:<w$}  {:<11}  {:>4}  {:>8}  {:>7}  {:>8}  {:>8}  {:>7}  {:>7}  {:>4}",
                row.kind.as_deref().unwrap_or("all"),
                row.n,
                rate(row.first_try, row.few),
                rate(row.passed, row.few),
                rate(row.applied, row.few),
                row.avg_minutes
                    .map_or("-".to_string(), |m| format!("{m:.1}")),
                tokens(row.avg_tokens),
                row.cost.map_or("-".to_string(), money),
                row.errors,
                w = key_width
            ));
        }
        if board.rows.iter().any(|r| r.few) {
            ctx.say("~ fewer than 10 jobs: too few to rank");
        }
    }

    if saved.jobs > 0 {
        let mut line = format!(
            "saved ≈ {} tokens of work on {} applied {}, for ≈ {} of the chief's (its orders and the reports it read)",
            tokens(Some((saved.tokens_in + saved.tokens_out) as f64)),
            saved.jobs,
            if saved.jobs == 1 { "job" } else { "jobs" },
            tokens(Some(saved.chief_tokens as f64)),
        );
        if let Some(dollars) = saved.dollars {
            line.push_str(&format!(" · ≈ ${dollars:.2} at the chief's prices"));
        }
        ctx.say(&line);
    }

    Ok(CommandResult::ok_with(json!({
        "by": match args.by {
            By::Model => "model",
            By::Role => "role",
        },
        "kind": args.kind,
        "repos": repos.len(),
        "rows": board.rows,
        "saved": saved,
    })))
}

/// A rate as a whole percent, `~`-prefixed when the row is too few to trust, `-` when there is
/// none.
fn rate(value: Option<f64>, few: bool) -> String {
    match value {
        Some(v) => format!("{}{}%", if few { "~" } else { "" }, (v * 100.0).round()),
        None => "-".to_string(),
    }
}

/// The mean tokens: `12k` at a thousand or more, the whole number below.
fn tokens(value: Option<f64>) -> String {
    match value {
        Some(t) if t >= 1000.0 => format!("{:.0}k", t / 1000.0),
        Some(t) => format!("{:.0}", t),
        None => "-".to_string(),
    }
}
