//! `delete_file(path)`: takes a file away. One in the order's scope, as a refactor needs; or one that wasn't there when the
//! job began, which only a command can have made (a coverage file), so that it doesn't end up in the change (#298).
//! Files only, one at a time: a folder may have what isn't the model's in it, a link leads elsewhere.

use serde_json::{Value, json};

use super::{ToolContext, ToolResult, arg_str};

pub const DESCRIPTION: &str = "Delete a file that you may change, or one that wasn't there before you began, such as \
     what a command left behind: whatever you leave there becomes part of your change.";

pub fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Relative to the repository root" }
        },
        "required": ["path"]
    })
}

pub async fn run(args: &Value, ctx: &ToolContext) -> ToolResult {
    let rel = arg_str(args, "path", "");
    let path = match ctx.guard.resolve(rel, false) {
        Ok(path) => path,
        Err(refused) => return ToolResult::error(refused),
    };
    if ctx.guard.is_link(rel) {
        return ToolResult::error(format!(
            "refused: {rel} is a link; delete_file deletes files"
        ));
    }
    if path.is_dir() {
        return ToolResult::error(format!(
            "{rel} is a folder; delete the files in it, one by one"
        ));
    }
    if !path.is_file() {
        return ToolResult::error(format!("{rel} doesn't exist"));
    }
    // By its real name: `SRC/Lib.rs` is `src/lib.rs` where the disk doesn't tell them apart.
    let shown = ctx.guard.display(&path);
    if ctx.guard.off_limits(&shown).is_some()
        && ctx.was_there(&shown).await
        && let Err(refused) = ctx.guard.resolve(&shown, true)
    {
        return ToolResult::error(refused);
    }
    match std::fs::remove_file(&path) {
        Ok(()) => ToolResult::ok(format!("deleted {rel}")),
        Err(err) => ToolResult::error(format!("can't delete {rel}: {err}")),
    }
}
