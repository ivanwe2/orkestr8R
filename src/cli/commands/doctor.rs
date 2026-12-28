//! `ork doctor`: is everything in place? Config, git, the server, tool calling, the allowed
//! commands. Each check says what it found and, when it fails, what to try.

use std::time::Instant;

use serde::Serialize;
use serde_json::{Value, json};

use crate::cli::commands::load_config;
use crate::cli::{CliContext, CommandResult};
use crate::config::KeySource;
use crate::config::{self, LoadedConfig, RoleConfig};
use crate::model::{ChatRequest, LEAST_CONTEXT_TOKENS, ModelClient, ToolSchema, WireMessage};
use crate::notify::NotifyKind;
use crate::process;
use crate::stats::Place;

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Check {
    fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: true,
            detail: detail.into(),
            hint: None,
        }
    }

    fn fail(name: &'static str, detail: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            name,
            ok: false,
            detail: detail.into(),
            hint: Some(hint.into()),
        }
    }

    fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

#[derive(Debug, clap::Args)]
pub struct DoctorArgs {
    /// The role whose server and tool calling to check (default: the one an order without a role gets)
    #[arg(long)]
    pub role: Option<String>,
    /// Probe what the role's local server can take: send 1, 2, 4, … up to N requests at once
    /// and advise a `max_concurrent` (local servers only)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=64))]
    pub parallel: Option<u32>,
    /// Send one test notification to `notify.url` and report it as a `notify` check
    #[arg(long)]
    pub notify: bool,
    /// Run the project's tests in a job's folder, to see that a job's checks can pass here
    #[arg(long = "try")]
    pub try_tests: bool,
}

pub async fn run(ctx: &CliContext, args: DoctorArgs) -> anyhow::Result<CommandResult> {
    let mut checks = Vec::new();

    let loaded = load_config(ctx);
    let usable = check_config(&loaded, &mut checks);
    let wanted = args.role.as_deref();
    let role_name = wanted.or(usable.map(|config| config.default_role()));
    let role_name = role_name.unwrap_or_default();
    if let Some(parallel) = args.parallel {
        let Some(config) = usable else {
            let why: Vec<&str> = checks.iter().map(|check| check.detail.as_str()).collect();
            return Ok(CommandResult::error(format!(
                "fix the config first: {}",
                why.join("; ")
            )));
        };
        // A level can take minutes on a slow server. Dropping the probe drops its requests.
        return tokio::select! {
            () = ctx.cancel.cancelled() => Ok(CommandResult::error("cancelled")),
            result = probe_parallel(ctx, config, role_name, parallel) => result,
        };
    }
    checks.push(check_git(ctx).await);

    let drained = usable
        .filter(|config| crate::drain::role_drained(config, &ctx.env, role_name))
        .and_then(|config| crate::drain::server_of(config, role_name));
    match usable.map(|config| ModelClient::for_role(config, role_name, &ctx.env)) {
        // Someone wants it for themselves: a request would load the model again.
        Some(Ok(_)) if let Some((server, _)) = drained => {
            for name in ["server", "tool_calling"] {
                checks.push(Check::pass(
                    name,
                    format!(
                        "not asked: {server} is drained (ork drain {server} --off uses it again)"
                    ),
                ));
            }
        }
        Some(Ok((mut client, role))) => {
            // Diagnose, don't wait: a down server should show at once, not after the backoff.
            client.retry_delays.clear();
            checks.push(check_server(&client, role_name, role.context_tokens).await);
            if let Some(config) = usable {
                checks.extend(check_keys(ctx, config, &role.server).await);
            }
            checks.push(check_tool_calling(&client, role.temperature, role.reply_tokens()).await);
            // After the try: the model is loaded now, so the server can say what with.
            checks.extend(check_context(&client, role_name, role.context_tokens).await);
        }
        Some(Err(err)) => {
            checks.push(Check::fail(
                "server",
                format!("{err:#}"),
                "fix the config first",
            ));
            checks.push(Check::fail(
                "tool_calling",
                "skipped",
                "fix the config first",
            ));
        }
        None => {
            checks.push(Check::fail(
                "server",
                "skipped: no usable config",
                "fix the config first",
            ));
            checks.push(Check::fail(
                "tool_calling",
                "skipped: no usable config",
                "fix the config first",
            ));
        }
    }
    if let Ok(loaded) = &loaded {
        checks.push(check_commands(
            ctx,
            &loaded.config.worktree.link,
            &loaded.config.allow_commands,
            &loaded.detected,
            &loaded.linked,
        ));
        checks.push(check_sandbox(ctx, &loaded.config));
        checks.extend(check_tests(ctx, &loaded.config, args.try_tests).await);
    }
    checks.push(check_agents(ctx));
    if args.notify {
        checks.push(check_notify(ctx, &loaded).await);
    }

    for check in &checks {
        let mark = if check.ok { "✓" } else { "✗" };
        ctx.say(&format!("{mark} {:<13} {}", check.name, check.detail));
        if let Some(hint) = &check.hint {
            ctx.say(&format!("  {:<13} hint: {hint}", ""));
        }
    }

    let failed = checks.iter().filter(|check| !check.ok).count();
    let data = json!({ "checks": checks });
    Ok(if failed == 0 {
        CommandResult::ok_with(data)
    } else {
        CommandResult::error(format!("{failed} of {} checks failed", checks.len())).with_data(data)
    })
}

/// `ork doctor --notify`: one test message to `notify.url`, reported as a check. Sends nothing
/// when the config failed to load or has no URL; a failed send fails only this check.
async fn check_notify(ctx: &CliContext, loaded: &anyhow::Result<LoadedConfig>) -> Check {
    let Ok(loaded) = loaded else {
        return Check::fail(
            "notify",
            "skipped: no usable config",
            "fix the config first",
        );
    };
    if loaded.config.notify.url.is_empty() {
        return Check::fail(
            "notify",
            "no notify.url in the config",
            "put notify.url in your user file (a repo's ork.json can't set it)",
        );
    }
    let ok = crate::notify::send(
        &loaded.config,
        &ctx.env,
        NotifyKind::Done,
        "ork test notification",
        "ork doctor --notify: notifications are on",
        &*ctx.events,
    )
    .await;
    if ok {
        Check::pass("notify", "test message sent")
    } else {
        Check::fail(
            "notify",
            "the test message couldn't be sent",
            "check notify.url and the variable its key_env names",
        )
    }
}

/// The config check; returns the config when the server checks can use it.
fn check_config<'a>(
    loaded: &'a anyhow::Result<LoadedConfig>,
    checks: &mut Vec<Check>,
) -> Option<&'a config::OrkConfig> {
    match loaded {
        Err(err) => {
            checks.push(Check::fail(
                "config",
                format!("{err:#}"),
                "fix the file, or run ork init --force",
            ));
            None
        }
        Ok(loaded) if loaded.sources.is_empty() => {
            checks.push(Check::fail(
                "config",
                "no ork.json found",
                "run ork init --url URL --model MODEL (add --user for every repo)",
            ));
            None
        }
        Ok(loaded) => {
            let from: Vec<String> = loaded
                .sources
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            let problems = loaded.config.validate();
            if problems.is_empty() {
                let mut check = Check::pass("config", from.join(" + "));
                let said = loaded.warnings.iter().chain(loaded.redefined.values());
                let said: Vec<&str> = said.map(String::as_str).collect();
                if !said.is_empty() {
                    check = check.with_hint(said.join("; "));
                }
                checks.push(check);
                Some(&loaded.config)
            } else {
                checks.push(Check::fail(
                    "config",
                    problems.join("; "),
                    format!("edit {}", from.join(" or ")),
                ));
                None
            }
        }
    }
}

async fn check_git(ctx: &CliContext) -> Check {
    let version = tokio::process::Command::new("git")
        .arg("--version")
        .output()
        .await;
    let version = match version {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => return Check::fail("git", "git didn't run", "install git and put it on PATH"),
    };
    match config::repo_root(&ctx.cwd) {
        Some(root) => {
            let check = Check::pass("git", format!("{version} · repo {}", root.display()));
            match login_in_config(ctx, &root).await {
                Some(name) => check.with_hint(format!(
                    "{name} in .git/config has a password or a token in it, and a job's commands can read that file, in a \
                     sandbox too: take it out and let git's credential helper keep it"
                )),
                None => check,
            }
        }
        None => Check::fail(
            "git",
            format!("{version} · not inside a repository"),
            "run ork in a git repo",
        ),
    }
}

/// The first setting in the repo's own git config with a login in it (`https://NAME:TOKEN@…`, or the header that
/// GitHub's checkout action leaves there), by its name.
async fn login_in_config(ctx: &CliContext, root: &std::path::Path) -> Option<String> {
    let git = crate::git::Git::new(process::ProcessRunner::new(ctx.env.clone()));
    let all = git.run(root, &["config", "--local", "--list", "-z"]).await;
    let has_login = |name: &str, value: &str| {
        let host = value.split_once("://").map(|(_, rest)| rest);
        let host = host.and_then(|rest| rest.split('/').next());
        let login = host
            .and_then(|host| host.rsplit_once('@'))
            .map(|(login, _)| login);
        let in_address = name.ends_with("url") && login.is_some_and(|login| login.contains(':'));
        in_address || name.ends_with(".extraheader")
    };
    // `<name>\n<value>\0`; the name's last part is in lower case.
    all.ok()?.split('\0').find_map(|entry| {
        let (name, value) = entry.split_once('\n')?;
        // A name can have the address in it too: `http.https://github.com/.extraheader`.
        let shown = match name.contains("://") {
            true => "a header",
            false => name,
        };
        has_login(name, value).then(|| shown.to_string())
    })
}

/// `1 model`, `5 models`.
pub(super) fn listed(models: usize) -> String {
    match models {
        1 => "1 model".to_string(),
        n => format!("{n} models"),
    }
}

/// Where the servers' keys come from, and what's left on them: the checked role's server first. Only that
/// one fails for want of a key; another may be there for later.
async fn check_keys(ctx: &CliContext, config: &config::OrkConfig, first: &str) -> Vec<Check> {
    let mut names: Vec<&String> = config.servers.keys().collect();
    names.sort_by_key(|name| *name != first);
    let mut checks = Vec::new();
    for name in names {
        let server = &config.servers[name];
        let source = match config::key_source(server, &ctx.env) {
            Ok(source) => source,
            // One file for all of them: said once.
            Err(err) => {
                let hint = "ork key set SERVER keeps a key again";
                checks.push(Check::fail("key", format!("{err:#}"), hint));
                return checks;
            }
        };
        checks.push(match &source {
            KeySource::None => continue,
            KeySource::Unset(var) => {
                let hint = if crate::user_env::user_has_var(var) {
                    format!(
                        "set for your user, but not in this terminal: open a new one (or restart your \
                         agent), or let ork keep it: ork key set {name}"
                    )
                } else {
                    format!("let ork keep the key: ork key set {name} (or set {var})")
                };
                let detail = format!("{name}: {var} isn't set in this environment");
                match name == first {
                    true => Check::fail("key", detail, hint),
                    false => Check::pass("key", detail).with_hint(hint),
                }
            }
            KeySource::Variable(_) | KeySource::Kept => {
                let left = crate::key_left::of(server, &ctx.env).await;
                let left = left.map(|left| format!(" · {}", left.words()));
                let words = source.words();
                let words = words.trim_start_matches("key: ");
                let detail = format!("{name}: {words}{}", left.unwrap_or_default());
                let check = Check::pass("key", detail);
                match &source {
                    KeySource::Variable(var) if readable_by_jobs(config, var) => {
                        let how = match cfg!(windows) {
                            true => format!("{var} in the registry, where setx put it"),
                            false => format!("{var}: macOS tells them the variables of your other programs"),
                        };
                        check.with_hint(format!(
                            "a job's commands can read {how}. ork key set {name} keeps the key where they can't; \
                             delete the variable then"
                        ))
                    }
                    _ if server.url.starts_with("http://") && !crate::notify::url_ok(&server.url) => {
                        check.with_hint(format!(
                            "servers.{name} is an http:// address outside your own network: whoever is on the way can read the \
                             key. Use https://"
                        ))
                    }
                    _ => check,
                }
            }
        });
    }
    checks
}

/// Whether a sandboxed command can read the variable all the same (SECURITY.md). On Windows `setx` keeps it in the
/// registry, and ork's own sandbox there stops writing, not reading. macOS tells any program of yours the variables of the
/// others, and its sandbox has no rule for that.
fn readable_by_jobs(config: &config::OrkConfig, var: &str) -> bool {
    let set = cfg!(target_os = "macos") || (cfg!(windows) && crate::user_env::user_has_var(var));
    set && config.sandbox.mode == config::SandboxMode::Native
}

async fn check_server(client: &ModelClient, role: &str, context_tokens: u32) -> Check {
    match client.list_models_raw().await {
        Ok(models) => {
            let ids: Vec<String> = models
                .iter()
                .filter_map(|model| model["id"].as_str().map(String::from))
                .collect();
            let mut check = if ids.iter().any(|m| m == client.model()) {
                Check::pass(
                    "server",
                    format!(
                        "{} · {}, {} among them",
                        client.base_url(),
                        listed(ids.len()),
                        client.model()
                    ),
                )
            } else {
                Check::pass(
                    "server",
                    format!("{} · {}", client.base_url(), listed(ids.len())),
                )
                .with_hint(format!(
                    "{} isn't in the server's list ({}); the request may still work, e.g. through an alias",
                    client.model(),
                    ids.join(", ")
                ))
            };
            // The server says how much context the model has; a role asking for more than
            // that can't use it all. Still passing: the request may work, just cut short.
            if check.hint.is_none()
                && let Some(limit) = crate::model::reported_context_limit(&models, client.model())
                && u64::from(context_tokens) > limit
            {
                check = check.with_hint(format!(
                    "roles.{role}.context_tokens is {context_tokens}, and the server reports a context of \
                     {limit} for {}: lower it",
                    client.model()
                ));
            } else if check.hint.is_none()
                && let Some(limit) = crate::model::reported_context_limit(&models, client.model())
            {
                // The other way round: the config uses only a small part of the window.
                // Count at most MOST_CONTEXT_TOKENS, the most `ork init` would write.
                let room = limit.min(u64::from(crate::model::MOST_CONTEXT_TOKENS));
                if u64::from(context_tokens) * 2 <= room {
                    check = check.with_hint(format!(
                        "the model has room for {} tokens, the config uses {}: set \
                         roles.{role}.context_tokens",
                        crate::model::format_tokens(room),
                        crate::model::format_tokens(u64::from(context_tokens))
                    ));
                }
            }
            check
        }
        Err(err) => Check::fail(
            "server",
            format!("{err:#}"),
            "is the server running, and is the url right (it ends in /v1)?",
        ),
    }
}

/// Whether the server keeps as much of a conversation as the role counts on. `None`: it doesn't say.
async fn check_context(client: &ModelClient, role: &str, context_tokens: u32) -> Option<Check> {
    let window = client.running_window().await?;
    let keeps = format!(
        "{} keeps {} tokens of a conversation",
        client.model(),
        window.tokens
    );
    if window.tokens < u64::from(context_tokens) {
        return Some(Check::fail(
            "context",
            format!(
                "{keeps}, and roles.{role}.context_tokens is {context_tokens}: what's over it is cut off or refused, \
                 and the job fails"
            ),
            window.program.how(),
        ));
    }
    let check = Check::pass("context", keeps);
    let room = window
        .tokens
        .min(u64::from(crate::model::MOST_CONTEXT_TOKENS));
    Some(if window.tokens < u64::from(LEAST_CONTEXT_TOKENS) {
        check.with_hint(format!(
            "a job does better with {LEAST_CONTEXT_TOKENS}. {}",
            window.program.how()
        ))
    } else if u64::from(context_tokens) * 2 <= room {
        check.with_hint(format!(
            "the config uses {context_tokens} of them: set roles.{role}.context_tokens"
        ))
    } else {
        check
    })
}

/// `ork doctor --parallel N`: what the role's local server can take. Levels of 1, 2, 4, …
/// requests at once (plus N itself when it isn't a power of two), each with a different
/// ~4,000-token prompt and one `probe` tool to call.
async fn probe_parallel(
    ctx: &CliContext,
    config: &config::OrkConfig,
    role_name: &str,
    parallel: u32,
) -> anyhow::Result<CommandResult> {
    let (mut client, role) = match ModelClient::for_role(config, role_name, &ctx.env) {
        Ok(pair) => pair,
        Err(err) => return Ok(CommandResult::error(format!("{err:#}"))),
    };
    // Diagnose, don't wait: a down server should show at once, not after the backoff.
    client.retry_delays.clear();
    let server = role.server.clone();
    if let Some(Place::Cloud) = Place::of_url(client.base_url()) {
        return Ok(CommandResult::error(format!(
            "{server} is a cloud server: cloud servers have no slots to measure and cost money, \
             so --parallel only probes local servers"
        )));
    }

    // One small request first, not measured: a server that loads models on demand loads
    // this one, so the levels measure the model, not the load.
    let warmup = ChatRequest {
        messages: vec![WireMessage::user("Reply with OK.")],
        tools: Vec::new(),
        think_less: false,
        temperature: role.temperature,
        max_tokens: role.reply_tokens(),
    };
    if let Err(err) = client.chat(&warmup).await {
        return Ok(CommandResult::error(format!("{err:#}")));
    }

    let mut levels: Vec<u32> = Vec::new();
    let mut n = 1u32;
    while n <= parallel {
        levels.push(n);
        n = n.saturating_mul(2);
    }
    if levels.last() != Some(&parallel) {
        levels.push(parallel);
    }

    let mut rows: Vec<Value> = Vec::new();
    // A server keeps what it has read: a prompt it saw before, at an earlier level or in an earlier
    // run, would cost it nothing. So each has a name of its own, first thing in it.
    let run = chrono::Utc::now().timestamp_millis();
    let mut measured: Vec<Level> = Vec::new();
    for &n in &levels {
        let requests: Vec<ChatRequest> = (0..n)
            .map(|index| probe_request(role, &format!("{run}-{n}-{index}")))
            .collect();
        let started = Instant::now();
        let replies =
            futures::future::join_all(requests.iter().map(|request| client.chat(request))).await;
        let seconds = started.elapsed().as_secs_f64();
        let successful: Vec<_> = replies.into_iter().flatten().collect();
        let failed = n as usize - successful.len();
        if n == 1 && failed > 0 {
            return Ok(CommandResult::error(
                "the server didn't answer a single request; nothing to measure",
            ));
        }
        let tokens_per_second: Vec<f64> = successful
            .iter()
            .map(|reply| {
                reply
                    .tokens_per_second
                    .unwrap_or_else(|| reply.tokens_out as f64 / reply.seconds.max(0.001))
            })
            .collect();
        let total_tokens_per_second = successful.iter().map(|reply| reply.tokens_out).sum::<u64>()
            as f64
            / seconds.max(0.001);
        let tool_calls_ok = successful
            .iter()
            .filter(|reply| probe_call_ok(reply))
            .count();
        measured.push(Level {
            n,
            total: total_tokens_per_second,
            failed,
        });
        ctx.say(&format!(
            "n={n} · {seconds:.1} s · {:.0} t/s each · {total_tokens_per_second:.0} t/s total · \
             {tool_calls_ok}/{n} tool calls ok{}",
            tokens_per_second.iter().sum::<f64>() / tokens_per_second.len().max(1) as f64,
            if failed > 0 {
                format!(" · {failed} failed")
            } else {
                String::new()
            }
        ));
        rows.push(json!({
            "n": n,
            "seconds": seconds,
            "tokens_per_second": tokens_per_second,
            "total_tokens_per_second": total_tokens_per_second,
            "tool_calls_ok": tool_calls_ok,
            "requests": n,
            "failed": failed,
        }));
        if failed > 0 {
            break;
        }
    }

    let advice = advised(&measured);
    let config_line = format!("servers.{server}.max_concurrent = {advice}");
    ctx.say(&format!(
        "advice: {config_line} (in your user config; more at once adds less than a fifth in total)"
    ));
    Ok(CommandResult::ok_with(json!({
        "parallel": {
            "role": role_name,
            "server": server,
            "levels": rows,
            "advice": advice,
            "config": config_line,
        }
    })))
}

/// What a level of `--parallel` measured: `n` requests at once, their tokens/sec in total, and
/// how many got no answer.
#[derive(Debug, Clone, Copy)]
pub struct Level {
    pub n: u32,
    pub total: f64,
    pub failed: usize,
}

/// How many at once to advise. It moves up to a level only when its total is at least a fifth more
/// than at the level advised so far: compared with the level just before it, several small gains in
/// a row would count for nothing. A level that lost a request is more than the server can take,
/// however fast the rest was.
pub fn advised(levels: &[Level]) -> u32 {
    let mut best = Level {
        n: 1,
        total: 0.0,
        failed: 0,
    };
    for level in levels {
        if level.failed == 0 && level.total >= 1.2 * best.total {
            best = *level;
        }
    }
    best.n
}

/// One probe request: a distinct prompt of at least 16,000 chars (~4,000 tokens) asking for
/// one `probe` call, so there is enough output to measure.
fn probe_request(role: &RoleConfig, name: &str) -> ChatRequest {
    let mut prompt = format!(
        "Request {name}. Read the text below, then call the probe tool exactly once, with \
         value \"ok\" and a summary of the text in about 200 words.\n\n"
    );
    let mut line = 0u32;
    while prompt.len() < 16_000 {
        prompt.push_str(&format!(
            "Line {line} of request {name}: the quick brown fox jumps over the lazy dog, \
             and the server answers every request it can take at once.\n"
        ));
        line += 1;
    }
    ChatRequest {
        messages: vec![WireMessage::user(prompt)],
        tools: vec![ToolSchema {
            name: "probe".into(),
            description: "Report that the probe text was read.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "value": { "type": "string" },
                    "summary": { "type": "string" }
                },
                "required": ["value", "summary"]
            }),
        }],
        think_less: false,
        temperature: role.temperature,
        max_tokens: role.reply_tokens(),
    }
}

/// A correct probe call: named `probe`, with arguments that parse as a JSON object whose
/// `value` is `"ok"`, with a summary.
fn probe_call_ok(reply: &crate::model::ModelReply) -> bool {
    reply.tool_calls.iter().any(|call| {
        call.name == "probe"
            && serde_json::from_str::<Value>(&call.arguments).is_ok_and(|args| {
                args["value"] == "ok"
                    && args["summary"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty())
            })
    })
}

/// The one request that proves the model can drive the loop: given one tool, does it call it?
pub(super) async fn check_tool_calling(
    client: &ModelClient,
    temperature: f64,
    max_tokens: u32,
) -> Check {
    let request = ChatRequest {
        messages: vec![WireMessage::user("Call the ping tool with value \"pong\".")],
        tools: vec![ToolSchema {
            name: "ping".into(),
            description: "Answers a ping.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "value": { "type": "string" } },
                "required": ["value"]
            }),
        }],
        think_less: false,
        temperature,
        max_tokens,
    };
    const HINT: &str = "the model replied with text instead of a tool call; for llama-server, \
                        check the chat template / --jinja, or try another model";
    match client.chat(&request).await {
        Ok(reply) if reply.tool_calls.iter().any(|call| call.name == "ping") => {
            let mut detail = format!("{} called ping", client.model());
            if let Some(tps) = reply.tokens_per_second {
                detail += &format!(" · {tps:.0} t/s");
            }
            let check = Check::pass("tool_calling", detail);
            if reply.warnings.iter().any(|w| w == "tool_calls_in_content") {
                check.with_hint("the call came as text and was recovered; the chat template doesn't parse tool calls")
            } else {
                check
            }
        }
        Ok(reply) => {
            let said = reply.content.unwrap_or_default();
            let said: String = said.chars().take(80).collect();
            Check::fail(
                "tool_calling",
                format!("no tool call; it said: {said}"),
                HINT,
            )
        }
        Err(err) => {
            let message = format!("{err:#}");
            let hint = if message.contains("the server answered 5") {
                "the server failed while answering: the model may have crashed or run out of \
                 memory; look at the server's logs (llama-swap: GET /logs)"
            } else {
                "fix the server check first"
            };
            Check::fail("tool_calling", message, hint)
        }
    }
}

fn check_agents(ctx: &CliContext) -> Check {
    let repo = config::repo_root(&ctx.cwd).unwrap_or_else(|| ctx.cwd.clone());
    let found: Vec<(crate::skill::Agent, bool)> =
        crate::skill::targets(&ctx.env, &ctx.cwd, crate::skill::Scope::User, Some(&repo))
            .map(|targets| {
                targets
                    .into_iter()
                    .filter(|target| target.found)
                    .filter_map(|target| {
                        crate::agents::registered(target.agent, &ctx.env, &repo)
                            .map(|registered| (target.agent, registered))
                    })
                    .collect()
            })
            .unwrap_or_default();

    if found.is_empty() {
        return Check::pass("agents", "none found on this machine");
    }
    let detail = found
        .iter()
        .map(|(agent, registered)| {
            format!("{} {}", agent.id(), if *registered { "✓" } else { "✗" })
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let check = Check::pass("agents", detail);
    let missing: Vec<&str> = found
        .iter()
        .filter(|(_, registered)| !*registered)
        .map(|(agent, _)| agent.id())
        .collect();
    if missing.is_empty() {
        check
    } else {
        check.with_hint(format!(
            "ork init --agent {} registers ork mcp with them",
            missing.join(" --agent ")
        ))
    }
}

/// Whether the project's tests pass in a job's folder (src/ready.rs): what's known, or tried now. `None` outside a repo,
/// and where ork knows no tests.
async fn check_tests(
    ctx: &CliContext,
    config: &crate::config::OrkConfig,
    now: bool,
) -> Option<Check> {
    use crate::ready::{self, Ready, Tried};
    use crate::sandbox::trial;
    let root = crate::config::repo_root(&ctx.cwd)?;
    let tests = trial::checks_of(&root, config, &ctx.env);
    if now {
        if tests.is_empty() {
            let hint = "say which command runs them: ork init --allow \"make test\"";
            return Some(Check::fail("tests", "ork knows none in this repo", hint));
        }
        ctx.say(&format!(
            "trying {} in a job's folder ...",
            tests.join(", ")
        ));
        let tried = trial::try_here(&root, config, &ctx.env, &tests, &ctx.cancel).await;
        let tried = match tried {
            Ok(tried) => tried,
            Err(err) => {
                let hint = "a job's folder is made the same way, so a job would end like this";
                return Some(Check::fail(
                    "tests",
                    format!("couldn't be tried: {err:#}"),
                    hint,
                ));
            }
        };
        for here in tried {
            if let Some(build) = &here.after {
                return Some(built_first(&here.result.cmd, build));
            }
            if let Err(err) = ready::note(&root, Tried::new(config, &here.result)) {
                return Some(Check::fail(
                    "tests",
                    format!("{err:#}"),
                    "is .ork/ writable?",
                ));
            }
            if here.result.exit != 0 {
                break;
            }
        }
    }
    Some(match ready::state(&root, config) {
        Ready::Yes(tried) if !tried.passed => Check::pass(
            "tests",
            format!(
                "{} runs in a job's folder; {} fail there on the code as it is ({})",
                tried.check,
                tried.a_few_red().unwrap_or_default(),
                tried.at.with_timezone(&chrono::Local).format("%Y-%m-%d")
            ),
        )
        .with_hint(match trial::build_not_allowed(&root, config) {
            Some(build) => format!(
                "if those few need the project built: ork init --allow \"{build}\", then ork doctor --try again. Else give orders a check that runs less than all of them"
            ),
            None => "give orders a check that runs less than all of them: those few stay red whatever a job does".into(),
        }),
        Ready::Yes(tried) => Check::pass(
            "tests",
            format!(
                "{} passes in a job's folder ({})",
                tried.check,
                tried.at.with_timezone(&chrono::Local).format("%Y-%m-%d")
            ),
        ),
        Ready::No(tried) if tried.after.is_some() => {
            built_first(&tried.check, tried.after.as_deref().unwrap_or_default())
        }
        Ready::No(tried) => {
            let said = crate::ready::in_short(&tried.said);
            Check::fail(
                "tests",
                format!("{} fails in a job's folder: {}", tried.check, said),
                match trial::build_not_allowed(&root, config) {
                    Some(build) => format!(
                        "if the tests need the project built: ork init --allow \"{build}\", then ork doctor --try again"
                    ),
                    None => "what it needs first can go into worktree.setup (docs/cli.md); ork doctor --try tries again".into(),
                },
            )
        }
        Ready::Unknown if tests.is_empty() => return None,
        Ready::Unknown if ready::from_old_jobs(&root, config) => {
            Check::pass("tests", "a job's have passed here")
        }
        Ready::Unknown => Check::pass("tests", "not tried in a job's folder yet")
            .with_hint("ork doctor --try does it now, else the first job does"),
    })
}

/// `test` passes in a job's folder once `build` has run there.
fn built_first(test: &str, build: &str) -> Check {
    Check::fail(
        "tests",
        format!("{test} passes in a job's folder only once {build} has run"),
        format!(
            "what it builds isn't in git. Give orders both checks, in this order: {build}, {test}"
        ),
    )
}

fn check_commands(
    ctx: &CliContext,
    links: &[String],
    allow: &[String],
    detected: &[String],
    linked: &[String],
) -> Check {
    // Folders linked by itself: jobs use your installed packages, so say so.
    let linked_hint = if linked.is_empty() {
        None
    } else {
        Some(format!(
            "jobs use your {}",
            linked
                .iter()
                .map(|path| path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    };
    if allow.is_empty() {
        let hint = "orders need at least one check command: none found in this repo's build files. Say which one runs its tests: ork init --allow \"make test\"";
        let hint = match linked_hint {
            Some(linked) => format!("{hint}; {linked}"),
            None => hint.to_string(),
        };
        // Outside a repo there's nothing to run.
        return match crate::config::repo_root(&ctx.cwd) {
            Some(_) => Check::fail("commands", "none allowed", hint),
            None => Check::pass("commands", "none allowed").with_hint(hint),
        };
    }
    let program = |entry: &String| {
        entry
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string()
    };
    let env = match crate::config::repo_root(&ctx.cwd) {
        Some(root) => crate::packages::with_programs_of(&ctx.env, &root, links),
        None => ctx.env.clone(),
    };
    let here = |name: &String| process::find(name, &env, &ctx.cwd).is_some();
    let mut missing: Vec<String> = Vec::new();
    for name in allow.iter().map(program) {
        if !missing.contains(&name) && !here(&name) {
            missing.push(name);
        }
    }
    // Guessed commands are in the detail, so a newcomer sees where they came from.
    let own: Vec<&str> = allow
        .iter()
        .filter(|entry| !detected.contains(entry))
        .map(String::as_str)
        .collect();
    let mut detail = own.join(", ");
    if !detected.is_empty() {
        if !detail.is_empty() {
            detail.push_str("; ");
        }
        detail.push_str(&format!(
            "guessed from build files: {}",
            detected.join(", ")
        ));
    }
    // A program only a guess needs may never be used here (a Python folder in a Rust project):
    // it isn't a failure, as long as something can run.
    let needed = own.iter().any(|entry| {
        let name = entry.split_whitespace().next().unwrap_or_default();
        missing.iter().any(|missing| missing == name)
    });
    let nothing_runs = allow
        .iter()
        .map(program)
        .all(|name| missing.contains(&name));
    let check = if missing.is_empty() {
        Check::pass("commands", detail)
    } else if needed || nothing_runs {
        Check::fail(
            "commands",
            format!("not on PATH: {}", missing.join(", ")),
            "install it, or say yourself which commands jobs may run: ork init --allow \"…\"",
        )
    } else {
        Check::pass("commands", detail).with_hint(format!(
            "not on PATH: {} (only guessed: install it if you want checks that use it)",
            missing.join(", ")
        ))
    };
    // After another hint, if there's one.
    match (check.hint.clone(), linked_hint) {
        (Some(hint), Some(linked)) => check.with_hint(format!("{hint}; {linked}")),
        (None, Some(linked)) => check.with_hint(linked),
        _ => check,
    }
}

/// The warm build cache (`worktree.warm`), for the sandbox's line; empty when there's none to have.
fn warm_cache(ctx: &CliContext, config: &crate::config::OrkConfig) -> String {
    let root = match crate::config::repo_root(&ctx.cwd) {
        Some(root) if !config.worktree.warm.is_empty() => root,
        _ => return String::new(),
    };
    let Some(record) = crate::warm::records(&root).into_iter().next() else {
        return " · warm cache not built yet: the first job builds it".into();
    };
    let commit = &record.commit[..record.commit.len().min(7)];
    match record.failed {
        Some(why) => format!(" · warm cache couldn't be built from {commit}: {why}"),
        None => format!(
            " · warm cache built from {commit} in {:.0} s ({:.1} GB)",
            record.seconds,
            record.size_mb as f64 / 1000.0
        ),
    }
}

/// The sandbox (v0.5): off, or what this machine enforces, or why it can't run.
fn check_sandbox(ctx: &CliContext, config: &crate::config::OrkConfig) -> Check {
    let sandbox = &config.sandbox;
    if sandbox.mode == crate::config::SandboxMode::Off {
        return Check::pass(
            "sandbox",
            "off: a check can do whatever you can (ork init --sandbox native, or ork init asks)",
        );
    }
    let mode = sandbox.mode.as_str();
    // Docker: whether the engine answers and the image is here, without pulling it.
    if sandbox.mode == crate::config::SandboxMode::Docker {
        return match crate::sandbox::container::status(sandbox, &ctx.env) {
            Ok((engine, here)) => {
                let image = sandbox.image.as_deref().unwrap_or_default();
                let image = if here {
                    format!("image {image} here")
                } else {
                    format!("image {image} not here yet: the first job pulls it")
                };
                let warm = warm_cache(ctx, config);
                Check::pass(
                    "sandbox",
                    format!("docker · {engine} answers · {image}{warm}"),
                )
            }
            Err(err) => Check::fail(
                "sandbox",
                format!("docker: {err:#}"),
                "start the engine, or use sandbox.mode native, or off",
            ),
        };
    }
    if let Err(err) = crate::sandbox::check(sandbox, &ctx.env) {
        return Check::fail(
            "sandbox",
            format!("{mode}: {err:#}"),
            "use sandbox.mode docker, or off",
        );
    }
    match crate::sandbox::run_probe(&ctx.env, None) {
        Ok(probe) => {
            let mut detail = format!("{mode} · enforced {}", probe.enforced);
            if probe.abi > 0 {
                detail.push_str(&format!(" (Landlock {})", probe.abi));
            }
            if !probe.missing.is_empty() {
                detail.push_str(&format!(
                    " · not enforced here: {}",
                    probe.missing.join(", ")
                ));
            }
            Check::pass("sandbox", detail)
        }
        Err(err) => Check::fail(
            "sandbox",
            format!("{mode}: {err:#}"),
            "use sandbox.mode docker, or off",
        ),
    }
}
