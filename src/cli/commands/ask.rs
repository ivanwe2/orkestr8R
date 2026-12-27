//! `ork ask`: a one-shot, read-only answer about some files from the local model. One request, no
//! loop, no tools: the chief uses it instead of reading a big file itself.

use std::path::PathBuf;

use anyhow::bail;
use clap::Args;
use serde_json::json;

use crate::cli::commands::load_config;
use crate::cli::{CliContext, CommandResult};
use crate::config;
use crate::events::OrkEvent;
use crate::git::Git;
use crate::jobs::{AskRecord, JobStore};
use crate::model::{ChatRequest, ModelClient, ModelReply, WireMessage};
use crate::process::ProcessRunner;
use crate::text;

const SYSTEM: &str =
    "Answer the question about the files below. Be concise. Cite file:line where it helps.";
/// Chars the prompt gets from a role at the default window; above it, more (see [`text::room`]).
const FLOOR_CHARS: usize = 48_000;

#[derive(Debug, Args)]
pub struct AskArgs {
    /// The question
    pub question: String,
    /// A file to ask about, relative to where you are or to the repo root (repeat for more).
    /// Left out: ork finds the code itself.
    #[arg(long = "path")]
    pub paths: Vec<PathBuf>,
    /// The role that answers, a name in the config's roles (default: picked from routing.pool, else grunt)
    #[arg(long)]
    pub role: Option<String>,
    /// Without --path: the most lines of code to print
    #[arg(long, value_name = "N", default_value_t = 400)]
    pub lines: usize,
}

pub async fn run(ctx: &CliContext, args: AskArgs) -> anyhow::Result<CommandResult> {
    if args.paths.is_empty() {
        return find(ctx, args).await;
    }
    // Like `ork run --path`: relative to where you are, else to the repo root.
    let root = config::repo_root(&ctx.cwd);
    let mut files = Vec::new();
    let mut missing = Vec::new();
    for path in &args.paths {
        if super::on_another_machine(&path.to_string_lossy()) {
            bail!("refused: {} is on another machine", path.display());
        }
        let here = ctx.cwd.join(path);
        let found = if here.is_file() {
            Some(here)
        } else {
            root.as_ref()
                .map(|root| root.join(path))
                .filter(|file| file.is_file())
        };
        match found {
            Some(file) => files.push((path.display().to_string().replace('\\', "/"), file)),
            None => missing.push(path.display().to_string()),
        }
    }
    if !missing.is_empty() {
        bail!("not found: {}", missing.join(", "));
    }

    let loaded = load_config(ctx)?;
    // Secret files never go to the model. Judged by every name the file goes by: as typed, and
    // where it really is (links followed), relative to the repo or, outside it, the full path.
    let secrets =
        crate::secrets::Secrets::new(&loaded.config.secrets.deny, &loaded.config.secrets.allow)?;
    let root = root.and_then(|root| dunce::canonicalize(root).ok());
    for (name, file) in &files {
        let real = dunce::canonicalize(file).unwrap_or_else(|_| file.clone());
        let real_name = match root.as_ref().and_then(|root| real.strip_prefix(root).ok()) {
            Some(rel) => rel.to_string_lossy().replace('\\', "/"),
            None => real.to_string_lossy().replace('\\', "/"),
        };
        if secrets.is_secret(name) || secrets.is_secret(&real_name) {
            bail!("refused: {name} is a secret file: ork doesn't show secrets to the model");
        }
    }
    let config = &loaded.config;
    let mut routed: Option<crate::routing::Routed> = None;
    let role_name = match args.role.as_deref() {
        Some(role) if role != crate::routing::AUTO => role.to_string(),
        _ if config.routing.pool.is_empty() => crate::orders::DEFAULT_ROLE.to_string(),
        _ => {
            let records = crate::routing::known_records(&ctx.env, root.as_deref()).await;
            let decision =
                crate::routing::decide(config, &ctx.env, Some("investigate"), &records).await;
            for (code, message) in decision.warnings {
                ctx.emit(OrkEvent::Warning {
                    code: code.into(),
                    message,
                });
            }
            let Some(pick) = decision.pick else {
                bail!(
                    "{}; name a role (--role) or try again later",
                    decision.error.unwrap_or_default()
                );
            };
            ctx.emit(OrkEvent::Routed {
                role: pick.role.clone(),
                reason: pick.reason.clone(),
                skipped: pick.skipped.clone(),
            });
            let name = pick.role.clone();
            routed = Some(pick);
            name
        }
    };
    crate::drain::refuse_if_drained(config, &ctx.env, &role_name)?;
    if let Some(message) = loaded.redefined.get(&role_name) {
        ctx.emit(OrkEvent::Warning {
            code: "role_changed".into(),
            message: message.clone(),
        });
    }
    let (client, role) = ModelClient::for_role(config, &role_name, &ctx.env)?;

    let (prompt, truncated) = render(&args.question, &files, role.context_tokens)?;
    if !truncated.is_empty() {
        ctx.emit(OrkEvent::Warning {
            code: "truncated".into(),
            message: format!("cut to fit: {}", truncated.join(", ")),
        });
    }

    let request = ChatRequest {
        messages: vec![WireMessage::system(SYSTEM), WireMessage::user(prompt)],
        tools: vec![],
        think_less: false,
        temperature: role.temperature,
        max_tokens: role.reply_tokens(),
    };
    let reply = tokio::select! {
        reply = client.chat(&request) => reply?,
        _ = ctx.cancel.cancelled() => bail!("cancelled"),
    };
    ctx.emit(OrkEvent::Call {
        turn: 1,
        model: client.model().to_string(),
        server: client.server_name().to_string(),
        tokens_in: reply.tokens_in,
        tokens_out: reply.tokens_out,
        seconds: reply.seconds,
        tokens_per_second: reply.tokens_per_second,
        cost: reply.cost,
    });
    // Kept for the token totals of `ork stats` (an ask outside a git repo isn't).
    if let Err(err) = record(ctx, &role_name, &client, &reply).await {
        ctx.emit(OrkEvent::Warning {
            code: "ask_not_recorded".into(),
            message: format!("the ask's tokens weren't recorded: {err:#}"),
        });
    }

    let answer = reply.content.unwrap_or_default();
    ctx.say(&answer);
    Ok(CommandResult::ok_with(json!({
        "answer": answer,
        "model": client.model(),
        "role": role_name,
        "routed": routed.as_ref().map(|r| r.reason.clone()),
        "tokens_in": reply.tokens_in,
        "tokens_out": reply.tokens_out,
        "seconds": reply.seconds,
    })))
}

/// `ork ask` with no `--path`: a read-only job finds the places, and ork prints the lines itself
/// from the disk (the job's worktree is gone by now, so the lines were read while it was there).
async fn find(ctx: &CliContext, args: AskArgs) -> anyhow::Result<CommandResult> {
    let run_args = super::run::RunArgs {
        goal: Some(args.question),
        roles: args.role.into_iter().collect(),
        kind: Some("investigate".into()),
        readonly: true,
        max_turns: Some(30),
        max_minutes: Some(10),
        answer: Some(crate::orders::Form::Places),
        ..Default::default()
    };
    let mut result = super::run::run(ctx, run_args).await?;
    let Some(report) = &result.report else {
        return Ok(result);
    };
    if result.exit_code != crate::cli::exit::OK {
        ctx.say(&format!("{} · {}", report.status.as_str(), report.job));
        if let Some(reason) = &report.reason {
            ctx.say(&format!("reason: {reason}"));
        }
        return Ok(result);
    }
    let data = {
        let answer = report.summary.clone();
        let places = report.places.clone();
        let shown = crate::places::within(&places, args.lines);
        ctx.say(&answer);
        for (place, text) in places.iter().zip(&shown) {
            ctx.say("");
            ctx.say(&format!(
                "{}:{}-{} · {}",
                place.path, place.from, place.to, place.why
            ));
            match text {
                Some(text) => ctx.say(text.trim_end()),
                None => ctx.say(&format!("(left out: over --lines {})", args.lines)),
            }
        }
        json!({
            "answer": answer,
            "places": places.iter().zip(&shown).map(|(place, text)| json!({
                "path": place.path,
                "from": place.from,
                "to": place.to,
                "why": place.why,
                "text": text.map(|text| text.to_string()),
            })).collect::<Vec<_>>(),
            "job": report.job,
            "model": report.model,
            "role": report.role,
            "tokens_in": report.tokens.input,
            "tokens_out": report.tokens.output,
            "cost": report.cost,
            "seconds": report.duration_s,
        })
    };
    result.data = Some(data);
    // The report has the same lines again: whoever asked pays for each of them.
    result.report = None;
    Ok(result)
}

/// Adds the ask to the repo's `.ork/asks.jsonl` (the main repo's, from a job's worktree), and the
/// repo to the ones `ork stats --all` reads. Nothing outside a git repo.
async fn record(
    ctx: &CliContext,
    role: &str,
    client: &ModelClient,
    reply: &ModelReply,
) -> anyhow::Result<()> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let Ok(root) = git.repo_root(&ctx.cwd).await else {
        return Ok(());
    };
    git.claim_ork_dir(&root).await?;
    JobStore::new(&root).record_ask(&AskRecord {
        at: chrono::Utc::now(),
        role: role.to_string(),
        model: client.model().to_string(),
        server: client.server_name().to_string(),
        tokens_in: reply.tokens_in,
        tokens_out: reply.tokens_out,
        cost: reply.cost,
    })?;
    if let Some(dir) = crate::queue::state_dir(&ctx.env) {
        crate::jobs::remember_repo(&dir, &root)?;
    }
    Ok(())
}

/// The question, then each file numbered under its name, cut to fit the answering role's context
/// window. Returns the files that were cut.
fn render(
    question: &str,
    files: &[(String, PathBuf)],
    context_tokens: u32,
) -> anyhow::Result<(String, Vec<String>)> {
    let (max_total_chars, max_lines_per_file) = text::room(context_tokens, FLOOR_CHARS);
    let mut prompt = format!("{question}\n");
    let mut truncated = Vec::new();

    for (name, file) in files {
        let name = name.clone();
        let room = max_total_chars.saturating_sub(prompt.chars().count());
        if room == 0 {
            truncated.push(name);
            continue;
        }
        let bytes = std::fs::read(file)?;
        let content = String::from_utf8_lossy(&bytes);
        let (numbered, cut_lines) = text::numbered(&content, 1, max_lines_per_file);
        let (block, cut_chars) = text::cut(&numbered, room);
        if cut_lines || cut_chars {
            truncated.push(name.clone());
        }
        let newline = if block.ends_with('\n') { "" } else { "\n" };
        prompt.push_str(&format!("\n## {name}\n```\n{block}{newline}```\n"));
    }
    Ok((prompt, truncated))
}
