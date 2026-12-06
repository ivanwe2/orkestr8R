//! `ork mcp`: the MCP server over stdio, in the directory it was started in (see `crate::mcp`).

use super::super::{CliContext, CommandResult};

pub async fn run(ctx: &CliContext) -> anyhow::Result<CommandResult> {
    crate::mcp::serve(ctx.cwd.clone(), ctx.env.clone(), ctx.cancel.clone()).await?;
    Ok(CommandResult::ok())
}
