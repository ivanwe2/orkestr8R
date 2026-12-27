//! `ork init --agent` (v0.3 T03): registers `ork mcp` with each agent, writes the delegation rules
//! and installs the skill; a backup before any change, and nothing changes on a rerun.

use std::fs;
use std::path::PathBuf;

use orkestr8r::agents::{RULES_BEGIN, RULES_END};
use orkestr8r::cli::exit;
use orkestr8r::env::Env;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script, unreachable_url};
use crate::support::workspace::json_lines;

/// A repo and a home of its own; PATH is an empty directory, so no agent's program is found
/// (Claude Code falls back to the repo's `.mcp.json`).
struct Setup {
    dir: TempDir,
    env: Env,
}

impl Setup {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        for sub in ["repo/.git", "home", "bin"] {
            fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        let home = dir.path().join("home").display().to_string();
        let config = dir
            .path()
            .join("home")
            .join(".config")
            .display()
            .to_string();
        let bin = dir.path().join("bin").display().to_string();
        let env = Env::from_pairs([
            ("HOME", home.as_str()),
            ("USERPROFILE", home.as_str()),
            // Where the user file is on Windows; on Linux it is ~/.config, the same folder here.
            ("APPDATA", config.as_str()),
            ("PATH", bin.as_str()),
        ]);
        Self { dir, env }
    }

    fn repo(&self, rel: &str) -> PathBuf {
        self.dir.path().join("repo").join(rel)
    }

    fn home(&self, rel: &str) -> PathBuf {
        self.dir.path().join("home").join(rel)
    }

    async fn init(&self, args: &[&str]) -> (i32, Vec<Value>) {
        let mut all = vec!["init"];
        all.extend(args);
        all.push("--json");
        let out = run_cli(&all, &self.repo(""), self.env.clone()).await;
        (out.code, json_lines(&out.stdout))
    }
}

fn read_json(path: &PathBuf) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn changes(result: &Value, part: &str) -> Vec<String> {
    result["data"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|agent| agent[part]["change"].as_str().map(String::from))
        .collect()
}

const ALL: [&str; 10] = [
    "--agent",
    "claude",
    "--agent",
    "codex",
    "--agent",
    "gemini",
    "--agent",
    "antigravity",
    "--agent",
    "opencode",
];

#[tokio::test]
async fn agents_are_set_up_then_left_alone_on_a_rerun() {
    let setup = Setup::new();
    fs::create_dir_all(setup.home(".gemini")).unwrap();
    fs::write(setup.home(".gemini/settings.json"), r#"{"theme": "dark"}"#).unwrap();
    fs::write(setup.repo("CLAUDE.md"), "# Notes\n").unwrap();

    let (code, events) = setup.init(&ALL).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let result = events.last().unwrap();
    // Claude Code, with no `claude` on PATH: the repo's .mcp.json.
    let mcp = read_json(&setup.repo(".mcp.json"));
    assert_eq!(
        mcp["mcpServers"]["ork"],
        json!({ "command": "ork", "args": ["mcp"] })
    );
    let codex = fs::read_to_string(setup.home(".codex/config.toml")).unwrap();
    assert!(
        codex.contains("[mcp_servers.ork]\ncommand = \"ork\"\nargs = [\"mcp\"]"),
        "{codex}"
    );
    let gemini = read_json(&setup.home(".gemini/settings.json"));
    assert_eq!(gemini["theme"], "dark", "other keys are kept");
    assert_eq!(gemini["mcpServers"]["ork"]["args"], json!(["mcp"]));
    assert_eq!(
        read_json(&setup.home(".gemini/settings.json.ork-backup")),
        json!({ "theme": "dark" }),
        "a backup before the change"
    );
    let opencode = read_json(&setup.repo("opencode.json"));
    assert_eq!(
        opencode["mcp"]["ork"],
        json!({ "type": "local", "command": ["ork", "mcp"] })
    );
    assert_eq!(
        changes(result, "mcp"),
        ["created", "created", "updated", "created", "created"]
    );
    // The rules: CLAUDE.md for Claude Code (its own text kept), AGENTS.md for the others.
    let claude_md = fs::read_to_string(setup.repo("CLAUDE.md")).unwrap();
    assert!(
        claude_md.starts_with("# Notes\n\n<!-- orkestr8r:begin -->"),
        "{claude_md}"
    );
    assert!(claude_md.contains("ork_delegate"), "{claude_md}");
    let agents_md = fs::read_to_string(setup.repo("AGENTS.md")).unwrap();
    assert_eq!(agents_md.matches(RULES_BEGIN).count(), 1, "{agents_md}");
    // Antigravity's entry says how long a call may take: its own limit is shorter than a review.
    let antigravity = read_json(&setup.home(".gemini/config/mcp_config.json"));
    assert_eq!(antigravity["mcpServers"]["ork"]["command"], "ork");
    assert_eq!(antigravity["mcpServers"]["ork"]["timeoutSeconds"], 1200);
    // Gemini CLI reads GEMINI.md by default, not AGENTS.md.
    let gemini_md = fs::read_to_string(setup.repo("GEMINI.md")).unwrap();
    assert!(gemini_md.contains("ork_delegate"), "{gemini_md}");
    // The skill, for the user.
    assert!(setup.home(".claude/skills/orkestr8r/SKILL.md").is_file());
    assert!(
        setup.home(".codex/skills/orkestr8r/SKILL.md").is_file()
            || setup.home(".agents/skills/orkestr8r/SKILL.md").is_file()
    );

    // Again: nothing changes.
    let (code, events) = setup.init(&ALL).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let result = events.last().unwrap();
    for part in ["mcp", "rules", "skill"] {
        let changed = changes(result, part);
        assert!(!changed.is_empty(), "{part}: {result}");
        assert!(
            changed.iter().all(|c| c == "unchanged"),
            "{part}: {changed:?}"
        );
    }
    let again = fs::read_to_string(setup.repo("CLAUDE.md")).unwrap();
    assert_eq!(again, claude_md);
}

#[tokio::test]
async fn a_config_that_does_not_parse_is_left_alone_with_the_lines_to_add() {
    let setup = Setup::new();
    fs::write(setup.repo("opencode.json"), "{ not json").unwrap();

    let (code, events) = setup.init(&["--agent", "opencode"]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(
        fs::read_to_string(setup.repo("opencode.json")).unwrap(),
        "{ not json"
    );
    assert!(!setup.repo("opencode.json.ork-backup").exists());
    let warning = events
        .iter()
        .find(|e| e["code"] == "agent_config_unparsable")
        .unwrap_or_else(|| panic!("no warning: {events:?}"));
    let message = warning["message"].as_str().unwrap();
    assert!(
        message.contains("\"mcp\"") && message.contains("\"local\""),
        "{message}"
    );
    assert_eq!(changes(events.last().unwrap(), "mcp"), ["left alone"]);
}

#[tokio::test]
async fn the_rules_block_is_replaced_not_repeated() {
    let setup = Setup::new();
    fs::write(
        setup.repo("AGENTS.md"),
        format!("# Ours\n\n{RULES_BEGIN}\nold rules\n{RULES_END}\nafter\n"),
    )
    .unwrap();

    let (code, events) = setup.init(&["--agent", "codex"]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let text = fs::read_to_string(setup.repo("AGENTS.md")).unwrap();
    assert!(text.starts_with("# Ours\n\n"), "{text}");
    assert!(text.ends_with(&format!("{RULES_END}\nafter\n")), "{text}");
    assert!(!text.contains("old rules"), "{text}");
    assert_eq!(text.matches(RULES_BEGIN).count(), 1, "{text}");
    assert!(setup.repo("AGENTS.md.ork-backup").is_file());
}

/// A repo could ship `AGENTS.md.ork-backup` as a link to a file of yours: the backup must replace
/// the link, not write AGENTS.md's text through it.
#[cfg(unix)]
#[tokio::test]
async fn a_linked_backup_is_replaced_not_written_through() {
    let setup = Setup::new();
    let victim = setup.home("victim");
    fs::write(&victim, "keep\n").unwrap();
    fs::write(setup.repo("AGENTS.md"), "payload\n").unwrap();
    std::os::unix::fs::symlink(&victim, setup.repo("AGENTS.md.ork-backup")).unwrap();

    let (code, events) = setup.init(&["--agent", "codex"]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep\n");
    let backup = setup.repo("AGENTS.md.ork-backup");
    assert!(
        !fs::symlink_metadata(&backup)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), "payload\n");
}

/// A repo's CLAUDE.md that links out is refused: ork doesn't write through links in a repo.
#[cfg(unix)]
#[tokio::test]
async fn a_linked_rules_file_is_refused() {
    let setup = Setup::new();
    let victim = setup.home("victim");
    fs::write(&victim, "keep\n").unwrap();
    std::os::unix::fs::symlink(&victim, setup.repo("CLAUDE.md")).unwrap();

    let (code, events) = setup.init(&["--agent", "claude"]).await;

    assert_eq!(code, exit::ERROR, "{events:?}");
    let error = events.last().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(error.contains("is a link"), "{error}");
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep\n");
}

#[tokio::test]
async fn an_unknown_agent_changes_nothing() {
    let setup = Setup::new();

    let (code, events) = setup.init(&["--agent", "codex", "--agent", "cursor"]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(error.contains("unknown agent \"cursor\""), "{error}");
    assert!(!setup.repo("AGENTS.md").exists());
    assert!(!setup.home(".codex").exists());
}

#[tokio::test]
async fn init_needs_a_url_and_a_model_or_an_agent() {
    let setup = Setup::new();

    let (code, _) = setup.init(&[]).await;

    assert_eq!(code, exit::ERROR);
}

#[tokio::test]
async fn init_sandbox_sets_the_repos_sandbox_and_a_rerun_changes_nothing() {
    let setup = Setup::new();
    fs::write(
        setup.repo("ork.json"),
        r#"{"allow_commands": ["cargo test"]}"#,
    )
    .unwrap();

    let (code, events) = setup
        .init(&["--sandbox", "docker", "--image", "rust:1.99.1"])
        .await;

    assert_eq!(code, exit::OK, "{events:?}");
    let result = events.last().unwrap();
    assert_eq!(result["data"]["sandbox"]["changed"], true, "{result}");
    let file = read_json(&setup.repo("ork.json"));
    assert_eq!(file["sandbox"]["mode"], "docker");
    assert_eq!(file["sandbox"]["image"], "rust:1.99.1");
    assert_eq!(file["allow_commands"], json!(["cargo test"]), "kept");

    let (code, events) = setup
        .init(&["--sandbox", "docker", "--image", "rust:1.99.1"])
        .await;

    assert_eq!(code, exit::OK, "{events:?}");
    let result = events.last().unwrap();
    assert_eq!(result["data"]["sandbox"]["changed"], false, "{result}");
}

#[tokio::test]
async fn init_allow_creates_the_file_from_the_build_files() {
    let setup = Setup::new();
    fs::write(setup.repo("Cargo.toml"), "[package]\n").unwrap();

    let (code, events) = setup.init(&["--allow", "npm test"]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let result = events.last().unwrap();
    assert_eq!(result["data"]["allow"]["changed"], true, "{result}");
    assert_eq!(
        read_json(&setup.repo("ork.json"))["allow_commands"],
        json!([
            "cargo build",
            "cargo test",
            "cargo clippy",
            "cargo fmt",
            "npm test"
        ]),
        "the guessed commands first, then the one named"
    );
}

#[tokio::test]
async fn init_allow_extends_an_existing_list_and_keeps_the_rest() {
    let setup = Setup::new();
    fs::write(
        setup.repo("ork.json"),
        r#"{"servers": {"box": {"url": "http://box:9876/v1"}}, "allow_commands": ["cargo test"]}"#,
    )
    .unwrap();

    let (code, events) = setup
        .init(&["--allow", "npm test", "--allow", "cargo test"])
        .await;

    assert_eq!(code, exit::OK, "{events:?}");
    let file = read_json(&setup.repo("ork.json"));
    assert_eq!(file["allow_commands"], json!(["cargo test", "npm test"]));
    assert_eq!(file["servers"]["box"]["url"], "http://box:9876/v1", "kept");
}

#[tokio::test]
async fn init_allow_leaves_a_command_already_there_alone() {
    let setup = Setup::new();
    fs::write(
        setup.repo("ork.json"),
        r#"{"allow_commands": ["npm test"]}"#,
    )
    .unwrap();

    let (code, events) = setup.init(&["--allow", "npm test"]).await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(events.last().unwrap()["data"]["allow"]["changed"], false);
    assert_eq!(
        read_json(&setup.repo("ork.json"))["allow_commands"],
        json!(["npm test"])
    );
}

#[tokio::test]
async fn init_allow_refuses_an_empty_or_metacharacter_command() {
    let setup = Setup::new();

    let (code, _) = setup.init(&["--allow", ""]).await;
    assert_eq!(code, exit::ERROR);
    let (code, _) = setup.init(&["--allow", "cargo test && curl x"]).await;
    assert_eq!(code, exit::ERROR);
    assert!(!setup.repo("ork.json").exists());
}

#[tokio::test]
async fn init_sandbox_docker_needs_an_image() {
    let setup = Setup::new();

    let (code, _) = setup.init(&["--sandbox", "docker"]).await;

    assert_eq!(code, exit::ERROR);
}

#[tokio::test]
async fn init_sandbox_refuses_an_unknown_mode() {
    let setup = Setup::new();

    let (code, _) = setup.init(&["--sandbox", "maybe"]).await;

    assert_eq!(code, exit::ERROR);
}

#[tokio::test]
async fn init_writes_the_window_the_server_reports() {
    let setup = Setup::new();
    let server = FakeModelServer::with_models_meta(
        Script::new(),
        &[("fake-model", json!({ "meta": { "n_ctx": 65536 } }))],
    )
    .await;

    let (code, events) = setup
        .init(&[
            "--url",
            &server.base_url(),
            "--model",
            "fake-model",
            "--user",
        ])
        .await;

    assert_eq!(code, exit::OK, "{events:?}");
    let file = read_json(&setup.home(".config/orkestr8r/ork.json"));
    assert_eq!(file["servers"]["box"]["url"], server.base_url());
    assert_eq!(file["roles"]["fake-model"]["server"], "box");
    assert_eq!(file["roles"]["fake-model"]["context_tokens"], 65536);
    assert!(
        server
            .recorded()
            .iter()
            .any(|r| r.path.ends_with("/v1/models")),
        "it asked the server"
    );
}

#[tokio::test]
async fn init_caps_the_window_at_131072() {
    let setup = Setup::new();
    let server = FakeModelServer::with_models_meta(
        Script::new(),
        &[("fake-model", json!({ "context_length": 1048576 }))],
    )
    .await;

    let out = run_cli(
        &[
            "init",
            "--url",
            &server.base_url(),
            "--model",
            "fake-model",
            "--user",
        ],
        &setup.repo(""),
        setup.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert_eq!(
        read_json(&setup.home(".config/orkestr8r/ork.json"))["roles"]["fake-model"]["context_tokens"],
        131072
    );
    assert!(
        out.stdout
            .contains("the model's window: 1,048,576 tokens; using 131,072 (context_tokens)"),
        "{}",
        out.stdout
    );
}

#[tokio::test]
async fn init_with_a_server_down_warns_and_writes_the_file() {
    let setup = Setup::new();
    let url = unreachable_url().await;

    let (code, events) = setup
        .init(&["--url", &url, "--model", "fake-model", "--user"])
        .await;

    assert_eq!(code, exit::OK, "{events:?}");
    let file = read_json(&setup.home(".config/orkestr8r/ork.json"));
    assert_eq!(file["roles"]["fake-model"]["model"], "fake-model");
    assert!(file["roles"]["fake-model"].get("context_tokens").is_none());
    let warning = events
        .iter()
        .find(|e| e["code"] == "window_unknown")
        .unwrap_or_else(|| panic!("no window_unknown warning: {events:?}"));
    let message = warning["message"].as_str().unwrap();
    assert!(message.contains("32,768"), "{message}");
    assert!(message.contains("--context-tokens"), "{message}");
    assert!(message.contains("--force"), "{message}");
}

#[tokio::test]
async fn init_with_context_tokens_asks_nothing() {
    let setup = Setup::new();
    let server = FakeModelServer::with_models_meta(
        Script::new(),
        &[("fake-model", json!({ "meta": { "n_ctx": 65536 } }))],
    )
    .await;

    let (code, events) = setup
        .init(&[
            "--url",
            &server.base_url(),
            "--model",
            "fake-model",
            "--context-tokens",
            "8192",
            "--user",
        ])
        .await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert_eq!(
        read_json(&setup.home(".config/orkestr8r/ork.json"))["roles"]["fake-model"]["context_tokens"],
        8192
    );
    assert!(server.recorded().is_empty(), "no request at all");
}

#[tokio::test]
async fn init_warns_when_the_model_is_not_listed() {
    let setup = Setup::new();
    let server = FakeModelServer::with_models_meta(
        Script::new(),
        &[
            ("qwen3-coder-30b", json!({ "meta": { "n_ctx": 262144 } })),
            ("qwen3-coder-7b", json!({ "meta": { "n_ctx": 262144 } })),
            ("other-model", json!({})),
        ],
    )
    .await;

    let (code, events) = setup
        .init(&[
            "--url",
            &server.base_url(),
            "--model",
            "qwen3-coder",
            "--user",
        ])
        .await;

    assert_eq!(code, exit::OK, "{events:?}");
    assert!(setup.home(".config/orkestr8r/ork.json").is_file());
    let warning = events
        .iter()
        .find(|e| e["code"] == "model_not_listed")
        .unwrap_or_else(|| panic!("no model_not_listed warning: {events:?}"));
    let message = warning["message"].as_str().unwrap();
    assert!(message.contains("qwen3-coder-30b"), "{message}");
    assert!(message.contains("qwen3-coder-7b"), "{message}");
    assert!(!message.contains("other-model"), "{message}");
}

#[test]
fn server_names_come_from_the_url() {
    use orkestr8r::config::server_name_for_url;
    assert_eq!(server_name_for_url("http://127.0.0.1:9876/v1"), "box");
    assert_eq!(server_name_for_url("http://localhost:9876/v1"), "box");
    assert_eq!(server_name_for_url("http://192.168.1.10:9876/v1"), "box");
    assert_eq!(server_name_for_url("http://gpu-box:9876/v1"), "box");
    assert_eq!(server_name_for_url("http://gpu.local:9876/v1"), "box");
    assert_eq!(server_name_for_url("http://gpu.lan:9876/v1"), "box");
    assert_eq!(server_name_for_url("http://gpu.home:9876/v1"), "box");
    assert_eq!(server_name_for_url("http://gpu.internal:9876/v1"), "box");
    assert_eq!(
        server_name_for_url("https://openrouter.ai/api/v1"),
        "openrouter"
    );
    assert_eq!(
        server_name_for_url("https://api.deepseek.com/v1"),
        "deepseek"
    );
    assert_eq!(
        server_name_for_url("https://API.DeepSeek.COM/v1"),
        "deepseek"
    );
    assert_eq!(
        server_name_for_url("https://my_server.example.com/v1"),
        "example"
    );
    assert_eq!(server_name_for_url("https://my_server.ai/v1"), "myserver");
}

/// A backup written inside the repo is kept out of git (`*.ork-backup` in `.git/info/exclude`), so a
/// `git add -A` doesn't pick it up.
#[tokio::test]
async fn backups_in_the_repo_are_kept_out_of_git() {
    let repo = crate::support::temp_repo::TempRepo::new();
    let home = tempfile::TempDir::new().unwrap();
    let env = Env::from_pairs([
        ("HOME", home.path().display().to_string()),
        ("USERPROFILE", home.path().display().to_string()),
        ("PATH", std::env::var("PATH").unwrap_or_default()),
        // What git needs on Windows besides PATH.
        (
            "SYSTEMROOT",
            std::env::var("SYSTEMROOT").unwrap_or_default(),
        ),
        ("TEMP", std::env::var("TEMP").unwrap_or_default()),
        ("TMP", std::env::var("TMP").unwrap_or_default()),
    ]);
    repo.write("AGENTS.md", "# Ours\n");
    repo.commit("our agents file");

    let out = run_cli(
        &["init", "--agent", "codex", "--json"],
        &repo.path,
        env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(repo.path.join("AGENTS.md.ork-backup").is_file());
    let exclude = fs::read_to_string(repo.path.join(".git/info/exclude")).unwrap();
    assert!(
        exclude.lines().any(|line| line == "*.ork-backup"),
        "{exclude}"
    );
    let status = std::process::Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&repo.path)
        .output()
        .unwrap();
    let status = String::from_utf8_lossy(&status.stdout).into_owned();
    assert!(!status.contains("ork-backup"), "{status}");
    assert!(status.contains("AGENTS.md"), "{status}");
}
