//! `ork serve`: the war room, a web page on this repo's jobs and plans, on this machine only
//! (docs/plan-v0.8.md). For people: no `--json`.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;

use crate::cli::commands::load_config;
use crate::cli::{CliContext, CommandResult};
use crate::git::Git;
use crate::process::{ProcessRunner, ProcessSpec};
use crate::web::api::Api;
use crate::web::phone;
use crate::web::server::Server;

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// The port to listen on (always on 127.0.0.1)
    #[arg(long, default_value_t = 6757)]
    pub port: u16,
    /// Print the link for your phone too, as a code to scan (needs Tailscale)
    #[arg(long)]
    pub phone: bool,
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
    if args.phone {
        match phone_link(ctx, &server).await {
            Ok(link) => {
                ctx.say(&format!("your phone: {link}"));
                match phone::qr(&link) {
                    Ok(code) => {
                        for line in code.lines() {
                            ctx.say(line);
                        }
                    }
                    Err(err) => ctx.say(&format!("couldn't draw the code: {err}")),
                }
                ctx.say(&format!(
                    "first, in another terminal: tailscale serve {port}"
                ));
            }
            Err(why) => ctx.say(&format!("no link for your phone: {why}")),
        }
    } else {
        ctx.say("on your phone: ork serve --phone prints a code to scan");
    }
    ctx.say("Ctrl+C stops it");
    server.run(ctx.cancel.clone()).await?;
    api.settled().await;
    Ok(CommandResult::ok())
}

/// The link for the phone: this machine's Tailscale address and the server's token. The token is
/// only ever in the link, which the caller prints.
async fn phone_link(ctx: &CliContext, server: &Server) -> Result<String, String> {
    let runner = ProcessRunner::new(ctx.env.clone());
    let spec = ProcessSpec {
        // Only this machine: ork has no use for the names of your other devices.
        argv: ["tailscale", "status", "--json", "--peers=false"]
            .map(String::from)
            .to_vec(),
        cwd: ctx.cwd.clone(),
        timeout: Duration::from_secs(10),
    };
    let result = runner
        .run(spec, &ctx.cancel)
        .await
        .map_err(|err| format!("{err:#}"))?;
    if result.timed_out {
        return Err("tailscale status timed out".into());
    }
    if result.exit_code != 0 {
        return Err(format!("tailscale status failed: {}", result.output.trim()));
    }
    let address = phone::address(&result.output)?;
    Ok(server.link_at(&address))
}
