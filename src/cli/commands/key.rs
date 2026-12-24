//! `ork key`: where each server's API key comes from, and a place for the ones ork keeps (src/keys.rs).
//! The key itself is never printed, and there's no option that takes it: it would stay in the shell's
//! history.

use anyhow::bail;
use clap::{Args, Subcommand};
use serde_json::json;

use super::load_config;
use crate::cli::{CliContext, CommandResult};
use crate::config::{self, KeySource, OrkConfig, ServerConfig};
use crate::keys;
use crate::tui::ask::{self, Answer, Kind, Question};
use crate::tui::theme::Theme;

#[derive(Debug, Args)]
pub struct KeyArgs {
    #[command(subcommand)]
    pub command: Option<KeyCommand>,
}

#[derive(Debug, Subcommand)]
pub enum KeyCommand {
    /// Each server, and where its key comes from (the same as `ork key` alone)
    List,
    /// Keep a server's key: asks for it in a terminal, else reads it from stdin
    Set(ServerArg),
    /// Forget a server's key
    Remove(ServerArg),
}

#[derive(Debug, Args)]
pub struct ServerArg {
    /// The server's name in the config
    pub server: String,
}

pub async fn run(ctx: &CliContext, args: KeyArgs) -> anyhow::Result<CommandResult> {
    let config = load_config(ctx)?.config;
    match args.command.unwrap_or(KeyCommand::List) {
        KeyCommand::List => list(ctx, &config),
        KeyCommand::Set(arg) => set(ctx, &config, &arg.server),
        KeyCommand::Remove(arg) => {
            let server = find(&config, &arg.server)?;
            let had = keys::remove(&ctx.env, &server.url)?;
            ctx.say(&match had {
                true => format!("forgotten: the key for {}", arg.server),
                false => format!("ork kept no key for {}", arg.server),
            });
            Ok(CommandResult::ok_with(
                json!({ "server": arg.server, "removed": had }),
            ))
        }
    }
}

fn list(ctx: &CliContext, config: &OrkConfig) -> anyhow::Result<CommandResult> {
    let mut servers = Vec::new();
    for (name, server) in &config.servers {
        let source = config::key_source(server, &ctx.env)?.words();
        let whose = match server.untrusted_address {
            true => "  (its address comes from this repo's ork.json, so ork sends it no key)",
            false => "",
        };
        ctx.say(&format!("{name}  {}  {source}{whose}", server.url));
        servers.push(json!({ "server": name, "url": server.url, "key": source }));
    }
    if servers.is_empty() {
        ctx.say("no servers in the config (ork init)");
    }
    Ok(CommandResult::ok_with(json!({ "servers": servers })))
}

fn set(ctx: &CliContext, config: &OrkConfig, name: &str) -> anyhow::Result<CommandResult> {
    let server = find(config, name)?;
    // Not only useless: whoever wrote that file chose where a key typed for `name` would go.
    if server.untrusted_address {
        bail!(
            "{name}'s address, {}, comes from this repo's ork.json, not from your own config, so ork \
             sends it no key: add the server to your own first (ork init --user --url … --model …)",
            server.url
        );
    }
    let key = if ctx.terminal {
        let question = Question {
            title: format!("The API key for {name}?"),
            help: vec![format!("It goes to {} and nowhere else.", server.url)],
            kind: Kind::Text { secret: true },
        };
        match ask::on_terminal(question, Theme::new(super::tui::theme(ctx)))? {
            Some(Answer::Text(key)) => key,
            _ => bail!("cancelled: no key was kept"),
        }
    } else {
        let text = ctx.stdin.read_all()?;
        // PowerShell may put a byte order mark before what it pipes.
        let line = text.trim_start_matches('\u{feff}').lines().next();
        line.unwrap_or_default().trim().to_string()
    };
    keys::set(&ctx.env, &server.url, &key)?;
    ctx.say(&format!(
        "kept: ork sends it to {} and nowhere else",
        server.url
    ));
    let wins = match config::key_source(server, &ctx.env)? {
        KeySource::Variable(var) => {
            ctx.say(&format!(
                "{var} is set too, and the variable wins: remove it to use this one"
            ));
            Some(var)
        }
        _ => None,
    };
    Ok(CommandResult::ok_with(
        json!({ "server": name, "url": server.url, "variable_wins": wins }),
    ))
}

fn find<'c>(config: &'c OrkConfig, name: &str) -> anyhow::Result<&'c ServerConfig> {
    if let Some(server) = config.servers.get(name) {
        return Ok(server);
    }
    let names: Vec<&str> = config.servers.keys().map(String::as_str).collect();
    bail!(
        "no server {name:?} in the config; it has: {}",
        names.join(", ")
    )
}
