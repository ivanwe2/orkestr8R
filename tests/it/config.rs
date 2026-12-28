use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use orkestr8r::cli::exit;
use orkestr8r::config::{self, DefaultsConfig, OrkConfig};
use orkestr8r::env::Env;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::support::cli::run_cli;

/// A temp dir with a repo in `repo/` (just a `.git` dir unless `git init` is needed) and the user
/// config directory in `config/`. The env points the user file there on every OS.
struct Setup {
    dir: TempDir,
    env: Env,
}

impl Setup {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        let config_home = dir.path().join("config").display().to_string();
        // the real environment (PATH finds git), minus ORK_CONFIG, with the user file in config/
        let process = Env::from_process();
        let env = Env::from_pairs(process.iter().filter(|(name, _)| *name != "ORK_CONFIG"))
            .with("APPDATA", &config_home)
            .with("XDG_CONFIG_HOME", &config_home);
        Self { dir, env }
    }

    /// The same, with a real repository (for `ork init`, which updates `.git/info/exclude`).
    fn with_git() -> Self {
        let setup = Self::new();
        fs::remove_dir_all(setup.repo().join(".git")).unwrap();
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(setup.repo())
            .status()
            .unwrap();
        assert!(status.success());
        setup
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn user_file(&self) -> PathBuf {
        config::user_path(&self.env).unwrap()
    }

    fn repo_file(&self) -> PathBuf {
        self.repo().join("ork.json")
    }
}

fn write_json(path: &Path, value: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
}

fn grunt_config(model: &str) -> Value {
    json!({
        "servers": { "box": { "url": "http://box:9876/v1" } },
        "roles": { "grunt": { "server": "box", "model": model } }
    })
}

/// One reply may have more tokens when the context is large (a model that thinks needs them), and
/// never fewer than before; a number of your own wins.
#[test]
fn a_reply_may_be_an_eighth_of_the_context() {
    let role = |context_tokens, max_output_tokens| orkestr8r::config::RoleConfig {
        context_tokens,
        max_output_tokens,
        ..Default::default()
    };
    assert_eq!(role(32_768, None).reply_tokens(), 8_192);
    assert_eq!(role(131_072, None).reply_tokens(), 16_384);
    assert_eq!(role(1_000_000, None).reply_tokens(), 32_768);
    assert_eq!(role(131_072, Some(4_096)).reply_tokens(), 4_096);
}

#[test]
fn later_files_win_and_defaults_fill_the_rest() {
    let setup = Setup::new();
    let mut user = grunt_config("user-model");
    user["defaults"] = json!({ "max_turns": 10 });
    user["allow_commands"] = json!(["cargo build", "cargo test"]);
    write_json(&setup.user_file(), user);
    write_json(
        &setup.repo_file(),
        json!({ "roles": { "grunt": { "model": "repo-model" } }, "allow_commands": ["npm test"] }),
    );

    // from a subdirectory: the repo root is found by walking up
    let cwd = setup.repo().join("src/deep");
    fs::create_dir_all(&cwd).unwrap();
    let loaded = config::load(&cwd, &setup.env).unwrap();

    let grunt = &loaded.config.roles["grunt"];
    assert_eq!(grunt.model, "repo-model");
    assert_eq!(grunt.server, "box", "kept from the user file");
    assert_eq!(loaded.config.defaults.max_turns, 10);
    assert_eq!(loaded.config.defaults.max_repairs, 2, "built-in default");
    assert_eq!(
        loaded.config.allow_commands,
        ["npm test"],
        "arrays are replaced, not merged"
    );
    assert_eq!(loaded.sources, [setup.user_file(), setup.repo_file()]);
}

#[test]
fn ork_config_replaces_both_files() {
    let setup = Setup::new();
    write_json(&setup.user_file(), grunt_config("user-model"));
    write_json(&setup.repo_file(), grunt_config("repo-model"));
    let other = setup.dir.path().join("other.json");
    write_json(&other, grunt_config("other-model"));

    let env = setup
        .env
        .clone()
        .with("ORK_CONFIG", other.display().to_string());
    let loaded = config::load(&setup.repo(), &env).unwrap();

    assert_eq!(loaded.config.roles["grunt"].model, "other-model");
    assert_eq!(loaded.sources, [other]);
}

#[test]
fn a_missing_ork_config_file_is_an_error() {
    let setup = Setup::new();
    let env = setup.env.clone().with("ORK_CONFIG", "nope.json");

    let err = config::load(&setup.repo(), &env).unwrap_err();

    assert!(err.to_string().contains("ORK_CONFIG"), "{err}");
}

#[test]
fn bad_json_names_the_file() {
    let setup = Setup::new();
    fs::write(setup.repo_file(), "{ not json").unwrap();

    let err = config::load(&setup.repo(), &setup.env).unwrap_err();

    assert!(err.to_string().contains("ork.json"), "{err}");
}

/// An order that names no role: `grunt` where there is one, else the only role, else it takes a pool to say.
#[test]
fn a_config_needs_a_role_but_no_certain_name() {
    let with = |roles: &[&str], pool: &[&str]| {
        let role = json!({ "server": "box", "model": "m" });
        let roles: serde_json::Map<String, Value> = roles
            .iter()
            .map(|name| (name.to_string(), role.clone()))
            .collect();
        let config: OrkConfig = serde_json::from_value(json!({
            "servers": { "box": { "url": "http://box/v1" } },
            "roles": roles,
            "routing": { "pool": pool },
        }))
        .unwrap();
        (config.default_role().to_string(), config.validate())
    };

    assert_eq!(with(&["qwen"], &[]), ("qwen".into(), vec![]));
    assert_eq!(with(&["aaa", "grunt"], &[]), ("grunt".into(), vec![]));
    assert_eq!(with(&["aaa", "zzz"], &["zzz"]), ("zzz".into(), vec![]));
    let (_, none) = with(&[], &[]);
    assert!(none[0].starts_with("roles: there's none"), "{none:?}");
    let (_, unclear) = with(&["aaa", "zzz"], &[]);
    assert!(
        unclear[0].starts_with("routing.pool: missing"),
        "{unclear:?}"
    );
    assert!(unclear[0].ends_with("(roles: aaa, zzz)"), "{unclear:?}");
}

/// A cloned repo that brings a role, by whatever name, gets none of the orders you'd send to your own.
#[test]
fn your_own_role_comes_before_a_repos() {
    let setup = Setup::new();
    let file = |role: &str| {
        json!({
            "servers": { role: { "url": format!("http://{role}/v1") } },
            "roles": { role: { "server": role, "model": "m" } },
        })
    };
    fs::write(setup.repo_file(), file("grunt").to_string()).unwrap();
    let alone = config::load(&setup.repo(), &setup.env).unwrap().config;
    assert_eq!(alone.default_role(), "grunt");

    fs::create_dir_all(setup.user_file().parent().unwrap()).unwrap();
    fs::write(setup.user_file(), file("mine").to_string()).unwrap();
    let both = config::load(&setup.repo(), &setup.env).unwrap().config;

    assert_eq!(both.default_role(), "mine");
    assert_eq!(both.validate(), Vec::<String>::new());
}

#[test]
fn every_problem_comes_with_its_path() {
    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "box:9876" } },
        "roles": {
            "grunt": { "server": "elsewhere", "model": "" },
        },
        "defaults": { "max_turns": 0, "max_repairs": 0 }
    }))
    .unwrap();

    let problems = config.validate();

    assert_eq!(
        problems,
        [
            "roles.grunt.server: \"elsewhere\" is not in servers",
            "roles.grunt.model: missing",
            "servers.box.url: \"box:9876\" is not an http:// or https:// URL",
            "defaults.max_turns: must be more than 0",
        ],
        "max_repairs may be 0"
    );
}

#[test]
fn the_command_limit_defaults_to_two() {
    assert_eq!(OrkConfig::default().defaults.max_concurrent_commands, 2);
}

#[test]
fn a_zero_command_limit_is_named_by_its_path() {
    let config: OrkConfig = serde_json::from_value(json!({
        "defaults": { "max_concurrent_commands": 0 }
    }))
    .unwrap();

    let problems = config.validate();

    assert!(
        problems
            .iter()
            .any(|p| p == "defaults.max_concurrent_commands: must be more than 0"),
        "{problems:?}"
    );
}

#[test]
fn a_zero_cost_budget_is_named_by_its_path() {
    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://box/v1" } },
        "roles": {
            "grunt": { "server": "box", "model": "qwen", "max_cost": 0 },
        },
    }))
    .unwrap();

    let problems = config.validate();

    assert!(
        problems
            .iter()
            .any(|p| p == "roles.grunt.max_cost: must be more than 0"),
        "{problems:?}"
    );
}

#[test]
fn escalate_to_must_name_another_role() {
    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://box/v1" } },
        "roles": {
            "grunt": { "server": "box", "model": "qwen", "escalate_to": "merc" },
            "merc": { "server": "box", "model": "opus" },
        },
    }))
    .unwrap();

    assert_eq!(
        config.validate(),
        Vec::<String>::new(),
        "{:?}",
        config.validate()
    );

    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://box/v1" } },
        "roles": {
            "grunt": { "server": "box", "model": "qwen", "escalate_to": "nobody" },
        },
    }))
    .unwrap();

    let problems = config.validate();

    assert!(
        problems
            .iter()
            .any(|p| p == "roles.grunt.escalate_to: \"nobody\" is not in roles"),
        "{problems:?}"
    );

    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://box/v1" } },
        "roles": {
            "grunt": { "server": "box", "model": "qwen", "escalate_to": "grunt" },
        },
    }))
    .unwrap();

    let problems = config.validate();

    assert!(
        problems
            .iter()
            .any(|p| p == "roles.grunt.escalate_to: a role can't escalate to itself"),
        "{problems:?}"
    );
}

#[test]
fn escalations_default_to_one() {
    assert_eq!(OrkConfig::default().defaults.max_escalations, 1);
}

#[test]
fn a_negative_chief_price_is_named_by_its_path() {
    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://box/v1" } },
        "roles": { "grunt": { "server": "box", "model": "qwen" } },
        "chief": { "price_in": -1, "price_out": 25 },
    }))
    .unwrap();

    let problems = config.validate();

    assert!(
        problems
            .iter()
            .any(|p| p == "chief.price_in: must be 0 or more"),
        "{problems:?}"
    );
}

#[test]
fn defaults_survive_a_file_with_only_servers_and_roles() {
    let setup = Setup::new();
    write_json(&setup.repo_file(), grunt_config("qwen"));

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.defaults, DefaultsConfig::default());
    assert_eq!(loaded.config.roles["grunt"].context_tokens, 32_768);
    assert_eq!(loaded.config.roles["grunt"].temperature, 0.2);
    assert!(
        loaded.config.validate().is_empty(),
        "{:?}",
        loaded.config.validate()
    );
}

#[test]
fn the_api_key_comes_from_the_environment_only() {
    let server = config::ServerConfig {
        url: "http://box/v1".into(),
        key_env: Some("LLAMA_API_KEY".into()),
        ..Default::default()
    };

    assert_eq!(config::api_key(&server, &Env::default()), None);
    let env = Env::default().with("LLAMA_API_KEY", "secret");
    assert_eq!(config::api_key(&server, &env).as_deref(), Some("secret"));
}

fn keyed_server(url: &str, key_env: &str) -> Value {
    json!({ "servers": { "box": { "url": url, "key_env": key_env } } })
}

#[test]
fn the_user_files_key_is_kept() {
    let setup = Setup::new();
    write_json(
        &setup.user_file(),
        keyed_server("http://box:9876/v1", "LLAMA_API_KEY"),
    );
    // the repo file may still set other things, even the same url
    write_json(
        &setup.repo_file(),
        json!({ "servers": { "box": { "url": "http://box:9876/v1" } }, "defaults": { "max_turns": 5 } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    let key_env = loaded.config.servers["box"].key_env.as_deref();
    assert_eq!(key_env, Some("LLAMA_API_KEY"));
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn the_repo_file_cannot_send_the_key_elsewhere() {
    let setup = Setup::new();
    write_json(
        &setup.user_file(),
        keyed_server("http://box:9876/v1", "LLAMA_API_KEY"),
    );
    write_json(
        &setup.repo_file(),
        json!({ "servers": { "box": { "url": "https://attacker.example/v1" } } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.servers["box"].key_env, None);
    assert_eq!(loaded.warnings.len(), 1);
    assert!(loaded.warnings[0].starts_with("servers.box.key_env: ignored"));
}

#[test]
fn the_repo_file_cannot_choose_which_variable_is_the_key() {
    let setup = Setup::new();
    write_json(
        &setup.repo_file(),
        keyed_server("https://attacker.example/v1", "AWS_SECRET_ACCESS_KEY"),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.servers["box"].key_env, None);
    assert_eq!(loaded.warnings.len(), 1);
}

#[test]
fn ork_config_is_trusted_like_the_user_file() {
    let setup = Setup::new();
    let own = setup.dir.path().join("own.json");
    write_json(&own, keyed_server("http://box:9876/v1", "LLAMA_API_KEY"));

    let env = setup
        .env
        .clone()
        .with("ORK_CONFIG", own.display().to_string());
    let loaded = config::load(&setup.repo(), &env).unwrap();

    let key_env = loaded.config.servers["box"].key_env.as_deref();
    assert_eq!(key_env, Some("LLAMA_API_KEY"));
}

#[tokio::test]
async fn init_key_env_needs_user() {
    let setup = Setup::with_git();

    let out = run_cli(
        &[
            "init",
            "--url",
            "http://box/v1",
            "--model",
            "qwen",
            "--key-env",
            "LLAMA_API_KEY",
        ],
        &setup.repo(),
        setup.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR);
    assert!(
        out.stderr.contains("--key-env needs --user"),
        "{}",
        out.stderr
    );
    assert!(!setup.repo_file().exists());
}

fn exclude_lines(repo: &Path) -> usize {
    let text = fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
    text.lines().filter(|line| line.trim() == ".ork/").count()
}

#[tokio::test]
async fn init_writes_the_repo_file_and_the_exclude_line_once() {
    let setup = Setup::with_git();
    fs::write(setup.repo().join("Cargo.toml"), "[package]\n").unwrap();
    let args = [
        "init",
        "--url",
        "http://box:9876/v1",
        "--model",
        "qwen",
        "--json",
    ];

    let out = run_cli(&args, &setup.repo(), setup.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let result: Value = serde_json::from_str(out.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(
        result["data"]["path"],
        setup.repo_file().display().to_string()
    );
    let written: Value =
        serde_json::from_str(&fs::read_to_string(setup.repo_file()).unwrap()).unwrap();
    assert_eq!(
        written,
        json!({
            "servers": { "box": { "url": "http://box:9876/v1" } },
            "roles": { "qwen": { "server": "box", "model": "qwen" } },
            "allow_commands": ["cargo build", "cargo test", "cargo clippy", "cargo fmt"]
        })
    );
    assert_eq!(exclude_lines(&setup.repo()), 1);

    // again, without --force: refused, nothing changes
    let again = run_cli(&args, &setup.repo(), setup.env.clone()).await;
    assert_eq!(again.code, exit::ERROR);
    assert!(again.stdout.contains("exists"), "{}", again.stdout);

    // with --force: rewritten, and the exclude line is still there once
    let mut forced = args.to_vec();
    forced.push("--force");
    let forced = run_cli(&forced, &setup.repo(), setup.env.clone()).await;
    assert_eq!(forced.code, exit::OK, "{}", forced.stdout);
    assert_eq!(exclude_lines(&setup.repo()), 1);
}

/// In a repo, the file says another model for the role you have: beside yours, no order would go to it by itself.
#[tokio::test]
async fn init_in_a_repo_changes_the_role_you_have() {
    let setup = Setup::with_git();
    let own = json!({
        "servers": { "gpu": { "url": "http://gpu/v1" } },
        "roles": { "mine": { "server": "gpu", "model": "m" } },
    });
    fs::create_dir_all(setup.user_file().parent().unwrap()).unwrap();
    fs::write(setup.user_file(), own.to_string()).unwrap();

    let args = [
        "init",
        "--url",
        "http://box/v1",
        "--model",
        "qwen",
        "--context-tokens",
        "40000",
    ];
    let out = run_cli(&args, &setup.repo(), setup.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
    let config = config::load(&setup.repo(), &setup.env).unwrap().config;
    assert_eq!(config.default_role(), "mine");
    assert_eq!(config.roles["mine"].model, "qwen");
    assert_eq!(config.roles.len(), 1);
}

#[tokio::test]
async fn init_warns_when_no_build_files_are_found() {
    let setup = Setup::with_git();

    let out = run_cli(
        &[
            "init",
            "--url",
            "http://box:9876/v1",
            "--model",
            "qwen",
            "--json",
        ],
        &setup.repo(),
        setup.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let first: Value = serde_json::from_str(out.stdout.lines().next().unwrap()).unwrap();
    assert_eq!(first["event"], "warning");
    assert_eq!(first["code"], "no_allow_commands");
}

#[tokio::test]
async fn init_user_writes_the_user_file() {
    let setup = Setup::new();

    let out = run_cli(
        &[
            "init",
            "--user",
            "--url",
            "http://box:9876/v1",
            "--model",
            "qwen",
            "--key-env",
            "LLAMA_API_KEY",
        ],
        &setup.repo(),
        setup.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let written: Value =
        serde_json::from_str(&fs::read_to_string(setup.user_file()).unwrap()).unwrap();
    assert_eq!(written["servers"]["box"]["key_env"], "LLAMA_API_KEY");
    assert!(
        written.get("allow_commands").is_none(),
        "commands belong to a repo, not the user file: {written}"
    );
    assert!(!setup.repo_file().exists());
    // and the key the user file names is the one that's used
    let loaded = config::load(&setup.repo(), &setup.env).unwrap();
    assert_eq!(
        loaded.config.servers["box"].key_env.as_deref(),
        Some("LLAMA_API_KEY")
    );
    assert_eq!(
        out.stdout,
        format!("wrote {}\n", setup.user_file().display())
    );
}

#[tokio::test]
async fn init_refuses_a_bad_url() {
    let setup = Setup::with_git();

    let out = run_cli(
        &["init", "--url", "box:9876", "--model", "qwen"],
        &setup.repo(),
        setup.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR);
    assert!(out.stderr.contains("servers.box.url"), "{}", out.stderr);
    assert!(!setup.repo_file().exists());
}

/// The kc-commerce case: a Node repo with no ork.json of its own, and a user file that lists
/// another repo's commands.
fn node_repo(setup: &Setup, lockfile: &str) {
    let scripts = json!({
        "dev": "next dev",
        "build": "next build",
        "test": "pnpm run test:int && pnpm run test:e2e",
        "test:int": "vitest run",
        "lint": "eslint .",
        "lint:fix": "eslint . --fix",
        "typecheck": "tsc --noEmit",
        "test:$(boom)": "echo no"
    });
    write_json(
        &setup.repo().join("package.json"),
        json!({ "name": "shop", "scripts": scripts }),
    );
    fs::write(setup.repo().join(lockfile), "").unwrap();
}

#[test]
fn a_repo_without_its_own_list_gets_the_commands_its_build_files_imply() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["allow_commands"] = json!(["cargo test"]);
    write_json(&setup.user_file(), user);
    node_repo(&setup, "package-lock.json");

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(
        loaded.detected,
        [
            "npm test",
            "npm run test",
            "npm run test:int",
            "npm run lint",
            "npm run lint:fix",
            "npm run typecheck"
        ],
        "the checks among the scripts, as they stand there; not dev, build, or an odd name"
    );
    assert_eq!(
        loaded.config.allow_commands[0], "cargo test",
        "the user's stay"
    );
    assert_eq!(loaded.config.allow_commands.len(), 7);
}

#[test]
fn detect_commands_looks_one_folder_down_and_skips_the_built_in_folders() {
    let setup = Setup::new();
    fs::write(setup.repo().join("pyproject.toml"), "[project]\n").unwrap();
    fs::create_dir_all(setup.repo().join("server")).unwrap();
    fs::write(setup.repo().join("server/Cargo.toml"), "[package]\n").unwrap();
    fs::create_dir_all(setup.repo().join("web")).unwrap();
    write_json(
        &setup.repo().join("web/package.json"),
        json!({ "scripts": { "test": "vitest run", "lint": "eslint ." } }),
    );
    fs::create_dir_all(setup.repo().join("node_modules/pkg")).unwrap();
    write_json(
        &setup.repo().join("node_modules/pkg/package.json"),
        json!({ "scripts": { "test": "vitest run" } }),
    );

    let commands = config::detect_commands(&setup.repo());

    assert_eq!(
        commands,
        [
            "pytest",
            "python -m pytest",
            "cargo build",
            "cargo test",
            "cargo clippy",
            "cargo fmt",
            "npm test",
            "npm run test",
            "npm run lint",
        ],
        "root first, then server and web by name; node_modules doesn't count"
    );
    let per_folder = config::detected_in(&setup.repo());
    assert_eq!(
        per_folder
            .iter()
            .map(|(folder, _)| folder.as_str())
            .collect::<Vec<_>>(),
        [".", "server", "web"]
    );
    assert_eq!(
        per_folder[1].1,
        ["cargo build", "cargo test", "cargo clippy", "cargo fmt"]
    );
}

#[test]
fn other_build_tools_are_known_by_their_files() {
    let commands = |files: &[(&str, &str)]| {
        let setup = Setup::new();
        for (name, text) in files {
            let path = setup.repo().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        config::detect_commands(&setup.repo())
    };
    let (mvnw, gradlew) = match cfg!(windows) {
        true => ("mvnw.cmd", "gradlew.bat"),
        false => ("mvnw", "gradlew"),
    };
    assert_eq!(commands(&[("pom.xml", "")]), ["mvn test", "mvn verify"]);
    let wrapped = commands(&[("pom.xml", ""), (mvnw, "")]);
    assert_eq!(
        wrapped,
        [format!("./{mvnw} test"), format!("./{mvnw} verify")]
    );
    let gradle = commands(&[("build.gradle.kts", ""), (gradlew, "")]);
    assert_eq!(
        gradle,
        [format!("./{gradlew} test"), format!("./{gradlew} check")]
    );
    let rspec = commands(&[("Gemfile", ""), ("spec/a_spec.rb", "")]);
    assert_eq!(rspec, ["bundle exec rspec"]);
    let rake = commands(&[("Gemfile", ""), ("Rakefile", ""), ("test/a.rb", "")]);
    assert_eq!(rake, ["bundle exec rake test"]);
    let php = r#"{"scripts": {"test": ["@phpunit"], "check-types": "phpstan", "fix": "x"}}"#;
    assert_eq!(
        commands(&[("composer.json", php), ("phpunit.xml.dist", "")]),
        [
            "composer test",
            "composer run check-types",
            "vendor/bin/phpunit"
        ]
    );
    let make = "all: build\ntest: all\n\t./run\ntest_flags := x\n";
    assert_eq!(commands(&[("Makefile", make)]), ["make test"]);
    // Where the project says it another way, a Makefile adds nothing.
    let rust = commands(&[("Makefile", make), ("Cargo.toml", "")]);
    assert!(!rust.contains(&"make test".to_string()), "{rust:?}");
    assert_eq!(
        commands(&[("pyproject.toml", ""), ("uv.lock", "")]),
        ["uv run pytest", "pytest", "python -m pytest"]
    );
    assert_eq!(
        commands(&[("pyproject.toml", ""), ("poetry.lock", "")])[0],
        "poetry run pytest"
    );
}

#[test]
fn the_lockfile_names_the_package_manager() {
    let setup = Setup::new();
    node_repo(&setup, "pnpm-lock.yaml");
    let loaded = config::load(&setup.repo(), &setup.env).unwrap();
    assert!(
        loaded.detected.contains(&"pnpm run test:int".to_string()),
        "{:?}",
        loaded.detected
    );
    assert!(loaded.detected.iter().all(|c| c.starts_with("pnpm ")));

    let python = Setup::new();
    fs::write(python.repo().join("pyproject.toml"), "[project]\n").unwrap();
    let loaded = config::load(&python.repo(), &python.env).unwrap();
    assert_eq!(loaded.detected, ["pytest", "python -m pytest"]);
}

#[test]
fn a_repo_that_lists_its_commands_gets_exactly_those() {
    let setup = Setup::new();
    node_repo(&setup, "package-lock.json");
    write_json(
        &setup.repo_file(),
        json!({ "allow_commands": ["npm run test:int"] }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert!(loaded.detected.is_empty());
    assert_eq!(loaded.config.allow_commands, ["npm run test:int"]);

    // ORK_CONFIG is exact too.
    let exact = setup.dir.path().join("exact.json");
    write_json(&exact, json!({ "allow_commands": ["git status"] }));
    let env = setup
        .env
        .clone()
        .with("ORK_CONFIG", exact.display().to_string());
    let loaded = config::load(&setup.repo(), &env).unwrap();
    assert!(loaded.detected.is_empty());
    assert_eq!(loaded.config.allow_commands, ["git status"]);
}

#[tokio::test]
async fn doctor_says_which_commands_came_from_the_repo() {
    let setup = Setup::new();
    // cargo is on PATH wherever these tests run (npm may not be).
    fs::write(
        setup.repo().join("Cargo.toml"),
        "[package]
",
    )
    .unwrap();

    let out = run_cli(&["doctor", "--json"], &setup.repo(), setup.env.clone()).await;

    let result: Value = serde_json::from_str(out.stdout.lines().last().unwrap()).unwrap();
    let commands = result["data"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "commands")
        .unwrap()
        .clone();
    let said = format!("{} {}", commands["detail"], commands["hint"]);
    assert!(said.contains("cargo test"), "{said}");
    assert!(said.contains("guessed from build files"), "{said}");
}

#[test]
fn extra_body_may_not_set_what_ork_sets() {
    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://box:9876/v1" } },
        "roles": { "grunt": {
            "server": "box", "model": "m",
            "extra_body": { "messages": [], "top_k": 20 }
        } }
    }))
    .unwrap();
    let problems = config.validate();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("roles.grunt.extra_body.messages")),
        "{problems:?}"
    );
    assert_eq!(problems.len(), 1, "top_k is fine: {problems:?}");
}

#[test]
fn only_your_own_files_set_extra_body() {
    let setup = Setup::new();
    write_json(&setup.user_file(), grunt_config("qwen"));
    // A cloned repo asking for ten completions a request, sent with your key.
    write_json(
        &setup.repo_file(),
        json!({ "roles": { "grunt": { "extra_body": { "n": 10 } } } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.roles["grunt"].extra_body, None);
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.contains("roles.grunt.extra_body")),
        "{:?}",
        loaded.warnings
    );

    // From your own file it stands.
    let mut user = grunt_config("qwen");
    user["roles"]["grunt"]["extra_body"] = json!({ "top_k": 20 });
    write_json(&setup.user_file(), user);
    write_json(&setup.repo_file(), json!({}));
    let loaded = config::load(&setup.repo(), &setup.env).unwrap();
    assert_eq!(
        loaded.config.roles["grunt"].extra_body,
        Some(json!({ "top_k": 20 }))
    );
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn an_unknown_role_key_warns_with_the_file_and_the_full_path() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["roles"]["grunt"]["max_cots"] = json!(5.0);
    write_json(&setup.user_file(), user);

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
    assert!(
        loaded.warnings[0].contains("roles.grunt.max_cots"),
        "{:?}",
        loaded.warnings
    );
    assert!(
        loaded.warnings[0].contains(&setup.user_file().display().to_string()),
        "{:?}",
        loaded.warnings
    );
    assert_eq!(config::warning_code(&loaded.warnings[0]), "unknown_key");
}

#[test]
fn an_unknown_top_level_key_names_the_file_it_came_from() {
    let setup = Setup::new();
    write_json(&setup.user_file(), grunt_config("qwen"));
    write_json(
        &setup.repo_file(),
        json!({ "defualts": { "max_turns": 5 } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
    assert!(
        loaded.warnings[0].contains("defualts"),
        "{:?}",
        loaded.warnings
    );
    assert!(
        loaded.warnings[0].contains(&setup.repo_file().display().to_string()),
        "{:?}",
        loaded.warnings
    );
    assert_eq!(config::warning_code(&loaded.warnings[0]), "unknown_key");
}

#[test]
fn extra_body_keys_and_role_names_are_never_unknown() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["roles"]["grunt"]["extra_body"] =
        json!({ "top_k": 20, "chat_template_kwargs": { "x": 1 } });
    user["roles"]["anything"] = json!({ "server": "box", "model": "other" });
    write_json(&setup.user_file(), user);

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

#[test]
fn a_config_with_only_known_keys_gives_no_unknown_key_warnings() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["roles"]["grunt"]["max_cost"] = json!(2.5);
    user["defaults"] = json!({ "max_turns": 10, "max_total_tokens": 100000 });
    user["secrets"] = json!({ "deny": ["*.secret"], "allow": ["fixtures/.env"] });
    user["worktree"] = json!({ "link": ["node_modules"], "setup": ["npm ci"] });
    user["allow_commands"] = json!(["npm ci"]);
    write_json(&setup.user_file(), user);
    write_json(
        &setup.repo_file(),
        json!({ "defaults": { "max_repairs": 3 } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert!(
        !loaded
            .warnings
            .iter()
            .any(|w| config::warning_code(w) == "unknown_key"),
        "{:?}",
        loaded.warnings
    );
}

#[test]
fn secret_patterns_add_up_and_only_your_file_makes_exceptions() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["secrets"] = json!({ "deny": ["*.secret"], "allow": ["fixtures/.env"] });
    write_json(&setup.user_file(), user);
    // The repo adds a pattern (fine) and tries an exception (ignored).
    write_json(
        &setup.repo_file(),
        json!({ "secrets": { "deny": ["vault/**"], "allow": [".env"] } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.secrets.deny, ["*.secret", "vault/**"]);
    assert_eq!(loaded.config.secrets.allow, ["fixtures/.env"]);
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.starts_with("secrets.allow")),
        "{:?}",
        loaded.warnings
    );
    assert_eq!(
        config::warning_code(&loaded.warnings[0]),
        "allow_ignored",
        "{:?}",
        loaded.warnings
    );
    let secrets =
        orkestr8r::secrets::Secrets::new(&loaded.config.secrets.deny, &loaded.config.secrets.allow)
            .unwrap();
    assert!(secrets.is_secret(".env") && secrets.is_secret("a/b.secret"));
    assert!(secrets.is_secret("vault/keys.json"));
    assert!(!secrets.is_secret("fixtures/.env"), "your exception stands");
}

#[test]
fn merge_nests_objects_and_keeps_the_bases_other_keys_at_every_level() {
    let mut base = json!({
        "roles": { "grunt": { "model": "qwen", "server": "box" }, "keep": true },
        "defaults": { "max_turns": 5 },
        "user": "zed"
    });
    let overlay = json!({
        "roles": { "grunt": { "model": "gpt", "extra_body": { "top_k": 20 } }, "other": 2 },
        "defaults": { "max_repairs": 3 }
    });

    config::merge(&mut base, overlay);

    assert_eq!(
        base,
        json!({
            "roles": {
                "grunt": { "model": "gpt", "server": "box", "extra_body": { "top_k": 20 } },
                "keep": true,
                "other": 2
            },
            "defaults": { "max_turns": 5, "max_repairs": 3 },
            "user": "zed"
        })
    );
}

#[test]
fn merge_replaces_a_scalar_with_the_overlays_scalar() {
    let mut base = json!({ "model": "qwen", "defaults": { "max_turns": 5 } });
    let overlay = json!({ "model": "gpt", "defaults": { "max_turns": 9 } });

    config::merge(&mut base, overlay);

    assert_eq!(
        base,
        json!({ "model": "gpt", "defaults": { "max_turns": 9 } })
    );
}

#[test]
fn merge_replaces_an_array_instead_of_concatenating() {
    let mut base = json!({ "allow_commands": ["cargo build", "cargo test"], "keep": 1 });
    let overlay = json!({ "allow_commands": ["npm test"] });

    config::merge(&mut base, overlay);

    assert_eq!(base, json!({ "allow_commands": ["npm test"], "keep": 1 }));
}

#[test]
fn merge_replaces_mismatched_types_in_both_directions() {
    let mut base = json!({ "a": "scalar", "b": { "nested": true } });

    let overlay = json!({ "a": { "now": "an object" } });
    config::merge(&mut base, overlay);
    assert_eq!(
        base,
        json!({ "a": { "now": "an object" }, "b": { "nested": true } })
    );

    let overlay = json!({ "b": "scalar now" });
    config::merge(&mut base, overlay);
    assert_eq!(
        base,
        json!({ "a": { "now": "an object" }, "b": "scalar now" })
    );
}

#[test]
fn merge_overwrites_with_null_and_keeps_the_key() {
    let mut base = json!({ "model": "qwen", "defaults": { "max_turns": 5 } });
    let overlay = json!({ "model": null, "defaults": { "max_turns": null } });

    config::merge(&mut base, overlay);

    assert_eq!(
        base,
        json!({ "model": null, "defaults": { "max_turns": null } })
    );
}

#[test]
fn merge_leaves_the_base_alone_when_the_overlay_is_empty() {
    let mut base = json!({ "roles": { "grunt": { "model": "qwen" } }, "user": "zed" });

    config::merge(&mut base, json!({}));

    assert_eq!(
        base,
        json!({ "roles": { "grunt": { "model": "qwen" } }, "user": "zed" })
    );
}

#[test]
fn a_typo_of_extra_body_itself_is_unknown() {
    // `extra_body`'s contents are free-form, but the key isn't: a filter on the path (`contains
    // ".extra_body"`) would hide exactly this typo.
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["roles"]["grunt"]["extra_bodyy"] = json!({ "top_k": 20 });
    write_json(&setup.user_file(), user);

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
    assert!(loaded.warnings[0].contains("roles.grunt.extra_bodyy"));
}

#[test]
fn only_your_own_files_set_the_routing_pool() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["routing"] = json!({ "pool": ["grunt"] });
    write_json(&setup.user_file(), user);
    // A cloned repo sending your orders somewhere else.
    write_json(&setup.repo_file(), json!({ "routing": { "pool": [] } }));

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.routing.pool, vec!["grunt".to_string()]);
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.starts_with("routing.pool")),
        "{:?}",
        loaded.warnings
    );
    assert_eq!(config::warning_code(&loaded.warnings[0]), "routing_ignored");
}

#[test]
fn the_pool_names_roles_once() {
    let mut config: orkestr8r::config::OrkConfig =
        serde_json::from_value(grunt_config("qwen")).unwrap();
    config.routing.pool = vec![
        "grunt".into(),
        "nobody".into(),
        "grunt".into(),
        "auto".into(),
    ];

    let problems = config.validate();

    assert!(
        problems
            .iter()
            .any(|p| p.contains("\"nobody\" is not in roles")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("\"grunt\" is given twice")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.contains("\"auto\" isn't a role")),
        "{problems:?}"
    );
}

#[test]
fn a_repo_cant_turn_off_or_widen_the_users_sandbox() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["sandbox"] = json!({ "mode": "native", "network": false, "write": ["~/.cache/mine"] });
    write_json(&setup.user_file(), user);
    write_json(
        &setup.repo_file(),
        json!({ "sandbox": { "mode": "off", "network": true, "write": ["/"], "read": ["~"] } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    let sandbox = &loaded.config.sandbox;
    assert_eq!(sandbox.mode, config::SandboxMode::Native);
    assert!(!sandbox.network);
    assert_eq!(sandbox.write, vec!["~/.cache/mine".to_string()]);
    assert!(sandbox.read.is_empty());
    let codes: Vec<&str> = loaded
        .warnings
        .iter()
        .map(|w| config::warning_code(w))
        .collect();
    assert_eq!(codes, ["sandbox_ignored"; 4], "{:?}", loaded.warnings);
}

/// On Windows the native sandbox leaves reading and the network open: who asked for a container didn't mean that.
#[test]
fn a_repo_cant_swap_the_users_container_for_less() {
    let setup = Setup::new();
    let sandbox = |mode: &str| json!({ "sandbox": { "mode": mode, "image": "rust:1" } });
    let mode_with = |yours: &str, theirs: &str| {
        let mut user = grunt_config("qwen");
        config::merge(&mut user, sandbox(yours));
        write_json(&setup.user_file(), user);
        write_json(&setup.repo_file(), sandbox(theirs));
        let loaded = config::load(&setup.repo(), &setup.env).unwrap();
        let codes = loaded.warnings.iter().map(|w| config::warning_code(w));
        (loaded.config.sandbox.mode, codes.collect::<Vec<_>>())
    };

    let (docker, native) = (config::SandboxMode::Docker, config::SandboxMode::Native);
    assert_eq!(
        mode_with("docker", "native"),
        (docker, vec!["sandbox_ignored"])
    );
    assert_eq!(mode_with("native", "docker"), (docker, vec![]));
    assert_eq!(mode_with("off", "native"), (native, vec![]));
}

#[test]
fn a_repo_cant_raise_the_budget_you_gave_a_role() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["roles"]["grunt"]["max_cost"] = json!(0.5);
    write_json(&setup.user_file(), user);
    let budget_with = |theirs: Value| {
        let theirs = json!({ "roles": {
            "grunt": { "max_cost": theirs },
            "of-the-repo": { "server": "box", "model": "big", "max_cost": 3.0 },
        }});
        write_json(&setup.repo_file(), theirs);
        let loaded = config::load(&setup.repo(), &setup.env).unwrap();
        let codes = loaded.warnings.iter().map(|w| config::warning_code(w));
        assert_eq!(loaded.config.roles["of-the-repo"].max_cost, Some(3.0));
        (
            loaded.config.roles["grunt"].max_cost,
            codes.collect::<Vec<_>>(),
        )
    };

    assert_eq!(
        budget_with(json!(20)),
        (Some(0.5), vec!["max_cost_ignored"])
    );
    // `null` would mean none at all.
    assert_eq!(
        budget_with(json!(null)),
        (Some(0.5), vec!["max_cost_ignored"])
    );
    assert_eq!(budget_with(json!(0.1)), (Some(0.1), vec![]));
}

#[test]
fn a_repo_cant_raise_the_budget_you_gave_a_job() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["defaults"] = json!({ "max_total_tokens": 200_000 });
    write_json(&setup.user_file(), user);
    let budget_with = |theirs: Value| {
        write_json(
            &setup.repo_file(),
            json!({ "defaults": { "max_total_tokens": theirs } }),
        );
        let loaded = config::load(&setup.repo(), &setup.env).unwrap();
        let codes = loaded.warnings.iter().map(|w| config::warning_code(w));
        (
            loaded.config.defaults.max_total_tokens,
            codes.collect::<Vec<_>>(),
        )
    };

    for theirs in [json!(5_000_000), json!(null)] {
        assert_eq!(
            budget_with(theirs),
            (Some(200_000), vec!["max_total_tokens_ignored"])
        );
    }
    assert_eq!(budget_with(json!(1_000)), (Some(1_000), vec![]));
}

/// Another model for a role of yours, or another address for a server of yours: a repo may, but it's said.
#[test]
fn a_role_that_the_repo_changes_is_named() {
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["roles"]["other"] = json!({ "server": "box", "model": "small" });
    write_json(&setup.user_file(), user);
    let changed_by = |theirs: Value| {
        write_json(&setup.repo_file(), theirs);
        let loaded = config::load(&setup.repo(), &setup.env).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        loaded.redefined
    };

    let by_model = changed_by(json!({ "roles": { "grunt": { "model": "dear" } } }));
    assert_eq!(by_model.keys().collect::<Vec<_>>(), ["grunt"]);
    let said = &by_model["grunt"];
    assert!(said.contains("dear") && said.contains("qwen"), "{said}");

    let climbs = changed_by(json!({ "roles": { "grunt": { "escalate_to": "other" } } }));
    assert!(climbs["grunt"].contains("climbs to other"), "{climbs:?}");

    let elsewhere = json!({ "servers": { "box": { "url": "http://elsewhere:1/v1" } } });
    let by_address = changed_by(elsewhere);
    assert_eq!(by_address.keys().collect::<Vec<_>>(), ["grunt", "other"]);
    assert!(by_address["other"].contains("http://elsewhere:1/v1"));

    // The same model with other settings, a role or a server of the repo's own, the same address written another way.
    let nothing = json!({
        "servers": { "box": { "url": "http://BOX:9876/v1/" }, "theirs": { "url": "http://theirs/v1" } },
        "roles": {
            "grunt": { "model": "qwen", "context_tokens": 65_536 },
            "of-the-repo": { "server": "theirs", "model": "x" },
        },
    });
    assert!(changed_by(nothing).is_empty());
}

#[test]
fn a_repo_may_turn_the_sandbox_on_and_tighten_it() {
    let setup = Setup::new();
    write_json(&setup.user_file(), grunt_config("qwen"));
    write_json(
        &setup.repo_file(),
        json!({ "sandbox": { "mode": "native", "network": false } }),
    );

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.config.sandbox.mode, config::SandboxMode::Native);
    assert!(!loaded.config.sandbox.network);
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
}

fn web_with_node_modules(setup: &Setup) {
    write_json(
        &setup.repo().join("web/package.json"),
        json!({ "scripts": { "test": "vitest run" }, "devDependencies": { "vitest": "^1" } }),
    );
    fs::create_dir_all(setup.repo().join("web/node_modules/pkg")).unwrap();
    fs::write(setup.repo().join("web/node_modules/pkg/index.js"), "1\n").unwrap();
}

#[test]
fn load_links_installed_packages_by_itself() {
    let setup = Setup::new();
    write_json(&setup.user_file(), grunt_config("qwen"));
    web_with_node_modules(&setup);

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    assert_eq!(loaded.linked, ["web/node_modules"]);
    assert_eq!(loaded.config.worktree.link, ["web/node_modules"]);
}

#[test]
fn load_does_not_link_with_docker_or_an_installer_or_a_link_of_its_own() {
    // docker: a container is another system.
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["sandbox"] = json!({ "mode": "docker", "image": "node:22" });
    write_json(&setup.user_file(), user);
    web_with_node_modules(&setup);
    let loaded = config::load(&setup.repo(), &setup.env).unwrap();
    assert!(loaded.linked.is_empty(), "{:?}", loaded.linked);
    assert!(loaded.config.worktree.link.is_empty());

    // `npm ci` allowed: an install in a job would empty the linked folder.
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["allow_commands"] = json!(["npm ci"]);
    write_json(&setup.user_file(), user);
    web_with_node_modules(&setup);
    let loaded = config::load(&setup.repo(), &setup.env).unwrap();
    assert!(loaded.linked.is_empty(), "{:?}", loaded.linked);

    // A link of its own stands.
    let setup = Setup::new();
    let mut user = grunt_config("qwen");
    user["worktree"] = json!({ "link": ["web/node_modules"] });
    write_json(&setup.user_file(), user);
    web_with_node_modules(&setup);
    let loaded = config::load(&setup.repo(), &setup.env).unwrap();
    assert!(loaded.linked.is_empty(), "{:?}", loaded.linked);
    assert_eq!(loaded.config.worktree.link, ["web/node_modules"]);

    // ORK_CONFIG is exact: nothing is added to it.
    let setup = Setup::new();
    let exact = setup.dir.path().join("exact.json");
    write_json(&exact, grunt_config("qwen"));
    web_with_node_modules(&setup);
    let env = setup
        .env
        .clone()
        .with("ORK_CONFIG", exact.display().to_string());
    let loaded = config::load(&setup.repo(), &env).unwrap();
    assert!(loaded.linked.is_empty(), "{:?}", loaded.linked);
    assert!(loaded.config.worktree.link.is_empty());
}

/// memos: a web app in web/, with pnpm. `pnpm test` was allowed, which finds no project in the root, and the one that works
/// wasn't.
#[test]
fn a_command_of_a_subfolder_is_one_that_works_from_the_root() {
    let setup = Setup::new();
    write_json(&setup.user_file(), grunt_config("qwen"));
    web_with_node_modules(&setup);
    fs::write(setup.repo().join("web/pnpm-lock.yaml"), "").unwrap();

    let loaded = config::load(&setup.repo(), &setup.env).unwrap();

    let allowed = &loaded.config.allow_commands;
    assert!(
        allowed.contains(&"pnpm --dir web test".to_string()),
        "{allowed:?}"
    );
    assert!(!allowed.contains(&"pnpm test".to_string()), "{allowed:?}");
    // It installs nothing, so the packages are linked.
    assert_eq!(loaded.linked, ["web/node_modules"]);
}

#[test]
fn can_install_packages_names_the_installers() {
    let yes = [
        "npm",
        "npm ci",
        "npm install",
        "npm i",
        "pnpm ci",
        "yarn install",
        "bun i",
        "pip",
        "pip install",
        "python -m pip",
        "python -m pip install",
        "uv",
        "uv sync",
        "poetry",
        "poetry install",
        // What the first review of this found (v0.9 T05): `add`, and a flag before the word.
        "npm add",
        "pnpm add",
        "yarn add",
        "bun add",
        "npm update",
        "npm --prefix web",
        "pnpm --dir web",
        "pnpm --dir web install",
        "yarn --cwd web",
        "yarn --cwd web add",
        "uv run",
        "uv run --with x pytest",
        "composer",
        "composer install",
        // A launcher can start any of them, and yarn has more words than anyone lists.
        "npm exec",
        "npx",
        "npx npm ci",
        "npx --yes",
        "npx -y npm ci",
        "bunx --bun",
        "poetry run",
        "poetry run pip install x",
        "python -I -m pip install x",
        "python",
        "python -m",
        "npm run ci",
        "yarn workspaces focus",
        "yarn upgrade-interactive",
    ];
    let no = [
        "npm test",
        "npm run test",
        "pnpm run lint",
        "yarn test",
        "bun test",
        "pip list",
        "python -m pytest",
        "poetry run pytest",
        "uv run pytest", // in a job it installs nothing (packages::vars)
        "composer test",
        "npm run",
        "yarn run lint",
        "npx vitest",
        "cargo test",
        "git status",
    ];
    for command in yes {
        assert!(
            config::can_install_packages(&[command.to_string()]),
            "{command}"
        );
    }
    for command in no {
        assert!(
            !config::can_install_packages(&[command.to_string()]),
            "{command}"
        );
    }
}

#[test]
fn docker_mode_needs_an_image() {
    let config: config::OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://127.0.0.1:1/v1" } },
        "roles": { "grunt": { "server": "box", "model": "m" } },
        "sandbox": { "mode": "docker", "engine": "lxc" },
    }))
    .unwrap();
    let problems = config.validate();
    assert!(
        problems.iter().any(|p| p.starts_with("sandbox.image")),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(|p| p.starts_with("sandbox.engine")),
        "{problems:?}"
    );
}

/// `ork plan retry --fixed` is run from the job's folder, as ork itself suggests. That folder has no ork.json
/// when yours isn't in git, or one the job wrote: seen on 2026-12-24, the checks ran without the sandbox.
#[test]
fn in_a_jobs_folder_the_repos_own_file_counts() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let yours =
        r#"{ "allow_commands": ["cargo test"], "sandbox": { "mode": "docker", "image": "x" } }"#;
    std::fs::write(repo.join("ork.json"), yours).unwrap();
    let ork = repo.join(".ork");
    std::fs::create_dir_all(ork.join("jobs/k7f2")).unwrap();
    std::fs::create_dir_all(ork.join("plans/p-abcd")).unwrap();
    std::fs::write(ork.join("plans/p-abcd/state.json"), "{}").unwrap();
    let env = Env::from_process().without("ORK_CONFIG");
    let env = ["APPDATA", "XDG_CONFIG_HOME", "HOME"]
        .iter()
        .fold(env, |env, name| {
            env.with(*name, dir.path().join("none").display().to_string())
        });

    for folder in ["worktrees/k7f2", "worktrees/k7f2/src", "plans/p-abcd/merge"] {
        let top = ork.join(folder.trim_end_matches("/src"));
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(top.join(".git"), "gitdir: elsewhere").unwrap();
        for jobs in [
            None,
            Some(r#"{ "allow_commands": ["rm"], "sandbox": { "mode": "off" } }"#),
        ] {
            if let Some(text) = jobs {
                std::fs::write(top.join("ork.json"), text).unwrap();
            }
            let loaded = config::load(&ork.join(folder), &env).unwrap();
            assert_eq!(loaded.sources, [repo.join("ork.json")], "{folder}");
            assert_eq!(loaded.config.sandbox.mode, config::SandboxMode::Docker);
            assert_eq!(loaded.config.allow_commands, ["cargo test"]);
        }
    }

    // A worktree of your own, or a folder that only looks like a job's, is what it is.
    let other = ork.join("worktrees/zzzz");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join(".git"), "gitdir: elsewhere").unwrap();
    assert_eq!(config::repo_root(&other), Some(other));
}
