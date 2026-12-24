//! `ork drain SERVER`: give a server back while jobs run (v0.9.5 T06, #236). Someone wants their graphics
//! card: nothing new starts there, in any repo of this machine, until `--off`. What runs there finishes, or
//! with `--now` goes on with another model from the work it has.
//!
//! The switch is a file in the server's queue folder (src/drain.rs). Routing skips a drained server, and a
//! job whose server is drained before it began is switched by its own worker (src/work.rs).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};
use crate::config::{self, OrkConfig};
use crate::env::Env;
use crate::git::Git;
use crate::jobs::{JobState, JobStore};
use crate::orders::JobStatus;
use crate::process::ProcessRunner;
use crate::{drain, escalation, queue, routing};

#[derive(Debug, Args)]
pub struct DrainArgs {
    /// The server's name in the config. Without one: which servers are drained, and what still runs there
    pub server: Option<String>,
    /// Use the server again
    #[arg(long, requires = "server", conflicts_with_all = ["now", "wait"])]
    pub off: bool,
    /// Don't wait for what runs there: move it to other models, with the work it has
    #[arg(long, requires = "server")]
    pub now: bool,
    /// Return once nothing of ork's runs there any more
    #[arg(long, requires = "server")]
    pub wait: bool,
}

pub async fn run(ctx: &CliContext, args: DrainArgs) -> anyhow::Result<CommandResult> {
    let Some(server) = &args.server else {
        return list(ctx).await;
    };
    if args.off {
        return set(ctx, server, false).await;
    }
    let mut result = match args.now {
        true => drain_now(ctx, server).await?,
        false => set(ctx, server, true).await?,
    };
    if args.wait {
        let (state_dir, url) = address(ctx, server)?;
        while !running(ctx, &state_dir, &url).await.is_empty() {
            tokio::select! {
                _ = ctx.cancel.cancelled() => bail!("cancelled; {server} stays drained"),
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        }
        ctx.say(&format!("nothing of ork's runs on {server} any more"));
        if let Some(data) = result.data.as_mut() {
            data["running"] = json!([]);
        }
    }
    Ok(result)
}

/// The state folder and the server's address, by its name in the config.
fn address(ctx: &CliContext, server: &str) -> anyhow::Result<(PathBuf, String)> {
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let Some(found) = config.servers.get(server) else {
        let names: Vec<&str> = config.servers.keys().map(String::as_str).collect();
        bail!(
            "no server {server:?} in the config; it has: {}",
            names.join(", ")
        );
    };
    let state_dir = queue::state_dir(&ctx.env)
        .context("there's no folder for ork's state (HOME or LOCALAPPDATA isn't set)")?;
    Ok((state_dir, found.url.clone()))
}

/// Drains the server or takes it back, and says what that means. What the war room's button calls too.
pub async fn set(ctx: &CliContext, server: &str, on: bool) -> anyhow::Result<CommandResult> {
    let (state_dir, url) = address(ctx, server)?;
    drain::set_drained(&state_dir, &url, on)?;
    if !on {
        ctx.say(&format!("{server} is used again"));
        return Ok(CommandResult::ok_with(
            json!({ "server": server, "drained": false }),
        ));
    }
    let left = running(ctx, &state_dir, &url).await;
    ctx.say(&format!(
        "{server} is drained: nothing new starts there · ork drain {server} --off uses it again"
    ));
    if !left.is_empty() {
        ctx.say(&format!(
            "still running there: {} · ork drain {server} --now moves {}",
            ids(&left),
            if left.len() == 1 { "it" } else { "them" }
        ));
    }
    let left: Vec<&str> = left.iter().map(|one| one.job.id.as_str()).collect();
    Ok(CommandResult::ok_with(
        json!({ "server": server, "drained": true, "running": left }),
    ))
}

/// Drains the server and moves what runs there, in every repo, each with that repo's own config.
pub async fn drain_now(ctx: &CliContext, server: &str) -> anyhow::Result<CommandResult> {
    let (state_dir, url) = address(ctx, server)?;
    drain::set_drained(&state_dir, &url, true)?;
    ctx.say(&format!(
        "{server} is drained: nothing new starts there · ork drain {server} --off uses it again"
    ));
    let mut moved = Vec::new();
    let mut stay: Vec<(String, String)> = Vec::new();
    // Twice: a job that had just been given its place may say only a moment later that it runs.
    for round in 0..2 {
        if round > 0 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let mut there = running(ctx, &state_dir, &url).await;
        there.retain(|one| !stay.iter().any(|(job, _)| *job == one.job.id));
        // All at once: one after another, the last would keep the server busy until the others have moved.
        let moves = there.iter().map(async |one| {
            let store = JobStore::new(&one.root);
            let id = &one.job.id;
            match &one.config {
                Some(config) => {
                    escalation::move_job(&store, id, None, config, &one.env, &ctx.cancel).await
                }
                None => Err(anyhow::anyhow!(
                    "{}'s own config doesn't name its server: ork move {id} there, with the ORK_CONFIG \
                     it was started with",
                    one.root.display()
                )),
            }
        });
        let results = futures::future::join_all(moves).await;
        for (one, to) in there.iter().zip(results) {
            let id = &one.job.id;
            match to {
                Ok(to) => {
                    ctx.say(&format!("{} → {} ({})", to.from, to.to, to.role));
                    moved.push(to);
                }
                Err(err) => {
                    ctx.say(&format!("{id} still runs there: {err:#}"));
                    stay.push((id.clone(), format!("{err:#}")));
                }
            }
        }
    }
    if moved.is_empty() && stay.is_empty() {
        ctx.say("nothing ran there");
    }
    let stay: Vec<_> = stay
        .iter()
        .map(|(job, why)| json!({ "job": job, "why": why }))
        .collect();
    Ok(CommandResult::ok_with(json!({
        "server": server,
        "drained": true,
        "moved": moved,
        "stayed": stay,
    })))
}

/// `ork drain` alone: the drained servers, each with what still runs there.
async fn list(ctx: &CliContext) -> anyhow::Result<CommandResult> {
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let mut servers = Vec::new();
    for name in drain::drained_servers(&config, &ctx.env) {
        let (state_dir, url) = address(ctx, &name)?;
        let left = running(ctx, &state_dir, &url).await;
        ctx.say(&format!(
            "{name} is drained · {} · ork drain {name} --off uses it again",
            match left.is_empty() {
                true => "nothing runs there".to_string(),
                false => format!("still running there: {}", ids(&left)),
            }
        ));
        let jobs: Vec<&str> = left.iter().map(|one| one.job.id.as_str()).collect();
        servers.push(json!({ "server": name, "running": jobs }));
    }
    if servers.is_empty() {
        ctx.say("no server is drained");
    }
    Ok(CommandResult::ok_with(json!({ "servers": servers })))
}

/// A job that runs on the server, and the repo it's in.
struct Running {
    root: PathBuf,
    /// What its repo's config is, without this command's `ORK_CONFIG`; `None` when that doesn't know the
    /// job's server.
    config: Option<OrkConfig>,
    /// The environment that a worker in its repo gets.
    env: Env,
    job: JobState,
}

fn ids(jobs: &[Running]) -> String {
    let ids: Vec<&str> = jobs.iter().map(|one| one.job.id.as_str()).collect();
    ids.join(", ")
}

/// The jobs that run on the server at `url`, in every repo that ork ran in on this machine. By the
/// address: another repo's config may call it something else.
async fn running(ctx: &CliContext, state_dir: &Path, url: &str) -> Vec<Running> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let here = git.repo_root(&ctx.cwd).await.ok();
    let same = |a: &Path, b: &Path| match (dunce::canonicalize(a), dunce::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    let key = queue::server_key(url);
    let serves = |config: &OrkConfig, name: &str| {
        let server = config.servers.get(name);
        server.is_some_and(|s| queue::server_key(&s.url) == key)
    };
    let own = config::load(&ctx.cwd, &ctx.env).ok();
    let mut found = Vec::new();
    for root in crate::jobs::known_repos(state_dir) {
        // Job files that came with a clone aren't ork's: nothing is started from them.
        if !root.is_dir() || routing::ships_ork_files(&ctx.env, &root).await {
            continue;
        }
        let Ok(jobs) = JobStore::new(&root).list() else {
            continue;
        };
        let runs = |job: &JobState| job.status == JobStatus::Running;
        let jobs: Vec<JobState> = jobs.into_iter().filter(runs).collect();
        if jobs.is_empty() {
            continue;
        }
        // `ORK_CONFIG` is this command's: another repo's job goes on under that repo's own config, its
        // sandbox included. (A relative one would even make that repo's file a trusted one.)
        let env = match here.as_deref().is_some_and(|here| same(here, &root)) {
            true => super::run::worker_env(ctx),
            false => ctx.env.clone().without("ORK_CONFIG"),
        };
        let loaded = config::load(&root, &env).ok();
        for job in jobs {
            let Some(name) = job.server.as_deref() else {
                continue;
            };
            let known = loaded.as_ref().map(|loaded| &loaded.config);
            let known = known.filter(|config| config.servers.contains_key(name));
            // Not in its repo's config: it was started with an `ORK_CONFIG`, maybe this one.
            let config = known.or(own.as_ref().map(|own| &own.config));
            if config.is_some_and(|config| serves(config, name)) {
                found.push(Running {
                    root: root.clone(),
                    config: known.cloned(),
                    env: env.clone(),
                    job,
                });
            }
        }
    }
    found
}
