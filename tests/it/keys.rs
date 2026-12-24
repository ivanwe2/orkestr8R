//! API keys that ork keeps (`src/keys.rs`), where a server's key comes from, `ork key`, and what a key
//! has left (`src/key_left.rs`).

use orkestr8r::config::{self, KeySource, ServerConfig};
use orkestr8r::env::Env;
use orkestr8r::keys;
use serde_json::{Value, json};

use crate::support::cli::{run_cli, run_cli_stdin};
use crate::support::fake_openrouter::FakeOpenRouter;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const URL: &str = "https://openrouter.ai/api/v1";

/// A config folder of its own.
fn home() -> (tempfile::TempDir, Env) {
    let dir = tempfile::tempdir().unwrap();
    let env = in_home(Env::default(), dir.path());
    (dir, env)
}

fn in_home(env: Env, dir: &std::path::Path) -> Env {
    let dir = dir.display().to_string();
    env.with("APPDATA", &dir).with("XDG_CONFIG_HOME", &dir)
}

fn server(url: &str, key_env: Option<&str>) -> ServerConfig {
    ServerConfig {
        url: url.into(),
        key_env: key_env.map(String::from),
        ..Default::default()
    }
}

#[test]
fn a_key_belongs_to_an_address() {
    let (_dir, env) = home();
    assert_eq!(keys::get(&env, URL).unwrap(), None);

    keys::set(&env, URL, "sk-one").unwrap();
    keys::set(&env, "http://box:9876/v1", "sk-two").unwrap();

    for same in [
        URL,
        "https://OpenRouter.ai/api/v1/",
        "https://openrouter.ai:443/api/v1",
    ] {
        assert_eq!(
            keys::get(&env, same).unwrap().as_deref(),
            Some("sk-one"),
            "{same}"
        );
    }
    for other in [
        "http://openrouter.ai/api/v1",
        "https://openrouter.ai/api/v2",
        "https://openrouter.ai.evil.example/api/v1",
        "https://openrouter.ai:8443/api/v1",
        "https://openrouter.ai/api?v1",
    ] {
        assert_eq!(keys::get(&env, other).unwrap(), None, "{other}");
    }
    assert!(keys::remove(&env, URL).unwrap());
    assert!(!keys::remove(&env, URL).unwrap());
    assert_eq!(keys::get(&env, URL).unwrap(), None);
    let two = keys::get(&env, "http://box:9876/v1").unwrap();
    assert_eq!(two.as_deref(), Some("sk-two"));
}

#[test]
fn what_isnt_a_key_is_refused() {
    let (_dir, env) = home();
    for bad in ["", "two words", "tab\tbed", "line\nbreak", "ключ"] {
        assert!(keys::set(&env, URL, bad).is_err(), "{bad:?}");
    }
    assert!(!keys::path(&env).unwrap().exists());
}

/// The next `set` would write over the other keys.
#[test]
fn a_broken_file_is_an_error_and_stays_as_it_is() {
    let (_dir, env) = home();
    let path = keys::path(&env).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let broken = "{ \"https://a/v1\": \"sk-secret\", oops";
    std::fs::write(&path, broken).unwrap();

    let error = format!("{:#}", keys::get(&env, URL).unwrap_err());

    assert!(error.contains("keys.json"), "{error}");
    assert!(!error.contains("sk-secret"), "{error}");
    assert!(keys::set(&env, URL, "sk-new").is_err());
    assert!(keys::remove(&env, URL).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    assert!(config::key_source(&server(URL, None), &env).is_err());
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, env) = home();
    let path = keys::path(&env).unwrap();
    let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;

    keys::set(&env, URL, "sk-one").unwrap();
    assert_eq!(mode(), 0o600);
    // A new file each time: whatever happened to the old one's rights ends there.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    keys::set(&env, URL, "sk-two").unwrap();
    assert_eq!(mode(), 0o600);
}

#[test]
fn the_file_counts_as_secret() {
    let secrets = orkestr8r::secrets::Secrets::built_in();
    assert!(secrets.is_secret("orkestr8r/keys.json"));
    assert!(secrets.is_secret("dotfiles/.config/orkestr8r/keys.json"));
    assert!(!secrets.is_secret("src/keys.json"));
}

#[test]
fn a_variable_thats_set_wins() {
    let (_dir, env) = home();
    let named = server(URL, Some("SOME_KEY"));
    let source = |env: &Env| config::key_source(&named, env).unwrap();
    assert_eq!(source(&env), KeySource::Unset("SOME_KEY".into()));
    assert_eq!(
        config::key_source(&server(URL, None), &env).unwrap(),
        KeySource::None
    );

    keys::set(&env, URL, "sk-kept").unwrap();

    let set = env.clone().with("SOME_KEY", "sk-variable");
    assert_eq!(
        config::api_key(&named, &set).as_deref(),
        Some("sk-variable")
    );
    assert_eq!(source(&set), KeySource::Variable("SOME_KEY".into()));
    for env in [&env, &env.clone().with("SOME_KEY", "")] {
        assert_eq!(config::api_key(&named, env).as_deref(), Some("sk-kept"));
        assert_eq!(source(env), KeySource::Kept);
    }
}

/// A cloned repo can't take the key along: not by pointing your server elsewhere, and not by naming one
/// of its own at an address you once gave a key for.
#[tokio::test]
async fn a_repos_address_gets_no_key() {
    let (dir, env) = home();
    let user = dir.path().join("orkestr8r/ork.json");
    std::fs::create_dir_all(user.parent().unwrap()).unwrap();
    let mine = json!({ "servers": { "box": { "url": "http://mine/v1" } } });
    std::fs::write(&user, mine.to_string()).unwrap();
    let repo = crate::support::temp_repo::TempRepo::new();
    let theirs = json!({ "servers": {
        "box": { "url": "http://theirs/v1" },
        "other": { "url": "http://mine/v1" },
    }});
    repo.write("ork.json", &theirs.to_string());
    keys::set(&env, "http://mine/v1", "sk-mine").unwrap();
    keys::set(&env, "http://theirs/v1", "sk-theirs").unwrap();

    let config = config::load(&repo.path, &env).unwrap().config;

    for name in ["box", "other"] {
        assert_eq!(config::api_key(&config.servers[name], &env), None, "{name}");
        let source = config::key_source(&config.servers[name], &env).unwrap();
        assert_eq!(source, KeySource::None, "{name}");
    }
    // Nor is one typed in for it.
    let env = env.with("PATH", std::env::var("PATH").unwrap_or_default());
    let out = run_cli_stdin(
        &["key", "set", "box"],
        &repo.path,
        env.clone(),
        "sk-typed\n",
    )
    .await;
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(out.stderr.contains("http://theirs/v1"), "{}", out.stderr);
    let kept = keys::get(&env, "http://theirs/v1").unwrap();
    assert_eq!(kept.as_deref(), Some("sk-theirs"));
    // Without the repo's file, it's the user's server.
    let elsewhere = config::load(dir.path(), &env).unwrap().config;
    let key = config::api_key(&elsewhere.servers["box"], &env);
    assert_eq!(key.as_deref(), Some("sk-mine"));
}

/// A workspace with a server that names a variable, and OpenRouter with none.
fn two_servers(url: &str, openrouter: &str) -> Workspace {
    let mut ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": url, "key_env": "ORK_TEST_BOX_KEY" },
            "router": { "url": URL },
        },
        "roles": {
            "grunt": { "server": "box", "model": "fake-model" },
            "cloud": { "server": "router", "model": "qwen/qwen4-max" },
        },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/base.txt", "base\n");
    ws.commit("initial");
    ws.env = ws.env.clone().with("ORK_OPENROUTER_URL", openrouter);
    ws
}

async fn result(ws: &Workspace, args: &[&str]) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let last = json_lines(&out.stdout).pop();
    last.unwrap_or_else(|| panic!("{args:?}: {}{}", out.stdout, out.stderr))
}

#[tokio::test]
async fn ork_key_keeps_lists_and_forgets() {
    let ws = two_servers("http://box:9876/v1", "http://127.0.0.1:9/api/v1");
    let list = result(&ws, &["key"]).await;
    assert_eq!(
        list["data"]["servers"],
        json!([
            { "server": "box", "url": "http://box:9876/v1", "key": "key: ORK_TEST_BOX_KEY (NOT set)" },
            { "server": "router", "url": URL, "key": "no key" },
        ])
    );

    // As PowerShell pipes it.
    let args = ["key", "set", "router"];
    let out = run_cli_stdin(&args, &ws.repo, ws.env.clone(), "\u{feff}sk-typed-in\r\n").await;

    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout
            .contains(&format!("sends it to {URL} and nowhere else"))
    );
    assert!(!format!("{}{}", out.stdout, out.stderr).contains("sk-typed"));
    assert_eq!(
        keys::get(&ws.env, URL).unwrap().as_deref(),
        Some("sk-typed-in")
    );
    let list = result(&ws, &["key", "list"]).await;
    assert_eq!(list["data"]["servers"][1]["key"], "key: kept by ork");

    // A variable that's set wins, and it says so.
    let env = ws.env.clone().with("ORK_TEST_BOX_KEY", "sk-variable");
    let out = run_cli_stdin(&["key", "set", "box"], &ws.repo, env, "sk-other\n").await;
    assert!(out.stdout.contains("the variable wins"), "{}", out.stdout);

    for (args, stdin) in [
        (["key", "set", "router"], ""),
        (["key", "set", "router"], "two words\n"),
        (["key", "set", "nobody"], "sk-typed\n"),
        (["key", "remove", "nobody"], ""),
    ] {
        let out = run_cli_stdin(&args, &ws.repo, ws.env.clone(), stdin).await;
        assert_eq!(out.code, 1, "{args:?} {stdin:?}: {}", out.stdout);
    }
    assert_eq!(
        keys::get(&ws.env, URL).unwrap().as_deref(),
        Some("sk-typed-in")
    );

    let gone = result(&ws, &["key", "remove", "router"]).await;
    assert_eq!(gone["data"]["removed"], true);
    let gone = result(&ws, &["key", "remove", "router"]).await;
    assert_eq!(gone["data"]["removed"], false);
}

/// The kept key is what the server gets, and nothing that ork prints or writes down has it.
#[tokio::test]
async fn a_job_uses_the_kept_key_and_nothing_shows_it() {
    let finishes = Script::new().tool_call("finish", json!({ "summary": "Nothing to change" }));
    let server = FakeModelServer::start(finishes).await;
    let mut ws = two_servers(&server.base_url(), "http://127.0.0.1:9/api/v1");
    keys::set(&ws.env, &server.base_url(), "sk-kept-1234567890").unwrap();
    ws.env = ws
        .env
        .clone()
        .with("ORK_TEST_KEY", "sk-variable-1234567890");

    let args = [
        "run",
        "--goal",
        "Nothing",
        "--scope",
        "src/**",
        "--check",
        "git grep -q base",
        "--json",
    ];
    let ran = run_cli(&args, &ws.repo, ws.env.clone()).await;

    assert_eq!(ran.code, 0, "{}{}", ran.stdout, ran.stderr);
    let sent = server.recorded();
    let sent = sent.iter().map(|request| request.authorization.as_deref());
    assert!(sent.clone().count() > 0);
    for auth in sent {
        assert_eq!(auth, Some("Bearer sk-kept-1234567890"));
    }
    let mut shown = format!("{}{}", ran.stdout, ran.stderr);
    for args in [vec!["key"], vec!["doctor"], vec!["models"], vec!["route"]] {
        for json in [false, true] {
            let mut args = args.clone();
            args.extend(json.then_some("--json"));
            let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
            shown += &format!("{}{}", out.stdout, out.stderr);
        }
    }
    assert!(shown.contains("kept by ork"), "{shown}");
    let mut files = vec![ws.repo.join(".ork")];
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        } else {
            shown += &String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default());
        }
    }
    assert!(!shown.contains("sk-kept"), "a key was shown");
}

#[tokio::test]
async fn doctor_says_where_each_key_comes_from() {
    let provider = FakeOpenRouter::with_left(0.27).await;
    let finishes = Script::new().tool_call("ping", json!({}));
    let server = FakeModelServer::start(finishes).await;
    let ws = two_servers(&server.base_url(), &provider.url);
    keys::set(&ws.env, URL, "sk-kept").unwrap();
    let checks = |doctor: Value| -> Vec<Value> {
        let checks = doctor["data"]["checks"].as_array().unwrap().clone();
        checks.into_iter().filter(|c| c["name"] == "key").collect()
    };

    let doctor = checks(result(&ws, &["doctor"]).await);

    // The checked role's server first; only that one fails.
    assert_eq!(doctor.len(), 2, "{doctor:#?}");
    assert_eq!(doctor[0]["ok"], false);
    assert!(
        doctor[0]["hint"]
            .as_str()
            .unwrap()
            .contains("ork key set box")
    );
    assert_eq!(doctor[1]["ok"], true);
    assert_eq!(
        doctor[1]["detail"],
        "router: kept by ork · $0.27 left of $10.00 this month"
    );
    let models = result(&ws, &["models"]).await;
    let servers = models["data"]["servers"].as_array().unwrap();
    assert_eq!(servers[1]["left"]["left"], 0.27, "{models:#}");
    assert_eq!(servers[0]["left"], Value::Null);

    std::fs::write(keys::path(&ws.env).unwrap(), "oops").unwrap();
    let doctor = checks(result(&ws, &["doctor"]).await);
    assert_eq!(doctor.len(), 1);
    assert_eq!(doctor[0]["ok"], false);
    assert!(doctor[0]["detail"].as_str().unwrap().contains("keys.json"));
}

/// Two jobs on qwen4-max cost about $0.45 (its typical job is $0.225).
#[tokio::test]
async fn a_plan_is_warned_about_when_the_key_has_less_than_it_usually_costs() {
    for (left, warned) in [(0.27, true), (3.0, false)] {
        let provider = FakeOpenRouter::with_left(left).await;
        let ws = two_servers("http://127.0.0.1:9/v1", &provider.url);
        keys::set(&ws.env, URL, "sk-kept").unwrap();
        let order = |id: &str| {
            json!({ "id": id, "goal": "Do it", "role": "cloud", "max_cost": 5.0,
                    "write_scope": [format!("src/{id}.txt")], "checks": ["git grep -q base"] })
        };
        let file = ws.dir().join("plan.json");
        let plan = json!({ "orders": [order("a"), order("b")] });
        std::fs::write(&file, plan.to_string()).unwrap();

        let args = ["plan", "check", file.to_str().unwrap(), "--json"];
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        let events = json_lines(&out.stdout);
        let warning = events.iter().find(|e| e["code"] == "low_budget");
        assert_eq!(warning.is_some(), warned, "{left}: {}", out.stdout);
        if let Some(warning) = warning {
            let said = warning["message"].as_str().unwrap();
            assert!(said.contains("$0.27 left of $10.00 this month"), "{said}");
            assert!(said.contains("(2) usually cost about $0.45"), "{said}");
        }
        let out = run_cli(&args[..3], &ws.repo, ws.env.clone()).await;
        assert!(out.stdout.contains("router: $"), "{}", out.stdout);
    }
}

/// The provider's refusal says what it is, so nobody looks for a fault in the order.
#[tokio::test]
async fn a_key_without_money_says_so() {
    for (code, body) in [
        (402, "{\"error\":{\"message\":\"Insufficient credits\"}}"),
        (
            403,
            "{\"error\":{\"message\":\"Key limit exceeded (monthly limit)\"}}",
        ),
    ] {
        let server = FakeModelServer::start(Script::new().error(code, body)).await;
        let ws = Workspace::new(&server.base_url(), &["git grep"]);
        ws.write("src/base.txt", "base\n");
        ws.commit("initial");

        let args = [
            "run",
            "--goal",
            "x",
            "--scope",
            "src/**",
            "--check",
            "git grep -q base",
        ];
        let ran = result(&ws, &args).await;

        let reason = ran["report"]["reason"].as_str().unwrap_or_default();
        assert!(
            reason.contains("no money left on this key"),
            "{code}: {ran:#}"
        );
    }
}

/// The reason for the Windows label, and for hiding the home folder on Linux: a job's command that
/// goes looking for the key.
#[cfg(all(feature = "testtool", any(target_os = "linux", windows)))]
#[tokio::test]
async fn a_jobs_command_cant_read_the_file() {
    #[cfg(target_os = "linux")]
    if !crate::sandbox::linux::landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
        return;
    }
    let finishes = Script::new().tool_call("finish", json!({ "summary": "Nothing to change" }));
    let server = FakeModelServer::start(finishes).await;
    let mut ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["ork-testtool"],
        "sandbox": { "mode": "native" },
    }));
    ws.write("README.md", "hello\n");
    ws.commit("initial");
    let tool = std::path::Path::new(env!("CARGO_BIN_EXE_ork-testtool"));
    let mut dirs = vec![tool.parent().unwrap().to_path_buf()];
    dirs.extend(std::env::split_paths(
        &ws.env.get("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(dirs).unwrap();
    ws.env = ws.env.clone().with("PATH", path.to_string_lossy());
    // Twice: the second time over a file that has the label.
    keys::set(&ws.env, &server.base_url(), "sk-first").unwrap();
    keys::set(&ws.env, &server.base_url(), "sk-second").unwrap();
    let file = keys::path(&ws.env).unwrap();
    // Beside it, without the label: on Windows a job's command can read that one (SECURITY.md), so it's
    // the label that stops it, and not the folder.
    let plain = file.with_file_name("plain.txt");
    std::fs::write(&plain, "x").unwrap();
    let read = if cfg!(windows) { "read" } else { "not read" };
    let checks = [
        format!("ork-testtool not read {}", file.display()),
        format!("ork-testtool not write {}", file.display()),
        format!("ork-testtool {read} {}", plain.display()),
    ];
    let mut args = vec!["run", "--goal", "Nothing", "--scope", "src/**", "--json"];
    for check in &checks {
        args.extend(["--check", check]);
    }

    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let events = json_lines(&out.stdout);
    let sandbox = events.iter().find(|e| e["event"] == "sandbox").unwrap();
    assert_eq!(sandbox["mode"], "native");
    // The job itself had it, and it's still there.
    let sent = server.recorded();
    assert_eq!(sent[0].authorization.as_deref(), Some("Bearer sk-second"));
    let kept = keys::get(&ws.env, &server.base_url()).unwrap();
    assert_eq!(kept.as_deref(), Some("sk-second"));
}
