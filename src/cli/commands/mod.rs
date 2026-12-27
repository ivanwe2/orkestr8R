//! One module per command. Each has an `Args` struct (clap) and
//! `async fn run(ctx: &CliContext, args) -> anyhow::Result<CommandResult>`.

pub mod ask;
pub mod doctor;
pub mod drain;
pub mod eval;
pub mod follow;
pub mod guide;
pub mod init;
pub mod job_move;
pub mod jobs;
pub mod key;
pub mod license;
pub mod mcp;
pub mod models;
pub mod open;
pub mod plan;
pub mod review;
pub mod route;
pub mod run;
pub mod serve;
pub mod setup;
pub mod skill;
pub mod stats;
pub mod tui;
pub mod update;
pub mod verify;
pub mod work;

use crate::cli::CliContext;
use crate::config::{self, LoadedConfig};
use crate::events::OrkEvent;

/// Loads the config for this command and reports its warnings (e.g. an API key ignored) as
/// `warning` events.
pub fn load_config(ctx: &CliContext) -> anyhow::Result<LoadedConfig> {
    let loaded = config::load(&ctx.cwd, &ctx.env)?;
    for warning in &loaded.warnings {
        ctx.emit(OrkEvent::Warning {
            code: config::warning_code(warning).into(),
            message: warning.clone(),
        });
    }
    Ok(loaded)
}

/// Before `whose` work (`job ab12`) is applied: names the files among `changed` that a program of yours acts on by itself.
/// They're also returned, for the result: an agent sees no warnings.
pub(crate) fn say_watched(ctx: &CliContext, whose: &str, changed: &[String]) -> Vec<String> {
    let hooks = crate::git::hook_files(changed);
    if !hooks.is_empty() {
        ctx.emit(OrkEvent::Warning {
            code: "hook_files_changed".into(),
            message: format!(
                "{whose} changed {}: your git hooks will run what it wrote",
                hooks.join(", ")
            ),
        });
    }
    let others = crate::git::watched_files(changed);
    if !others.is_empty() {
        let named: Vec<String> = others
            .iter()
            .map(|(path, why)| format!("{path} ({why})"))
            .collect();
        ctx.emit(OrkEvent::Warning {
            code: "watched_files_changed".into(),
            message: format!(
                "{whose} changed {}: read that part yourself",
                named.join(", ")
            ),
        });
    }
    let others = others.into_iter().map(|(path, _)| path);
    hooks.into_iter().chain(others).collect()
}

/// Whether `path` is a Windows network path (`\\server\share\x`), judged by its text: only asking
/// whether it exists connects to that server, and signs in to it. An agent's paths come here too.
pub fn on_another_machine(path: &str) -> bool {
    cfg!(windows) && path.starts_with(['/', '\\']) && path[1..].starts_with(['/', '\\'])
}

/// A file path someone typed, relative to where they are (`cwd`), as a path relative to the repo
/// root with `/` (what orders store). `None` when it isn't a file under `cwd`, or isn't inside the
/// repo: the caller then takes it as relative to the root already.
pub fn repo_relative(path: &str, cwd: &std::path::Path, root: &std::path::Path) -> Option<String> {
    if on_another_machine(path) {
        return None;
    }
    let file = dunce::canonicalize(cwd.join(path)).ok()?;
    if !file.is_file() {
        return None;
    }
    let root = dunce::canonicalize(root).ok()?;
    let rel = file.strip_prefix(&root).ok()?;
    Some(
        rel.components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}
