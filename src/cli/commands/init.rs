//! `ork init`: writes `ork.json` with the server and the grunt's model. The repo's file also gets
//! the build and test commands its build files imply, and `.ork/` is kept out of git.
//!
//! With `--agent` (v0.3), it also sets up each agent named: registers `ork mcp` with it, writes the
//! delegation rules into the repo's CLAUDE.md, GEMINI.md or AGENTS.md, and installs the skill. Every file is
//! backed up before it changes, and a rerun changes nothing (`crate::agents`).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;
use serde_json::{Value, json};

use crate::agents::{self, Registered, Registration};
use crate::cli::{CliContext, CommandResult};
use crate::config::{self, OrkConfig};
use crate::events::OrkEvent;
use crate::git::Git;
use crate::process::{ProcessRunner, ProcessSpec};
use crate::skill::{self, Agent, Scope};

#[derive(Debug, Args)]
pub struct InitArgs {
    /// The server's OpenAI-compatible URL, ending in /v1 (e.g. http://gpu-box:9876/v1)
    #[arg(long, requires = "model")]
    pub url: Option<String>,
    /// The model that does the work, as the server names it
    #[arg(long, requires = "url")]
    pub model: Option<String>,
    /// The environment variable that holds the API key (the key itself never goes in the file).
    /// Needs --user.
    #[arg(long)]
    pub key_env: Option<String>,
    /// The model's context window, in tokens
    #[arg(long)]
    pub context_tokens: Option<u32>,
    /// Write the user's file instead of the repo's
    #[arg(long)]
    pub user: bool,
    /// Overwrite an existing file
    #[arg(long)]
    pub force: bool,
    /// Set up an agent for this repo: register `ork mcp` with it, write the delegation rules into
    /// CLAUDE.md, GEMINI.md or AGENTS.md, install the skill (claude, codex, gemini, antigravity, opencode, other; repeat
    /// for more). Without --url and --model, only this
    #[arg(long = "agent", value_name = "NAME")]
    pub agents: Vec<String>,
    /// Set the repo's sandbox (sandbox.mode): native, docker or off. Without --url and --model, only this
    #[arg(long, value_name = "MODE")]
    pub sandbox: Option<String>,
    /// The container image for --sandbox docker (sandbox.image)
    #[arg(long, requires = "sandbox")]
    pub image: Option<String>,
    /// Allow a command in the repo's ork.json (allow_commands; repeat for more). Without --url
    /// and --model, only this
    #[arg(long = "allow", value_name = "CMD")]
    pub allow: Vec<String>,
}

pub async fn run(ctx: &CliContext, args: InitArgs) -> anyhow::Result<CommandResult> {
    let says_what = args.url.is_some()
        || args.sandbox.is_some()
        || !(args.agents.is_empty() && args.allow.is_empty());
    if !says_what {
        let bare =
            !args.user && !args.force && args.key_env.is_none() && args.context_tokens.is_none();
        // A person at a terminal is asked; scripts and agents say it all in options.
        if bare && ctx.terminal && !ctx.json {
            return super::setup::run(ctx).await;
        }
        bail!(
            "say what to set up: --url URL --model MODEL, --agent NAME, --allow CMD or --sandbox MODE \
             (ork init alone, in a terminal, asks)"
        );
    }
    // The agents named, all checked before anything is written.
    let mut picked = Vec::new();
    for id in &args.agents {
        let agent = Agent::from_id(id).with_context(|| {
            let known: Vec<&str> = Agent::ALL.iter().map(|agent| agent.id()).collect();
            format!("unknown agent {id:?} (known: {})", known.join(", "))
        })?;
        if !picked.contains(&agent) {
            picked.push(agent);
        }
    }
    let mut data = json!({});
    if let (Some(url), Some(model)) = (&args.url, &args.model) {
        data = write_config(ctx, &args, url, model).await?;
    }
    if let Some(mode) = &args.sandbox {
        data["sandbox"] = write_sandbox(ctx, mode, args.image.as_deref())?;
    }
    if !args.allow.is_empty() {
        data["allow"] = allow(ctx, &args.allow)?;
    }
    if !picked.is_empty() {
        let root = config::repo_root(&ctx.cwd)
            .context("not inside a git repository: ork init --agent sets up an agent for a repo")?;
        data["agents"] = setup_agents(ctx, &picked, &root).await?;
    }
    Ok(CommandResult::ok_with(data))
}

/// The config file (`--url`, `--model`): the repo's, or the user's with `--user`.
async fn write_config(
    ctx: &CliContext,
    args: &InitArgs,
    url: &str,
    model: &str,
) -> anyhow::Result<Value> {
    if args.key_env.is_some() && !args.user {
        bail!(
            "--key-env needs --user: API keys are only sent to servers your user file defines, \
             so a repo's ork.json can't send your key elsewhere"
        );
    }
    let root = config::repo_root(&ctx.cwd);
    let path = if args.user {
        config::user_path(&ctx.env)
            .context("can't find the user config directory (APPDATA or HOME isn't set)")?
    } else {
        root.as_ref()
            .context("not inside a git repository: run ork init in a repo, or use --user")?
            .join("ork.json")
    };
    if path.exists() && !args.force {
        bail!("{} exists; use --force to overwrite it", path.display());
    }

    // The commands belong to a repo: the user file has none (each repo's come from its build
    // files, or its own ork.json).
    let detect_in = root.as_deref().unwrap_or(&ctx.cwd);
    let allow_commands = if args.user {
        Vec::new()
    } else {
        config::detect_commands(detect_in)
    };
    if allow_commands.is_empty() && !args.user {
        ctx.emit(OrkEvent::Warning {
            code: "no_allow_commands".into(),
            message: format!(
                "found no command that runs tests in {}: say which one does (ork init --allow \"make test\"), or add allow_commands to {}",
                detect_in.display(),
                path.display()
            ),
        });
    }

    let name = config::server_name_for_url(url);
    let mut server = json!({ "url": url });
    if let Some(key_env) = &args.key_env {
        server["key_env"] = json!(key_env);
    }
    let mut role = json!({ "server": name, "model": model });
    if let Some(tokens) = args.context_tokens {
        role["context_tokens"] = json!(tokens);
    } else if let Some(tokens) = ask_server_for_window(ctx, args, url, model).await {
        role["context_tokens"] = json!(tokens);
    }
    // A repo's file says another model for the role you have already: beside yours, no order would go to it by itself.
    let own = config::own_role(&ctx.env).filter(|_| !args.user);
    let role_name = own.unwrap_or_else(|| super::setup::role_name(model));
    let mut file = json!({
        "servers": { name: server },
        "roles": { role_name: role },
    });
    if !args.user {
        file["allow_commands"] = json!(allow_commands);
    }

    // Catch a bad --url now rather than at the first `ork run`.
    let problems = serde_json::from_value::<OrkConfig>(file.clone())?.validate();
    if !problems.is_empty() {
        bail!("not written:\n  {}", problems.join("\n  "));
    }

    if !args.user {
        write_repo_config(&path, &file)?;
    } else {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(&file)? + "\n")
            .with_context(|| format!("writing {}", path.display()))?;
    }
    if let (false, Some(root)) = (args.user, &root) {
        Git::new(ProcessRunner::new(ctx.env.clone()))
            .add_exclude(root, ".ork/")
            .await?;
    }

    ctx.say(&format!("wrote {}", path.display()));
    Ok(json!({ "path": path.display().to_string() }))
}

/// Ask the server how big `model`'s context window is, for `context_tokens` when `--context-tokens`
/// wasn't given. The client is for the server and role about to be written, with at most 5 s and
/// the key from `--key-env` when it's set. A reported window is capped at
/// [`crate::model::MOST_CONTEXT_TOKENS`]. When the server can't be reached or doesn't say, a
/// `window_unknown` warning says jobs will use 32,768 and how to set it; the file is written all
/// the same. A model that isn't in the server's list gets a warning naming up to three that look
/// like it. Returns the tokens to write, or `None` to leave `context_tokens` out.
async fn ask_server_for_window(
    ctx: &CliContext,
    args: &InitArgs,
    url: &str,
    model: &str,
) -> Option<u32> {
    use crate::model::{
        MOST_CONTEXT_TOKENS, format_tokens, reported_context_limit, similar_models,
    };
    let server = config::ServerConfig {
        url: url.to_string(),
        key_env: args.key_env.clone(),
        ..Default::default()
    };
    let role = config::RoleConfig {
        server: config::server_name_for_url(url),
        model: model.to_string(),
        ..Default::default()
    };
    let key = config::api_key(&server, &ctx.env);
    let unknown = |why: &str| {
        ctx.emit(OrkEvent::Warning {
            code: "window_unknown".into(),
            message: format!(
                "{why} how big {model}'s context window is, so context_tokens isn't written: jobs \
                 will use 32,768. To set it, run the same command again with --context-tokens N \
                 --force"
            ),
        });
    };
    let asked = async {
        let mut client =
            crate::model::ModelClient::new(&server, &role, key, Duration::from_secs(5))?;
        client.retry_delays.clear();
        client.list_models_raw().await
    };
    let Ok(models) = asked.await else {
        unknown(&format!("couldn't ask {url}"));
        return None;
    };
    let listed = models
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .any(|id| id == model);
    if !listed {
        let similar = similar_models(&models, model);
        let message = if similar.is_empty() {
            format!(
                "{model} isn't in the server's list of models; the request may still work, \
                 e.g. through an alias"
            )
        } else {
            format!(
                "{model} isn't in the server's list of models; did you mean {}?",
                similar.join(", ")
            )
        };
        ctx.emit(OrkEvent::Warning {
            code: "model_not_listed".into(),
            message,
        });
    }
    let Some(limit) = reported_context_limit(&models, model) else {
        unknown(&format!("{url} doesn't say"));
        return None;
    };
    let tokens = u32::try_from(limit)
        .unwrap_or(u32::MAX)
        .min(MOST_CONTEXT_TOKENS);
    ctx.say(&format!(
        "the model's window: {} tokens; using {} (context_tokens)",
        format_tokens(limit),
        format_tokens(u64::from(tokens))
    ));
    Some(tokens)
}

/// The repo's sandbox (`--sandbox`): `sandbox.mode` (and `sandbox.image` for docker) in the repo's
/// ork.json, keeping the rest. A rerun changes nothing.
pub(super) fn write_sandbox(
    ctx: &CliContext,
    mode: &str,
    image: Option<&str>,
) -> anyhow::Result<Value> {
    if !matches!(mode, "native" | "docker" | "off") {
        bail!("--sandbox: {mode} isn't native, docker or off");
    }
    let root = config::repo_root(&ctx.cwd)
        .context("not inside a git repository: ork init --sandbox sets a repo's sandbox")?;
    let path = root.join("ork.json");
    let mut file = if path.exists() {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?
    } else {
        json!({})
    };
    let before = file.clone();
    if !file["sandbox"].is_object() {
        file["sandbox"] = json!({});
    }
    file["sandbox"]["mode"] = json!(mode);
    if let Some(image) = image {
        file["sandbox"]["image"] = json!(image);
    }
    if mode == "docker" && !file["sandbox"]["image"].is_string() {
        bail!("--sandbox docker needs --image (for example rust:1.99.1)");
    }
    let changed = file != before;
    if changed {
        write_repo_config(&path, &file)?;
    }
    ctx.say(&if changed {
        format!("wrote sandbox.mode {mode} to {}", path.display())
    } else {
        format!("{} already has sandbox.mode {mode}", path.display())
    });
    Ok(json!({
        "file": path.display().to_string(),
        "mode": mode,
        "changed": changed
    }))
}

/// Writes a repo's `ork.json`. The repo may be somebody else's, so never through a link that came with it:
/// not `ork.json` itself, nor the file beside it that the new text goes into first.
pub(super) fn write_repo_config(path: &Path, file: &Value) -> anyhow::Result<()> {
    use std::io::Write;
    let link = path.symlink_metadata();
    if link.is_ok_and(|found| found.file_type().is_symlink()) {
        bail!(
            "{} is a link, so ork doesn't write through it: edit the file it leads to",
            path.display()
        );
    }
    let new = path.with_extension(format!("json.{}.new", std::process::id()));
    let written = (|| -> anyhow::Result<()> {
        // `create_new` fails on anything that's there, a link too.
        let mut out = std::fs::File::create_new(&new)?;
        let written = writeln!(out, "{}", serde_json::to_string_pretty(file)?)
            .and_then(|()| crate::jobs::replace(&new, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&new);
        }
        Ok(written?)
    })();
    written.with_context(|| format!("writing {}", path.display()))
}

/// Whether a command can go on the list at all.
pub(super) fn check_command(command: &str) -> anyhow::Result<()> {
    if command.trim().is_empty() {
        bail!("--allow: the command is empty");
    }
    // The same characters `CommandPolicy` refuses: a command with one could never run.
    if command
        .chars()
        .any(|c| matches!(c, ';' | '&' | '|' | '<' | '>' | '$' | '`' | '\n' | '\r'))
    {
        bail!(
            "--allow: {command} has a shell metacharacter; commands run without a shell, one at a time"
        );
    }
    Ok(())
}

/// The repo's `allow_commands` (`--allow`): each command added to the repo's ork.json, keeping
/// the rest of the file as it is, and creating the file when there's none. A file with no
/// `allow_commands` yet starts from what `detect_commands` finds, since listing some turns the
/// guessing off. A rerun changes nothing.
pub(super) fn allow(ctx: &CliContext, commands: &[String]) -> anyhow::Result<Value> {
    for command in commands {
        check_command(command)?;
    }
    let root = config::repo_root(&ctx.cwd)
        .context("not inside a git repository: ork init --allow sets a repo's allow_commands")?;
    let path = root.join("ork.json");
    let mut file = if path.exists() {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?
    } else {
        json!({})
    };
    let before = file.clone();
    let mut list: Vec<String> = match file.get("allow_commands") {
        Some(Value::Array(entries)) => entries
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        Some(_) => bail!("allow_commands in {} isn't a list", path.display()),
        None => config::detect_commands(&root),
    };
    for command in commands {
        if !list.contains(command) {
            list.push(command.clone());
        }
    }
    file["allow_commands"] = json!(list);
    let changed = file != before;
    if changed {
        write_repo_config(&path, &file)?;
    }
    ctx.say(&format!(
        "{}: allow_commands: {}",
        path.display(),
        list.join(", ")
    ));
    Ok(json!({
        "file": path.display().to_string(),
        "allow_commands": list,
        "changed": changed
    }))
}

/// Each agent: `ork mcp` registered, the rules block written, the skill installed. One line each
/// for people; `data.agents` says the same.
pub(super) async fn setup_agents(
    ctx: &CliContext,
    picked: &[Agent],
    root: &Path,
) -> anyhow::Result<Value> {
    let claude = crate::process::find("claude", &ctx.env, root).is_some();
    let skills = skill::targets(&ctx.env, &ctx.cwd, Scope::User, Some(root))?;
    let mut out = Vec::new();
    let mut backup_in_repo = false;
    for &agent in picked {
        let mut entry = json!({ "agent": agent.id() });

        match agents::registration(agent, &ctx.env, root, claude) {
            None => {}
            Some(registration @ Registration::Command(_)) => {
                let (how, change) = register_with_claude(ctx, root, &registration).await?;
                ctx.say(&format!("{}: ork mcp {change} ({how})", agent.id()));
                entry["mcp"] = json!({ "how": how, "change": change });
            }
            Some(registration) => {
                let path = match &registration {
                    Registration::Json { path, .. } | Registration::Toml { path, .. } => {
                        path.clone()
                    }
                    Registration::Command(_) => unreachable!("handled above"),
                };
                match agents::register_in_file(&registration, root)? {
                    Registered::File(change) => {
                        if change == agents::Change::Updated && path.starts_with(root) {
                            backup_in_repo = true;
                        }
                        let change = change_word(change);
                        ctx.say(&format!(
                            "{}: ork mcp {change} in {}",
                            agent.id(),
                            path.display()
                        ));
                        entry["mcp"] = json!({ "path": path, "change": change });
                    }
                    Registered::Unparsable(lines) => {
                        ctx.emit(OrkEvent::Warning {
                            code: "agent_config_unparsable".into(),
                            message: format!(
                                "{} doesn't parse, so it's left alone; add this to it by hand:\n{lines}",
                                path.display()
                            ),
                        });
                        entry["mcp"] =
                            json!({ "path": path, "change": "left alone", "add": lines });
                    }
                }
            }
        }

        let rules = agents::rules_file(agent, root);
        let written = agents::write_rules(&rules, root)?;
        if written == agents::Change::Updated {
            backup_in_repo = true;
        }
        let change = change_word(written);
        ctx.say(&format!(
            "{}: rules {change} in {}",
            agent.id(),
            rules.display()
        ));
        entry["rules"] = json!({ "path": rules, "change": change });

        if let Some(target) = skills.iter().find(|target| target.agent == agent) {
            let change = skill::install(&target.path, None)?;
            ctx.say(&format!(
                "{}: skill {} in {}",
                agent.id(),
                change.as_str(),
                target.path.display()
            ));
            entry["skill"] = json!({ "path": target.path, "change": change.as_str() });
        }
        out.push(entry);
    }
    // Best effort: a repo without git (or git not on PATH) just doesn't get the line.
    if backup_in_repo {
        let _ = Git::new(ProcessRunner::new(ctx.env.clone()))
            .add_exclude(root, "*.ork-backup")
            .await;
    }
    Ok(Value::Array(out))
}

/// Claude Code's own `claude mcp add`, for the user: nothing when `claude mcp get ork` finds it
/// already. Returns how, and what changed.
async fn register_with_claude(
    ctx: &CliContext,
    root: &Path,
    registration: &Registration,
) -> anyhow::Result<(String, &'static str)> {
    let Registration::Command(argv) = registration else {
        bail!("not a command");
    };
    let runner = ProcessRunner::new(ctx.env.clone());
    let run = |argv: Vec<String>| {
        runner.run(
            ProcessSpec {
                argv,
                cwd: root.to_path_buf(),
                timeout: Duration::from_secs(60),
            },
            &ctx.cancel,
        )
    };
    let how = argv.join(" ");
    let get = ["claude", "mcp", "get", agents::SERVER]
        .map(String::from)
        .to_vec();
    if run(get).await.is_ok_and(|done| done.exit_code == 0) {
        return Ok((how, "unchanged"));
    }
    let added = run(argv.clone()).await?;
    if added.exit_code != 0 {
        bail!(
            "{how} failed (exit {}): {}\nrun it yourself, or add ork mcp to the repo's .mcp.json",
            added.exit_code,
            added.output.trim()
        );
    }
    Ok((how, "registered"))
}

fn change_word(change: agents::Change) -> &'static str {
    match change {
        agents::Change::Created => "created",
        agents::Change::Updated => "updated",
        agents::Change::Unchanged => "unchanged",
    }
}
