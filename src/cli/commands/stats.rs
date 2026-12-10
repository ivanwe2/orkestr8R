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
use crate::stats::{GroupBy, JobRecord, Place, Scoreboard, TokenRow, TokenTotals, money};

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
    let mut asks = Vec::new();
    for repo in &repos {
        let store = JobStore::new(repo);
        asks.extend(store.asks());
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

    // The config only gives the chief's prices and where each server is; a config that fails to
    // load means neither, not an error.
    let loaded = crate::config::load(&ctx.cwd, &ctx.env).ok();
    let config = loaded.as_ref().map(|loaded| &loaded.config);
    let saved = crate::stats::saved(&records, config.and_then(|c| c.chief.as_ref()));

    let mut totals = TokenTotals::from_jobs(&records, by, args.kind.as_deref());
    // An ask has no kind: with --kind, only jobs count.
    if args.kind.is_none() {
        totals = totals.with_asks(&asks, by);
    }
    totals.place(|server| {
        config
            .and_then(|c| c.servers.get(server))
            .and_then(|s| Place::of_url(&s.url))
    });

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
            "{:<w$}  {:<11}  {:>4}  {:>8}  {:>7}  {:>8}  {:>8}  {:>9}  {:>7}  {:>7}  {:>4}",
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
            "checks min",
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
                "{key:<w$}  {:<11}  {:>4}  {:>8}  {:>7}  {:>8}  {:>8}  {:>9}  {:>7}  {:>7}  {:>4}",
                row.kind.as_deref().unwrap_or("all"),
                row.n,
                rate(row.first_try, row.few),
                rate(row.passed, row.few),
                rate(row.applied, row.few),
                row.avg_minutes
                    .map_or("-".to_string(), |m| format!("{m:.1}")),
                row.avg_check_minutes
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

    if !totals.rows.is_empty() {
        let head = match args.by {
            By::Model => "tokens by model",
            By::Role => "tokens by role",
        };
        let key_width = totals
            .rows
            .iter()
            .map(|r| r.key.chars().count())
            .max()
            .unwrap_or(0)
            .max(head.len());
        let line = |key: &str, place: &str, row: &TokenRow| {
            format!(
                "{key:<w$}  {place:<5}  {:>5}  {:>5}  {:>7}  {:>7}  {:>7}  {:>7}",
                row.jobs,
                row.asks,
                count(row.input),
                count(row.output),
                count(row.input + row.output),
                row.cost.map_or("-".to_string(), money),
                w = key_width
            )
        };
        ctx.say("");
        ctx.say(&format!(
            "{head:<w$}  {:<5}  {:>5}  {:>5}  {:>7}  {:>7}  {:>7}  {:>7}",
            "where",
            "jobs",
            "asks",
            "in",
            "out",
            "total",
            "cost",
            w = key_width
        ));
        for row in &totals.rows {
            ctx.say(&line(&row.key, row.place.unwrap_or("?"), row));
        }
        if totals.places.len() > 1 {
            for row in &totals.places {
                ctx.say(&line("all", &row.key, row));
            }
        }
        if totals.rows.len() > 1 {
            ctx.say(&line("all", "", &totals.total));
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
        "tokens": totals,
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

/// A total of tokens: `1.2M` at a million or more, `12k` at a thousand, the whole number below.
fn count(tokens: u64) -> String {
    match tokens {
        t if t >= 1_000_000 => format!("{:.1}M", t as f64 / 1_000_000.0),
        t if t >= 1000 => format!("{:.0}k", t as f64 / 1000.0),
        t => t.to_string(),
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
