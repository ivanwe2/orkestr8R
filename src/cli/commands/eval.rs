//! `ork eval [--suite DIR] --role A [--role B…] [--task NAME…] [--keep]`: the suite's tasks on
//! every role, a table with a row per task and a column per role, and a results file (see
//! `crate::eval`).

use std::path::PathBuf;

use anyhow::Context;
use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config;
use crate::eval::{self, TaskResult};

#[derive(Debug, Args)]
pub struct EvalArgs {
    /// The suite: a directory of tasks, each `<task>/task.json`, `repo/` and `hidden/` (default:
    /// the repo's `eval/`)
    #[arg(long)]
    pub suite: Option<PathBuf>,
    /// A role to run every task on (repeat it: the roles become the table's columns)
    #[arg(long = "role", required = true)]
    pub roles: Vec<String>,
    /// Only this task (repeat for more)
    #[arg(long = "task")]
    pub tasks: Vec<String>,
    /// Keep the throwaway repos (their paths are printed) instead of removing them
    #[arg(long)]
    pub keep: bool,
}

pub async fn run(ctx: &CliContext, args: EvalArgs) -> anyhow::Result<CommandResult> {
    let suite = match &args.suite {
        Some(dir) => ctx.cwd.join(dir),
        None => config::repo_root(&ctx.cwd)
            .context("not inside a git repository: say which suite, --suite DIR")?
            .join("eval"),
    };
    let tasks = eval::load_suite(&suite, &args.tasks)?;
    let started = chrono::Utc::now();

    ctx.say(&header(&args.roles));
    let mut results: Vec<TaskResult> = Vec::new();
    for task in &tasks {
        ctx.note(&format!(
            "{}: running on {}…",
            task.task.name,
            args.roles.join(", ")
        ));
        let result = eval::run_task(ctx, task, &args.roles, args.keep).await?;
        ctx.say(&row(&result, &args.roles));
        results.push(result);
        if ctx.cancel.is_cancelled() {
            break;
        }
    }

    // The total: per role, the tasks verified out of those that ran, and the summed cost.
    let ran: Vec<&TaskResult> = results.iter().filter(|r| r.skipped.is_none()).collect();
    let totals: Vec<serde_json::Value> = args
        .roles
        .iter()
        .map(|role| {
            let cells: Vec<&eval::Cell> = ran
                .iter()
                .flat_map(|r| r.cells.iter().filter(|c| &c.role == role))
                .collect();
            let cost: Option<f64> = cells.iter().filter_map(|c| c.cost).reduce(|a, b| a + b);
            json!({
                "role": role,
                "verified": cells.iter().filter(|c| c.verified).count(),
                "ran": ran.len(),
                "cost": cost,
            })
        })
        .collect();
    let total_line = std::iter::once(format!("{:<24}", "total"))
        .chain(totals.iter().map(|t| {
            let cost = t["cost"]
                .as_f64()
                .map_or("free".to_string(), crate::stats::money);
            format!("{:<24}", format!("{}/{} · {cost}", t["verified"], t["ran"]))
        }))
        .collect::<String>();
    ctx.say(total_line.trim_end());

    // The results file, next to the suite's tasks (git-ignored).
    let dir = suite.join("results");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let file = dir.join(format!("{}.json", started.format("%Y%m%d-%H%M%S")));
    let data = json!({
        "suite": suite.display().to_string(),
        "roles": args.roles,
        "started_at": started,
        "tasks": results,
        "totals": totals,
        "results_file": file.display().to_string(),
    });
    std::fs::write(&file, serde_json::to_string_pretty(&data)? + "\n")
        .with_context(|| format!("writing {}", file.display()))?;
    ctx.say(&format!("results: {}", file.display()));
    Ok(CommandResult::ok_with(data))
}

fn header(roles: &[String]) -> String {
    std::iter::once(format!("{:<24}", "task"))
        .chain(roles.iter().map(|role| format!("{role:<24}")))
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// One task's line: a cell per role, or why it was skipped.
fn row(result: &TaskResult, roles: &[String]) -> String {
    let name = format!("{:<24}", result.task);
    if let Some(why) = &result.skipped {
        return format!("{name}skipped: {why}");
    }
    let cells: String = roles
        .iter()
        .map(|role| {
            let text = result
                .cells
                .iter()
                .find(|c| &c.role == role)
                .map_or("-".to_string(), eval::Cell::text);
            format!("{text:<24}")
        })
        .collect();
    format!("{name}{cells}").trim_end().to_string()
}
