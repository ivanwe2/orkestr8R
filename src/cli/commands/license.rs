//! `ork license`: ork's own licence, and those of the projects that it's made with. Most of them ask that their notice comes along
//! with the program, so it's in there. The file is made by scripts/licences.mjs.

use serde_json::json;

use crate::cli::{CliContext, CommandResult};

const OURS: &str = include_str!("../../../LICENSE");
/// Each text once, under the names of the packages it's for.
pub const OTHERS: &str = include_str!("../../../assets/licences.txt");

pub async fn run(ctx: &CliContext) -> anyhow::Result<CommandResult> {
    if !ctx.json {
        ctx.stdout.write_str(&format!("{OURS}\n{OTHERS}"));
    }
    Ok(CommandResult::ok_with(
        json!({ "ork": OURS, "others": OTHERS }),
    ))
}
