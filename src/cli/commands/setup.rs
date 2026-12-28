//! `ork init` alone, in a terminal: it asks (v0.9.5 T05, #240). Where the models run, the key, which model,
//! what may run in this repo, which agents; then the doctor. Run again, it shows what's set and changes
//! one thing. With options, or without a terminal, `ork init` is what it was (src/cli/commands/init.rs).
//!
//! - **Everything is tried before it's written:** the address answers, the key is taken, the model calls a
//!   tool. So the doctor at the end has nothing new to say, and nobody edits a file to find out.
//! - **It writes your own config,** never a repo's, except for the commands and the sandbox: those are the repo's.
//! - The questions go through [`Asker`]: a person answers at the terminal, a test from a list.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Value, json};

use super::doctor::{self, DoctorArgs};
use super::init;
use crate::agents;
use crate::cli::{CliContext, CommandResult, exit};
use crate::config::{
    self, KeySource, OrkConfig, RoleConfig, SandboxConfig, SandboxMode, ServerConfig,
};
use crate::keys;
use crate::model::{self, ModelClient, format_tokens};
use crate::openrouter::{self, Catalog};
use crate::orders::{CheckResult, DEFAULT_ROLE};
use crate::process::shown;
use crate::ready;
use crate::sandbox::trial::{self, Tried as Trial};
use crate::skill::{self, Agent, Scope};
use crate::stats::{self, money};
use crate::tui::ask::{Answer, Asker, Kind, Person, Question, Row};
use crate::tui::picker;
use crate::tui::theme::Theme;

/// What does most of ork's own work (README): first in OpenRouter's long list.
const RECOMMENDED: &str = "deepseek/deepseek-v4.1-flash-1214";
const OPENROUTER_KEY: &str = "OPENROUTER_API_KEY";
/// For someone who has no model yet.
const FIRST_MODEL: &str = "https://github.com/ivanwe2/orkestr8R/blob/main/docs/local-model.md";
/// A server on this machine answers at once, or isn't there.
const LOOK: Duration = Duration::from_millis(800);
const ASK: Duration = Duration::from_secs(10);

/// Where to look. A test has its own.
pub struct Places {
    /// The programs people run models with, at the address each has by itself: a name for the config, one
    /// for people, the address.
    pub local: Vec<(String, String, String)>,
    pub openrouter: String,
}

impl Default for Places {
    fn default() -> Self {
        let local = [
            ("ollama", "Ollama", 11434),
            ("lmstudio", "LM Studio", 1234),
            ("llama", "llama.cpp or llama-swap", 8080),
            ("vllm", "vLLM", 8000),
        ];
        Self {
            local: local
                .map(|(name, label, port)| {
                    let url = format!("http://127.0.0.1:{port}/v1");
                    (name.to_string(), label.to_string(), url)
                })
                .to_vec(),
            openrouter: openrouter::DEFAULT_URL.to_string(),
        }
    }
}

pub async fn run(ctx: &CliContext) -> anyhow::Result<CommandResult> {
    let mut person = Person(Theme::new(super::tui::theme(ctx)));
    ask(ctx, &mut person, Places::default()).await
}

/// The whole of it, with whoever answers.
pub async fn ask(
    ctx: &CliContext,
    asker: &mut dyn Asker,
    places: Places,
) -> anyhow::Result<CommandResult> {
    if let Some(path) = ctx.env.get("ORK_CONFIG") {
        bail!(
            "ORK_CONFIG is set, so ork reads {path} and nothing else: unset it, or edit that file"
        );
    }
    let path = config::user_path(&ctx.env)
        .context("can't find the user config directory (APPDATA or HOME isn't set)")?;
    let mut setup = Setup {
        ctx,
        asker,
        places,
        file: read(&path)?,
        path,
        saved: false,
        typed: Vec::new(),
        may_try: MayTry::Unasked,
    };
    let done = match setup.now()?.roles.is_empty() {
        true => setup.first_time().await?,
        false => setup.change_one_thing().await?,
    };
    if done.is_none() {
        ctx.say(match setup.saved {
            true => "stopped; what you answered so far is kept. ork init goes on from there",
            false => "stopped; nothing was changed",
        });
        return Ok(CommandResult::ok_with(json!({ "stopped": true })));
    }
    ctx.say("");
    let args = DoctorArgs {
        role: None,
        parallel: None,
        notify: false,
        try_tests: false,
    };
    let result = doctor::run(ctx, args).await?;
    let root = config::repo_root(&ctx.cwd);
    let ready = match &root {
        Some(root) => {
            let config = config::load(root, &ctx.env)?.config;
            matches!(ready::state(root, &config), ready::Ready::Yes(_))
        }
        None => true,
    };
    if result.exit_code == exit::OK && !ready {
        ctx.say("");
        ctx.say("Nearly: no test of this project has passed in a job's folder yet, so ork can't tell good work from bad here.");
        ctx.say("  ork doctor --try runs them there and says what's missing.");
    } else if result.exit_code == exit::OK {
        ctx.say("");
        ctx.say("All set. Something to try, in a repo:");
        ctx.say("  ork ask \"What does this project do, and where does it start?\"");
        ctx.say("Or ask your agent to hand the tests for some function to ork.");
        ctx.say("ork init again changes any of this, or adds another model: on this server, another one, or OpenRouter.");
    }
    Ok(result)
}

/// An OpenAI-compatible service, while it's being set up.
struct Place {
    name: String,
    url: String,
    key_env: Option<String>,
    openrouter: bool,
    /// What it lists; `None` until it answered.
    models: Option<Vec<Value>>,
}

impl Place {
    fn server(&self) -> ServerConfig {
        ServerConfig {
            url: self.url.clone(),
            key_env: self.key_env.clone(),
            ..Default::default()
        }
    }
}

/// How a service answered.
enum Tried {
    Models(Vec<Value>),
    /// It wants a key, or another one.
    Refused,
    /// Why there's no list.
    No(String),
}

struct Setup<'a> {
    ctx: &'a CliContext,
    asker: &'a mut dyn Asker,
    places: Places,
    /// The user's `ork.json`, as it will be.
    file: Value,
    path: PathBuf,
    /// Something was written.
    saved: bool,
    /// Commands they typed themselves, just now.
    typed: Vec<String>,
    may_try: MayTry,
}

/// What they said to "Run your tests now?": nobody is asked twice about the same.
#[derive(Debug, Clone, Copy, PartialEq)]
enum MayTry {
    Unasked,
    Later,
    /// The tests, and a build they need, where jobs run in this mode.
    Yes(SandboxMode),
}

/// What `ork init` offers to change, once there's a model.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Change {
    Project,
    Models,
    Usual,
    Key,
    Commands,
    Sandbox,
    Agents,
    Nothing,
}

/// `None` all the way up: they stopped.
type Asked<T> = anyhow::Result<Option<T>>;

impl Setup<'_> {
    async fn first_time(&mut self) -> Asked<()> {
        let Some(place) = self.find_place().await? else {
            return Ok(None);
        };
        let Some((model, window)) = self.choose_model(&place).await? else {
            return Ok(None);
        };
        self.set_role(&role_name(&model), &place, &model, window);
        self.save()?;
        let Some(root) = config::repo_root(&self.ctx.cwd) else {
            self.ctx
                .say("Not in a git repository: run ork init again in one, for its commands and your agents.");
            return Ok(Some(()));
        };
        self.project(&root).await
    }

    /// All that's asked about one repo.
    async fn project(&mut self, root: &Path) -> Asked<()> {
        if self.commands(root)?.is_none()
            || self.sandbox(root, false).await?.is_none()
            || self.tests(root).await?.is_none()
        {
            return Ok(None);
        }
        self.agents(root).await
    }

    /// What's set, and one thing to change.
    async fn change_one_thing(&mut self) -> Asked<()> {
        let config = self.now()?;
        for (name, server) in &config.servers {
            let key = config::key_source(server, &self.ctx.env)?.words();
            self.ctx.say(&format!("{name}  {}  {key}", server.url));
        }
        for (name, role) in &config.roles {
            self.ctx
                .say(&format!("{name}  {} on {}", role.model, role.server));
        }
        let root = config::repo_root(&self.ctx.cwd);
        let usual = config.roles.get(config.default_role());
        let mut rows = Vec::new();
        let mut add = |change: Change, name: &str, note: String| {
            rows.push((change, Row::new(name, note)));
        };
        // Your second project: the models are there, and nothing of this repo's.
        if root
            .as_ref()
            .is_some_and(|root| !root.join(".ork").exists())
        {
            let note = "new to ork: what may run here, the sandbox, your agents";
            add(Change::Project, "This project", note.into());
        }
        let note = "on any server, beside the one you have: the cheapest free one is taken";
        add(Change::Models, "Another model", note.into());
        let now = usual.map_or_else(String::new, |now| format!("now {}", now.model));
        add(Change::Usual, "The usual model", now);
        add(
            Change::Key,
            "A key",
            "a new one for a service you have".into(),
        );
        if let Some(root) = &root {
            let sandbox = config::load(root, &self.ctx.env)?.config.sandbox.mode;
            add(
                Change::Commands,
                "Commands",
                "what ork may run in this repo".into(),
            );
            let note = format!("where a model's code runs; now {}", sandbox.as_str());
            add(Change::Sandbox, "Sandbox", note);
            add(
                Change::Agents,
                "Agents",
                "who hands work to ork here".into(),
            );
        }
        add(
            Change::Nothing,
            "Nothing",
            "just check that all is well".into(),
        );
        let (changes, rows): (Vec<Change>, Vec<Row>) = rows.into_iter().unzip();
        let Some(choice) = self.one("What do you want to change?", &[], rows)? else {
            return Ok(None);
        };
        match (changes[choice], root) {
            (Change::Models, _) => self.another_model(&config).await,
            (Change::Usual, _) => self.usual_model(&config).await,
            (Change::Key, _) => self.new_key(&config).await,
            (Change::Project, Some(root)) => self.project(&root).await,
            (Change::Commands, Some(root)) => match self.commands(&root)? {
                Some(()) => self.tests(&root).await,
                None => Ok(None),
            },
            (Change::Sandbox, Some(root)) => match self.sandbox(&root, true).await? {
                Some(()) => self.tests(&root).await,
                None => Ok(None),
            },
            (Change::Agents, Some(root)) => self.agents(&root).await,
            (Change::Nothing, _) | (_, None) => Ok(Some(())),
        }
    }

    /// The user's file as it is now, read as a config.
    fn now(&self) -> anyhow::Result<OrkConfig> {
        serde_json::from_value(self.file.clone())
            .with_context(|| format!("{} has a value of the wrong type", self.path.display()))
    }

    async fn another_model(&mut self, config: &OrkConfig) -> Asked<()> {
        let Some(place) = self.find_place().await? else {
            return Ok(None);
        };
        let Some((model, window)) = self.choose_model(&place).await? else {
            return Ok(None);
        };
        let role = free_name(&role_name(&model), |name| config.roles.contains_key(name));
        self.set_role(&role, &place, &model, window);
        let mut pool = config.routing.pool.clone();
        if pool.is_empty() {
            pool.push(config.default_role().to_string());
        }
        pool.push(role.clone());
        self.file["routing"]["pool"] = json!(pool);
        self.save()?;
        self.ctx.say(&format!(
            "✓ it's the role {role}. An order that names no role goes to the cheapest free one of: {}",
            pool.join(", ")
        ));
        Ok(Some(()))
    }

    async fn usual_model(&mut self, config: &OrkConfig) -> Asked<()> {
        let Some((name, server)) = self.which_server(config, "Where does it run?")? else {
            return Ok(None);
        };
        let mut place = self.place(&name, &server.url);
        place.key_env = server.key_env;
        if self.key(&mut place).await?.is_none() {
            return Ok(None);
        }
        let Some((model, window)) = self.choose_model(&place).await? else {
            return Ok(None);
        };
        let usual = config.default_role();
        // Named after its model (the setup does that), the name goes with it. `grunt`, or one they gave it, stays.
        let named = |role: &RoleConfig| {
            let rest = usual.strip_prefix(&role_name(&role.model));
            let number = |rest: &str| {
                rest.strip_prefix('-')
                    .is_some_and(|n| n.parse::<u32>().is_ok())
            };
            rest.is_some_and(|rest| rest.is_empty() || number(rest))
        };
        let role = match config.roles.get(usual).is_some_and(named) {
            true => match self.who_needs(usual) {
                Some(who) => {
                    self.ctx.say(&format!(
                        "✓ the role stays {usual}: {who} knows it by that name"
                    ));
                    usual.to_string()
                }
                None => self.rename_role(usual, &role_name(&model)),
            },
            false => usual.to_string(),
        };
        self.set_role(&role, &place, &model, window);
        self.save()?;
        Ok(Some(()))
    }

    /// What would lose the role if it had another name: a job or a plan that isn't over, in any repo, or this repo's own file.
    fn who_needs(&self, role: &str) -> Option<String> {
        use crate::orders::JobStatus;
        use crate::plans::PlanStatus;
        let here = config::repo_root(&self.ctx.cwd);
        if let Some(path) = here.as_ref().map(|root| root.join("ork.json"))
            && read(&path).is_ok_and(|file| mentions(&file, role))
        {
            return Some(path.display().to_string());
        }
        let known = crate::queue::state_dir(&self.ctx.env);
        let mut repos = known.map_or_else(Vec::new, |dir| crate::jobs::known_repos(&dir));
        repos.extend(here.filter(|root| !repos.contains(root)));
        repos.iter().find_map(|root| {
            let jobs = crate::jobs::JobStore::new(root).list().unwrap_or_default();
            let job = jobs.iter().find(|job| {
                let open = job.status.is_live() || job.status == JobStatus::Waiting;
                open && job.role.as_deref() == Some(role)
            });
            if let Some(job) = job {
                return Some(format!("job {} in {}", job.id, root.display()));
            }
            let store = crate::plans::PlanStore::new(root);
            let open = store.list().unwrap_or_default().into_iter();
            let mut open =
                open.filter(|p| matches!(p.status, PlanStatus::Running | PlanStatus::Waiting));
            let plan = open.find(|plan| {
                let plan = store.load_plan(&plan.id).ok();
                let plan = plan.and_then(|plan| serde_json::to_value(plan).ok());
                plan.is_some_and(|plan| mentions(&plan, role))
            })?;
            Some(format!("plan {} in {}", plan.id, root.display()))
        })
    }

    async fn new_key(&mut self, config: &OrkConfig) -> Asked<()> {
        let Some((name, server)) = self.which_server(config, "A new key for which one?")? else {
            return Ok(None);
        };
        let mut place = self.place(&name, &server.url);
        place.key_env = server.key_env.clone();
        if self.ask_for_key(&mut place, None).await?.is_none() {
            return Ok(None);
        }
        if let KeySource::Variable(var) = config::key_source(&server, &self.ctx.env)? {
            self.ctx.say(&format!(
                "{var} is set too, and the variable wins: remove it to use the new key"
            ));
        }
        Ok(Some(()))
    }

    fn which_server(&mut self, config: &OrkConfig, title: &str) -> Asked<(String, ServerConfig)> {
        let servers: Vec<_> = config.servers.iter().collect();
        let picked = match servers.len() {
            1 => Some(0),
            _ => {
                let rows = servers.iter();
                let rows = rows.map(|(name, server)| Row::new(*name, &server.url));
                self.one(title, &[], rows.collect())?
            }
        };
        Ok(picked.map(|i| (servers[i].0.clone(), servers[i].1.clone())))
    }

    // --- where the models run -------------------------------------------------------------------

    /// A service that answers, with the key it needs.
    async fn find_place(&mut self) -> Asked<Place> {
        self.ctx.say("looking for models on this machine…");
        let tries = self
            .places
            .local
            .iter()
            .map(|(_, _, url)| list(url, None, LOOK));
        let tried = futures::future::join_all(tries).await;
        let mut found = Vec::new();
        let mut rows = Vec::new();
        for ((name, label, url), tried) in self.places.local.clone().into_iter().zip(tried) {
            let (note, models) = match tried {
                Tried::Models(models) => (doctor::listed(models.len()), Some(models)),
                Tried::Refused => ("wants a key".to_string(), None),
                Tried::No(_) => continue,
            };
            rows.push(Row::new(format!("{label}, on this machine"), note));
            found.push((name, url, models));
        }
        rows.push(Row::new(
            "OpenRouter",
            "one key for hundreds of models; you pay for what you use",
        ));
        rows.push(Row::new(
            "Another address",
            "a server in your network, or any OpenAI-compatible service",
        ));
        let mut help = vec!["The models that will do the work ork hands out."];
        if found.is_empty() {
            help.push("None runs on this machine yet. How to get one, and whether yours can:");
            help.push(FIRST_MODEL);
        }
        let Some(choice) = self.one("Where do the models run?", &help, rows)? else {
            return Ok(None);
        };
        let mut place = if choice < found.len() {
            let (name, url, models) = found.swap_remove(choice);
            Place {
                models,
                ..self.place(&name, &url)
            }
        } else if choice == found.len() {
            let url = self.places.openrouter.clone();
            Place {
                openrouter: true,
                ..self.place("openrouter", &url)
            }
        } else {
            match self.address().await? {
                Some(place) => place,
                None => return Ok(None),
            }
        };
        let known = place.models.is_some();
        if !known && self.key(&mut place).await?.is_none() {
            return Ok(None);
        }
        Ok(Some(place))
    }

    /// A place by its address: under the name it has in the config already, else `wanted` or the next free
    /// one like it.
    fn place(&self, wanted: &str, url: &str) -> Place {
        let servers = self.file["servers"].as_object();
        let mut known = servers.iter().flat_map(|servers| servers.iter());
        let same = known.find(|(_, server)| {
            let its = server["url"].as_str().unwrap_or_default();
            keys::address(its) == keys::address(url)
        });
        let (name, key_env) = match same {
            Some((name, server)) => (name.clone(), server["key_env"].as_str().map(String::from)),
            None => {
                let taken = |name: &str| servers.is_some_and(|servers| servers.contains_key(name));
                (free_name(wanted, taken), None)
            }
        };
        Place {
            name,
            url: url.to_string(),
            key_env,
            // Exactly there: the key everyone has in a variable goes to nothing that only looks like it.
            openrouter: keys::address(url) == keys::address(&self.places.openrouter),
            models: None,
        }
    }

    /// Asks for an address until something answers there.
    async fn address(&mut self) -> Asked<Place> {
        let mut help = vec![
            "OpenAI-compatible; its address usually ends in /v1, for example".to_string(),
            "http://192.168.1.20:8080/v1 or https://api.example.com/v1".to_string(),
        ];
        loop {
            let Some(typed) = self.text("At which address?", &strs(&help), false)? else {
                return Ok(None);
            };
            let url = full_address(&typed);
            let mut place = self.place(&config::server_name_for_url(&url), &url);
            match list(&url, None, ASK).await {
                Tried::Models(models) => place.models = Some(models),
                Tried::Refused => {}
                Tried::No(why) => {
                    help = vec![format!("{url}: {why}."), "Try another one:".to_string()];
                    continue;
                }
            }
            return Ok(Some(place));
        }
    }

    // --- the key --------------------------------------------------------------------------------

    /// The key that's there already when the service takes it, else one that's typed in; and its models.
    async fn key(&mut self, place: &mut Place) -> Asked<()> {
        let env = &self.ctx.env;
        // The variable that everyone's instructions name.
        if place.openrouter && place.key_env.is_none() {
            let set = env.get(OPENROUTER_KEY).is_some_and(|key| !key.is_empty());
            place.key_env = set.then(|| OPENROUTER_KEY.to_string());
        }
        let server = place.server();
        let key = config::api_key(&server, env);
        let mut why = None;
        match self.try_key(place, key.as_deref()).await {
            Tried::Models(models) => {
                place.models = Some(models);
                match config::key_source(&server, env)? {
                    // A variable that isn't set here may be elsewhere: the config keeps its name.
                    KeySource::None | KeySource::Unset(_) => {}
                    source => self.ctx.say(&format!("✓ {}", source.words())),
                }
                return Ok(Some(()));
            }
            Tried::No(why) => bail!("{} doesn't answer: {why}", place.url),
            Tried::Refused => {
                if key.is_some() {
                    let source = config::key_source(&server, env)?.words();
                    let source = source.trim_start_matches("key: ");
                    why = Some(format!(
                        "{} doesn't take the key you have ({source}).",
                        place.name
                    ));
                    // A refused variable would win over the new key.
                    place.key_env = None;
                }
            }
        }
        self.ask_for_key(place, why).await
    }

    /// Asks until the service takes one; ork keeps it.
    async fn ask_for_key(&mut self, place: &mut Place, why: Option<String>) -> Asked<()> {
        let mut help = vec![
            "ork keeps it in a file that only you can read, and sends it nowhere else.".into(),
        ];
        if place.openrouter {
            help.push("You make one at https://openrouter.ai/settings/keys".to_string());
        }
        help.extend(why);
        let title = format!("The API key for {}?", place.name);
        loop {
            let Some(key) = self.text(&title, &strs(&help), true)? else {
                return Ok(None);
            };
            let said = match key.is_empty() {
                true => "Nothing typed. Esc stops.".to_string(),
                false => match self.try_key(place, Some(&key)).await {
                    Tried::Models(models) => match keys::set(&self.ctx.env, &place.url, &key) {
                        Ok(()) => {
                            place.models = Some(models);
                            self.saved = true;
                            self.ctx
                                .say(&format!("✓ key: {} takes it; kept by ork", place.name));
                            return Ok(Some(()));
                        }
                        Err(err) => format!("{err:#}"),
                    },
                    Tried::Refused => format!("{} doesn't take that key. Try again:", place.name),
                    Tried::No(why) => format!("{}: {why}. Try again:", place.name),
                },
            };
            help = vec![said];
        }
    }

    /// OpenRouter lists its models to anyone, so there the key itself is asked about.
    async fn try_key(&self, place: &Place, key: Option<&str>) -> Tried {
        if place.openrouter {
            let Some(key) = key else {
                return Tried::Refused;
            };
            let url = format!("{}/key", openrouter::base_url(&self.ctx.env));
            match get(&url, Some(key), ASK).await {
                Ok((401 | 403, _)) => return Tried::Refused,
                Ok(_) => {}
                Err(why) => return Tried::No(why),
            }
        }
        list(&place.url, key, ASK).await
    }

    // --- the model ------------------------------------------------------------------------------

    /// One of the service's models, tried: it can call a tool. With its window, when the service says it.
    async fn choose_model(&mut self, place: &Place) -> Asked<(String, Option<u32>)> {
        let models = place.models.clone().unwrap_or_default();
        let key = config::api_key(&place.server(), &self.ctx.env);
        let candidates = self.candidates(place, &models, key.as_deref()).await;
        if candidates.is_empty() {
            bail!(
                "{} lists no models: load or pull one there first",
                place.url
            );
        }
        let rows: Vec<Row> = candidates.iter().map(Candidate::row).collect();
        let mut help = vec!["It has to be good at calling tools; ork tries that next.".to_string()];
        if candidates[0].recommended {
            help.push("The first one does most of ork's own work.".to_string());
        }
        loop {
            let Some(choice) =
                self.one("Which model does the work?", &strs(&help), rows.clone())?
            else {
                return Ok(None);
            };
            let id = &candidates[choice].id;
            let window = context_tokens(&models, id);
            let mut role = RoleConfig {
                server: place.name.clone(),
                model: id.clone(),
                ..Default::default()
            };
            if let Some(window) = window {
                role.context_tokens = window;
            }
            self.ctx.say(&match place.openrouter {
                true => format!("trying {id}…"),
                false => format!("trying {id}… (loading it may take a while)"),
            });
            let client = ModelClient::new(
                &place.server(),
                &role,
                key.clone(),
                Duration::from_secs(300),
            )?;
            let check =
                doctor::check_tool_calling(&client, role.temperature, role.reply_tokens()).await;
            if check.ok {
                self.ctx.say(&format!("✓ model: {}", check.detail));
                match self.room(&client, &role, window).await? {
                    None => return Ok(None),
                    Some(Room::Takes(window)) => return Ok(Some((id.clone(), window))),
                    Some(Room::Another) => {
                        help = vec![format!(
                            "{id} keeps too little of a conversation. Another one?"
                        )];
                        continue;
                    }
                }
            }
            let title = format!("{id} didn't call the tool. What now?");
            let said = crate::text::ellipsize(&check.detail.replace('\n', " "), 74);
            let rows = vec![
                Row::new("Pick another model", ""),
                Row::new("Take it all the same", "its jobs will probably fail"),
            ];
            match self.one(&title, &[said.as_str()], rows)? {
                None => return Ok(None),
                Some(1) => return Ok(Some((id.clone(), window))),
                Some(_) => help = vec![format!("{id} didn't call the tool. Another one?")],
            }
        }
    }

    /// Whether the server keeps enough of a conversation for a job. The small try says nothing about it: it
    /// passes with 4,096 tokens, and the first job doesn't. `listed` is what the server's list said.
    async fn room(
        &mut self,
        client: &ModelClient,
        role: &RoleConfig,
        mut listed: Option<u32>,
    ) -> Asked<Room> {
        // A provider's model is as it is.
        if stats::Place::of_url(client.base_url()) != Some(stats::Place::Local) {
            return Ok(Some(Room::Takes(listed)));
        }
        loop {
            let running = client.running_window().await;
            let window = running.map_or(listed, |window| {
                let tokens = u32::try_from(window.tokens).unwrap_or(u32::MAX);
                Some(tokens.min(model::MOST_CONTEXT_TOKENS))
            });
            let Some(tokens) = window.filter(|&tokens| tokens < model::LEAST_CONTEXT_TOKENS) else {
                return Ok(Some(Room::Takes(window)));
            };
            let program = running.map_or(model::Program::Other, |window| window.program);
            let title = format!("It keeps only {tokens} tokens of a conversation. What now?");
            let need = format!(
                "A job needs {}. With less, its requests are refused or cut short.",
                model::LEAST_CONTEXT_TOKENS
            );
            let rows = vec![
                Row::new("I've changed it, look again", ""),
                Row::new("Pick another model", ""),
                Row::new("Take it all the same", "its jobs will probably fail"),
            ];
            match self.one(&title, &[need.as_str(), program.how()], rows)? {
                None => return Ok(None),
                Some(1) => return Ok(Some(Room::Another)),
                Some(2) => return Ok(Some(Room::Takes(window))),
                // Loaded again, with the new setting.
                Some(_) => {
                    self.ctx.say(&format!(
                        "trying {}… (loading it may take a while)",
                        role.model
                    ));
                    let check =
                        doctor::check_tool_calling(client, role.temperature, role.reply_tokens())
                            .await;
                    let mark = if check.ok { "✓" } else { "✗" };
                    self.ctx.say(&format!("{mark} model: {}", check.detail));
                    if let Ok(models) = client.list_models_raw().await {
                        listed = context_tokens(&models, client.model());
                    }
                }
            }
        }
    }

    /// The models to choose from: the recommended one first, then by strength, then by name. Those that say
    /// they can't call tools are left out.
    async fn candidates(
        &self,
        place: &Place,
        models: &[Value],
        key: Option<&str>,
    ) -> Vec<Candidate> {
        let mut config = OrkConfig::default();
        let mut catalog = Catalog::default();
        if place.openrouter {
            let server = ServerConfig {
                url: openrouter::DEFAULT_URL.into(),
                ..Default::default()
            };
            config.servers.insert("openrouter".into(), server);
            let any = role_on_openrouter(RECOMMENDED);
            config.roles.insert(DEFAULT_ROLE.into(), any);
            let env = self.ctx.env.clone();
            let env = env.with(OPENROUTER_KEY, key.unwrap_or_default());
            catalog = Catalog::load(&env, &config, false).await.catalog;
        }
        let mut candidates: Vec<Candidate> = models
            .iter()
            .filter(|entry| {
                let can = entry["supported_parameters"].as_array();
                can.is_none_or(|can| can.iter().any(|one| one == "tools"))
            })
            .filter_map(|entry| entry["id"].as_str())
            .map(|id| {
                let facts = catalog.facts(&config, &role_on_openrouter(id));
                Candidate {
                    id: id.to_string(),
                    recommended: place.openrouter && id == RECOMMENDED,
                    price: facts.price.filter(|_| place.openrouter),
                    strength: facts.strength.filter(|_| place.openrouter),
                    window: model::reported_context_limit(models, id),
                }
            })
            .collect();
        candidates.sort_by(|a, b| {
            let strength = |c: &Candidate| c.strength.unwrap_or(-1.0);
            b.recommended
                .cmp(&a.recommended)
                .then(strength(b).total_cmp(&strength(a)))
                .then_with(|| a.id.cmp(&b.id))
        });
        candidates
    }

    /// A role under another name (`wanted`, or the next free one like it), wherever the file names it. The new name.
    fn rename_role(&mut self, role: &str, wanted: &str) -> String {
        let Some(roles) = self.file["roles"].as_object_mut() else {
            return wanted.to_string();
        };
        // Made anew, so that each stays where it was in the file.
        let before = std::mem::take(roles);
        let name = free_name(wanted, |name| name != role && before.contains_key(name));
        let renamed = |key: String| if key == role { name.clone() } else { key };
        *roles = before
            .into_iter()
            .map(|(key, value)| (renamed(key), value))
            .collect();
        let rename = |named: &mut Value| {
            if named == role {
                *named = json!(name);
            }
        };
        let others = roles.values_mut();
        others
            .filter_map(|other| other.get_mut("escalate_to"))
            .for_each(rename);
        let pool = self.file.pointer_mut("/routing/pool");
        let pool = pool.and_then(Value::as_array_mut);
        pool.into_iter().flatten().for_each(rename);
        name
    }

    /// The role and its server, in the file as it will be. A role that's there is replaced: what else it had
    /// (thinking, a price) was about the model before.
    fn set_role(&mut self, role: &str, place: &Place, model: &str, window: Option<u32>) {
        let server = &mut self.file["servers"][&place.name];
        server["url"] = json!(place.url);
        match &place.key_env {
            Some(var) => server["key_env"] = json!(var),
            None => {
                if let Some(server) = server.as_object_mut() {
                    server.remove("key_env");
                }
            }
        }
        let mut entry = json!({ "server": place.name, "model": model });
        if let Some(window) = window {
            entry["context_tokens"] = json!(window);
        }
        self.file["roles"][role] = entry;
    }

    /// Writes the user's file, the one before beside it.
    fn save(&mut self) -> anyhow::Result<()> {
        let problems = serde_json::from_value::<OrkConfig>(self.file.clone())?.validate();
        if !problems.is_empty() {
            bail!("not written:\n  {}", problems.join("\n  "));
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        if self.path.exists() {
            std::fs::copy(&self.path, self.path.with_file_name("ork.json.ork-backup"))
                .with_context(|| format!("backing up {}", self.path.display()))?;
        }
        let text = serde_json::to_string_pretty(&self.file)? + "\n";
        crate::jobs::write_atomic(&self.path, text.as_bytes())?;
        self.saved = true;
        self.ctx.say(&format!("✓ wrote {}", self.path.display()));
        Ok(())
    }

    // --- the repo -------------------------------------------------------------------------------

    /// What ork may run in the repo. Written only when it isn't what ork finds by itself anyway.
    fn commands(&mut self, root: &Path) -> Asked<()> {
        // A yes was for the commands as they were.
        self.may_try = MayTry::Unasked;
        let path = root.join("ork.json");
        let mut file = read(&path)?;
        let found = config::detect_commands(root);
        let listed: Option<Vec<String>> = file["allow_commands"].as_array().map(|list| {
            let list = list.iter().filter_map(Value::as_str);
            list.map(String::from).collect()
        });
        if found.is_empty() && listed.is_none() {
            return self.test_command(&path, file);
        }
        let mut commands = listed.clone().unwrap_or_else(|| found.clone());
        // What only the repo's file says. The question cuts a long line at the terminal's edge and shows eight at a time, so
        // these are printed too: all of them, and all of each.
        let theirs = |command: &String| !found.contains(command) && !self.typed.contains(command);
        let from_file: Vec<&String> = commands.iter().filter(|command| theirs(command)).collect();
        if !from_file.is_empty() {
            self.ctx.say(&format!(
                "besides what ork finds by itself, this repo's ork.json allows {} more:",
                from_file.len()
            ));
            for command in &from_file {
                self.ctx.say(&format!("  {}", shown(command)));
            }
        }
        let mut rows: Vec<Row> = commands
            .iter()
            .map(|command| {
                let note = if theirs(command) {
                    "from its ork.json"
                } else {
                    ""
                };
                Row::new(shown(command), note).ticked(true)
            })
            .collect();
        for command in &found {
            if !commands.contains(command) {
                commands.push(command.clone());
                rows.push(Row::new(shown(command), "found in this repo"));
            }
        }
        rows.push(Row::new("Another one", "you type it"));
        let help = [
            "The model may run these, and checks are made of them. Each stands for",
            "everything that starts with it.",
        ];
        let Some(ticked) = self.many("What may ork run in this repo?", &help, rows)? else {
            return Ok(None);
        };
        let mut chosen: Vec<String> = ticked
            .iter()
            .filter_map(|&i| commands.get(i).cloned())
            .collect();
        let mut help =
            vec!["For example: npm test. Without a shell: no && and no pipes.".to_string()];
        while ticked.contains(&commands.len()) {
            let Some(typed) =
                self.text("Which command? (Enter alone: no more)", &strs(&help), false)?
            else {
                return Ok(None);
            };
            if typed.is_empty() {
                break;
            }
            help = match init::check_command(&typed) {
                Ok(()) => {
                    chosen.push(typed.clone());
                    self.typed.push(typed.clone());
                    vec![format!("{typed}: added. Another one?")]
                }
                Err(err) => vec![format!("{err:#}")],
            };
        }
        if chosen == *listed.as_ref().unwrap_or(&found) {
            self.ctx.say(&format!("✓ commands: {}", or_none(&chosen)));
            return Ok(Some(()));
        }
        file["allow_commands"] = json!(chosen);
        init::write_repo_config(&path, &file)?;
        self.saved = true;
        self.ctx.say(&format!(
            "✓ commands: {} (in {})",
            or_none(&chosen),
            path.display()
        ));
        Ok(Some(()))
    }

    /// A repo whose build files say nothing to ork: one question works for every build tool.
    fn test_command(&mut self, path: &Path, mut file: Value) -> Asked<()> {
        let mut help = vec![
            "ork found nothing in this repo that says it. A job is judged by it.".to_string(),
            "For example: make test. Without a shell: no && and no pipes.".to_string(),
        ];
        loop {
            let title = "Which command runs your tests? (Enter alone: none)";
            let Some(typed) = self.text(title, &strs(&help), false)? else {
                return Ok(None);
            };
            if typed.is_empty() {
                self.ctx.say("– commands: none, so jobs can only read here (ork init --allow \"make test\" adds one)");
                return Ok(Some(()));
            }
            if let Err(err) = init::check_command(&typed) {
                help = vec![format!("{err:#}")];
                continue;
            }
            file["allow_commands"] = json!([typed]);
            self.typed.push(typed.clone());
            init::write_repo_config(path, &file)?;
            self.saved = true;
            self.ctx
                .say(&format!("✓ commands: {typed} (in {})", path.display()));
            return Ok(Some(()));
        }
    }

    /// Asks before anything of the repo's runs, and shows all of it: its `ork.json` may bring commands for `worktree.setup`,
    /// and its tests are its own too. Whoever only looks at someone's project hasn't said yes to that. `in_trial`: it's the
    /// sandbox's own trial that wants to know. The answer is in `self.may_try`.
    fn ask_to_try(
        &mut self,
        root: &Path,
        config: &OrkConfig,
        tests: &[String],
        in_trial: bool,
    ) -> Asked<()> {
        let mode = match in_trial {
            true => SandboxMode::Native,
            false => config.sandbox.mode,
        };
        let (first, place) = match mode {
            SandboxMode::Off => ("as you", "as you"),
            SandboxMode::Native => ("as you", "in the sandbox"),
            SandboxMode::Docker => ("in a container", "in a container"),
        };
        let again = match in_trial {
            true => ", and as you if it fails there",
            false => "",
        };
        // Printed, not in the question: that cuts a line at the terminal's edge, and what's cut may be what matters. What ork
        // says about a command comes before it, so nothing in the command can pass for it.
        self.ctx
            .say("in a fresh copy of your last commit, ork would run");
        // An image is a program too, and the repo's `ork.json` may name any.
        if let (SandboxMode::Docker, Some(image)) = (mode, &config.sandbox.image) {
            self.ctx.say(&format!("  a container of {}", shown(image)));
        }
        for command in &config.worktree.setup {
            self.ctx.say(&format!(
                "  {first} (from worktree.setup): {}",
                shown(command)
            ));
        }
        for test in tests {
            self.ctx.say(&format!("  {place}{again}: {}", shown(test)));
        }
        if let Some(build) = build_of(root, tests) {
            self.ctx.say(&format!(
                "  {place}, only when a test fails without it: {}",
                shown(&build)
            ));
        }
        let help = [
            "Jobs are judged by your tests. They may take minutes.",
            "This is the project's own code: in one you don't trust, not now.",
        ];
        let now = Row::new("Run them now", "all of the commands above");
        let later = Row::new("Not now", "the first job does it, or ork doctor --try");
        // What only the repo's `ork.json` names needs a closer look: then it's not the answer that Enter gives.
        let known = trial::detected(root, config, &self.ctx.env);
        let theirs = |test: &String| !known.contains(test) && !self.typed.contains(test);
        let careful = !config.worktree.setup.is_empty() || tests.iter().any(theirs);
        let rows = if careful {
            vec![later, now]
        } else {
            vec![now, later]
        };
        let Some(choice) = self.one("Run your tests now?", &help, rows)? else {
            return Ok(None);
        };
        self.may_try = match (choice == 0) != careful {
            true => MayTry::Yes(mode),
            false => MayTry::Later,
        };
        Ok(Some(()))
    }

    /// Do the project's tests pass in a job's folder, as jobs are run from now on (src/ready.rs)? Said at once, not by the
    /// first job. The sandbox's question may have found out already.
    async fn tests(&mut self, root: &Path) -> Asked<()> {
        let mut config = config::load(root, &self.ctx.env)?.config;
        let tests = trial::checks_of(root, &config, &self.ctx.env);
        if tests.is_empty() || matches!(ready::state(root, &config), ready::Ready::Yes(_)) {
            return Ok(Some(()));
        }
        let mode = config.sandbox.mode;
        let asked = [MayTry::Later, MayTry::Yes(mode)].contains(&self.may_try);
        if !asked && self.ask_to_try(root, &config, &tests, false)?.is_none() {
            return Ok(None);
        }
        if self.may_try == MayTry::Later {
            self.ctx
                .say("– tests: not tried in a job's folder yet (ork doctor --try)");
            return Ok(Some(()));
        }
        let build = build_of(root, &tests);
        // They said yes to that one too.
        let allowed = config.allow_commands.clone();
        config.allow_commands.extend(build);
        let env = &self.ctx.env;
        self.ctx.say(&format!(
            "trying {} in a fresh copy of your last commit, as a job gets it ...",
            tests.join(", ")
        ));
        let tried = trial::try_here(root, &config, env, &tests, &self.ctx.cancel).await;
        if self.ctx.cancel.is_cancelled() {
            return Ok(None);
        }
        let tried = match tried {
            Ok(tried) => tried,
            Err(err) => {
                self.ctx.say(&format!("✗ they couldn't be tried: {err:#}"));
                return Ok(Some(()));
            }
        };
        for here in tried {
            let test = &here.result.cmd;
            if let Some(build) = &here.after {
                self.ctx.say(&format!(
                    "– {test} passes there only once {build} has run: what it builds isn't in git."
                ));
                self.ctx.say(&format!(
                    "  Give orders both checks, in this order: {build}, {test}"
                ));
                if !allowed.contains(build) {
                    init::allow(self.ctx, std::slice::from_ref(build))?;
                }
                continue;
            }
            let noted = ready::Tried::new(&config, &here.result);
            let few = noted.a_few_red();
            ready::note(root, noted)?;
            if here.result.exit == 0 {
                self.ctx.say(&format!("✓ {test} passes there"));
                continue;
            }
            if let Some(few) = few {
                self.ctx.say(&format!(
                    "✓ {test} runs there. {few} tests fail on the code as it is, so give orders a check that runs less than all of them"
                ));
                continue;
            }
            self.ctx.say(&format!(
                "✗ {test} fails there, so a job's check would too. It said:"
            ));
            self.quote(&here.result.tail);
            self.ctx
                .say("  what it needs first can go into worktree.setup (docs/cli.md)");
        }
        Ok(Some(()))
    }

    /// Where code that a model wrote may run in this repo. The sandbox is only turned on when the project's own tests
    /// pass in it: some need a setting first, and a first job that fails for that says nothing good about either.
    /// One that's on already is left alone, unless that's what they came for (`again`).
    async fn sandbox(&mut self, root: &Path, again: bool) -> Asked<()> {
        let env = &self.ctx.env;
        let config = config::load(root, env)?.config;
        let now = config.sandbox.mode;
        // A container keeps more out than what's asked about here.
        if now == SandboxMode::Docker || now != SandboxMode::Off && !again {
            self.ctx.say(&format!(
                "✓ sandbox: {} (ork init --sandbox MODE changes it)",
                now.as_str()
            ));
            return Ok(Some(()));
        }
        let native = SandboxConfig {
            mode: SandboxMode::Native,
            ..config.sandbox.clone()
        };
        let docker = "ork init --sandbox docker --image IMAGE runs them in a container instead";
        if let Err(why) = crate::sandbox::check(&native, env) {
            self.ctx.say(&format!("sandbox: {}. {why:#}", now.as_str()));
            self.ctx.say(&format!("  {docker}"));
            if now == SandboxMode::Off {
                return Ok(Some(()));
            }
            let rows = vec![
                Row::new("Leave it on", "no job starts until it can run"),
                Row::new("Turn it off", "a model's code can do whatever you can"),
            ];
            let Some(choice) =
                self.one("The sandbox is on, but can't run. What now?", &[], rows)?
            else {
                return Ok(None);
            };
            if choice == 1 {
                init::write_sandbox(self.ctx, "off", None)?;
                self.saved = true;
            }
            return Ok(Some(()));
        }
        let checks = trial::checks_of(root, &config, env);
        let mut help =
            vec!["Your tests call what a model changed, so its code runs here.".to_string()];
        if !checks.is_empty() {
            help.push("Before the sandbox is on, ork can try your own tests in it.".into());
        }
        let rows = vec![
            Row::new(
                "In a sandbox",
                match cfg!(windows) {
                    true => "it writes only in its own copy of the repo; it can read your files",
                    false => {
                        "it writes only in its own copy of the repo, and can't read your files"
                    }
                },
            ),
            Row::new("As you", "it can do whatever you can"),
        ];
        let Some(choice) = self.one("Where may a model's code run?", &strs(&help), rows)? else {
            return Ok(None);
        };
        if choice == 1 {
            if now != SandboxMode::Off {
                init::write_sandbox(self.ctx, "off", None)?;
                self.saved = true;
            }
            self.ctx.say("✓ sandbox: off");
            return Ok(Some(()));
        }
        // Not all of it runs in the sandbox: `worktree.setup` doesn't, and neither does a test's second try.
        if !checks.is_empty() && self.ask_to_try(root, &config, &checks, true)?.is_none() {
            return Ok(None);
        }
        // Without a test there's nothing to try, and the setup's commands alone show nothing.
        let tried = if checks.is_empty() || self.may_try == MayTry::Later {
            Ok(Vec::new())
        } else {
            self.ctx.say(&format!("trying {} ...", checks.join(", ")));
            let (env, cancel) = (&self.ctx.env, &self.ctx.cancel);
            trial::try_out(root, &config, env, &checks, cancel).await
        };
        if self.ctx.cancel.is_cancelled() {
            return Ok(None);
        }
        let tried = match tried {
            Ok(tried) => tried,
            Err(err) => {
                self.ctx.say(&format!("✗ it couldn't be tried: {err:#}"));
                self.ctx
                    .say(&format!("sandbox: {}, as before", now.as_str()));
                return Ok(Some(()));
            }
        };
        let mut refused = false;
        for (check, trial) in checks.iter().zip(&tried) {
            match trial {
                Trial::Works => self.ctx.say(&format!("✓ {check} passes in the sandbox")),
                // Why, and what helps, is said by the next step (`tests`).
                Trial::FailsAnyway(_) => self.ctx.say(&format!(
                    "– {check} fails in a fresh copy of your last commit, sandbox or not"
                )),
                Trial::Refused(said) => {
                    refused = true;
                    self.ctx.say(&format!(
                        "✗ {check} passes, but not in the sandbox. It said:"
                    ));
                    self.quote(said);
                }
            }
        }
        if refused {
            let passed = |trial: &Trial| matches!(trial, Trial::Refused(_));
            // They pass as you, and that's how jobs go on.
            if now == SandboxMode::Off
                && let Some(refused) = tried.iter().find(|trial| passed(trial))
            {
                self.passed_there(root, &checks, &tried, refused)?;
            }
            self.ctx
                .say(&format!("sandbox: {}, as before", now.as_str()));
            self.ctx.say(
                "  sandbox.read and sandbox.write in your own ork.json open more folders to it (docs/cli.md)",
            );
            self.ctx.say(&format!("  {docker}"));
            return Ok(Some(()));
        }
        init::write_sandbox(self.ctx, "native", None)?;
        self.saved = true;
        self.passed_there(root, &checks, &tried, &Trial::Works)?;
        let proven = checks.is_empty() || tried.contains(&Trial::Works);
        self.ctx.say(&format!(
            "✓ sandbox: on{} (ork init --sandbox off turns it off)",
            if proven {
                ""
            } else {
                ", though no test could show that it fits"
            }
        ));
        Ok(Some(()))
    }

    /// What the sandbox's trial showed about jobs as they are run now: a check that came out as `good` passes there.
    fn passed_there(
        &self,
        root: &Path,
        checks: &[String],
        tried: &[Trial],
        good: &Trial,
    ) -> anyhow::Result<()> {
        let config = config::load(root, &self.ctx.env)?.config;
        for (check, _) in checks.iter().zip(tried).filter(|(_, trial)| *trial == good) {
            let result = CheckResult {
                cmd: check.clone(),
                exit: 0,
                seconds: 0.0,
                tail: String::new(),
            };
            ready::note(root, ready::Tried::new(&config, &result))?;
        }
        Ok(())
    }

    /// The end of what a program said, without what a terminal would act on.
    fn quote(&self, said: &str) {
        for line in crate::checks::last_lines(said, 12).lines() {
            self.ctx.say(&format!("    {}", crate::text::clean(line)));
        }
    }

    /// Registers `ork mcp` with each agent, writes the rules, installs the skill (`ork init --agent`).
    async fn agents(&mut self, root: &Path) -> Asked<()> {
        let targets = skill::targets(&self.ctx.env, &self.ctx.cwd, Scope::User, Some(root))?;
        let rows = targets.iter().map(|target| {
            let ready = agents::registered(target.agent, &self.ctx.env, root) == Some(true);
            let note = match (ready, target.found) {
                (true, _) => "knows ork already",
                (false, true) => "on this machine",
                (false, false) => "",
            };
            Row::new(picker::label(target.agent), note).ticked(target.found)
        });
        let rows = rows.collect();
        let help = [
            "ork gives each its tools and a skill, and writes a few lines about",
            "handing over work into the rules file it reads in this repo.",
        ];
        let Some(ticked) = self.many("Which agents do you use?", &help, rows)? else {
            return Ok(None);
        };
        let picked: Vec<Agent> = ticked.iter().map(|&i| targets[i].agent).collect();
        if !picked.is_empty() {
            init::setup_agents(self.ctx, &picked, root).await?;
            self.saved = true;
        }
        Ok(Some(()))
    }

    // --- the questions --------------------------------------------------------------------------

    fn one(&mut self, title: &str, help: &[&str], rows: Vec<Row>) -> Asked<usize> {
        match self.put(title, help, Kind::One(rows))? {
            Some(Answer::One(row)) => Ok(Some(row)),
            None => Ok(None),
            other => bail!("not an answer to {title:?}: {other:?}"),
        }
    }

    fn many(&mut self, title: &str, help: &[&str], rows: Vec<Row>) -> Asked<Vec<usize>> {
        match self.put(title, help, Kind::Many(rows))? {
            Some(Answer::Many(rows)) => Ok(Some(rows)),
            None => Ok(None),
            other => bail!("not an answer to {title:?}: {other:?}"),
        }
    }

    fn text(&mut self, title: &str, help: &[&str], secret: bool) -> Asked<String> {
        match self.put(title, help, Kind::Text { secret })? {
            Some(Answer::Text(text)) => Ok(Some(text)),
            None => Ok(None),
            // Not what came: it may be a key.
            Some(_) => bail!("not an answer to {title:?}"),
        }
    }

    fn put(&mut self, title: &str, help: &[&str], kind: Kind) -> Asked<Answer> {
        // What a server or a file said may be in it: nothing of that reaches the terminal raw.
        let clean = |text: &str| crate::text::clean(text).to_string();
        let kind = match kind {
            Kind::One(rows) => {
                Kind::One(rows.into_iter().map(|row| clean_row(row, clean)).collect())
            }
            Kind::Many(rows) => {
                Kind::Many(rows.into_iter().map(|row| clean_row(row, clean)).collect())
            }
            text => text,
        };
        self.asker.ask(Question {
            title: clean(title),
            help: help.iter().map(|line| clean(line)).collect(),
            kind,
        })
    }
}

fn strs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

fn clean_row(row: Row, clean: impl Fn(&str) -> String) -> Row {
    Row {
        name: clean(&row.name),
        note: clean(&row.note),
        ticked: row.ticked,
    }
}

struct Candidate {
    id: String,
    recommended: bool,
    price: Option<f64>,
    strength: Option<f64>,
    window: Option<u64>,
}

impl Candidate {
    fn row(&self) -> Row {
        let mut note = Vec::new();
        if self.recommended {
            note.push("recommended".to_string());
        }
        match self.price {
            Some(0.0) => note.push("free".to_string()),
            Some(price) => note.push(format!("~{}/job", money(price))),
            None => {}
        }
        if let Some(strength) = self.strength {
            note.push(format!("strength {strength:.0}"));
        }
        if let Some(window) = self.window.filter(|_| !self.recommended) {
            note.push(format!("reads {} tokens", format_tokens(window)));
        }
        Row::new(&self.id, note.join(" · "))
    }
}

fn role_on_openrouter(model: &str) -> RoleConfig {
    RoleConfig {
        server: "openrouter".into(),
        model: model.into(),
        ..Default::default()
    }
}

/// The JSON in the file, or `{}` without one. Never `{}` for one that doesn't parse: it would be written
/// over.
fn read(path: &Path) -> anyhow::Result<Value> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let file: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("{} isn't JSON; mend it first", path.display()))?;
    match file.is_object() {
        true => Ok(file),
        false => bail!("{} isn't a JSON object; mend it first", path.display()),
    }
}

/// `gpu-box:8080` → `http://gpu-box:8080/v1`: `http` for an address in the network, `https` for a service.
pub fn full_address(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    let full = if typed.contains("://") {
        typed.to_string()
    } else {
        let guess = format!("http://{typed}");
        match crate::stats::Place::of_url(&guess) {
            Some(crate::stats::Place::Cloud) => format!("https://{typed}"),
            _ => guess,
        }
    };
    match reqwest::Url::parse(&full) {
        Ok(url) if url.path() == "/" => format!("{}/v1", full.trim_end_matches('/')),
        _ => full,
    }
}

/// `deepseek/deepseek-v4.1-flash-1214` → `deepseek-v4-1-flash-1214`.
pub fn role_name(model: &str) -> String {
    let last = model.rsplit('/').next().unwrap_or(model);
    let last = last.split(':').next().unwrap_or(last).to_ascii_lowercase();
    let words = last.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    match words.join("-") {
        name if name.is_empty() => "model".to_string(),
        // Not a role's name: it means that ork picks one. OpenRouter has a model called that.
        name if name == crate::routing::AUTO => format!("{name}-model"),
        name => name,
    }
}

/// Whether `name` is a key or a whole value anywhere in `value`.
fn mentions(value: &Value, name: &str) -> bool {
    match value {
        Value::String(text) => text == name,
        Value::Array(items) => items.iter().any(|item| mentions(item, name)),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| key == name || mentions(value, name)),
        _ => false,
    }
}

fn free_name(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut names = (2..).map(|n| format!("{wanted}-{n}"));
    match taken(wanted) {
        true => names.find(|name| !taken(name)).unwrap_or_default(),
        false => wanted.to_string(),
    }
}

/// The project's build, unless it's one of its `tests`.
fn build_of(root: &Path, tests: &[String]) -> Option<String> {
    config::build_command(root).filter(|build| !tests.contains(build))
}

fn or_none(commands: &[String]) -> String {
    match commands.is_empty() {
        true => "none".to_string(),
        false => {
            let shown: Vec<String> = commands.iter().map(|command| shown(command)).collect();
            shown.join(", ")
        }
    }
}

/// What the server's list says a model takes, as a role's `context_tokens`.
fn context_tokens(models: &[Value], id: &str) -> Option<u32> {
    let limit = model::reported_context_limit(models, id)?;
    let limit = u32::try_from(limit).unwrap_or(u32::MAX);
    Some(limit.min(model::MOST_CONTEXT_TOKENS))
}

/// What came of looking at how much a model keeps.
enum Room {
    /// It's taken, with this as its `context_tokens` when the server said.
    Takes(Option<u32>),
    Another,
}

/// The models at `url`.
async fn list(url: &str, key: Option<&str>, timeout: Duration) -> Tried {
    let url = format!("{}/models", url.trim_end_matches('/'));
    match get(&url, key, timeout).await {
        Ok((401 | 403, _)) => Tried::Refused,
        Ok((200..=299, body)) => match serde_json::from_str::<Value>(&body) {
            Ok(body) if body["data"].is_array() => {
                Tried::Models(body["data"].as_array().cloned().unwrap_or_default())
            }
            _ => Tried::No("answers, but not with a list of models".to_string()),
        },
        Ok((status, _)) => Tried::No(format!("answers {status}")),
        Err(why) => Tried::No(why),
    }
}

async fn get(url: &str, key: Option<&str>, timeout: Duration) -> Result<(u16, String), String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|err| err.to_string())?;
    let mut request = client.get(url);
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let reply = request.send().await.map_err(|err| match err {
        err if err.is_timeout() => format!("no answer in {} s", timeout.as_secs_f32()),
        err if err.is_builder() => "that isn't an address, or not a key".to_string(),
        _ => "nothing answers there".to_string(),
    })?;
    let status = reply.status().as_u16();
    let body = reply.text().await.map_err(|err| err.to_string())?;
    Ok((status, body))
}
