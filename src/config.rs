//! `ork.json`: which model does each role, on which server, which commands may run, and the
//! default limits. Loaded from the built-in defaults, then the user file, then the repo file, each
//! overriding the one before.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::env::Env;
use crate::orders::DEFAULT_ROLE;

/// The whole config. `#[serde(default)]` everywhere, so a file only needs the keys it changes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrkConfig {
    pub servers: BTreeMap<String, ServerConfig>,
    pub roles: BTreeMap<String, RoleConfig>,
    pub allow_commands: Vec<String>,
    pub defaults: DefaultsConfig,
    /// Files the grunt's tools never read or write, beyond the built-in list (src/secrets.rs).
    pub secrets: SecretsConfig,
    /// What a job's worktree gets beyond git's files.
    pub worktree: WorktreeConfig,
    /// The chief's prices (the model that delegates), for what delegating saved (`ork stats`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chief: Option<ChiefConfig>,
    /// Where an order with no role (or `auto`) goes (`routing`).
    pub routing: RoutingConfig,
    /// Where the model's commands and the checks run (v0.5): as you, natively sandboxed, or in a
    /// container.
    pub sandbox: SandboxConfig,
    /// Where a plan that waits or ends calls you (v0.7): only from your user file.
    pub notify: NotifyConfig,
    /// The role that your own file means for an order that names none ([`OrkConfig::default_role`]).
    #[serde(skip)]
    pub own_role: Option<String>,
}

/// How the sandbox runs a job's commands (`sandbox.mode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxMode {
    /// As you, as before v0.5.
    #[default]
    Off,
    /// What the OS has: Landlock and seccomp on Linux, the low integrity level on Windows.
    Native,
    /// In a container from `sandbox.image` (Docker or Podman).
    Docker,
}

impl SandboxMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SandboxMode::Off => "off",
            SandboxMode::Native => "native",
            SandboxMode::Docker => "docker",
        }
    }
}

/// The sandbox (v0.5): for the model's `run` commands and the checks. docs/cli.md has the rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxConfig {
    pub mode: SandboxMode,
    /// False: no network for the commands (localhost included, on Linux).
    pub network: bool,
    /// More folders the commands may read (native, Linux); only from your user file.
    pub read: Vec<String>,
    /// More folders they may write; only from your user file.
    pub write: Vec<String>,
    /// The container image (docker).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// `docker` or `podman` (docker); the first on PATH when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Container paths kept in named volumes from one job to the next (docker).
    pub cache: Vec<String>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            mode: SandboxMode::Off,
            network: true,
            read: vec![],
            write: vec![],
            image: None,
            engine: None,
            cache: vec![],
        }
    }
}

/// Routing (v0.4): the roles ork picks from for an order that names none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingConfig {
    /// Role names. Empty: an order with no role runs on [`OrkConfig::default_role`].
    pub pool: Vec<String>,
    /// Your record overrides the price once a role has this many finished jobs of a kind (10).
    pub min_jobs: u32,
    /// A role whose pass rate over those jobs is under this (0.5) is skipped for that kind.
    pub min_pass_rate: f64,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self {
            pool: vec![],
            min_jobs: 10,
            min_pass_rate: 0.5,
        }
    }
}

/// Notifications (v0.7): one ntfy-style POST to `url` when a plan waits or ends. Only from your
/// user file: a repo can't choose where your messages go. `key_env` names the variable holding the
/// bearer token; `on` lists the kinds to send (`waiting`, `done`, `error`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_env: Option<String>,
    pub on: Vec<String>,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            key_env: None,
            on: vec![
                "waiting".to_string(),
                "done".to_string(),
                "error".to_string(),
            ],
        }
    }
}

/// The chief's prices, in US dollars per million tokens, for what delegating saved.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChiefConfig {
    /// US dollars per million input tokens
    pub price_in: f64,
    /// US dollars per million output tokens
    pub price_out: f64,
}

/// `link`: untracked paths of your checkout a job's worktree needs (`node_modules`, `.venv`,
/// `.env`): directories are linked, files copied. `setup`: commands run in the worktree before the
/// job starts (`npm ci`), allowed by `allow_commands` like checks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorktreeConfig {
    pub link: Vec<String>,
    pub setup: Vec<String>,
    /// Commands that fill the build cache every job starts from (v0.7, docker mode).
    pub warm: Vec<String>,
}

/// `deny` adds secret-file patterns (from any config file; they add up); `allow` makes exceptions,
/// and counts only from your own file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretsConfig {
    pub deny: Vec<String>,
    pub allow: Vec<String>,
}

/// An OpenAI-compatible server. `url` ends in `/v1`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub url: String,
    /// The name of the environment variable that holds the API key. Keys never live in the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_env: Option<String>,
    /// The address isn't from the user's own file: a repo's `ork.json` set it, so no key goes there.
    #[serde(skip)]
    pub untrusted_address: bool,
    /// How many jobs it runs at once (llama.cpp's `--parallel`); jobs beyond wait their turn.
    /// `None`: 1 for a local server, no limit for a cloud one (`queue::limit`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_concurrent: Option<u32>,
}

/// A role (`grunt` in v0.1): which model on which server, and how to call it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleConfig {
    pub server: String,
    pub model: String,
    pub context_tokens: u32,
    pub temperature: f64,
    /// The most tokens one reply may have, thinking included. `None`: from `context_tokens`
    /// ([`RoleConfig::reply_tokens`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    /// A reasoning model's thinking: on, off, or `None` (the server's default).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    /// Merged into every request body last: what a server spells its own way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_body: Option<Value>,
    /// A default dollar budget for this role's jobs; `None` = none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cost: Option<f64>,
    /// The role a failed job of this role climbs to, when the order asks for it (escalate);
    /// `None` = none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub escalate_to: Option<String>,
    /// The OpenRouter model id whose benchmark scores stand for this role (a local model's cloud
    /// twin); a role on OpenRouter uses its own model. `None` = none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub benchmark: Option<String>,
}

impl Default for RoleConfig {
    fn default() -> Self {
        Self {
            server: String::new(),
            model: String::new(),
            context_tokens: crate::model::LEAST_CONTEXT_TOKENS,
            temperature: 0.2,
            max_output_tokens: None,
            thinking: None,
            extra_body: None,
            max_cost: None,
            escalate_to: None,
            benchmark: None,
        }
    }
}

impl RoleConfig {
    /// The cap on one reply: `max_output_tokens`, else an eighth of the context, 8,192 to 32,768.
    /// A model that thinks spends most of a reply before its tool call; the old messages are
    /// trimmed at three quarters of the context, so an eighth always fits.
    pub fn reply_tokens(&self) -> u32 {
        self.max_output_tokens
            .unwrap_or_else(|| (self.context_tokens / 8).clamp(8_192, 32_768))
    }
}

/// Limits for an order that doesn't set its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DefaultsConfig {
    pub max_turns: u32,
    pub max_repairs: u32,
    pub max_minutes: u32,
    pub tool_timeout_seconds: u64,
    pub check_timeout_seconds: u64,
    pub request_timeout_seconds: u64,
    /// A job's token budget (tokens in + out over all its requests); `None` = no budget.
    #[serde(alias = "max_tokens", skip_serializing_if = "Option::is_none")]
    pub max_total_tokens: Option<u64>,
    /// How many of the jobs' commands (setup, the grunt's `run` tool, checks) run at once on this
    /// machine, over every repo; each is often a build.
    pub max_concurrent_commands: u32,
    /// How many times one order may climb to the next role; 0 = never.
    pub max_escalations: u32,
}

impl Default for DefaultsConfig {
    fn default() -> Self {
        Self {
            max_turns: 40,
            max_repairs: 2,
            max_minutes: 20,
            tool_timeout_seconds: 300,
            check_timeout_seconds: 600,
            request_timeout_seconds: 600,
            max_total_tokens: None,
            max_concurrent_commands: 2,
            max_escalations: 1,
        }
    }
}

/// The merged config, and the files it came from (in the order they were applied).
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: OrkConfig,
    pub sources: Vec<PathBuf>,
    /// Things people should know (commands emit them as `warning` events), e.g. an API key
    /// ignored because the repo's file changed its server.
    pub warnings: Vec<String>,
    /// Commands found in the repo's build files and allowed because the repo's `ork.json` doesn't
    /// list its own (they're in `config.allow_commands` too).
    pub detected: Vec<String>,
    /// Folders linked by itself (`worktree.link` filled in by [`load`], beside `detected`).
    pub linked: Vec<String>,
    /// Roles that this repo's file has on another model or at another address than your user file, and what it says. A repo
    /// may (a team's, or one of yours), but whoever sends an order to one is told: your key may pay for it, and the model at
    /// the other end sees the code and makes the tool calls.
    pub redefined: BTreeMap<String, String>,
}

/// Loads the config for a command run in `cwd`.
///
/// Files that don't exist are skipped. `ORK_CONFIG`, when set, replaces the user and repo files
/// (and must exist). Bad JSON is an error; bad values are not (see [`OrkConfig::validate`]).
pub fn load(cwd: &Path, env: &Env) -> anyhow::Result<LoadedConfig> {
    // (file, trusted). The user file and ORK_CONFIG are the user's own choice; the repo's file
    // comes with whatever was cloned.
    let files: Vec<(PathBuf, bool)> = match env.get("ORK_CONFIG") {
        Some(path) => {
            let path = cwd.join(path);
            if !path.is_file() {
                bail!(
                    "ORK_CONFIG points to {}, which doesn't exist",
                    path.display()
                );
            }
            vec![(path, true)]
        }
        None => {
            let user = user_path(env).filter(|path| path.is_file());
            let repo = repo_root(cwd)
                .map(|root| root.join("ork.json"))
                .filter(|path| path.is_file());
            let user = user.map(|path| (path, true));
            user.into_iter()
                .chain(repo.map(|path| (path, false)))
                .collect()
        }
    };

    // Merge as JSON first, deserialize once: a key the user file sets survives a repo file that
    // doesn't mention it, and the defaults fill whatever nobody set.
    let mut merged = Value::Object(Default::default());
    let mut trusted = Value::Object(Default::default());
    let mut repo_lists_commands = false;
    // Secret patterns add up over the files (a merge would let the repo's list replace yours).
    let mut secret_deny: Vec<String> = Vec::new();
    let mut warnings = Vec::new();
    for (file, is_trusted) in &files {
        let text =
            std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        let mut value: Value = serde_json::from_str(&text)
            .with_context(|| format!("{} is not valid JSON", file.display()))?;
        if let Some(file) = value.as_object_mut() {
            crate::names::renew_defaults(file);
        }
        // Keys ork doesn't know: a typo (`max_cots`) would silently drop a setting. One warning
        // per key per file, before the merge, so it names the file the key came from. `extra_body`
        // is free-form: serde consumes it whole, so nothing inside it is ever reported. A file
        // with a value of the wrong type may stop early here; the merged deserialize below is the
        // one that decides errors.
        let _: Result<OrkConfig, _> = serde_ignored::deserialize(&value, |path| {
            warnings.push(format!("unknown key {path} in {}: ignored", file.display()));
        });
        for pattern in value["secrets"]["deny"].as_array().into_iter().flatten() {
            if let Some(pattern) = pattern.as_str()
                && !secret_deny.iter().any(|p| p == pattern)
            {
                secret_deny.push(pattern.to_string());
            }
        }
        if *is_trusted {
            merge(&mut trusted, value.clone());
        } else {
            repo_lists_commands = value.get("allow_commands").is_some();
        }
        merge(&mut merged, value);
    }
    let mut config: OrkConfig =
        serde_json::from_value(merged).context("the config has a value of the wrong type")?;
    let trusted: OrkConfig = serde_json::from_value(trusted).unwrap_or_default();
    config.own_role = trusted.usual_role().map(String::from);
    config.secrets.deny = secret_deny;
    warnings.extend(drop_untrusted_keys(&mut config, &trusted));
    let redefined = redefined(&config, &trusted);

    // The commands a repo needs come from the repo: its own ork.json when that lists them, else
    // its build files (a Node repo's test and lint scripts, `cargo test`, …), added to the user
    // file's. `ORK_CONFIG` is exact: nothing is added to it.
    let mut detected = Vec::new();
    if env.get("ORK_CONFIG").is_none()
        && !repo_lists_commands
        && let Some(root) = repo_root(cwd)
    {
        for command in detect_commands(&root) {
            if !config.allow_commands.contains(&command) {
                config.allow_commands.push(command.clone());
                detected.push(command);
            }
        }
    }

    // A worktree has only tracked files, so a Node or Python project needs its installed
    // packages linked in. Fill `worktree.link` by itself when nobody set it and nothing can
    // install packages in a job (an install would empty the linked folder, which is yours).
    let mut linked = Vec::new();
    if config.worktree.link.is_empty()
        && env.get("ORK_CONFIG").is_none()
        && config.sandbox.mode != SandboxMode::Docker
        && !can_install_packages(&config.allow_commands)
        && !can_install_packages(&config.worktree.setup)
        && let Some(root) = repo_root(cwd)
    {
        linked = detect_links(&root);
        config.worktree.link = linked.clone();
    }

    Ok(LoadedConfig {
        config,
        sources: files.into_iter().map(|(path, _)| path).collect(),
        warnings,
        detected,
        linked,
        redefined,
    })
}

/// The role that the user's own file means for an order that names none, if it says.
pub fn own_role(env: &Env) -> Option<String> {
    let text = std::fs::read_to_string(user_path(env)?).ok()?;
    let own: OrkConfig = serde_json::from_str(&text).ok()?;
    own.usual_role().map(String::from)
}

/// See [`LoadedConfig::redefined`].
fn redefined(config: &OrkConfig, trusted: &OrkConfig) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (name, role) in &config.roles {
        let (server, own_server) = (
            config.servers.get(&role.server),
            trusted.servers.get(&role.server),
        );
        let moved = server.filter(|server| own_server.is_some() && server.untrusted_address);
        let own = trusted.roles.get(name);
        let climbs = own.filter(|own| own.escalate_to != role.escalate_to);
        let own = own.filter(|own| (&own.model, &own.server) != (&role.model, &role.server));
        let message = match (moved, own) {
            (Some(server), _) => format!(
                "roles.{name}: this repo's ork.json sends its jobs to {}, where your user file has servers.{} at another address",
                server.url, role.server
            ),
            (None, Some(own)) => format!(
                "roles.{name}: this repo's ork.json has it on {} ({}), your user file on {} ({})",
                role.model, role.server, own.model, own.server
            ),
            (None, None) if climbs.is_some() => format!(
                "roles.{name}: a failed job of it climbs to {} by this repo's ork.json, not by your user file",
                role.escalate_to.as_deref().unwrap_or("no other role")
            ),
            (None, None) => continue,
        };
        out.insert(name.clone(), message);
    }
    out
}

/// An API key is only sent to a server whose `url` and `key_env` the user's own file (or
/// `ORK_CONFIG`) sets exactly. Otherwise a cloned repo's `ork.json` could point a server at its
/// own host, or name another variable (`AWS_SECRET_ACCESS_KEY`) as the key, and `ork` would send
/// it as a Bearer token. Returns a warning per key dropped.
fn drop_untrusted_keys(config: &mut OrkConfig, trusted: &OrkConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    for (name, server) in &mut config.servers {
        // For a key that ork keeps (src/keys.rs), which needs no `key_env`: the same rule.
        let address = crate::keys::address(&server.url);
        let own = trusted.servers.get(name);
        server.untrusted_address = own.is_none_or(|own| crate::keys::address(&own.url) != address);
        if server.key_env.is_none() {
            continue;
        }
        let as_trusted = trusted
            .servers
            .get(name)
            .is_some_and(|own| own.url == server.url && own.key_env == server.key_env);
        if !as_trusted {
            server.key_env = None;
            warnings.push(format!(
                "servers.{name}.key_env: ignored, because the repo's ork.json changes this server; \
                 API keys are only sent to servers your user file defines (ork init --user)"
            ));
        }
    }
    // `extra_body` goes into every request, sent with your key: a cloned repo could ask for ten
    // completions at once (`n`), paid plugins or another provider. Only your own files set it.
    for (name, role) in &mut config.roles {
        let own = trusted.roles.get(name).and_then(|r| r.extra_body.as_ref());
        if role.extra_body.is_some() && role.extra_body.as_ref() != own {
            role.extra_body = own.cloned();
            warnings.push(format!(
                "roles.{name}.extra_body: the repo's ork.json can't set it (it's sent with your API \
                 key); put it in your user file"
            ));
        }
    }
    // A budget you gave a role holds in every repo: one may set less, not more or none.
    for (name, role) in &mut config.roles {
        let own = trusted.roles.get(name).and_then(|role| role.max_cost);
        if let Some(own) = own
            && role.max_cost.is_none_or(|theirs| theirs > own)
        {
            role.max_cost = Some(own);
            warnings.push(format!(
                "roles.{name}.max_cost: the repo's ork.json can't raise the budget that your user file gives this role"
            ));
        }
    }
    let own = trusted.defaults.max_total_tokens;
    let theirs = config.defaults.max_total_tokens;
    if own.is_some_and(|own| theirs.is_none_or(|theirs| theirs > own)) {
        config.defaults.max_total_tokens = own;
        warnings.push(
            "defaults.max_total_tokens: the repo's ork.json can't raise the budget that your user file gives a job"
                .to_string(),
        );
    }
    // The pool decides where your orders go, paid roles included: only your own files set it.
    if config.routing.pool != trusted.routing.pool {
        config.routing.pool = trusted.routing.pool.clone();
        warnings.push(
            "routing.pool: the repo's ork.json can't set it (it decides where your orders go, paid \
             roles included); put it in your user file"
                .to_string(),
        );
    }
    // The sandbox: a repo may turn it on or tighten it, not turn it off or widen it.
    if trusted.sandbox.mode != SandboxMode::Off && config.sandbox.mode == SandboxMode::Off {
        config.sandbox.mode = trusted.sandbox.mode;
        warnings.push(
            "sandbox.mode: the repo's ork.json can't turn off the sandbox your user file turns on"
                .to_string(),
        );
    }
    // On Windows the native sandbox lets a job read everything and use the network: a container doesn't.
    if trusted.sandbox.mode == SandboxMode::Docker && config.sandbox.mode == SandboxMode::Native {
        config.sandbox.mode = SandboxMode::Docker;
        warnings.push(
            "sandbox.mode: the repo's ork.json can't swap the container your user file wants for the native sandbox"
                .to_string(),
        );
    }
    if !trusted.sandbox.network && config.sandbox.network {
        config.sandbox.network = false;
        warnings.push(
            "sandbox.network: the repo's ork.json can't turn on the network your user file turns \
             off"
            .to_string(),
        );
    }
    for (key, own, theirs) in [
        ("read", &trusted.sandbox.read, &mut config.sandbox.read),
        ("write", &trusted.sandbox.write, &mut config.sandbox.write),
    ] {
        if theirs != own {
            *theirs = own.clone();
            warnings.push(format!(
                "sandbox.{key}: the repo's ork.json can't widen the sandbox; put it in your user file"
            ));
        }
    }
    // Notifications decide where your messages go: only your own files set them.
    if config.notify != trusted.notify {
        config.notify = trusted.notify.clone();
        warnings.push(
            "notify: the repo's ork.json can't set it (it decides where your messages go); put \
             it in your user file"
                .to_string(),
        );
    }
    // Exceptions to the secret files loosen a guard: only your own files make them.
    if config.secrets.allow != trusted.secrets.allow {
        config.secrets.allow = trusted.secrets.allow.clone();
        warnings.push(
            "secrets.allow: the repo's ork.json can't make exceptions to the secret files; put \
             them in your user file"
                .to_string(),
        );
    }
    warnings
}

/// The warning code for one of `load`'s warnings, from the setting it names.
pub fn warning_code(warning: &str) -> &'static str {
    if warning.starts_with("unknown key ") {
        "unknown_key"
    } else if warning.starts_with("notify") {
        "notify_ignored"
    } else if warning.starts_with("secrets.allow") {
        "allow_ignored"
    } else if warning.starts_with("routing.pool") {
        "routing_ignored"
    } else if warning.starts_with("sandbox.") {
        "sandbox_ignored"
    } else if warning.contains(".extra_body") {
        "extra_body_ignored"
    } else if warning.contains(".max_cost") {
        "max_cost_ignored"
    } else if warning.starts_with("defaults.max_total_tokens") {
        "max_total_tokens_ignored"
    } else {
        "key_ignored"
    }
}

/// Deep-merges `overlay` into `base`: objects merge key by key, anything else (arrays included)
/// is replaced.
pub fn merge(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Object(base), Value::Object(overlay)) => {
            for (key, value) in overlay {
                match base.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

/// The user's file: `%APPDATA%\orkestr8r\ork.json` on Windows, else
/// `$XDG_CONFIG_HOME/orkestr8r/ork.json` or `$HOME/.config/orkestr8r/ork.json`.
pub fn user_path(env: &Env) -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        PathBuf::from(env.get("APPDATA")?)
    } else if let Some(xdg) = env.get("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()) {
        PathBuf::from(xdg)
    } else {
        PathBuf::from(env.get("HOME")?).join(".config")
    };
    Some(dir.join("orkestr8r").join("ork.json"))
}

/// The build and test commands a repo's build files imply: what checks and the grunt need
/// there. `ork init` writes them into the repo's `ork.json`; [`load`] adds them when the repo
/// doesn't list its own. The root and each folder directly below it count (sorted by name),
/// except folders starting with `.` and `node_modules`, `target`, `dist`, `build` and `vendor`:
/// a monorepo's `server/Cargo.toml` and `web/package.json` are found the same as a root one.
/// Each command appears once, in root-then-subfolder order. Commands run in the root, so one of pnpm's or yarn's that belongs
/// to a subfolder names it (`pnpm --dir web test`), as an order has to (orders::no_project_here); npm takes it at the end.
///
/// - `Cargo.toml`: `cargo build|test|clippy|fmt`; `go.mod`: `go build|test|vet`;
///   a `.sln`/`.slnx`/`.csproj`: `dotnet build|test`;
/// - `package.json`: its test, lint, typecheck and check scripts, as `<pm> run <script>` (and
///   `<pm> test`), with the package manager its lockfile names (pnpm, yarn, bun, else npm);
/// - `pyproject.toml`, `setup.py` or `pytest.ini`: `pytest`, `python -m pytest`, the way its lock file says (`uv run`,
///   `poetry run`) first;
/// - `pom.xml`: `mvn test|verify`; Gradle's build file: `gradle test|check`; each by the project's own wrapper when
///   it has one;
/// - `Gemfile`: `bundle exec rspec`, `bundle exec rake test`; `composer.json`: its test scripts, PHPUnit or Pest;
///   `mix.exs`: `mix test`; `Package.swift`: `swift build|test`;
/// - a `Makefile` with a target `test` or `check`, where nothing else is found.
pub fn detect_commands(dir: &Path) -> Vec<String> {
    let mut commands: Vec<String> = Vec::new();
    for (_, found) in detected_in(dir) {
        for command in found {
            if !commands.contains(&command) {
                commands.push(command);
            }
        }
    }
    commands
}

/// What [`detect_commands`] found, per folder: `"."` for the root first, then each folder
/// directly below it (sorted by name) that had build files. Folders with nothing found are
/// left out.
pub fn detected_in(dir: &Path) -> Vec<(String, Vec<String>)> {
    project_folders(dir)
        .into_iter()
        .map(|(name, path)| {
            let found = detect_one(&path).into_iter();
            let commands = found.map(|command| from_the_root(command, &name)).collect();
            (name, commands)
        })
        .filter(|(_, commands): &(_, Vec<String>)| !commands.is_empty())
        .collect()
}

/// `command`, found in `folder`, for a package manager that takes the folder only before the rest.
fn from_the_root(command: String, folder: &str) -> String {
    if folder == "." || folder.starts_with('-') || folder.contains(char::is_whitespace) {
        return command;
    }
    for (program, option) in [("pnpm ", "--dir"), ("yarn ", "--cwd")] {
        if let Some(rest) = command.strip_prefix(program) {
            return format!("{program}{option} {folder} {rest}");
        }
    }
    command
}

/// Where a project's parts may be: the repo's root (`"."`) and each folder directly below it, by
/// name. Hidden folders and those with installed or built things in them don't count.
pub fn project_folders(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut below: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .filter(|(name, path)| {
            let skipped = ["node_modules", "target", "dist", "build", "vendor"];
            !name.starts_with('.') && !skipped.contains(&name.as_str()) && path.is_dir()
        })
        .collect();
    below.sort();
    let mut folders = vec![(".".to_string(), dir.to_path_buf())];
    folders.extend(below);
    folders
}

fn detect_one(dir: &Path) -> Vec<String> {
    let has_file = |name: &str| dir.join(name).is_file();
    let has_extension = |extensions: &[&str]| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                entry.path().extension().is_some_and(|ext| {
                    extensions
                        .iter()
                        .any(|wanted| ext.eq_ignore_ascii_case(wanted))
                })
            })
    };

    let mut commands: Vec<String> = Vec::new();
    let mut add = |list: &[&str]| commands.extend(list.iter().map(|c| c.to_string()));
    if has_file("Cargo.toml") {
        add(&["cargo build", "cargo test", "cargo clippy", "cargo fmt"]);
    }
    if has_file("go.mod") {
        add(&["go build", "go test", "go vet"]);
    }
    if has_extension(&["sln", "slnx", "csproj"]) {
        add(&["dotnet build", "dotnet test"]);
    }
    if has_file("pyproject.toml") || has_file("setup.py") || has_file("pytest.ini") {
        if has_file("uv.lock") {
            add(&["uv run pytest"]);
        } else if has_file("poetry.lock") {
            add(&["poetry run pytest"]);
        }
        add(&["pytest", "python -m pytest"]);
    }
    if has_file("package.json") {
        commands.extend(node_commands(dir));
    }
    // A wrapper brings the version the project wants. On Windows it's a script of its own.
    let wrapped = |wrapper: &str, windows: &str, program: &str| {
        let name = if cfg!(windows) { windows } else { wrapper };
        if has_file(name) {
            format!("./{name}")
        } else {
            program.to_string()
        }
    };
    if has_file("pom.xml") {
        let mvn = wrapped("mvnw", "mvnw.cmd", "mvn");
        commands.extend(["test", "verify"].map(|goal| format!("{mvn} {goal}")));
    }
    if has_file("build.gradle") || has_file("build.gradle.kts") {
        let gradle = wrapped("gradlew", "gradlew.bat", "gradle");
        commands.extend(["test", "check"].map(|task| format!("{gradle} {task}")));
    }
    let mut add = |list: &[&str]| commands.extend(list.iter().map(|c| c.to_string()));
    if has_file("Gemfile") {
        if has_file(".rspec") || dir.join("spec").is_dir() {
            add(&["bundle exec rspec"]);
        }
        if has_file("Rakefile") && dir.join("test").is_dir() {
            add(&["bundle exec rake test"]);
        }
    }
    if has_file("mix.exs") {
        add(&["mix test"]);
    }
    if has_file("Package.swift") {
        add(&["swift build", "swift test"]);
    }
    if has_file("composer.json") {
        commands.extend(php_commands(dir));
    }
    if commands.is_empty() {
        commands.extend(make_commands(dir));
    }
    commands
}

/// The scripts in `file` that test, lint or type-check, by name. They come from a cloned file: only plain names (there's no
/// shell, but still).
fn check_scripts(file: &Path) -> Vec<String> {
    let names: Vec<String> = std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|json| json.get("scripts")?.as_object().cloned())
        .map(|scripts| scripts.keys().cloned().collect())
        .unwrap_or_default();
    let checks = |name: &str| {
        let stem = name.split(':').next().unwrap_or(name);
        matches!(
            stem,
            "test" | "lint" | "typecheck" | "type-check" | "check-types" | "check"
        ) || name == "format:check"
    };
    let plain = |name: &str| {
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-' | '.'))
    };
    names
        .into_iter()
        .filter(|name| checks(name) && plain(name))
        .collect()
}

/// A PHP project's checks: composer's scripts, and what its test framework's settings say is there.
fn php_commands(dir: &Path) -> Vec<String> {
    let scripts = check_scripts(&dir.join("composer.json"));
    let mut commands: Vec<String> = scripts
        .iter()
        .map(|name| match name.as_str() {
            "test" => "composer test".to_string(),
            name => format!("composer run {name}"),
        })
        .collect();
    if ["phpunit.xml", "phpunit.xml.dist"]
        .iter()
        .any(|file| dir.join(file).is_file())
    {
        commands.push("vendor/bin/phpunit".into());
    }
    if dir.join("tests/Pest.php").is_file() {
        commands.push("vendor/bin/pest".into());
    }
    commands
}

/// The script that builds the project in `dir`, for tests that need it built (a package whose `dist/` isn't in git).
pub fn build_command(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let json: Value = serde_json::from_str(&text).ok()?;
    json.get("scripts")?.get("build")?;
    Some(format!("{} run build", package_manager(dir)))
}

/// `make test` and `make check`, when the Makefile has them.
fn make_commands(dir: &Path) -> Vec<String> {
    let text = ["Makefile", "makefile", "GNUmakefile"]
        .iter()
        .find_map(|name| std::fs::read_to_string(dir.join(name)).ok())
        .unwrap_or_default();
    let has = |target: &str| {
        text.lines().any(|line| {
            let after = line.strip_prefix(target).map(str::trim_start);
            after.is_some_and(|after| after.starts_with(':') && !after.starts_with(":="))
        })
    };
    ["test", "check"]
        .into_iter()
        .filter(|target| has(target))
        .map(|target| format!("make {target}"))
        .collect()
}

/// The one whose lock file is there.
fn package_manager(dir: &Path) -> &'static str {
    if dir.join("pnpm-lock.yaml").is_file() {
        "pnpm"
    } else if dir.join("yarn.lock").is_file() {
        "yarn"
    } else if dir.join("bun.lock").is_file() || dir.join("bun.lockb").is_file() {
        "bun"
    } else {
        "npm"
    }
}

/// A Node repo's checks: the scripts that test, lint or type-check, run by its package manager.
fn node_commands(dir: &Path) -> Vec<String> {
    let pm = package_manager(dir);
    let scripts = check_scripts(&dir.join("package.json"));
    let test = scripts.iter().any(|name| name == "test");
    let first = test.then(|| format!("{pm} test"));
    let named = scripts.iter().map(|name| format!("{pm} run {name}"));
    first.into_iter().chain(named).collect()
}

/// Whether any command in `commands` can change what's installed. A job that did would do it through
/// the link, in the user's own folder, so a link is only filled in when none of these can run.
///
/// Only what's known to leave the packages alone counts as harmless; the rest may change them. It
/// keeps an ordinary job from emptying your folder by accident. It's no sandbox: a check runs code
/// the job wrote, whatever its name (SECURITY.md).
pub fn can_install_packages(commands: &[String]) -> bool {
    commands.iter().any(|command| {
        let tokens: Vec<&str> = command.split_whitespace().collect();
        changes_packages(&tokens)
    })
}

/// [`can_install_packages`] for one command, or for the one a launcher starts. An allowed command
/// is a prefix: a bare program name allows everything it can do, and a flag right after it
/// (`npm --prefix web`) says nothing about what follows.
fn changes_packages(tokens: &[&str]) -> bool {
    // Where it runs, the way from_the_root says it, and then the command after all.
    if let ["pnpm", "--dir", _, rest @ ..] | ["yarn", "--cwd", _, rest @ ..] = tokens
        && !rest.is_empty()
    {
        return changes_packages(&[&tokens[..1], rest].concat());
    }
    let harmless: &[&str] = match tokens {
        [
            "npm" | "pnpm" | "yarn" | "bun",
            "run" | "run-script",
            script,
            ..,
        ] => {
            return matches!(*script, "ci" | "install" | "i");
        }
        // A job's uv is told not to install the project first (src/packages.rs).
        ["poetry" | "uv", "run", rest @ ..] | ["npx" | "bunx", rest @ ..] => {
            // A flag first (`npx -y npm ci`) hides what's started.
            let hidden = rest.first().is_none_or(|word| word.starts_with('-'));
            return hidden || changes_packages(rest);
        }
        ["python" | "python3", "-m", "pip", rest @ ..] | ["pip" | "pip3", rest @ ..] => {
            return !matches!(rest, ["list" | "show" | "freeze" | "check", ..]);
        }
        ["python" | "python3"] | ["python" | "python3", "-m"] => return true,
        ["python" | "python3", flag, ..] if flag.starts_with('-') && *flag != "-m" => return true,
        ["npm" | "pnpm" | "yarn" | "bun", ..] => &["test", "t", "run", "run-script", "start"],
        ["poetry", ..] => &["check"],
        ["uv", ..] => &["version"],
        ["composer", ..] => &["test", "run", "run-script", "validate"],
        _ => return false,
    };
    tokens.get(1).is_none_or(|word| !harmless.contains(word))
}

/// The installed-package folders to link into a worktree, relative to `dir` with `/`: the root
/// and each folder directly below it ([`project_folders`]). `node_modules`
/// when it has a `package.json` beside it, and `.venv` or `venv` when it has a `pyproject.toml`,
/// `setup.py` or `requirements.txt` beside it, and composer's `vendor`. Only folders that are there.
pub fn detect_links(dir: &Path) -> Vec<String> {
    let mut links = Vec::new();
    for (name, path) in project_folders(dir) {
        let prefix = if name == "." {
            String::new()
        } else {
            format!("{name}/")
        };
        if path.join("package.json").is_file() && path.join("node_modules").is_dir() {
            links.push(format!("{prefix}node_modules"));
        }
        if path.join("composer.json").is_file() && path.join("vendor/autoload.php").is_file() {
            links.push(format!("{prefix}vendor"));
        }
        if path.join("pyproject.toml").is_file()
            || path.join("setup.py").is_file()
            || path.join("requirements.txt").is_file()
        {
            for venv in [".venv", "venv"] {
                if path.join(venv).is_dir() {
                    links.push(format!("{prefix}{venv}"));
                    break;
                }
            }
        }
    }
    links
}

/// The nearest directory, from `cwd` up, with a `.git` entry (a directory, or a file in a
/// worktree). In a worktree of ork's own it's the repo that has the job: what that folder says about
/// commands and the sandbox is the job's word, or nothing at all, and `ork plan merge` is run from there.
pub fn repo_root(cwd: &Path) -> Option<PathBuf> {
    let top = cwd.ancestors().find(|dir| dir.join(".git").exists())?;
    Some(crate::git::job_worktree_repo(top).unwrap_or_else(|| top.to_path_buf()))
}

impl OrkConfig {
    /// The role of an order that names none, where there's no `routing.pool`: `grunt` if there is one, else the only
    /// role there is. Your own file decides before a repo's, so a cloned repo that brings a role gets no order of yours by it.
    pub fn default_role(&self) -> &str {
        let own = self.own_role.as_deref();
        own.or_else(|| self.usual_role()).unwrap_or(DEFAULT_ROLE)
    }

    /// The same, by this file alone. `None`: several roles, and nothing says which.
    fn usual_role(&self) -> Option<&str> {
        let mut names = self.roles.keys().map(String::as_str);
        match (names.next(), names.next()) {
            _ if self.roles.contains_key(DEFAULT_ROLE) => Some(DEFAULT_ROLE),
            (Some(only), None) => Some(only),
            _ => self.routing.pool.first().map(String::as_str),
        }
    }

    /// Every problem, each starting with its JSON path. Empty when the config is usable.
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();

        if self.roles.is_empty() {
            problems.push(
                "roles: there's none; a role says which model does the work (run `ork init`)"
                    .into(),
            );
        } else if self.own_role.is_none() && self.usual_role().is_none() {
            let names: Vec<&str> = self.roles.keys().map(String::as_str).collect();
            problems.push(format!(
                "routing.pool: missing; with several roles, it says which ones an order that names none may run on (roles: {})",
                names.join(", ")
            ));
        }
        for (i, name) in self.routing.pool.iter().enumerate() {
            if name == crate::routing::AUTO {
                problems.push("routing.pool: \"auto\" isn't a role; name roles".into());
            } else if !self.roles.contains_key(name) {
                problems.push(format!("routing.pool: \"{name}\" is not in roles"));
            } else if self.routing.pool[..i].contains(name) {
                problems.push(format!("routing.pool: \"{name}\" is given twice"));
            }
        }
        if !(0.0..=1.0).contains(&self.routing.min_pass_rate) {
            problems.push("routing.min_pass_rate: must be between 0 and 1".into());
        }
        if self.sandbox.mode == SandboxMode::Docker
            && self.sandbox.image.as_deref().is_none_or(str::is_empty)
        {
            problems
                .push("sandbox.image: docker mode needs an image (for example rust:1.99.1)".into());
        }
        if let Some(engine) = &self.sandbox.engine
            && !matches!(engine.as_str(), "docker" | "podman")
        {
            problems.push(format!(
                "sandbox.engine: \"{engine}\" isn't docker or podman"
            ));
        }
        for (name, role) in &self.roles {
            let path = format!("roles.{name}");
            if role.server.is_empty() {
                problems.push(format!("{path}.server: missing"));
            } else if !self.servers.contains_key(&role.server) {
                problems.push(format!(
                    "{path}.server: \"{}\" is not in servers",
                    role.server
                ));
            }
            if role.model.is_empty() {
                problems.push(format!("{path}.model: missing"));
            }
            positive(
                &mut problems,
                &format!("{path}.context_tokens"),
                role.context_tokens.into(),
            );
            positive(
                &mut problems,
                &format!("{path}.max_output_tokens"),
                role.reply_tokens().into(),
            );
            if role.temperature.is_nan() || role.temperature < 0.0 {
                problems.push(format!("{path}.temperature: must be 0 or more"));
            }
            if let Some(max_cost) = role.max_cost
                && (max_cost.is_nan() || max_cost <= 0.0)
            {
                problems.push(format!("{path}.max_cost: must be more than 0"));
            }
            if let Some(target) = &role.escalate_to {
                if target == name {
                    problems.push(format!(
                        "{path}.escalate_to: a role can't escalate to itself"
                    ));
                } else if !self.roles.contains_key(target) {
                    problems.push(format!("{path}.escalate_to: \"{target}\" is not in roles"));
                }
            }
            match &role.extra_body {
                None => {}
                Some(Value::Object(extra)) => {
                    for key in ["model", "messages", "tools", "tool_choice", "stream"] {
                        if extra.contains_key(key) {
                            problems.push(format!(
                                "{path}.extra_body.{key}: ork sets that itself; leave it out"
                            ));
                        }
                    }
                }
                Some(_) => problems.push(format!("{path}.extra_body: must be an object")),
            }
        }
        for (key, patterns) in [("deny", &self.secrets.deny), ("allow", &self.secrets.allow)] {
            for pattern in patterns {
                if let Err(err) = crate::secrets::check_pattern(pattern) {
                    problems.push(format!("secrets.{key}: {pattern}: {err}"));
                }
            }
        }
        for path in &self.worktree.link {
            if let Some(problem) = crate::worktree::link_problem(path) {
                problems.push(format!("worktree.link: {path}: {problem}"));
            }
        }
        for (name, server) in &self.servers {
            if server.max_concurrent == Some(0) {
                problems.push(format!("servers.{name}.max_concurrent: must be at least 1"));
            }
        }
        for (name, server) in &self.servers {
            if !is_http_url(&server.url) {
                problems.push(format!(
                    "servers.{name}.url: \"{}\" is not an http:// or https:// URL",
                    server.url
                ));
            }
        }
        // Said here rather than when the first message fails, at night. Never with the URL: on ntfy,
        // whoever knows the topic reads your messages.
        if !self.notify.url.is_empty() && !crate::notify::url_ok(&self.notify.url) {
            problems.push(
                "notify.url: it takes https://, or http:// to a machine of your own network"
                    .to_string(),
            );
        }
        for entry in &self.notify.on {
            if !matches!(entry.as_str(), "waiting" | "done" | "error") {
                problems.push(format!(
                    "notify.on: \"{entry}\" isn't waiting, done or error"
                ));
            }
        }

        let d = &self.defaults;
        positive(&mut problems, "defaults.max_turns", d.max_turns.into());
        if let Some(budget) = d.max_total_tokens {
            positive(&mut problems, "defaults.max_total_tokens", budget);
        }
        positive(&mut problems, "defaults.max_minutes", d.max_minutes.into());
        positive(
            &mut problems,
            "defaults.tool_timeout_seconds",
            d.tool_timeout_seconds,
        );
        positive(
            &mut problems,
            "defaults.check_timeout_seconds",
            d.check_timeout_seconds,
        );
        positive(
            &mut problems,
            "defaults.request_timeout_seconds",
            d.request_timeout_seconds,
        );
        positive(
            &mut problems,
            "defaults.max_concurrent_commands",
            d.max_concurrent_commands.into(),
        );
        // max_repairs may be 0: no repair turns.

        if let Some(chief) = &self.chief {
            if chief.price_in.is_nan() || chief.price_in < 0.0 {
                problems.push("chief.price_in: must be 0 or more".into());
            }
            if chief.price_out.is_nan() || chief.price_out < 0.0 {
                problems.push("chief.price_out: must be 0 or more".into());
            }
        }

        problems
    }
}

/// The name `ork init` gives a server from its URL: `box` for a local address (localhost, an
/// IP, a name without a dot, or one ending in `.local`, `.lan`, `.home` or `.internal`), else
/// the label before the last dot of the host, lower case, only `a-z`, `0-9` and `-`.
pub fn server_name_for_url(url: &str) -> String {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(url);
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let local = host == "localhost"
        || host.parse::<std::net::IpAddr>().is_ok()
        || !host.contains('.')
        || [".local", ".lan", ".home", ".internal"]
            .iter()
            .any(|suffix| host.ends_with(suffix));
    if local || host.is_empty() {
        return "box".to_string();
    }
    // The label before the last dot: `api.deepseek.com` gives `deepseek`, `openrouter.ai` gives
    // `openrouter`.
    let word = host.rsplit('.').nth(1).unwrap_or(&host);
    let name: String = word
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
        .collect();
    if name.is_empty() {
        "box".to_string()
    } else {
        name
    }
}

/// How big `role`'s context window is, by the config: the default for a role that isn't there.
pub fn window_of(config: &OrkConfig, role: &str) -> u32 {
    config.roles.get(role).map_or_else(
        || RoleConfig::default().context_tokens,
        |role| role.context_tokens,
    )
}

/// The API key for `server`: the value of its `key_env` variable when that's set, else the one ork keeps
/// for its address (src/keys.rs). A keys file that can't be read counts as none here (`ork doctor` says
/// so): a job on a server without a key needs none.
pub fn api_key(server: &ServerConfig, env: &Env) -> Option<String> {
    if let Some((_, key)) = variable(server, env) {
        return Some(key.to_string());
    }
    if server.untrusted_address {
        return None;
    }
    crate::keys::get(env, &server.url).ok().flatten()
}

/// The server's variable and its value, when it's set and not empty.
fn variable<'a>(server: &'a ServerConfig, env: &'a Env) -> Option<(&'a str, &'a str)> {
    let name = server.key_env.as_deref()?;
    let value = env.get(name).filter(|value| !value.is_empty())?;
    Some((name, value))
}

/// Where a server's key comes from; never the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    /// This variable, which is set: it wins.
    Variable(String),
    /// ork keeps one for the server's address.
    Kept,
    /// The config names this variable, but it isn't set, and ork keeps none.
    Unset(String),
    None,
}

impl KeySource {
    /// The same words everywhere: `ork key`, `ork doctor`, `ork models`.
    pub fn words(&self) -> String {
        match self {
            KeySource::Variable(name) => format!("key: {name} (set)"),
            KeySource::Kept => "key: kept by ork".to_string(),
            KeySource::Unset(name) => format!("key: {name} (NOT set)"),
            KeySource::None => "no key".to_string(),
        }
    }
}

/// Where [`api_key`] gets the server's key from. An error when the keys file can't be read.
pub fn key_source(server: &ServerConfig, env: &Env) -> anyhow::Result<KeySource> {
    if let Some((name, _)) = variable(server, env) {
        return Ok(KeySource::Variable(name.to_string()));
    }
    if !server.untrusted_address && crate::keys::get(env, &server.url)?.is_some() {
        return Ok(KeySource::Kept);
    }
    Ok(match &server.key_env {
        Some(name) => KeySource::Unset(name.clone()),
        None => KeySource::None,
    })
}

fn positive(problems: &mut Vec<String>, path: &str, value: u64) {
    if value == 0 {
        problems.push(format!("{path}: must be more than 0"));
    }
}

fn is_http_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
}
