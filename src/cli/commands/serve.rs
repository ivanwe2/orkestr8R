//! `ork serve`: the war room, a web page on this repo's jobs and plans, on this machine only
//! (docs/plan-v0.8.md). For people: no `--json`.

use std::sync::Arc;

use anyhow::{Context, bail};
use clap::Args;

use crate::cli::commands::load_config;
use crate::cli::{CliContext, CommandResult};
use crate::git::Git;
use crate::process::ProcessRunner;
use crate::web::api::Api;
use crate::web::server::Server;

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// The port to listen on (always on 127.0.0.1)
    #[arg(long, default_value_t = 6757)]
    pub port: u16,
}

pub async fn run(ctx: &CliContext, args: ServeArgs) -> anyhow::Result<CommandResult> {
    if ctx.json {
        bail!("ork serve is for people: open the link it prints in a browser");
    }
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await.context(
        "the war room shows a repo's jobs: run ork in a git repository (your project's)",
    )?;
    let loaded = load_config(ctx)?;
    let api = Api::new(
        ctx.cwd.clone(),
        ctx.env.clone(),
        ctx.cancel.clone(),
        &loaded.config,
    )
    .await?;
    let api = Arc::new(api);
    let server = Server::bind(args.port, Api::routes(api.clone())).await?;
    let repo = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let port = server.addr().port();
    ctx.say(&format!("the war room for {repo}: {}", server.link()));
    ctx.say(&format!(
        "from your phone: tailscale serve {port}, then this link with the address it gives you in place of http://127.0.0.1:{port}"
    ));
    ctx.say("Ctrl+C stops it");
    server.run(ctx.cancel.clone()).await?;
    api.settled().await;
    Ok(CommandResult::ok())
}
