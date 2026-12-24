//! `ork route`: where an order with no role would go now, and why. It runs routing's probes and
//! reads the queues, but creates nothing and claims nothing.

use anyhow::bail;
use clap::Args;
use serde_json::json;

use crate::cli::commands::load_config;
use crate::cli::{CliContext, CommandResult};
use crate::events::OrkEvent;
use crate::orders::KINDS;
use crate::routing;
use crate::stats::money;

#[derive(Debug, Args)]
pub struct RouteArgs {
    /// The kind of order (test, fix, feature, …): your record per kind can skip a role
    #[arg(long)]
    pub kind: Option<String>,
}

pub async fn run(ctx: &CliContext, args: RouteArgs) -> anyhow::Result<CommandResult> {
    if let Some(kind) = &args.kind
        && !KINDS.contains(&kind.as_str())
        && kind != "other"
    {
        bail!("--kind: {kind} isn't one of {}, other", KINDS.join(", "));
    }
    let loaded = load_config(ctx)?;
    let config = &loaded.config;
    if config.routing.pool.is_empty() {
        let role = crate::orders::DEFAULT_ROLE;
        ctx.say(&format!(
            "no routing.pool in the config: an order with no role runs on {role}"
        ));
        return Ok(CommandResult::ok_with(json!({
            "pick": role,
            "reason": "no routing.pool",
            "roles": [],
        })));
    }

    let root = crate::git::Git::new(crate::process::ProcessRunner::new(ctx.env.clone()))
        .repo_root(&ctx.cwd)
        .await
        .ok();
    let decision = routing::decide(
        config,
        &ctx.env,
        args.kind.as_deref(),
        &routing::known_records(&ctx.env, root.as_deref()).await,
    )
    .await;
    for (code, message) in &decision.warnings {
        ctx.emit(OrkEvent::Warning {
            code: (*code).into(),
            message: message.clone(),
        });
    }
    for seen in &decision.roles {
        let state = if seen.drained {
            "drained".to_string()
        } else if !seen.up {
            format!("down ({})", seen.detail)
        } else {
            match seen.queue {
                Some(q) if !q.free => {
                    format!("busy ({} running, {} waiting)", q.running, q.waiting)
                }
                _ => "idle".to_string(),
            }
        };
        let price = match seen.price {
            Some(0.0) => "no charge".to_string(),
            Some(p) => format!("~{}/job", money(p)),
            None => "price ?".to_string(),
        };
        let strength = seen
            .strength
            .map_or("strength ?".to_string(), |s| format!("strength {s:.0}"));
        let record = seen
            .record
            .as_ref()
            .map(|record| format!("  {record}"))
            .unwrap_or_default();
        let mark = if seen.skipped.is_none() { "→" } else { " " };
        ctx.say(&format!(
            "{mark} {}  {state}  {price}  {strength}{record}{}",
            seen.role,
            // A down or busy role's reason is its state already.
            seen.skipped
                .as_deref()
                .filter(|why| seen.up && *why != state.as_str())
                .map(|why| format!("  · {why}"))
                .unwrap_or_default()
        ));
    }
    let data = json!({
        "pick": decision.pick.as_ref().map(|p| &p.role),
        "reason": decision.pick.as_ref().map(|p| &p.reason),
        "roles": decision.roles,
    });
    Ok(match (&decision.pick, decision.error) {
        (Some(pick), _) => {
            ctx.say(&format!(
                "an order with no role goes to {}: {}",
                pick.role, pick.reason
            ));
            CommandResult::ok_with(data)
        }
        (None, error) => CommandResult::error(error.unwrap_or_default()).with_data(data),
    })
}
