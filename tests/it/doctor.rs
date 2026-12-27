use orkestr8r::cli::exit;
use orkestr8r::env::Env;
use orkestr8r::user_env::parse_reg_query;
use serde_json::{Value, json};

use crate::support::cli::{run_cli, run_cli_until};
use crate::support::fake_notify::FakeNotifyServer;
use crate::support::fake_server::{FakeModelServer, Script, unreachable_url};
use crate::support::workspace::{Workspace, json_lines};

fn checks(stdout: &str) -> Vec<Value> {
    let result = json_lines(stdout).pop().unwrap();
    assert_eq!(result["event"], "result");
    result["data"]["checks"].as_array().unwrap().clone()
}

fn check<'a>(checks: &'a [Value], name: &str) -> &'a Value {
    checks
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no {name} check"))
}

#[tokio::test]
async fn all_checks_pass() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let checks = checks(&out.stdout);
    let names: Vec<_> = checks.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "config",
            "git",
            "server",
            "tool_calling",
            "commands",
            "sandbox",
            "agents"
        ]
    );
    assert!(checks.iter().all(|c| c["ok"] == true), "{checks:#?}");
    assert!(
        check(&checks, "server").get("hint").is_none(),
        "fake-model is listed"
    );

    // one GET /models, then the ping request with exactly one tool
    let ping = &server.requests()[0];
    assert_eq!(ping["tools"].as_array().unwrap().len(), 1);
    assert_eq!(ping["tools"][0]["function"]["name"], "ping");
    assert_eq!(
        ping["messages"][0]["content"],
        "Call the ping tool with value \"pong\"."
    );
}

#[tokio::test]
async fn the_sandbox_check_says_off_by_default() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let checks = checks(&out.stdout);
    let sandbox = check(&checks, "sandbox");
    assert_eq!(sandbox["ok"], true, "{sandbox}");
    assert!(
        sandbox["detail"].as_str().unwrap().contains("off"),
        "{sandbox}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_sandbox_check_names_landlock() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git status"],
        "sandbox": { "mode": "native" }
    }));

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    let checks = checks(&out.stdout);
    let sandbox = check(&checks, "sandbox");
    // whether it passed or not, the message names Landlock
    assert!(
        sandbox["detail"].as_str().unwrap().contains("Landlock"),
        "{sandbox}"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn the_sandbox_check_says_writes_only_on_windows() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git status"],
        "sandbox": { "mode": "native" }
    }));

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    let checks = checks(&out.stdout);
    let sandbox = check(&checks, "sandbox");
    assert_eq!(sandbox["ok"], true, "{sandbox}");
    let detail = sandbox["detail"].as_str().unwrap();
    assert!(detail.contains("partial"), "{sandbox}");
    assert!(detail.contains("writes only"), "{sandbox}");
}

/// Docker: the engine answers and the image is here (or not yet), or why not; never a pull.
#[tokio::test]
async fn the_sandbox_check_for_docker_names_the_engine_or_why_not() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git status"],
        "sandbox": { "mode": "docker", "image": "alpine:3.20" }
    }));

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    let checks = checks(&out.stdout);
    let sandbox = check(&checks, "sandbox");
    let detail = sandbox["detail"].as_str().unwrap();
    assert!(detail.starts_with("docker"), "{sandbox}");
    if sandbox["ok"] == true {
        assert!(detail.contains("answers"), "{sandbox}");
        assert!(detail.contains("alpine:3.20"), "{sandbox}");
    } else {
        assert!(sandbox["hint"].is_string(), "{sandbox}");
    }
}

#[tokio::test]
async fn a_text_reply_fails_tool_calling_with_a_hint() {
    let server = FakeModelServer::start(Script::new().text("pong")).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    let checks = checks(&out.stdout);
    let tool_calling = check(&checks, "tool_calling");
    assert_eq!(tool_calling["ok"], false);
    assert!(
        tool_calling["hint"]
            .as_str()
            .unwrap()
            .contains("chat template")
    );
    assert_eq!(check(&checks, "server")["ok"], true);
}

#[tokio::test]
async fn a_server_error_fails_tool_calling_with_a_server_hint() {
    let server = FakeModelServer::start(Script::new().status(502)).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    let checks = checks(&out.stdout);
    let tool_calling = check(&checks, "tool_calling");
    assert_eq!(tool_calling["ok"], false);
    assert!(
        tool_calling["hint"]
            .as_str()
            .unwrap()
            .contains("the server failed while answering")
    );
    assert!(
        !tool_calling["detail"].as_str().unwrap().ends_with(": "),
        "{}",
        tool_calling["detail"]
    );
}

#[tokio::test]
async fn a_server_that_is_down_fails_server_and_tool_calling() {
    let ws = Workspace::new(&unreachable_url().await, &["git status"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    let checks = checks(&out.stdout);
    assert_eq!(check(&checks, "server")["ok"], false);
    assert_eq!(check(&checks, "tool_calling")["ok"], false);
    assert_eq!(check(&checks, "config")["ok"], true);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["error"], "2 of 7 checks failed");
}

#[tokio::test]
async fn a_missing_command_fails_its_check() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let ws = Workspace::new(&server.base_url(), &["git status", "no-such-tool-x9 test"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    let commands = check(&checks(&out.stdout), "commands").clone();
    assert_eq!(commands["ok"], false);
    assert_eq!(commands["detail"], "not on PATH: no-such-tool-x9");
    assert_eq!(
        commands["hint"],
        "install it, or say yourself which commands jobs may run: ork init --allow \"…\""
    );
}

#[tokio::test]
async fn a_guessed_command_that_isnt_installed_is_no_failure() {
    let server = FakeModelServer::start(Script::new().tool_call("ping", json!({}))).await;
    // Nothing listed: the commands are guessed. PATH has cargo and git, and no pytest.
    let mut ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
    }));
    ws.write("Cargo.toml", "[package]\nname = \"x\"\n");
    ws.write("tools/pyproject.toml", "[project]\n");
    let config = ws.repo.join("ork.json");
    std::fs::rename(ws.env.get("ORK_CONFIG").unwrap_or_default(), &config).ok();
    let process = Env::from_process();
    let empty = ws.dir().join("empty-config-home").display().to_string();
    ws.env = Env::from_pairs(process.iter().filter(|(name, _)| *name != "ORK_CONFIG"))
        .with("APPDATA", &empty)
        .with("XDG_CONFIG_HOME", &empty);
    if orkestr8r::process::find("pytest", &ws.env, &ws.repo).is_some() {
        return; // a machine that has it can't show this
    }

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    let checks = checks(&out.stdout);
    let commands = check(&checks, "commands");
    assert_eq!(commands["ok"], true, "{commands:#}");
    let detail = commands["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("guessed from build files: cargo build"),
        "{detail}"
    );
    assert!(
        commands["hint"].as_str().unwrap().contains("pytest"),
        "{commands:#}"
    );
}

#[tokio::test]
async fn no_config_at_all_says_run_init() {
    let ws = Workspace::new("http://unused/v1", &[]);
    let empty = ws.dir().join("empty-config-home").display().to_string();
    // the real environment, minus any ORK_CONFIG, with the user file in an empty directory
    let process = Env::from_process();
    let env = Env::from_pairs(process.iter().filter(|(name, _)| *name != "ORK_CONFIG"))
        .with("APPDATA", &empty)
        .with("XDG_CONFIG_HOME", &empty);

    let out = run_cli(&["doctor", "--json"], &ws.repo, env).await;

    assert_eq!(out.code, exit::ERROR);
    let checks = checks(&out.stdout);
    let config = check(&checks, "config");
    assert_eq!(config["detail"], "no ork.json found");
    assert!(config["hint"].as_str().unwrap().contains("ork init"));
}

#[tokio::test]
async fn the_agents_check_says_which_are_registered() {
    let server = FakeModelServer::start(Script::new().text("pong")).await;
    let ws = Workspace::new(&server.base_url(), &[]);

    // a home with Codex's directory (no config.toml) and Gemini CLI registered
    let home = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(home.path().join(".codex")).unwrap();
    std::fs::create_dir_all(home.path().join(".gemini")).unwrap();
    std::fs::write(
        home.path().join(".gemini").join("settings.json"),
        r#"{"mcpServers": {"ork": {"command": "ork", "args": ["mcp"]}}}"#,
    )
    .unwrap();
    let home = home.path().display().to_string();
    let env = Env::from_pairs(ws.env.iter().filter(|(name, _)| {
        !["CODEX_HOME", "CLAUDE_CONFIG_DIR", "XDG_CONFIG_HOME"].contains(name)
    }))
    .with("HOME", &home)
    .with("USERPROFILE", &home);

    let out = run_cli(&["doctor", "--json"], &ws.repo, env).await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let checks = checks(&out.stdout);
    let agents = check(&checks, "agents");
    assert_eq!(agents["ok"], true);
    let detail = agents["detail"].as_str().unwrap();
    assert!(detail.contains("codex ✗"), "{detail}");
    assert!(detail.contains("gemini ✓"), "{detail}");
    let hint = agents["hint"].as_str().unwrap();
    assert!(hint.contains("--agent codex"), "{hint}");
    assert!(!hint.contains("gemini"), "{hint}");
}

#[tokio::test]
async fn doctor_prints_a_checklist_for_people() {
    let server = FakeModelServer::start(Script::new().text("pong")).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(&["doctor"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR);
    assert!(out.stdout.contains("✓ config"), "{}", out.stdout);
    assert!(out.stdout.contains("✗ tool_calling"), "{}", out.stdout);
    assert!(
        out.stdout.contains("hint: the model replied with text"),
        "{}",
        out.stdout
    );
    assert_eq!(out.stderr, "error: 1 of 7 checks failed\n");
}

#[test]
fn parse_reg_query_finds_the_value() {
    let out = "\r\nHKEY_CURRENT_USER\\Environment\r\n    OPENROUTER_API_KEY    REG_SZ    sk-or-v1-abc\r\n\r\n";
    assert_eq!(
        parse_reg_query(out, "openrouter_api_key").as_deref(),
        Some("sk-or-v1-abc")
    );
    let expand = out.replace("REG_SZ", "REG_EXPAND_SZ");
    assert_eq!(
        parse_reg_query(&expand, "OPENROUTER_API_KEY").as_deref(),
        Some("sk-or-v1-abc")
    );
    let spaces = out.replace("sk-or-v1-abc", "a b c");
    assert_eq!(
        parse_reg_query(&spaces, "OPENROUTER_API_KEY").as_deref(),
        Some("a b c")
    );
}

#[test]
fn parse_reg_query_misses() {
    let out = "\r\nHKEY_CURRENT_USER\\Environment\r\n    OPENROUTER_API_KEY    REG_SZ    sk-or-v1-abc\r\n\r\n";
    assert_eq!(parse_reg_query(out, "OTHER_API_KEY"), None);
    let empty = out.replace("sk-or-v1-abc", "");
    assert_eq!(parse_reg_query(&empty, "OPENROUTER_API_KEY"), None);
    let error = "ERROR: The system was unable to find the specified registry key or value.";
    assert_eq!(parse_reg_query(error, "OPENROUTER_API_KEY"), None);
}

/// A job's commands can read `.git/config`, in the sandbox too. The login itself is never shown.
#[tokio::test]
async fn doctor_names_a_login_in_the_repos_git_config() {
    let ping = || Script::new().tool_call("ping", json!({ "value": "pong" }));
    let server = FakeModelServer::start(ping().then(ping()).then(ping())).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);
    let hint = async || {
        let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;
        assert!(!out.stdout.contains("tok3n"), "{}", out.stdout);
        let checks = checks(&out.stdout);
        check(&checks, "git")["hint"].as_str().map(str::to_string)
    };

    let address = |url: &str| ws.temp.git(&["config", "remote.origin.url", url]);
    address("https://me@example.com/x/y.git");
    assert_eq!(hint().await, None, "a name is no login");
    address("https://me:tok3n@example.com/x/y.git");
    let said = hint().await.unwrap();
    assert!(
        said.starts_with("remote.origin.url in .git/config"),
        "{said}"
    );

    address("git@example.com:x/y.git");
    let header = "http.https://example.com/.extraheader";
    ws.temp
        .git(&["config", header, "AUTHORIZATION: basic tok3n"]);
    let said = hint().await.unwrap();
    assert!(said.starts_with("a header in .git/config"), "{said}");
}

/// No rule of the Mac's sandbox keeps a variable from a job, so the hint says where a key is safe.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn doctor_says_that_a_job_can_read_a_key_in_a_variable() {
    let ping = || Script::new().tool_call("ping", json!({ "value": "pong" }));
    let server = FakeModelServer::start(ping().then(ping())).await;
    let mut ws = Workspace::new(&server.base_url(), &["git status"]);
    ws.env = ws.env.clone().with("BOX_KEY", "k");
    let mut config: Value =
        serde_json::from_str(&std::fs::read_to_string(&ws.config_path).unwrap()).unwrap();
    for server in config["servers"].as_object_mut().unwrap().values_mut() {
        server["key_env"] = json!("BOX_KEY");
    }
    for (mode, warned) in [("native", true), ("off", false)] {
        config["sandbox"] = json!({ "mode": mode });
        std::fs::write(&ws.config_path, config.to_string()).unwrap();
        let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;
        let checks = checks(&out.stdout);
        let hint = check(&checks, "key")["hint"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(hint.contains("ork key set"), warned, "{mode}: {hint}");
    }
}

#[tokio::test]
async fn doctor_warns_of_a_key_that_goes_over_plain_http() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let far = |url: &str| json!({ "url": url, "key_env": "ORK_TEST_KEY_9z" });
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": server.base_url(), "key_env": "ORK_TEST_KEY_9z" },
            "far": far("http://models.example.com/v1"),
            "safe": far("https://models.example.com/v1"),
        },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git status"],
    }));
    let env = ws.env.clone().with("ORK_TEST_KEY_9z", "k");

    let out = run_cli(&["doctor", "--json"], &ws.repo, env).await;

    let checks = checks(&out.stdout);
    let hinted = checks
        .iter()
        .filter(|c| c["name"] == "key" && c["hint"].is_string());
    let hints: Vec<&str> = hinted.map(|c| c["hint"].as_str().unwrap()).collect();
    assert_eq!(hints.len(), 1, "{checks:#?}");
    assert!(
        hints[0].starts_with("servers.far is an http:// address"),
        "{hints:?}"
    );
}

#[tokio::test]
async fn doctor_names_a_missing_key() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url(), "key_env": "ORK_TEST_KEY_NOT_SET_9z" } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git status"],
    }));
    // an environment without the key variable
    let env = Env::from_pairs(
        ws.env
            .iter()
            .filter(|(name, _)| !name.eq_ignore_ascii_case("ORK_TEST_KEY_NOT_SET_9z")),
    );

    let out = run_cli(&["doctor", "--json"], &ws.repo, env).await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let checks = checks(&out.stdout);
    let key = check(&checks, "key");
    assert_eq!(key["ok"], false);
    assert!(
        key["detail"]
            .as_str()
            .unwrap()
            .contains("ORK_TEST_KEY_NOT_SET_9z"),
        "{key:#?}"
    );
}

fn probe_script(replies: usize) -> Script {
    (0..replies).fold(Script::new(), |script, _| {
        script.tool_call("probe", json!({ "value": "ok", "summary": "Foxes." }))
    })
}

fn parallel_result(stdout: &str) -> Value {
    let result = json_lines(stdout).pop().unwrap();
    assert_eq!(result["event"], "result");
    result["data"]["parallel"].clone()
}

#[tokio::test]
async fn the_parallel_probe_says_what_is_wrong_with_the_config() {
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": "http://unused/v1" } },
        "roles": { "grunt": { "server": "bax", "model": "m" } },
    }));

    let out = run_cli(
        &["doctor", "--parallel", "2", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR);
    let result = json_lines(&out.stdout).pop().unwrap();
    let error = result["error"].as_str().unwrap();
    assert!(
        error.starts_with("fix the config first: ") && error.contains("bax"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_parallel_probe_stops_when_cancelled() {
    // Each reply takes a minute.
    let server = FakeModelServer::start_delayed(probe_script(4), 60_000, false).await;
    let ws = Workspace::new(&server.base_url(), &[]);
    let cancel = tokio_util::sync::CancellationToken::new();
    let stop = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        stop.cancel();
    });

    let started = std::time::Instant::now();
    let out = run_cli_until(
        &["doctor", "--parallel", "2", "--json"],
        &ws.repo,
        ws.env.clone(),
        cancel,
    )
    .await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["error"], "cancelled");
    assert!(started.elapsed().as_secs() < 30);
}

#[tokio::test]
async fn the_parallel_probe_advises_the_largest_level_that_scales() {
    // 1 warmup + 1 + 2 + 4 probe replies
    let server = FakeModelServer::start_delayed(probe_script(8), 150, false).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(
        &["doctor", "--role", "grunt", "--parallel", "4", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let parallel = parallel_result(&out.stdout);
    assert_eq!(parallel["role"], "grunt");
    assert_eq!(parallel["server"], "box");
    assert_eq!(parallel["advice"], 4);
    assert_eq!(parallel["config"], "servers.box.max_concurrent = 4");
    // No prompt starts like another: the server would have it in its cache.
    let starts: std::collections::HashSet<String> = server
        .requests()
        .iter()
        .skip(1)
        .map(|body| {
            let prompt = body["messages"][0]["content"].as_str().unwrap();
            prompt.split('.').next().unwrap().to_string()
        })
        .collect();
    assert_eq!(starts.len(), 7);
    let levels = parallel["levels"].as_array().unwrap();
    let ns: Vec<_> = levels
        .iter()
        .map(|level| level["n"].as_u64().unwrap())
        .collect();
    assert_eq!(ns, [1, 2, 4]);
    for level in levels {
        assert_eq!(level["tool_calls_ok"], level["n"]);
        assert_eq!(level["requests"], level["n"]);
        assert_eq!(
            level["tokens_per_second"].as_array().unwrap().len(),
            level["n"].as_u64().unwrap() as usize
        );
    }
}

#[tokio::test]
async fn the_parallel_probe_advises_one_when_the_server_answers_in_turn() {
    let server = FakeModelServer::start_delayed(probe_script(8), 150, true).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(
        &["doctor", "--role", "grunt", "--parallel", "4", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let parallel = parallel_result(&out.stdout);
    assert_eq!(parallel["advice"], 1);
    assert_eq!(parallel["config"], "servers.box.max_concurrent = 1");
}

#[tokio::test]
async fn the_parallel_probe_counts_wrong_tool_calls() {
    // The warmup, then n=1 with no summary, then n=2 with one call of another tool.
    let script = probe_script(1)
        .tool_call("probe", json!({ "value": "ok", "summary": "" }))
        .then(probe_script(1))
        .tool_call("other", json!({ "value": "ok", "summary": "Foxes." }));
    let server = FakeModelServer::start_delayed(script, 150, false).await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(
        &["doctor", "--role", "grunt", "--parallel", "2", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let parallel = parallel_result(&out.stdout);
    let levels = parallel["levels"].as_array().unwrap();
    assert_eq!(levels[0]["tool_calls_ok"], 0);
    assert_eq!(levels[1]["tool_calls_ok"], 1);
}

#[tokio::test]
async fn the_parallel_probe_never_advises_a_level_that_lost_a_request() {
    let server = FakeModelServer::start_delayed(
        probe_script(3).status(400).then(probe_script(9)),
        150,
        false,
    )
    .await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(
        &["doctor", "--parallel", "4", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let parallel = parallel_result(&out.stdout);
    assert_eq!(parallel["advice"], 1);
    let levels = parallel["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 2, "it stops there");
    assert_eq!(levels[1]["failed"], 1);
}

#[test]
fn the_advice_moves_up_when_the_total_is_a_fifth_more_than_at_the_level_advised() {
    use orkestr8r::cli::commands::doctor::{Level, advised};
    let level = |n, total| Level {
        n,
        total,
        failed: 0,
    };

    assert_eq!(
        advised(&[level(1, 80.0), level(2, 94.0), level(4, 112.0)]),
        4
    );
    assert_eq!(
        advised(&[level(1, 80.0), level(2, 110.0), level(4, 120.0)]),
        2
    );
    assert_eq!(
        advised(&[level(1, 80.0), level(2, 60.0), level(4, 90.0)]),
        1
    );
}

#[tokio::test]
async fn the_parallel_probe_refuses_a_cloud_server() {
    let ws = Workspace::with_config(json!({
        "servers": { "cloud": { "url": "https://api.openai.com/v1" } },
        "roles": { "grunt": { "server": "cloud", "model": "gpt-5" } },
        "allow_commands": ["git status"],
    }));

    let out = run_cli(
        &["doctor", "--role", "grunt", "--parallel", "4", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert!(
        result["error"].as_str().unwrap().contains("cloud"),
        "{result:#?}"
    );
}

#[tokio::test]
async fn server_check_warns_when_context_tokens_exceeds_the_reported_limit() {
    for meta in [
        json!({ "meta": { "n_ctx": 8192 } }),
        json!({ "context_length": 8192 }),
        json!({ "max_model_len": 8192 }),
    ] {
        let server = FakeModelServer::with_models_meta(
            Script::new().tool_call("ping", json!({ "value": "pong" })),
            &[("fake-model", meta)],
        )
        .await;
        let ws = Workspace::new(&server.base_url(), &["git status"]);

        let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

        assert_eq!(out.code, exit::OK, "{}", out.stdout);
        let found = checks(&out.stdout);
        let server_check = check(&found, "server");
        assert_eq!(server_check["ok"], true, "{server_check}");
        let hint = server_check["hint"].as_str().unwrap();
        assert!(hint.contains("roles.grunt.context_tokens"), "{hint}");
        assert!(hint.contains("8192"), "{hint}");
        assert!(hint.contains("32768"), "{hint}");
    }
}

#[tokio::test]
async fn server_check_hints_when_the_config_uses_only_a_small_part() {
    let server = FakeModelServer::with_models_meta(
        Script::new().tool_call("ping", json!({ "value": "pong" })),
        &[("fake-model", json!({ "meta": { "n_ctx": 262144 } }))],
    )
    .await;
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let found = checks(&out.stdout);
    let server_check = check(&found, "server");
    assert_eq!(server_check["ok"], true, "{server_check}");
    let hint = server_check["hint"].as_str().unwrap();
    assert!(hint.contains("131,072"), "{hint}");
    assert!(hint.contains("32,768"), "{hint}");
    assert!(hint.contains("roles.grunt.context_tokens"), "{hint}");
}

#[tokio::test]
async fn server_check_stays_quiet_when_the_config_uses_more_than_half() {
    let server = FakeModelServer::with_models_meta(
        Script::new().tool_call("ping", json!({ "value": "pong" })),
        &[("fake-model", json!({ "meta": { "n_ctx": 65536 } }))],
    )
    .await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model", "context_tokens": 40000 } },
        "allow_commands": ["git status"],
    }));

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(check(&checks(&out.stdout), "server").get("hint").is_none());
}

#[tokio::test]
async fn server_check_stays_quiet_when_the_reported_limit_fits() {
    let server = FakeModelServer::with_models_meta(
        Script::new().tool_call("ping", json!({ "value": "pong" })),
        &[("fake-model", json!({ "meta": { "n_ctx": 65536 } }))],
    )
    .await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model", "context_tokens": 40000 } },
        "allow_commands": ["git status"],
    }));

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(check(&checks(&out.stdout), "server").get("hint").is_none());
}

fn notify_config(server: &FakeModelServer, notify: Value) -> Value {
    json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git status"],
        "notify": notify,
    })
}

#[tokio::test]
async fn doctor_notify_sends_exactly_one_test_message() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let notify = FakeNotifyServer::start().await;
    let ws = Workspace::with_config(notify_config(
        &server,
        json!({ "url": notify.url(), "key_env": "ORK_TEST_NTFY_TOKEN" }),
    ));
    let env = ws.env.clone().with("ORK_TEST_NTFY_TOKEN", "test-token");

    let out = run_cli(&["doctor", "--notify", "--json"], &ws.repo, env).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let found = checks(&out.stdout);
    let notify_check = check(&found, "notify");
    assert_eq!(notify_check["ok"], true, "{notify_check}");
    assert_eq!(notify_check["detail"], "test message sent");
    assert_eq!(found.last().unwrap()["name"], "notify");
    let requests = notify.requests();
    assert_eq!(requests.len(), 1, "exactly one test message");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/notify");
    assert_eq!(requests[0].header("title"), Some("ork test notification"));
    assert_eq!(
        requests[0].body,
        "ork doctor --notify: notifications are on"
    );
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer test-token")
    );
    // the notify event carries only `on` and `ok`, never the URL or token
    let events = json_lines(&out.stdout);
    let notify_event = events
        .iter()
        .find(|event| event["event"] == "notify")
        .expect("a notify event");
    assert_eq!(notify_event["on"], "done");
    assert_eq!(notify_event["ok"], true);
    assert!(!out.stdout.contains(&notify.url()));
    assert!(!out.stdout.contains("test-token"));
}

#[tokio::test]
async fn doctor_notify_without_a_url_fails_the_check_and_sends_nothing() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let notify = FakeNotifyServer::start().await;
    let ws = Workspace::with_config(notify_config(&server, json!({})));

    let out = run_cli(&["doctor", "--notify", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let found = checks(&out.stdout);
    let notify_check = check(&found, "notify");
    assert_eq!(notify_check["ok"], false, "{notify_check}");
    assert_eq!(notify_check["detail"], "no notify.url in the config");
    assert!(
        notify_check["hint"].as_str().unwrap().contains("user file"),
        "{notify_check}"
    );
    assert!(notify.requests().is_empty(), "nothing sent");
    assert_eq!(check(&found, "server")["ok"], true);
}

#[tokio::test]
async fn doctor_notify_to_a_refused_connection_fails_only_the_notify_check() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let url = unreachable_url().await;
    let ws = Workspace::with_config(notify_config(&server, json!({ "url": url })));

    let out = run_cli(&["doctor", "--notify", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let found = checks(&out.stdout);
    let notify_check = check(&found, "notify");
    assert_eq!(notify_check["ok"], false, "{notify_check}");
    assert_eq!(notify_check["detail"], "the test message couldn't be sent");
    assert!(
        notify_check["hint"].as_str().unwrap().contains("key_env"),
        "{notify_check}"
    );
    // the other checks still ran and passed
    assert_eq!(check(&found, "config")["ok"], true);
    assert_eq!(check(&found, "server")["ok"], true);
    assert_eq!(check(&found, "tool_calling")["ok"], true);
    assert_eq!(check(&found, "commands")["ok"], true);
    assert_eq!(check(&found, "sandbox")["ok"], true);
    assert_eq!(check(&found, "agents")["ok"], true);
    // the URL appears in no event
    assert!(!out.stdout.contains(&url), "{}", out.stdout);
}

#[tokio::test]
async fn plain_doctor_sends_no_notification() {
    let server =
        FakeModelServer::start(Script::new().tool_call("ping", json!({ "value": "pong" }))).await;
    let notify = FakeNotifyServer::start().await;
    let ws = Workspace::with_config(notify_config(
        &server,
        json!({ "url": notify.url(), "key_env": "ORK_TEST_NTFY_TOKEN" }),
    ));

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(notify.requests().is_empty(), "plain doctor sends nothing");
    assert!(
        checks(&out.stdout).iter().all(|c| c["name"] != "notify"),
        "no notify check without --notify"
    );
}

#[tokio::test]
async fn models_lists_the_roles() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = Workspace::new(&server.base_url(), &[]);

    let out = run_cli(&["models", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    let grunt = &result["data"]["roles"][0];
    assert_eq!(grunt["role"], "grunt");
    assert_eq!(grunt["server"], "box");
    assert_eq!(grunt["url"], server.base_url());
    assert_eq!(grunt["model"], "fake-model");
    assert_eq!(grunt["key_set"], false);
    assert!(grunt.get("test").is_none());
    assert!(server.requests().is_empty(), "no request without --test");
    // the server: a local one runs one job at a time unless it says otherwise
    let box_server = &result["data"]["servers"][0];
    assert_eq!(box_server["name"], "box");
    assert_eq!(box_server["place"], "local");
    assert_eq!(box_server["max_concurrent"], 1);
    assert_eq!(box_server["default"], true);
}

#[tokio::test]
async fn models_test_sends_a_tiny_request() {
    let server = FakeModelServer::start(Script::new().text("OK")).await;
    let ws = Workspace::new(&server.base_url(), &[]);

    let out = run_cli(&["models", "--test", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    let test = &result["data"]["roles"][0]["test"];
    assert_eq!(test["ok"], true);
    assert_eq!(
        (test["tokens_in"].as_u64(), test["tokens_out"].as_u64()),
        (Some(100), Some(20))
    );
    assert_eq!(
        server.requests()[0]["messages"][0]["content"],
        "Reply with OK."
    );
}

/// What a loaded model really keeps, in the words of the program that runs it (#268).
#[tokio::test]
async fn doctor_says_when_the_server_keeps_less_than_the_role_counts_on() {
    let ollama = |tokens: u64| {
        let one = json!({ "name": "fake-model:latest", "context_length": tokens });
        ("/api/ps", json!({ "models": [one] }))
    };
    let lm_studio = |tokens: u64| {
        let instance = json!({ "id": "fake-model", "config": { "context_length": tokens } });
        let one = json!({ "key": "acme/fake", "loaded_instances": [instance] });
        ("/api/v1/models", json!({ "models": [one] }))
    };
    let cases = [
        (ollama(4_096), exit::ERROR, "Ollama's app"),
        (lm_studio(4_096), exit::ERROR, "lms load"),
        (ollama(32_768), exit::OK, ""),
        (lm_studio(131_072), exit::OK, "roles.grunt.context_tokens"),
    ];
    for ((path, says), code, hint) in cases {
        let script = Script::new().tool_call("ping", json!({ "value": "pong" }));
        let server = FakeModelServer::start(script).await.page(path, &[says]);
        let ws = Workspace::new(&server.base_url(), &["git status"]);

        let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

        assert_eq!(out.code, code, "{}", out.stdout);
        let found = checks(&out.stdout);
        let context = check(&found, "context");
        assert_eq!(context["ok"], code == exit::OK, "{context}");
        let said = context["hint"].as_str().unwrap_or_default();
        assert!(
            said.contains(hint) && said.is_empty() == hint.is_empty(),
            "{context}"
        );
    }
}

/// A server that doesn't say gets no line about it.
#[tokio::test]
async fn doctor_says_nothing_about_a_window_it_does_not_know() {
    let script = Script::new().tool_call("ping", json!({ "value": "pong" }));
    let other = json!({ "models": [{ "name": "another", "context_length": 4_096 }] });
    let server = FakeModelServer::start(script)
        .await
        .page("/api/ps", &[other]);
    let ws = Workspace::new(&server.base_url(), &["git status"]);

    let out = run_cli(&["doctor", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let found = checks(&out.stdout);
    assert!(
        found.iter().all(|check| check["name"] != "context"),
        "{found:#?}"
    );
}
