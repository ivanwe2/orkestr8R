//! `ork mcp`: ork as an MCP server, so an agent can delegate through tools instead of the CLI.
//!
//! MCP is JSON-RPC 2.0 over the server's stdin and stdout: the client (Claude Code, Codex, …)
//! starts `ork mcp` in its project, says `initialize`, asks `tools/list`, then sends `tools/call`
//! with a tool's name and arguments. stdout carries only the protocol; logs go to stderr.
//!
//! The tools are adapters: each builds the arguments of an ork command and calls the same
//! function the CLI does (see [`tools`]). There's no logic here that `ork run`, `ork wait` and
//! the rest don't have, so the CLI and the tools can't drift apart.

pub mod brief;
mod tools;
pub use tools::{ApplyMode, Mode, PlanAction, Until, wait_s};

use std::path::PathBuf;

use rmcp::ServiceExt;
use tokio_util::sync::CancellationToken;

pub use tools::OrkServer;

use crate::env::Env;

/// Serves MCP on stdin and stdout until the client closes them (or Ctrl+C).
pub async fn serve(cwd: PathBuf, env: Env, cancel: CancellationToken) -> anyhow::Result<()> {
    let server = OrkServer::new(cwd, env, cancel.clone());
    // `serve` runs the `initialize` handshake, then hands back the running service.
    let running = server.serve(rmcp::transport::stdio()).await?;
    tokio::select! {
        // The client closed stdin: the session is over.
        ended = running.waiting() => { ended?; }
        _ = cancel.cancelled() => {}
    }
    Ok(())
}
