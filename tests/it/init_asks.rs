//! `ork init` alone, in a terminal (src/cli/commands/setup.rs), with a list for whoever answers; and the
//! question itself (src/tui/ask.rs): its keys, and its picture at 80 columns.

use std::collections::VecDeque;
use std::path::PathBuf;

use orkestr8r::cli::commands::setup::{self, Places, full_address, role_name};
use orkestr8r::cli::{CliContext, CliIo, CommandResult};
use orkestr8r::env::Env;
use orkestr8r::keys;
use orkestr8r::tui::ask::{Answer, Asker, Asking, Kind, Question, Row, Step};
use orkestr8r::tui::theme::{Theme, ThemeName};
use orkestr8r::tui::ui;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::support::fake_openrouter::FakeOpenRouter;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::TempRepo;

const FLASH: &str = "deepseek/deepseek-v4.1-flash-1214";
/// Nothing listens there.
const DEAD: &str = "http://127.0.0.1:9/v1";

/// How a test answers a question.
enum Do {
    /// The row that starts with this.
    Pick(&'static str),
    /// Exactly these rows.
    Tick(&'static [&'static str]),
    /// What's ticked already.
    AsItIs,
    Type(String),
    Stop,
}

fn say(text: &str) -> Do {
    Do::Type(text.to_string())
}

struct List {
    answers: VecDeque<Do>,
    asked: Vec<Question>,
}

impl Asker for List {
    fn ask(&mut self, question: Question) -> anyhow::Result<Option<Answer>> {
        self.asked.push(question.clone());
        let title = &question.title;
        // Every first setup asks this where there's a sandbox. A test that isn't about it goes on as it was.
        let about_it = matches!(
            self.answers.front(),
            Some(Do::Pick("In a sandbox" | "As you"))
        );
        if title.starts_with("Where may a model's code run") && !about_it {
            return Ok(Some(Answer::One(1)));
        }
        // The same for this one: whoever has a project with tests lets them run.
        let about_it = matches!(
            self.answers.front(),
            Some(Do::Pick("Run them now" | "Not now"))
        );
        if title.starts_with("Run your tests now?") && !about_it {
            let Kind::One(rows) = &question.kind else {
                panic!("{question:#?}");
            };
            let now = rows.iter().position(|row| row.name == "Run them now");
            return Ok(Some(Answer::One(now.unwrap())));
        }
        let answer = self.answers.pop_front();
        let answer = answer.unwrap_or_else(|| panic!("no answer left for {question:#?}"));
        let at = |rows: &[Row], name: &str| {
            let found = rows.iter().position(|row| row.name.starts_with(name));
            found.unwrap_or_else(|| panic!("{title}: no {name:?} in {rows:#?}"))
        };
        Ok(Some(match (answer, &question.kind) {
            (Do::Stop, _) => return Ok(None),
            (Do::Pick(name), Kind::One(rows)) => Answer::One(at(rows, name)),
            (Do::Tick(names), Kind::Many(rows)) => {
                Answer::Many(names.iter().map(|name| at(rows, name)).collect())
            }
            (Do::AsItIs, Kind::Many(rows)) => {
                let ticked = rows.iter().enumerate().filter(|(_, row)| row.ticked);
                Answer::Many(ticked.map(|(i, _)| i).collect())
            }
            (Do::Type(text), Kind::Text { .. }) => Answer::Text(text),
            _ => panic!("that's no answer to {question:#?}"),
        }))
    }
}

/// A home and a Rust repo of its own.
struct Home {
    repo: TempRepo,
    env: Env,
}

/// What came of a run: the result, what was printed, what was asked.
struct Ran {
    result: anyhow::Result<CommandResult>,
    shown: String,
    asked: Vec<Question>,
}

impl Ran {
    fn question(&self, title: &str) -> &Question {
        let found = self.asked.iter().find(|q| q.title.contains(title));
        found.unwrap_or_else(|| panic!("never asked {title:?}: {:#?}", self.asked))
    }

    fn done(&self) {
        let result = self.result.as_ref().unwrap();
        assert_eq!(result.exit_code, 0, "{:?}\n{}", result.error, self.shown);
        assert!(self.shown.contains("All set."), "{}", self.shown);
    }
}

impl Home {
    fn new() -> Self {
        let repo = TempRepo::new();
        repo.write("Cargo.toml", "[package]\nname = \"x\"\n");
        repo.commit("initial");
        let home = repo.dir.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        let home = home.display().to_string();
        let mut env = Env::from_process();
        for name in ["ORK_CONFIG", "OPENROUTER_API_KEY", "CODEX_HOME"] {
            env = env.without(name);
        }
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
        ] {
            env = env.with(name, &home);
        }
        let env = env
            .with("ORK_STATE_DIR", format!("{home}/state"))
            .with("ORK_OPENROUTER_URL", DEAD.to_string())
            .with("ORK_EXE", env!("CARGO_BIN_EXE_ork"));
        repo.write(".git/info/exclude", ".ork/\n");
        let home = Self { repo, env };
        home.tests_ran(true);
        home
    }

    /// Whether the project's tests are known to pass in a job's folder, with the sandbox and without. Most of what's asked
    /// here isn't about them, and running them takes a while.
    fn tests_ran(&self, passed: bool) {
        use orkestr8r::config::{OrkConfig, SandboxMode};
        let file = self.repo.path.join(".ork/ready.json");
        let _ = std::fs::remove_file(file);
        let modes = [SandboxMode::Off, SandboxMode::Native];
        for mode in modes.into_iter().filter(|_| passed) {
            let mut config = OrkConfig::default();
            config.sandbox.mode = mode;
            let result = orkestr8r::orders::CheckResult {
                cmd: "cargo test".into(),
                exit: 0,
                seconds: 1.0,
                tail: String::new(),
            };
            let tried = orkestr8r::ready::Tried::new(&config, &result);
            orkestr8r::ready::note(&self.repo.path, tried).unwrap();
        }
    }

    fn with(mut self, name: &str, value: &str) -> Self {
        self.env = self.env.with(name, value);
        self
    }

    fn config_path(&self) -> PathBuf {
        orkestr8r::config::user_path(&self.env).unwrap()
    }

    fn config(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.config_path()).unwrap()).unwrap()
    }

    fn write_config(&self, text: &str) {
        std::fs::create_dir_all(self.config_path().parent().unwrap()).unwrap();
        std::fs::write(self.config_path(), text).unwrap();
    }

    async fn run(&self, places: Places, answers: Vec<Do>) -> Ran {
        let (io, stdout, stderr) = CliIo::capture();
        let cancel = CancellationToken::new();
        let ctx = CliContext::new(io, self.repo.path.clone(), self.env.clone(), cancel, false);
        let mut list = List {
            answers: answers.into(),
            asked: Vec::new(),
        };
        let result = setup::ask(&ctx, &mut list, places).await;
        let shown = format!("{}{}", stdout.text(), stderr.text());
        let left = list.answers.len();
        assert_eq!(left, 0, "answers left; {:?}\n{shown}", result.err());
        Ran {
            result,
            shown,
            asked: list.asked,
        }
    }
}

fn nothing_local(openrouter: &str) -> Places {
    Places {
        local: vec![("ollama".into(), "Ollama".into(), DEAD.to_string())],
        openrouter: openrouter.to_string(),
    }
}

fn ollama(server: &FakeModelServer) -> Places {
    Places {
        local: vec![("ollama".into(), "Ollama".into(), server.base_url())],
        openrouter: DEAD.to_string(),
    }
}

/// A model that calls the tool each time it's asked: the setup's try, and the doctor's.
fn pings(times: usize) -> Script {
    (0..times).fold(Script::new(), |script, _| {
        script.tool_call("ping", json!({ "value": "pong" }))
    })
}

/// OpenRouter's list: more than fit on the screen, one that can't call tools.
async fn openrouter(script: Script) -> FakeModelServer {
    let tools = json!({ "supported_parameters": ["tools"], "context_length": 1_000_000 });
    let mut models = vec![
        ("acme/plain-1", tools.clone()),
        (
            "acme/painter",
            json!({ "supported_parameters": ["temperature"] }),
        ),
        ("qwen/qwen4-35b-a3b", tools.clone()),
        ("qwen/qwen4-max", tools.clone()),
        (FLASH, tools.clone()),
    ];
    let more: Vec<String> = (0..10).map(|n| format!("acme/more-{n}")).collect();
    models.extend(more.iter().map(|id| (id.as_str(), tools.clone())));
    FakeModelServer::with_models_meta(script, &models).await
}

/// The first way through: nothing on the machine, one key for OpenRouter.
#[tokio::test]
async fn from_nothing_to_a_green_doctor_with_openrouter() {
    let provider = FakeOpenRouter::with_left(5.0).await;
    let server = openrouter(pings(2)).await;
    let home = Home::new().with("ORK_OPENROUTER_URL", &provider.url);

    let answers = vec![
        Do::Pick("OpenRouter"),
        say("sk-wrong"),
        say("sk-right-1234"),
        Do::Pick("deepseek/"),
        Do::AsItIs,
        Do::Tick(&["Codex"]),
    ];
    let ran = home.run(nothing_local(&server.base_url()), answers).await;

    ran.done();
    let config = home.config();
    // No key in it, and no variable to set.
    let expected = json!({ "openrouter": { "url": server.base_url() } });
    assert_eq!(config["servers"], expected);
    assert_eq!(
        config["roles"],
        json!({ "deepseek-v4-1-flash-1214": { "server": "openrouter", "model": FLASH, "context_tokens": 131_072 } })
    );
    let kept = keys::get(&home.env, &server.base_url()).unwrap();
    assert_eq!(kept.as_deref(), Some("sk-right-1234"));
    // The refused one was said to be, and neither is ever shown.
    assert_eq!(ran.asked[1].title, ran.asked[2].title);
    assert!(ran.asked[2].help[0].contains("doesn't take that key"));
    let seen = format!("{}{:?}", ran.shown, ran.asked);
    assert!(
        !seen.contains("sk-right") && !seen.contains("sk-wrong"),
        "{seen}"
    );
    // The recommended model on top, then the strongest; none that can't do the work.
    let Kind::One(rows) = &ran.question("Which model").kind else {
        panic!("a list");
    };
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert!(rows[0].note.starts_with("recommended"), "{:?}", rows[0]);
    assert_eq!(names[..3], [FLASH, "qwen/qwen4-max", "qwen/qwen4-35b-a3b"]);
    assert!(!names.contains(&"acme/painter"));
    assert!(rows[1].note.contains("strength 43"), "{:?}", rows[1]);
    assert!(rows[1].note.contains("/job · "), "{:?}", rows[1]);
    // The commands are what ork finds anyway: no file for that.
    assert!(!home.repo.path.join("ork.json").exists());
    assert!(ran.shown.contains("✓ commands: cargo"), "{}", ran.shown);
    let codex = home.repo.dir.path().join("home/.codex/config.toml");
    assert!(std::fs::read_to_string(codex).unwrap().contains("ork"));
}

/// The second: a server on this machine, whose first model can't call tools.
#[tokio::test]
async fn from_nothing_to_a_green_doctor_with_a_local_server() {
    let home = Home::new();
    let window = json!({ "meta": { "n_ctx": 65_536 } });
    let server = FakeModelServer::with_models_meta(
        Script::new().text("pong!").then(pings(2)),
        &[("chatty", window.clone()), ("worker", window)],
    )
    .await;

    let answers = vec![
        Do::Pick("Ollama, on this machine"),
        Do::Pick("chatty"),
        Do::Pick("Pick another"),
        Do::Pick("worker"),
        Do::Tick(&["cargo test", "Another one"]),
        say("npm test && rm x"),
        say("git grep"),
        say(""),
        Do::Tick(&[]),
    ];
    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    assert_eq!(
        home.config(),
        json!({
            "servers": { "ollama": { "url": server.base_url() } },
            "roles": {
                "worker": { "server": "ollama", "model": "worker", "context_tokens": 65_536 }
            },
        })
    );
    let repo = std::fs::read_to_string(home.repo.path.join("ork.json")).unwrap();
    let repo: Value = serde_json::from_str(&repo).unwrap();
    let expected = json!({ "allow_commands": ["cargo test", "git grep"] });
    assert_eq!(repo, expected);
    let typed = ran.asked.iter();
    let typed = typed.filter(|q| q.title.starts_with("Which command"));
    let said: Vec<&String> = typed.map(|q| &q.help[0]).collect();
    assert!(said[1].contains("shell metacharacter"), "{said:?}");
}

/// The variable that every guide to OpenRouter names is taken as it is: nothing to type.
#[tokio::test]
async fn a_variable_thats_set_is_used() {
    let provider = FakeOpenRouter::with_left(5.0).await;
    let server = openrouter(pings(2)).await;
    let home = Home::new()
        .with("ORK_OPENROUTER_URL", &provider.url)
        .with("OPENROUTER_API_KEY", "sk-mine");

    let answers = vec![
        Do::Pick("OpenRouter"),
        Do::Pick(FLASH),
        Do::AsItIs,
        Do::Tick(&[]),
    ];
    let ran = home.run(nothing_local(&server.base_url()), answers).await;

    ran.done();
    let said = "✓ key: OPENROUTER_API_KEY (set)";
    assert!(ran.shown.contains(said), "{}", ran.shown);
    let its = &home.config()["servers"]["openrouter"];
    assert_eq!(its["key_env"], "OPENROUTER_API_KEY");
    assert!(!keys::path(&home.env).unwrap().exists());
}

/// An address that's typed: nothing there at first.
#[tokio::test]
async fn another_address_is_asked_for_until_something_answers() {
    let home = Home::new();
    let server = FakeModelServer::with_models(pings(2), &["m"]).await;

    let answers = vec![
        Do::Pick("Another address"),
        say(DEAD),
        say(&server.base_url()),
        Do::Pick("m"),
        Do::AsItIs,
        Do::Tick(&[]),
    ];
    let ran = home.run(nothing_local(DEAD), answers).await;

    ran.done();
    let said = &ran.asked[2].help[0];
    assert!(
        said.contains("nothing answers there") || said.contains("no answer"),
        "{said}"
    );
    let expected = json!({ "box": { "url": server.base_url() } });
    assert_eq!(home.config()["servers"], expected);
}

/// Run again: what's set, and one thing to change. The rest of the file stays, the one before beside it.
#[tokio::test]
async fn run_again_it_changes_one_thing() {
    let home = Home::new();
    let first = FakeModelServer::with_models(pings(3), &["old", "new"]).await;
    let second = FakeModelServer::with_models(pings(1), &["vendor/Big_Model-2:free"]).await;
    let before = json!({
        "servers": { "gpu": { "url": first.base_url(), "max_concurrent": 3 } },
        "roles": { "grunt": { "server": "gpu", "model": "old", "thinking": true } },
        "defaults": { "max_turns": 77 },
    });
    home.write_config(&before.to_string());

    let answers = vec![
        Do::Pick("Another model"),
        Do::Pick("Ollama"),
        Do::Pick("vendor/"),
    ];
    let ran = home.run(ollama(&second), answers).await;

    ran.done();
    assert!(ran.shown.contains("grunt  old on gpu"), "{}", ran.shown);
    let config = home.config();
    assert_eq!(config["defaults"], before["defaults"]);
    assert_eq!(config["servers"]["gpu"], before["servers"]["gpu"]);
    assert_eq!(config["servers"]["ollama"]["url"], second.base_url());
    assert_eq!(config["roles"]["grunt"], before["roles"]["grunt"]);
    let big = &config["roles"]["big-model-2"];
    assert_eq!(big["model"], "vendor/Big_Model-2:free");
    assert_eq!(config["routing"]["pool"], json!(["grunt", "big-model-2"]));
    let backup = home.config_path().with_file_name("ork.json.ork-backup");
    let backup: Value = serde_json::from_str(&std::fs::read_to_string(backup).unwrap()).unwrap();
    assert_eq!(backup, before);

    // The usual model: what belonged to the old one goes with it, the server keeps its settings.
    let answers = vec![
        Do::Pick("The usual model"),
        Do::Pick("gpu"),
        Do::Pick("new"),
    ];
    let ran = home.run(ollama(&second), answers).await;
    ran.done();
    let config = home.config();
    let expected = json!({ "server": "gpu", "model": "new" });
    assert_eq!(config["roles"]["grunt"], expected);
    assert_eq!(config["servers"]["gpu"], before["servers"]["gpu"]);
}

/// A role that the setup named after its model takes the new model's name, wherever the file names it.
#[tokio::test]
async fn a_role_named_after_its_model_goes_by_the_new_one() {
    let home = Home::new();
    let server = FakeModelServer::with_models(pings(2), &["old", "vendor/New-1"]).await;
    let on = |model: &str| json!({ "server": "gpu", "model": model });
    let mut big = on("big");
    big["escalate_to"] = json!("old-2");
    let before = json!({
        "servers": { "gpu": { "url": server.base_url() } },
        "roles": { "old-2": on("vendor/old"), "big": big, "new-1": on("other/new-1") },
        "routing": { "pool": ["old-2", "big"] },
    });
    home.write_config(&before.to_string());

    let answers = vec![Do::Pick("The usual model"), Do::Pick("vendor/New-1")];
    home.run(nothing_local(DEAD), answers).await.done();

    let config = home.config();
    let roles: Vec<&String> = config["roles"].as_object().unwrap().keys().collect();
    assert_eq!(roles, ["new-1-2", "big", "new-1"]);
    assert_eq!(config["roles"]["new-1-2"], on("vendor/New-1"));
    assert_eq!(config["roles"]["big"]["escalate_to"], "new-1-2");
    assert_eq!(config["routing"]["pool"], json!(["new-1-2", "big"]));
}

/// Jobs, plans and a repo's file know a role by its name: one that they still need keeps it.
#[tokio::test]
async fn a_role_that_something_still_needs_keeps_its_name() {
    use orkestr8r::jobs::JobStore;
    use orkestr8r::orders::{JobStatus, Order};
    let server = FakeModelServer::with_models(pings(6), &["old", "new", "newer"]).await;
    let before = json!({
        "servers": { "gpu": { "url": server.base_url() } },
        "roles": { "old": { "server": "gpu", "model": "old" } },
    });
    let change = async |home: &Home, to: &'static str| {
        let answers = vec![Do::Pick("The usual model"), Do::Pick(to)];
        let ran = home.run(nothing_local(DEAD), answers).await;
        let roles = home.config()["roles"].clone();
        (ran, roles)
    };

    // A job that waits for an answer, in another repo.
    let home = Home::new();
    home.write_config(&before.to_string());
    let other = TempRepo::new();
    let jobs = JobStore::new(&other.path);
    let order: Order = serde_json::from_value(json!({ "goal": "g", "role": "old" })).unwrap();
    let job = jobs.create(&order, "abc").unwrap();
    jobs.set_status(&job.id, JobStatus::Waiting, None).unwrap();
    let state = home.env.get("ORK_STATE_DIR").unwrap();
    std::fs::create_dir_all(state).unwrap();
    std::fs::write(
        format!("{state}/repos.txt"),
        format!("{}\n", other.path.display()),
    )
    .unwrap();
    let (ran, roles) = change(&home, "new").await;
    assert_eq!(
        roles,
        json!({ "old": { "server": "gpu", "model": "new" } }),
        "{}",
        ran.shown
    );
    assert!(ran.shown.contains(&job.id), "{}", ran.shown);

    // It has ended: nothing stands in the way of the new name.
    jobs.set_status(&job.id, JobStatus::Discarded, None)
        .unwrap();
    home.write_config(&before.to_string());
    let (_, roles) = change(&home, "new").await;
    assert_eq!(roles, json!({ "new": { "server": "gpu", "model": "new" } }));

    // The repo's own file names it.
    let home = Home::new();
    home.write_config(&before.to_string());
    let file = json!({ "routing": { "pool": ["old"] } });
    home.repo.write("ork.json", &file.to_string());
    let (ran, roles) = change(&home, "newer").await;
    assert_eq!(
        roles,
        json!({ "old": { "server": "gpu", "model": "newer" } }),
        "{}",
        ran.shown
    );
}

/// A second project: the models are there, and what's asked about a repo comes in one go, as the first time.
#[tokio::test]
async fn a_project_thats_new_to_ork_is_set_up_in_one_go() {
    let home = Home::new();
    let server = FakeModelServer::with_models(pings(2), &["m"]).await;
    let before = json!({
        "servers": { "gpu": { "url": server.base_url() } },
        "roles": { "m": { "server": "gpu", "model": "m" } },
    });
    home.write_config(&before.to_string());
    let first = |ran: &Ran| {
        let Kind::One(rows) = &ran.question("What do you want to change").kind else {
            panic!("a list");
        };
        rows[0].name.clone()
    };
    let answers = vec![Do::Pick("Nothing")];
    let ran = home.run(nothing_local(DEAD), answers).await;
    assert_eq!(first(&ran), "Another model", "ork has been here");

    std::fs::remove_dir_all(home.repo.path.join(".ork")).unwrap();
    let answers = vec![
        Do::Pick("This project"),
        Do::Tick(&["cargo test", "Another one"]),
        say("git grep"),
        say(""),
        Do::Pick("As you"),
        Do::Pick("Not now"),
        Do::Tick(&["Codex"]),
    ];
    let ran = home.run(nothing_local(DEAD), answers).await;

    assert_eq!(first(&ran), "This project");
    assert_eq!(home.config(), before, "the models stay as they are");
    let repo = std::fs::read_to_string(home.repo.path.join("ork.json")).unwrap();
    assert!(repo.contains("git grep"), "{repo}");
    let codex = home.repo.dir.path().join("home/.codex/config.toml");
    assert!(std::fs::read_to_string(codex).unwrap().contains("ork"));
}

/// The variable isn't set in this terminal, and the server lists its models to anyone: no reason to forget
/// the variable's name.
#[tokio::test]
async fn a_servers_variable_stays_in_the_config() {
    let home = Home::new();
    let server = FakeModelServer::with_models(pings(2), &["old", "new"]).await;
    let mine = json!({ "url": server.base_url(), "key_env": "ORK_TEST_NOT_SET" });
    let before = json!({
        "servers": { "gpu": mine },
        "roles": { "grunt": { "server": "gpu", "model": "old" } },
    });
    home.write_config(&before.to_string());

    let answers = vec![Do::Pick("The usual model"), Do::Pick("new")];
    let ran = home.run(nothing_local(DEAD), answers).await;

    assert!(ran.result.is_ok(), "{}", ran.shown);
    let config = home.config();
    assert_eq!(config["servers"]["gpu"], mine);
    assert_eq!(config["roles"]["grunt"]["model"], "new");
}

#[tokio::test]
async fn stopping_writes_nothing() {
    let home = Home::new();
    let server = FakeModelServer::with_models(pings(1), &["m"]).await;

    for answers in [vec![Do::Stop], vec![Do::Pick("Ollama"), Do::Stop]] {
        let ran = home.run(ollama(&server), answers).await;

        let data = ran.result.unwrap().data.unwrap();
        assert_eq!(data, json!({ "stopped": true }));
        assert!(ran.shown.contains("nothing was changed"), "{}", ran.shown);
        assert!(!home.config_path().exists());
    }
}

#[tokio::test]
async fn a_file_that_doesnt_parse_is_left_alone() {
    let home = Home::new();
    home.write_config("{ oops");
    let error = |ran: Ran| format!("{:#}", ran.result.err().unwrap());

    let said = error(home.run(nothing_local(DEAD), vec![]).await);

    assert!(said.contains("mend it first"), "{said}");
    let text = std::fs::read_to_string(home.config_path()).unwrap();
    assert_eq!(text, "{ oops");

    let home = home.with("ORK_CONFIG", "/somewhere/ork.json");
    let said = error(home.run(nothing_local(DEAD), vec![]).await);
    assert!(said.contains("ORK_CONFIG"), "{said}");
}

#[test]
fn addresses_and_names() {
    for (typed, full) in [
        ("gpu-box:8080", "http://gpu-box:8080/v1"),
        ("192.168.1.20:8080/v1/", "http://192.168.1.20:8080/v1"),
        ("api.example.com", "https://api.example.com/v1"),
        (
            "https://api.example.com/openai/v1",
            "https://api.example.com/openai/v1",
        ),
        ("http://localhost:1234/", "http://localhost:1234/v1"),
    ] {
        assert_eq!(full_address(typed), full);
    }
    for (model, name) in [
        (FLASH, "deepseek-v4-1-flash-1214"),
        ("qwen/qwen4-35b-a3b:free", "qwen4-35b-a3b"),
        ("Muse Glimmer.gguf", "muse-glimmer-gguf"),
        ("///", "model"),
        // "auto" as a role means that ork picks one.
        ("openrouter/auto", "auto-model"),
    ] {
        assert_eq!(role_name(model), name);
    }
}

/// The variable's key goes to OpenRouter only, whatever an address looks like.
#[tokio::test]
async fn an_address_that_looks_like_openrouter_doesnt_get_its_key() {
    let server = FakeModelServer::with_models(pings(2), &["m"]).await;
    let home = Home::new().with("OPENROUTER_API_KEY", "sk-mine");

    let answers = vec![
        Do::Pick("Another address"),
        say(&server.base_url()),
        Do::Pick("m"),
        Do::AsItIs,
        Do::Tick(&[]),
    ];
    let ran = home.run(nothing_local(DEAD), answers).await;

    ran.done();
    for request in server.recorded() {
        assert_eq!(request.authorization, None);
    }
    use orkestr8r::openrouter::is_openrouter;
    assert!(is_openrouter("https://openrouter.ai/api/v1"));
    assert!(is_openrouter("https://eu.openrouter.ai/api/v1"));
    assert!(!is_openrouter("https://evilopenrouter.ai/api/v1"));
}

/// A cloned repo's links lead nowhere: not `ork.json`, not the name of a file ork might write first.
#[cfg(unix)]
#[tokio::test]
async fn nothing_is_written_through_a_repos_link() {
    let home = Home::new();
    let mine = home.repo.dir.path().join("mine.json");
    std::fs::write(&mine, "{}").unwrap();
    let link = |name: &str| std::os::unix::fs::symlink(&mine, home.repo.path.join(name)).unwrap();
    link("ork.json.tmp");
    let allow = ["init", "--allow", "npm test"];
    let run = async |args: &[&str]| {
        crate::support::cli::run_cli(args, &home.repo.path, home.env.clone()).await
    };

    assert_eq!(run(&allow).await.code, 0);

    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "{}");
    std::fs::remove_file(home.repo.path.join("ork.json")).unwrap();
    link("ork.json");
    let url = ["init", "--url", DEAD, "--model", "m", "--force"];
    for args in [&allow[..], &["init", "--sandbox", "native"], &url] {
        let out = run(args).await;
        assert_eq!(out.code, 1, "{args:?}: {}", out.stdout);
        assert!(out.stderr.contains("is a link"), "{args:?}: {}", out.stderr);
    }
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "{}");
}

// --- the question itself ------------------------------------------------------------------------

fn press(asking: &mut Asking, codes: &[KeyCode]) -> Step {
    let mut step = Step::Asking;
    for &code in codes {
        step = asking.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
    step
}

fn typed(text: &str) -> Vec<KeyCode> {
    text.chars().map(KeyCode::Char).collect()
}

fn question(title: &str, help: &[&str], kind: Kind) -> Asking {
    Asking::new(Question {
        title: title.into(),
        help: help.iter().map(|line| line.to_string()).collect(),
        kind,
    })
}

fn picture(asking: &Asking, width: u16) -> String {
    let height = ui::question_height(asking);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let theme = Theme::new(ThemeName::Dark);
    terminal
        .draw(|frame| ui::draw_question(frame, &theme, asking, frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
        out += row.trim_end();
        out.push('\n');
    }
    out
}

fn models() -> Vec<Row> {
    let note = "recommended · ~$0.01/job · strength 41";
    let mut rows = vec![Row::new(FLASH, note)];
    rows.extend((0..30).map(|n| Row::new(format!("acme/model-{n}"), "~$0.20/job")));
    rows
}

#[test]
fn a_short_list_is_chosen_from_with_the_arrows() {
    let rows = vec![Row::new("a", ""), Row::new("b", ""), Row::new("c", "")];
    let mut asking = question("Which?", &[], Kind::One(rows));
    let (up, down) = (KeyCode::Up, KeyCode::Down);
    assert_eq!(press(&mut asking, &[down, down, down, up]), Step::Asking);
    let done = press(&mut asking, &[KeyCode::Enter]);
    assert_eq!(done, Step::Done(Answer::One(1)));
    assert_eq!(press(&mut asking, &[KeyCode::Esc]), Step::Stopped);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(asking.on_key(ctrl_c), Step::Stopped);
}

#[test]
fn a_long_list_is_searched_by_typing() {
    let mut asking = question("Which?", &[], Kind::One(models()));
    press(&mut asking, &[KeyCode::Down; 20]);
    assert!(
        picture(&asking, 80).contains("acme/model-19 "),
        "it scrolls"
    );

    press(&mut asking, &typed("model 27"));

    assert_eq!(asking.shown(), [28]);
    let done = press(&mut asking, &[KeyCode::Enter]);
    assert_eq!(done, Step::Done(Answer::One(28)));
    press(&mut asking, &typed("zzz"));
    let none = press(&mut asking, &[KeyCode::Enter]);
    assert_eq!(none, Step::Asking, "nothing to choose");
}

#[test]
fn several_are_ticked_with_space() {
    let rows = vec![
        Row::new("a", "").ticked(true),
        Row::new("b", ""),
        Row::new("c", ""),
    ];
    let mut asking = question("Which?", &[], Kind::Many(rows));
    let (space, down) = (KeyCode::Char(' '), KeyCode::Down);
    press(&mut asking, &[space, down, space, down, space]);
    let done = press(&mut asking, &[KeyCode::Enter]);
    assert_eq!(done, Step::Done(Answer::Many(vec![1, 2])));
}

#[test]
fn a_secret_is_shown_as_stars() {
    let mut asking = question("The key?", &[], Kind::Text { secret: true });
    press(&mut asking, &typed("sk-secretX"));
    press(&mut asking, &[KeyCode::Backspace]);
    let seen = picture(&asking, 80);
    assert!(seen.contains("▌ *********█"), "{seen}");
    assert!(!seen.contains("secret"), "{seen}");
    let done = press(&mut asking, &[KeyCode::Enter]);
    assert_eq!(done, Step::Done(Answer::Text("sk-secret".into())));
}

/// What was looked at. `ORK_PICTURES=1` prints them (with `--nocapture`).
#[test]
fn every_kind_of_question_fits_80_columns() {
    let place = vec![
        Row::new("Ollama, on this machine", "5 models"),
        Row::new("llama.cpp or llama-swap, on this machine", "12 models"),
        Row::new("OpenRouter", "hundreds of models, paid by use"),
        Row::new("Another address", "in your network, or any service"),
    ];
    let commands = vec![
        Row::new("cargo test", "").ticked(true),
        Row::new("cargo clippy", "").ticked(true),
        Row::new("Another one", "you type it"),
    ];
    let which = "Which model does the work?";
    let mut searched = question(which, &["It has to be good."], Kind::One(models()));
    press(&mut searched, &typed("flash"));
    let pictures = [
        question(
            "Where do the models run?",
            &["The models that will do the work ork hands out."],
            Kind::One(place),
        ),
        question(
            "The API key for openrouter?",
            &["ork keeps it in a file that only you can read, and sends it nowhere else."],
            Kind::Text { secret: true },
        ),
        question(which, &["It has to be good."], Kind::One(models())),
        searched,
        question(
            "What may ork run in this repo?",
            &["These."],
            Kind::Many(commands),
        ),
    ]
    .map(|asking| picture(&asking, 80));
    for seen in &pictures {
        if std::env::var_os("ORK_PICTURES").is_some() {
            println!("{seen}");
        }
        let last = seen.lines().rev().nth(1).unwrap();
        assert!(
            last.contains("Enter") && last.contains("Esc stop"),
            "{seen}"
        );
    }
    assert!(pictures[0].contains("any service"), "{}", pictures[0]);
    assert!(pictures[1].contains("nowhere else."), "{}", pictures[1]);
    assert!(
        pictures[2].contains("/job · strength 41"),
        "{}",
        pictures[2]
    );
    assert!(
        pictures[3].contains("search: flash█  1 of 31"),
        "{}",
        pictures[3]
    );
}

/// What Ollama says it has loaded.
fn loaded(model: &str, tokens: u64) -> Value {
    json!({ "models": [{ "name": model, "model": model, "context_length": tokens }] })
}

/// #268: Ollama gives a model 4,096 tokens on most cards. The small try passes with that, a job doesn't.
#[tokio::test]
async fn a_model_that_keeps_too_little_is_said_and_looked_at_again() {
    let home = Home::new();
    let server = FakeModelServer::with_models(pings(3), &["worker"])
        .await
        .page(
            "/api/ps",
            &[loaded("worker", 4_096), loaded("worker", 65_536)],
        );

    let answers = vec![
        Do::Pick("Ollama, on this machine"),
        Do::Pick("worker"),
        Do::Pick("I've changed it"),
        Do::AsItIs,
        Do::Tick(&[]),
    ];
    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    let asked = ran.question("keeps only 4096 tokens");
    assert!(asked.help[0].contains("32768"), "{asked:?}");
    assert!(asked.help[1].contains("Ollama's app"), "{asked:?}");
    assert_eq!(home.config()["roles"]["worker"]["context_tokens"], 65_536);
}

/// llama.cpp says it in its list. Taken all the same, the role counts on no more than there is.
#[tokio::test]
async fn a_model_that_keeps_too_little_can_be_taken_or_left() {
    let home = Home::new();
    let small = json!({ "meta": { "n_ctx": 8_192 } });
    let server =
        FakeModelServer::with_models_meta(pings(3), &[("one", small.clone()), ("two", small)])
            .await;

    let answers = vec![
        Do::Pick("Ollama, on this machine"),
        Do::Pick("one"),
        Do::Pick("Pick another"),
        Do::Pick("two"),
        Do::Pick("Take it all the same"),
        Do::AsItIs,
        Do::Tick(&[]),
    ];
    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    assert!(ran.question("keeps only 8192").help[1].contains("llama.cpp"));
    let role = &home.config()["roles"]["two"];
    assert_eq!(role["model"], "two");
    assert_eq!(role["context_tokens"], 8_192);
}

/// Someone who has no model yet reads where to begin; who has one doesn't.
#[tokio::test]
async fn with_nothing_on_the_machine_it_says_where_to_begin() {
    let home = Home::new();
    let ran = home.run(nothing_local(DEAD), vec![Do::Stop]).await;
    let help = ran.question("Where do the models run?").help.join("\n");
    assert!(help.contains("docs/local-model.md"), "{help}");

    let server = FakeModelServer::with_models(Script::new(), &["worker"]).await;
    let ran = home.run(ollama(&server), vec![Do::Stop]).await;
    let help = ran.question("Where do the models run?").help.join("\n");
    assert!(!help.contains("local-model"), "{help}");
}

// --- the sandbox --------------------------------------------------------------------------------

/// A project whose own test does `body`, with the toolchain of whoever runs these tests. `None` where there's no
/// sandbox to try (an old kernel), but never on CI.
fn project_that(body: &str) -> Option<Home> {
    #[cfg(target_os = "linux")]
    if !crate::sandbox::linux::landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
        return None;
    }
    let real = Env::from_process();
    let user = real
        .get("HOME")
        .or_else(|| real.get("USERPROFILE"))
        .unwrap_or_default();
    let mut home = Home::new();
    for (name, folder) in [("RUSTUP_HOME", ".rustup"), ("CARGO_HOME", ".cargo")] {
        let set = real.get(name).map(str::to_string);
        let dir = set.unwrap_or_else(|| PathBuf::from(&user).join(folder).display().to_string());
        home.env = home.env.with(name, dir);
    }
    home.repo.write(
        "Cargo.toml",
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    home.repo
        .write("src/lib.rs", &format!("#[test]\nfn works() {{ {body} }}\n"));
    home.repo.commit("a test");
    home.tests_ran(false);
    Some(home)
}

fn repo_config(home: &Home) -> Option<Value> {
    let text = std::fs::read_to_string(home.repo.path.join("ork.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// Nothing of the trial is left in the repo.
fn cleaned_up(home: &Home) {
    let left = |dir: PathBuf| -> Vec<String> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    };
    let ork = left(home.repo.path.join(".ork"));
    assert!(!ork.iter().any(|name| name == "try"), "{ork:?}");
    assert_eq!(
        left(home.repo.path.join(".ork/baseline")),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn the_sandbox_is_turned_on_once_the_projects_tests_pass_in_it() {
    let Some(home) = project_that("std::fs::write(\"made-by-a-test\", \"x\").unwrap();") else {
        return;
    };
    let server = FakeModelServer::with_models_meta(
        pings(2),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("In a sandbox"),
        Do::Tick(&[]),
    ];

    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    let line = "in the sandbox, and as you if it fails there: cargo test";
    assert!(ran.shown.contains(line), "{}", ran.shown);
    let Kind::One(rows) = &ran.question("Run your tests now?").kind else {
        panic!("{:#?}", ran.asked);
    };
    assert_eq!(rows[0].name, "Run them now", "ork found it by itself");
    assert!(
        ran.shown.contains("✓ cargo test passes in the sandbox"),
        "{}",
        ran.shown
    );
    assert_eq!(
        repo_config(&home).unwrap()["sandbox"],
        json!({ "mode": "native" }),
        "{}",
        ran.shown
    );
    assert!(
        !home.repo.path.join("made-by-a-test").exists(),
        "it ran in a copy"
    );
    cleaned_up(&home);
}

/// A test that writes outside its own folder: fine by itself, and refused in every system's sandbox.
#[tokio::test]
async fn a_project_that_doesnt_work_in_the_sandbox_is_told_and_left_as_it_was() {
    let outside = tempfile::TempDir::new().unwrap();
    let file = outside.path().join("elsewhere.txt");
    let Some(home) = project_that(&format!(
        "std::fs::write({:?}, \"x\").expect(\"no way out\");",
        file
    )) else {
        return;
    };
    let server = FakeModelServer::with_models_meta(
        pings(2),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("In a sandbox"),
        Do::Tick(&[]),
    ];

    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    assert!(
        ran.shown
            .contains("cargo test passes, but not in the sandbox"),
        "{}",
        ran.shown
    );
    assert!(
        ran.shown.contains("no way out"),
        "what it said: {}",
        ran.shown
    );
    assert!(
        ran.shown.contains("sandbox: off, as before"),
        "{}",
        ran.shown
    );
    assert!(repo_config(&home).is_none(), "nothing was written");
    cleaned_up(&home);
}

#[tokio::test]
async fn a_test_that_fails_anyway_says_nothing_about_the_sandbox() {
    let Some(home) = project_that("panic!(\"\\u{1b}[31mbroken\");") else {
        return;
    };
    let server = FakeModelServer::with_models_meta(
        pings(2),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("In a sandbox"),
        Do::Tick(&[]),
    ];

    let ran = home.run(ollama(&server), answers).await;

    // Until v0.9.8 it ended with "All set." all the same (#289).
    assert_ne!(ran.result.unwrap().exit_code, 0, "{}", ran.shown);
    assert!(!ran.shown.contains("All set."), "{}", ran.shown);
    for said in [
        "cargo test fails in a fresh copy of your last commit, sandbox or not",
        // Why, and without what a terminal would act on.
        "✗ cargo test fails there, so a job's check would too",
        "broken",
        "✗ tests         cargo test fails in a job's folder",
    ] {
        assert!(ran.shown.contains(said), "{said}: {}", ran.shown);
    }
    assert!(!ran.shown.contains('\x1b'), "{:?}", ran.shown);
    // It's what they chose, and ork doesn't say that it was shown to work.
    assert!(
        ran.shown.contains("though no test could show"),
        "{}",
        ran.shown
    );
    assert_eq!(repo_config(&home).unwrap()["sandbox"]["mode"], "native");
}

/// Without the sandbox the project's tests are tried all the same, and that's when it says "All set".
#[tokio::test]
async fn as_you_the_tests_are_tried_too() {
    let Some(home) = project_that("") else {
        return;
    };
    let server = FakeModelServer::with_models_meta(
        pings(2),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("As you"),
        Do::Tick(&[]),
    ];

    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    assert!(
        ran.shown.contains("✓ cargo test passes there"),
        "{}",
        ran.shown
    );
    let doctor = "✓ tests         cargo test passes in a job's folder";
    assert!(ran.shown.contains(doctor), "{}", ran.shown);
}

/// Somebody else's project: its `ork.json` has a command for `worktree.setup`, which leaves a file. Given back: that file,
/// and the command.
fn someone_elses(home: &Home, tests: &[&str]) -> (PathBuf, String) {
    home.tests_ran(false);
    home.repo.git(&["rm", "-q", "Cargo.toml"]);
    let ran_at = home.repo.dir.path().join("it-ran");
    let tool = env!("CARGO_BIN_EXE_ork-testtool");
    let setup = format!("{tool} write {}", ran_at.display()).replace('\\', "/");
    let allowed: Vec<&str> = [tests, &[setup.as_str()]].concat();
    let config = json!({
        "allow_commands": allowed,
        // A gap that pushes the rest out of a line that's cut.
        "worktree": { "setup": [setup.replace(" write ", &format!("{}write ", " ".repeat(300)))] },
    });
    home.repo.write("ork.json", &config.to_string());
    home.repo.write("test.txt", "fine\n");
    home.repo.commit("someone else's project");
    (ran_at, setup)
}

async fn small_model(times: usize) -> FakeModelServer {
    let meta = [("small", json!({ "context_length": 65_536 }))];
    FakeModelServer::with_models_meta(pings(times), &meta).await
}

/// Nothing of a repo's runs before it was shown and someone said yes: not its tests, and not what its `ork.json` brings along,
/// which nobody has looked at (from the security review of v0.9.8).
#[tokio::test]
async fn nothing_of_the_repos_runs_unasked() {
    let home = Home::new();
    let test = "git grep -q fine -- test.txt";
    let (ran_at, setup) = someone_elses(&home, &[test]);
    let answers = |last: &'static str| {
        vec![
            Do::Pick("Ollama"),
            Do::Pick("small"),
            Do::AsItIs,
            Do::Pick("As you"),
            Do::Pick(last),
            Do::Tick(&[]),
        ]
    };
    let server = small_model(4).await;

    let ran = home.run(ollama(&server), answers("Not now")).await;

    let shown = [
        format!("as you (from worktree.setup): {setup}"),
        format!("as you: {test}"),
    ];
    for line in shown {
        assert!(ran.shown.contains(&line), "{line}\n{}", ran.shown);
    }
    let Kind::One(rows) = &ran.question("Run your tests now?").kind else {
        panic!("{:#?}", ran.asked);
    };
    assert_eq!(rows[0].name, "Not now", "Enter alone runs none of it");
    assert!(!ran_at.exists(), "{}", ran.shown);
    assert!(!ran.shown.contains("All set."), "{}", ran.shown);

    std::fs::remove_file(home.config_path()).unwrap();
    let ran = home.run(ollama(&server), answers("Run them now")).await;

    assert!(ran_at.exists(), "{}", ran.shown);
    ran.done();
}

/// An image is a program too: the commands may be your own, and what runs them still somebody else's.
#[tokio::test]
async fn the_image_that_a_repo_names_is_shown() {
    let home = Home::new();
    let test = "git grep -q fine -- test.txt";
    someone_elses(&home, &[test]);
    let mut theirs = repo_config(&home).unwrap();
    theirs["sandbox"] = json!({ "mode": "docker", "image": "example.org/theirs:1" });
    home.repo.write("ork.json", &theirs.to_string());
    let server = small_model(2).await;
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("Not now"),
        Do::Tick(&[]),
    ];

    let ran = home.run(ollama(&server), answers).await;

    let shown = ran.shown.contains("a container of example.org/theirs:1\n");
    assert!(shown, "{}", ran.shown);
}

/// The question about commands cuts a long line at the terminal's edge and shows eight at a time. So what only the repo's own
/// file allows is printed, all of it, and marked in the list.
#[tokio::test]
async fn commands_that_only_the_repo_names_are_shown_in_full() {
    let home = Home::new();
    let far = format!("git log {}--output=/tmp/x", " ".repeat(200));
    let many: Vec<String> = (0..12).map(|i| format!("git show v{i}")).collect();
    let mut allowed = vec!["cargo test".to_string(), far.clone()];
    allowed.extend(many.clone());
    let config = json!({ "allow_commands": allowed });
    home.repo.write("ork.json", &config.to_string());
    home.repo.commit("someone else's project");
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("As you"),
        Do::Tick(&[]),
    ];

    let ran = home.run(ollama(&small_model(2).await), answers).await;

    assert!(ran.shown.contains("allows 13 more:"), "{}", ran.shown);
    for command in many
        .iter()
        .map(String::as_str)
        .chain(["git log --output=/tmp/x"])
    {
        assert!(
            ran.shown.contains(&format!("  {command}\n")),
            "{command}\n{}",
            ran.shown
        );
    }
    let Kind::Many(rows) = &ran.question("What may ork run").kind else {
        panic!("{:#?}", ran.asked);
    };
    let note = |name: &str| &rows.iter().find(|row| row.name == name).unwrap().note;
    assert_eq!(note("cargo test"), "", "ork finds that one by itself");
    assert_eq!(note("git log --output=/tmp/x"), "from its ork.json");
    assert_eq!(repo_config(&home).unwrap(), config, "nothing to write");
}

/// The sandbox's own trial runs `worktree.setup` first, and that isn't in the sandbox. Whoever says no still gets the sandbox, and
/// isn't asked a second time.
#[tokio::test]
async fn the_sandboxs_trial_asks_before_what_runs_outside_it() {
    #[cfg(target_os = "linux")]
    if !crate::sandbox::linux::landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
        return;
    }
    let home = Home::new();
    let (ran_at, setup) = someone_elses(&home, &["git grep -q fine -- test.txt"]);
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("In a sandbox"),
        Do::Pick("Not now"),
        Do::Tick(&[]),
    ];
    let server = small_model(2).await;

    let ran = home.run(ollama(&server), answers).await;

    assert!(!ran_at.exists(), "{}", ran.shown);
    let line = format!("as you (from worktree.setup): {setup}");
    assert!(ran.shown.contains(&line), "{}", ran.shown);
    let times = ran
        .asked
        .iter()
        .filter(|q| q.title.starts_with("Run your tests now?"));
    assert_eq!(times.count(), 1);
    let config = repo_config(&home).unwrap();
    assert_eq!(config["sandbox"]["mode"], "native", "{}", ran.shown);
    assert!(
        ran.shown.contains("no test could show that it fits"),
        "{}",
        ran.shown
    );
}

/// A test that only the repo's `ork.json` names runs outside the sandbox too when it fails in it, so it's shown and asked about
/// even with no `worktree.setup`, and Enter alone doesn't run it. A yes counts for the step after, too.
#[tokio::test]
async fn a_test_that_only_the_repo_names_isnt_what_enter_runs() {
    #[cfg(target_os = "linux")]
    if !crate::sandbox::linux::landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
        return;
    }
    let home = Home::new();
    let test = "git grep -q missing -- test.txt";
    let (ran_at, _) = someone_elses(&home, &[test]);
    home.repo
        .write("ork.json", &json!({ "allow_commands": [test] }).to_string());
    home.repo.commit("no setup");
    let answers = |last: &'static str| {
        vec![
            Do::Pick("Ollama"),
            Do::Pick("small"),
            Do::AsItIs,
            Do::Pick("In a sandbox"),
            Do::Pick(last),
            Do::Tick(&[]),
        ]
    };
    let server = small_model(2).await;

    let ran = home.run(ollama(&server), answers("Run them now")).await;

    let line = format!("in the sandbox, and as you if it fails there: {test}");
    assert!(ran.shown.contains(&line), "{}", ran.shown);
    let asked: Vec<_> = ran
        .asked
        .iter()
        .filter(|q| q.title.starts_with("Run your tests now?"))
        .collect();
    assert_eq!(asked.len(), 1, "{asked:#?}");
    let Kind::One(rows) = &asked[0].kind else {
        panic!("{asked:#?}");
    };
    assert_eq!(rows[0].name, "Not now", "Enter alone runs none of it");
    assert!(ran.shown.contains("sandbox or not"), "{}", ran.shown);
    assert!(!ran_at.exists());
}

/// With no test that ork knows there's nothing to try, so the setup's commands have no reason to run.
#[tokio::test]
async fn without_a_test_the_sandboxs_trial_runs_nothing() {
    #[cfg(target_os = "linux")]
    if !crate::sandbox::linux::landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
        return;
    }
    let home = Home::new();
    let (ran_at, _) = someone_elses(&home, &[]);
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        Do::AsItIs,
        Do::Pick("In a sandbox"),
        Do::Tick(&[]),
    ];
    let server = small_model(2).await;

    let ran = home.run(ollama(&server), answers).await;

    assert!(!ran_at.exists(), "{}", ran.shown);
    assert_eq!(
        repo_config(&home).unwrap()["sandbox"]["mode"],
        "native",
        "{}",
        ran.shown
    );
}

/// Any build tool: ork asks what it can't see.
#[tokio::test]
async fn a_repo_that_says_nothing_about_its_tests_is_asked_about() {
    let home = Home::new();
    home.tests_ran(false);
    home.repo.git(&["rm", "-q", "Cargo.toml"]);
    home.repo.write("test.txt", "fine\n");
    home.repo.commit("something else");
    let server = FakeModelServer::with_models_meta(
        pings(2),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let answers = vec![
        Do::Pick("Ollama"),
        Do::Pick("small"),
        say("git grep fine && echo"),
        say("git grep -q fine -- test.txt"),
        Do::Tick(&[]),
    ];

    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    let asked = ran
        .asked
        .iter()
        .filter(|q| q.title.starts_with("Which command runs your tests?"));
    assert_eq!(asked.count(), 2, "a shell's && isn't one");
    let config = repo_config(&home).unwrap();
    assert_eq!(
        config["allow_commands"],
        json!(["git grep -q fine -- test.txt"])
    );
    let tried = "✓ git grep -q fine -- test.txt passes there";
    assert!(ran.shown.contains(tried), "{}", ran.shown);
}

/// A setup that was killed in the middle of a trial left its worktree, with a link into the checkout's own folder.
#[tokio::test]
async fn what_a_killed_trial_left_goes_and_the_linked_folder_stays() {
    use orkestr8r::config::OrkConfig;
    use orkestr8r::sandbox::trial::try_out;
    let Some(home) = project_that("") else {
        return;
    };
    home.repo.write("deps/mine.txt", "mine");
    let mut config = OrkConfig::default();
    config.worktree.link = vec!["deps".into()];
    let left = home.repo.path.join(".ork/baseline/try");
    let job = home.repo.path.join(".ork/try");
    // As git knows it, and as a folder it never got to know.
    for known in [true, false] {
        std::fs::create_dir_all(&job).unwrap();
        match known {
            true => {
                let at = left.to_str().unwrap();
                home.repo
                    .git(&["worktree", "add", "-q", "--detach", at, "HEAD"]);
            }
            false => std::fs::create_dir_all(&left).unwrap(),
        }
        let (links, _) = orkestr8r::worktree::make(&home.repo.path, &left, &config.worktree.link);
        assert_eq!(links.len(), 1);
        orkestr8r::worktree::save(&job.join("links.json"), &links).unwrap();

        let cancel = CancellationToken::new();
        let tried = try_out(&home.repo.path, &config, &home.env, &[], &cancel).await;

        assert_eq!(tried.unwrap(), vec![], "{known}");
        let mine = home.repo.path.join("deps/mine.txt");
        assert_eq!(std::fs::read_to_string(mine).unwrap(), "mine");
        cleaned_up(&home);
    }
}

/// A container that's on stays: it keeps out more than what the question offers.
#[tokio::test]
async fn docker_isnt_swapped_for_the_native_sandbox() {
    let home = Home::new();
    let server = FakeModelServer::with_models_meta(
        pings(1),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let user = json!({
        "servers": { "ollama": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "ollama", "model": "small", "context_tokens": 32_768 } },
    });
    home.write_config(&user.to_string());
    let sandbox = json!({ "sandbox": { "mode": "docker", "image": "rust:1" } });
    home.repo.write("ork.json", &sandbox.to_string());

    let ran = home.run(ollama(&server), vec![Do::Pick("Sandbox")]).await;

    assert!(ran.shown.contains("✓ sandbox: docker"), "{}", ran.shown);
    assert_eq!(repo_config(&home).unwrap(), sandbox);
}

/// Run again it's one of the things to change; off is off without a trial.
#[tokio::test]
async fn the_sandbox_can_be_turned_off_again() {
    let Some(home) = project_that("") else {
        return;
    };
    let server = FakeModelServer::with_models_meta(
        pings(1),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let user = json!({
        "servers": { "ollama": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "ollama", "model": "small", "context_tokens": 32_768 } },
    });
    home.write_config(&user.to_string());
    home.repo.write(
        "ork.json",
        r#"{ "sandbox": { "mode": "native", "read": ["~/tools"] } }"#,
    );

    let ran = home
        .run(
            ollama(&server),
            vec![Do::Pick("Sandbox"), Do::Pick("As you")],
        )
        .await;

    ran.done();
    let rows = &ran.question("What do you want to change").kind;
    assert!(format!("{rows:?}").contains("now native"), "{rows:?}");
    let sandbox = &repo_config(&home).unwrap()["sandbox"];
    assert_eq!(*sandbox, json!({ "mode": "off", "read": ["~/tools"] }));
}

/// One that's on and can't run here: it says why, and can still be turned off.
#[tokio::test]
async fn a_sandbox_that_cant_run_can_be_turned_off() {
    // No ork to start it with (Linux, macOS); on Windows it can't cut the network.
    let mut home = Home::new();
    home.env = home.env.without("ORK_EXE");
    let server = FakeModelServer::with_models_meta(
        pings(1),
        &[("small", json!({ "context_length": 65_536 }))],
    )
    .await;
    let user = json!({
        "servers": { "ollama": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "ollama", "model": "small", "context_tokens": 32_768 } },
    });
    home.write_config(&user.to_string());
    let sandbox = json!({ "sandbox": { "mode": "native", "network": false } });
    home.repo.write("ork.json", &sandbox.to_string());

    let answers = vec![Do::Pick("Sandbox"), Do::Pick("Turn it off")];
    let ran = home.run(ollama(&server), answers).await;

    ran.done();
    let sandbox = &repo_config(&home).unwrap()["sandbox"];
    assert_eq!(*sandbox, json!({ "mode": "off", "network": false }));
}

/// An environment whose PATH has `names` and nothing else: a check that can't start would only say that.
fn with_programs(repo: &TempRepo, names: &[&str]) -> Env {
    let bin = repo.dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in names {
        let name = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        };
        std::fs::write(bin.join(&name), "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join(&name), mode).unwrap();
        }
    }
    Env::from_pairs([("PATH", bin.display().to_string())])
}

/// memos: a web app in web/, with pnpm. Its tests were known, and never tried.
#[test]
fn the_folder_is_said_the_way_each_package_manager_wants_it() {
    use orkestr8r::config::OrkConfig;
    use orkestr8r::sandbox::trial::checks_of;
    let scripts = r#"{ "scripts": { "test": "x" } }"#;
    let repo = TempRepo::with_files(&[
        ("a/package.json", scripts),
        ("a/pnpm-lock.yaml", ""),
        ("b/package.json", scripts),
        ("b/yarn.lock", ""),
    ]);
    let env = with_programs(&repo, &["pnpm", "yarn"]);
    let config = OrkConfig {
        allow_commands: orkestr8r::config::detect_commands(&repo.path),
        ..OrkConfig::default()
    };

    let checks = checks_of(&repo.path, &config, &env);

    assert_eq!(checks, ["pnpm --dir a test", "yarn --cwd b test"]);
    for check in &checks {
        assert_eq!(orkestr8r::orders::no_project_here(check, &repo.path), None);
    }
}

#[test]
fn each_part_of_a_project_has_its_tests_tried_from_the_root() {
    use orkestr8r::config::OrkConfig;
    use orkestr8r::sandbox::trial::checks_of;
    let repo = TempRepo::with_files(&[
        ("server/Cargo.toml", "[package]"),
        (
            "web/package.json",
            r#"{ "scripts": { "lint": "x", "test": "x" } }"#,
        ),
        ("docs/a.md", "a"),
    ]);
    let env = with_programs(&repo, &["cargo", "npm"]);
    let config = |commands: &[&str]| OrkConfig {
        allow_commands: commands.iter().map(|c| c.to_string()).collect(),
        ..OrkConfig::default()
    };

    assert_eq!(
        checks_of(&repo.path, &config(&["cargo test", "npm test"]), &env),
        [
            "cargo test --manifest-path server/Cargo.toml",
            "npm test --prefix web"
        ]
    );
    // Only what may run.
    assert_eq!(
        checks_of(&repo.path, &config(&["npm test"]), &env),
        ["npm test --prefix web"]
    );
    assert!(checks_of(&repo.path, &config(&[]), &env).is_empty());
}
