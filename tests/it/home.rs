//! The home folder of a sandboxed job (v0.9.8 T05, #290): what it has of yours, what it doesn't, and what tools are told.

use std::path::{Path, PathBuf};

use orkestr8r::config::SandboxConfig;
use orkestr8r::env::Env;
use orkestr8r::sandbox::home::{Home, clear};
use orkestr8r::sandbox::{Policy, policy_for};
use tempfile::TempDir;

/// Your machine: a home folder, a checkout in it and a job's folder.
struct Machine {
    _temp: TempDir,
    home: PathBuf,
    repo: PathBuf,
    worktree: PathBuf,
    /// Where jobs' home folders are.
    homes: PathBuf,
    tmp: PathBuf,
    env: Env,
}

fn machine(files: &[&str]) -> Machine {
    let temp = TempDir::new().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let home = root.join("you");
    for file in files {
        let path = home.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "yours\n").unwrap();
    }
    let repo = home.join("project");
    let worktree = repo.join(".ork/worktrees/k7f2");
    let (homes, tmp) = (root.join("state/homes"), root.join("tmp"));
    for dir in [&repo.join(".git"), &worktree, &tmp] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let env = Env::default().with(
        if cfg!(windows) { "USERPROFILE" } else { "HOME" },
        home.to_string_lossy(),
    );
    Machine {
        _temp: temp,
        home,
        repo,
        worktree,
        homes,
        tmp,
        env,
    }
}

impl Machine {
    fn on_path(mut self, dirs: &[&str]) -> Self {
        let dirs = dirs.iter().map(|dir| self.home.join(dir));
        let path = std::env::join_paths(dirs).unwrap();
        self.env = self.env.with("PATH", path.to_string_lossy());
        self
    }

    fn policy(&self, config: &SandboxConfig) -> Policy {
        let (repo, worktree) = (&self.repo, &self.worktree);
        policy_for(config, &self.env, repo, worktree, &self.tmp, None, &[])
    }

    /// Makes the job's home folder.
    fn fill(&self, config: &SandboxConfig) -> Home {
        let mut home = Home::new(&self.homes, "k7f2").unwrap();
        let policy = self.policy(config);
        home.fill(&self.env, &policy, &self.repo, &self.tmp)
            .unwrap();
        home
    }
}

fn told<'a>(home: &'a Home, name: &str) -> Option<&'a str> {
    let (_, value) = home.vars.iter().rev().find(|(var, _)| var == name)?;
    Some(value)
}

fn reads(policy: &Policy, path: &Path) -> bool {
    policy.read.iter().any(|dir| path.starts_with(dir))
}

/// `~/.docker/bin` and `~/.fly/bin` are on many PATHs, and beside them is your login.
#[test]
fn a_login_beside_a_program_on_the_path_stays_private() {
    let machine = machine(&[
        ".docker/bin/docker-ai",
        ".docker/config.json",
        ".pyenv/shims/python",
        ".pyenv/versions/3.14/bin/python",
        "tools/zig/bin/zig",
        "tools/zig/lib/std.zig",
        ".gem/ruby/3.4.0/bin/rake",
        ".gem/credentials",
        "go/bin/dlv",
        "go/pkg/mod/x",
        "go/src/other-project/.env",
        ".m2/settings.xml",
        ".npmrc",
    ])
    .on_path(&[".docker/bin", ".pyenv/shims", "tools/zig/bin", "go/bin"]);

    let policy = machine.policy(&SandboxConfig::default());

    let open = |path: &str| reads(&policy, &machine.home.join(path));
    assert!(open(".docker/bin/docker-ai"));
    assert!(
        open(".pyenv/versions/3.14/bin/python"),
        "a known tool: all of it"
    );
    assert!(open("tools/zig/lib/std.zig"), "not a folder with a dot");
    assert!(open(".gem/ruby/3.4.0/bin/rake"));
    assert!(open("go/bin/dlv") && open("go/pkg/mod/x"));
    for private in [
        ".docker/config.json",
        ".gem/credentials",
        "go/src/other-project/.env",
        ".m2/settings.xml",
        ".npmrc",
    ] {
        assert!(!open(private), "{private}: {:?}", policy.read);
    }
}

/// Whoever keeps their settings in a repo has links there.
#[cfg(unix)]
#[test]
fn a_login_is_private_by_either_name() {
    let machine = machine(&[
        "dotfiles/docker/bin/docker-ai",
        "dotfiles/docker/config.json",
        "dotfiles/bundle/config",
        "dotfiles/bundle/ruby/x",
        ".config/composer/bin/x",
        ".config/composer/auth.json",
    ])
    .on_path(&[".docker/bin", ".config/composer/bin"]);
    let at = |path: &str| machine.home.join(path);
    std::os::unix::fs::symlink(at("dotfiles/docker"), at(".docker")).unwrap();
    std::os::unix::fs::symlink(at("dotfiles/bundle"), at(".bundle")).unwrap();
    let env = machine.env.clone();
    let env = env.with("BUNDLE_PATH", at(".bundle").to_string_lossy());
    let machine = Machine { env, ..machine };

    let policy = machine.policy(&SandboxConfig::default());

    let open = |path: &str| reads(&policy, &machine.home.join(path));
    assert!(open("dotfiles/docker/bin/docker-ai") && open("dotfiles/bundle/ruby/x"));
    assert!(open(".config/composer/bin/x"));
    for private in [
        "dotfiles/docker/config.json",
        "dotfiles/bundle/config",
        ".config/composer/auth.json",
    ] {
        assert!(!open(private), "{private}: {:?}", policy.read);
    }
}

/// A variable that's meant for a tool's folder can name one with a login in it.
#[test]
fn a_variable_doesnt_open_a_login_either() {
    let mut machine = machine(&[
        ".bundle/config",
        ".bundle/ruby/3.4.0/gems/rack/rack.rb",
        ".m2/settings.xml",
        ".m2/repository/junit/x",
        "jdk/lib/modules",
        "jdk/release",
    ]);
    for (var, dir) in [
        ("BUNDLE_PATH", ".bundle"),
        ("M2_HOME", ".m2"),
        ("JAVA_HOME", "jdk"),
    ] {
        let dir = machine.home.join(dir);
        machine.env = machine.env.with(var, dir.to_string_lossy());
    }

    let policy = machine.policy(&SandboxConfig::default());

    let open = |path: &str| reads(&policy, &machine.home.join(path));
    assert!(open(".bundle/ruby/3.4.0/gems/rack/rack.rb"));
    assert!(open(".m2/repository/junit/x"));
    assert!(open("jdk/lib/modules") && open("jdk/release"));
    for private in [".bundle/config", ".m2/settings.xml"] {
        assert!(!open(private), "{private}: {:?}", policy.read);
    }
}

/// Tools look in the folders above theirs, and some stop at a file they can't read. One that the job has too says nothing new.
#[test]
fn a_file_of_your_checkout_that_the_job_has_too_can_be_read() {
    let machine = machine(&[]);
    let write = |dir: &Path, name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(&machine.repo, "nuget.config", "<configuration/>\n");
    write(&machine.worktree, "nuget.config", "<configuration/>\n");
    // Yours has a token since.
    write(&machine.repo, ".npmrc", "token=1\n");
    write(&machine.worktree, ".npmrc", "\n");
    write(&machine.repo, ".env", "KEY=1\n");
    // npm asks each package of a workspace above for its name.
    write(
        &machine.repo,
        "package.json",
        r#"{ "workspaces": ["packages/*"] }"#,
    );
    write(
        &machine.repo,
        "packages/a/package.json",
        r#"{ "name": "a", "version": "2" }"#,
    );
    write(&machine.repo, "packages/a/index.js", "\n");

    let policy = machine.policy(&SandboxConfig::default());

    let open = |path: &str| reads(&policy, &machine.repo.join(path));
    assert!(open("nuget.config"));
    assert!(open("packages/a/package.json"));
    for private in [".npmrc", ".env", "packages/a/index.js"] {
        assert!(!open(private), "{private}: {:?}", policy.read);
    }
    assert!(policy.list.contains(&machine.repo), "names only");
}

#[cfg(unix)]
#[test]
fn a_job_finds_your_tools_in_its_own_home_and_nothing_else_of_yours() {
    let machine = machine(&[
        ".cargo/registry/x",
        ".cargo/credentials.toml",
        ".rustup/toolchains/x",
        ".pyenv/shims/python",
        "go/pkg/mod/x",
        ".m2/settings.xml",
        ".npmrc",
        ".ssh/id_ed25519",
        ".gitconfig",
        "notes/today.md",
    ])
    .on_path(&[".pyenv/shims"]);

    let home = machine.fill(&SandboxConfig::default());

    let own = |path: &str| home.dir.join(path);
    let real = |path: &str| dunce::canonicalize(own(path)).ok();
    assert_eq!(told(&home, "HOME"), home.dir.to_str());
    assert_eq!(real("go/pkg"), Some(machine.home.join("go/pkg")));
    assert_eq!(real(".pyenv"), Some(machine.home.join(".pyenv")));
    for gone in [".m2/settings.xml", ".npmrc", ".ssh", "notes", "project"] {
        assert!(own(gone).symlink_metadata().is_err(), "{gone}");
    }
    // cargo takes a registry somewhere else for other packages.
    let cargo = machine.home.join(".cargo");
    assert_eq!(told(&home, "CARGO_HOME"), cargo.to_str());
    // Tests that commit need somebody to be the author, and it isn't you.
    let git = std::fs::read_to_string(own(".gitconfig")).unwrap();
    assert!(
        git.contains("name = ork") && !git.contains("yours"),
        "{git}"
    );
    // Java doesn't go by HOME.
    let java = told(&home, "JAVA_TOOL_OPTIONS").unwrap();
    assert!(
        java.contains(&format!("-Duser.home={}\"", home.dir.display())),
        "{java}"
    );
}

/// What `sandbox.write` opens is yours, not a new one: whoever wrote it there wants the cache to stay.
#[cfg(unix)]
#[test]
fn a_cache_that_you_let_jobs_write_stays_yours() {
    let mut machine = machine(&[".cache/go-build/x", ".m2/repository/x", "elsewhere/deno/x"]);
    machine.env = machine
        .env
        .with(
            "DENO_DIR",
            machine.home.join("elsewhere/deno").to_string_lossy(),
        )
        .with(
            "GOCACHE",
            machine.home.join("elsewhere/go").to_string_lossy(),
        );
    let config = SandboxConfig {
        write: ["~/.cache/go-build", "~/.m2/repository", "~/elsewhere/deno"]
            .map(String::from)
            .to_vec(),
        ..SandboxConfig::default()
    };

    let home = machine.fill(&config);

    let go = dunce::canonicalize(home.dir.join(".cache/go-build")).unwrap();
    assert_eq!(go, machine.home.join(".cache/go-build"));
    assert_eq!(told(&home, "MAVEN_ARGS"), None);
    assert_eq!(told(&home, "DENO_DIR"), None);
    // One that you moved, and that a job may not write.
    let moved = home.cache().join("go-build");
    assert_eq!(told(&home, "GOCACHE"), moved.to_str());
}

#[test]
fn maven_gradle_and_nuget_get_a_store_of_their_own_with_yours_behind_it() {
    let dist = ".gradle/wrapper/dists/gradle-9.2-bin/abc";
    let machine = machine(&[
        ".m2/repository/junit/x",
        ".nuget/packages/x",
        ".gradle/caches/modules-2/files-2.1/x",
        ".gradle/gradle.properties",
        &format!("{dist}/gradle-9.2/bin/gradle"),
        &format!("{dist}/gradle-9.2-bin.zip.ok"),
        &format!("{dist}/gradle-9.2-bin.zip.lck"),
    ]);

    let home = machine.fill(&SandboxConfig::default());

    let maven = told(&home, "MAVEN_ARGS").unwrap();
    let (own, yours) = (&home.dir, &machine.home);
    let store = home.cache().join("maven").display().to_string();
    assert!(
        maven.contains(&format!("-Dmaven.repo.local={store}")),
        "{maven}"
    );
    let behind = yours.join(".m2/repository").display().to_string();
    assert!(
        maven.contains(&format!("-Dmaven.repo.local.tail={behind}")),
        "{maven}"
    );
    let packages = yours.join(".nuget/packages");
    assert_eq!(told(&home, "NUGET_FALLBACK_PACKAGES"), packages.to_str());

    let gradle = own.join(".gradle");
    assert_eq!(told(&home, "GRADLE_USER_HOME"), gradle.to_str());
    let caches = yours.join(".gradle/caches");
    // As paths: on Windows a slash is as good as the other one.
    let told_path = told(&home, "GRADLE_RO_DEP_CACHE").map(Path::new);
    assert_eq!(told_path, Some(caches.as_path()));
    // A daemon would outlive the job; and yours may have a password.
    let settings = std::fs::read_to_string(gradle.join("gradle.properties")).unwrap();
    assert_eq!(settings, "org.gradle.daemon=false\n");
    let place = own.join(dist);
    assert!(place.join("gradle-9.2/bin/gradle").is_file());
    assert!(place.join("gradle-9.2-bin.zip.ok").is_file());
    assert!(!place.join("gradle-9.2-bin.zip.lck").exists());
    // The wrapper locks a file beside it: that's the job's own folder.
    std::fs::write(place.join("gradle-9.2-bin.zip.lck"), "").unwrap();

    clear(home.root()).unwrap();
    assert!(yours.join(dist).join("gradle-9.2/bin/gradle").is_file());
}

/// A line in a tool's settings can make any test pass, and the job's diff wouldn't show it. So each round of checks has a home
/// folder where nothing of the job's has been, at another path; what takes long to make is the same.
#[test]
fn a_round_of_checks_has_a_new_home_and_the_same_caches() {
    let machine = machine(&["go/pkg/mod/x", ".gradle/caches/modules-2/x"]);
    let home = machine.fill(&SandboxConfig::default());
    // What a model's command could leave.
    std::fs::write(home.dir.join(".npmrc"), "script-shell=true\n").unwrap();
    std::fs::create_dir_all(home.dir.join(".config/go")).unwrap();
    std::fs::write(home.dir.join(".config/go/env"), "GOFLAGS=-run=^$\n").unwrap();
    std::fs::write(home.dir.join(".gradle/init.gradle"), "").unwrap();
    std::fs::write(home.dir.join(".gradle/caches/built"), "").unwrap();

    let mut new = home.another().unwrap();
    new.fill_again().unwrap();

    assert_ne!(new.dir, home.dir);
    for gone in [".npmrc", ".config/go/env", ".gradle/init.gradle"] {
        assert!(!new.dir.join(gone).exists(), "{gone}");
    }
    assert!(new.dir.join(".gradle/gradle.properties").is_file());
    assert!(new.dir.join(".gradle/caches/built").is_file());
    assert_eq!(told(&new, "GOCACHE"), told(&home, "GOCACHE"));
    assert_eq!(
        told(&new, "GRADLE_USER_HOME"),
        new.dir.join(".gradle").to_str()
    );
    if cfg!(unix) {
        assert!(new.dir.join("go/pkg/mod/x").is_file());
        assert_eq!(told(&new, "HOME"), new.dir.to_str());
    }
    // The same job again: nothing of the first time is there, nor at the same path.
    let again = Home::new(&machine.homes, "k7f2").unwrap();
    assert!(!home.root().exists());
    assert_ne!(again.root(), home.root());
}

/// Go makes what it downloads read-only, folders too. A link is taken out, and what it leads to stays as it is.
#[cfg(unix)]
#[test]
fn a_home_folder_goes_whatever_a_job_left_in_it() {
    use std::os::unix::fs::PermissionsExt;
    let machine = machine(&["mine/file"]);
    let home = Home::new(&machine.homes, "k7f2").unwrap();
    let deep = home.dir.join("go/pkg/mod/x@v1");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("x.go"), "").unwrap();
    let mine = machine.home.join("mine");
    std::os::unix::fs::symlink(&mine, deep.join("link")).unwrap();
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(&mine, 0o500);
    mode(&deep, 0o555);

    clear(home.root()).unwrap();

    assert!(!home.root().exists());
    assert!(mine.join("file").is_file());
    let left = mine.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(left, 0o500, "nothing of yours was opened up");
    // Nothing there: fine too.
    clear(home.root()).unwrap();
}

/// On Windows a job reads what you can, so its home stays yours. What it writes doesn't.
#[cfg(windows)]
#[test]
fn on_windows_only_the_caches_move() {
    let machine = machine(&[".npmrc"]);

    let home = machine.fill(&SandboxConfig::default());

    assert_eq!(told(&home, "HOME"), None);
    for (var, place) in [("GOCACHE", "go-build"), ("npm_config_cache", "npm")] {
        let own = home.cache().join(place);
        assert_eq!(told(&home, var), own.to_str(), "{var}");
    }
}

/// The whole way: a job's commands in the sandbox, as ork starts them.
#[cfg(all(target_os = "linux", feature = "testtool"))]
#[tokio::test]
async fn a_sandboxed_command_writes_in_its_home_and_its_temp_folder_is_in_no_repo() {
    use std::time::Duration;

    use crate::support::events::CollectSink;
    use orkestr8r::checks::CheckRunner;
    use orkestr8r::config::{OrkConfig, SandboxMode};
    use orkestr8r::process::{CommandPolicy, ProcessRunner, ProcessSpec};
    use orkestr8r::sandbox::{Finish, prepare};
    use tokio_util::sync::CancellationToken;

    if !crate::sandbox::linux::landlock_at_least(2) {
        return;
    }
    let mut machine = machine(&[".npmrc", "go/pkg/mod/x"]);
    let job_dir = machine.repo.join(".ork/jobs/k7f2");
    std::fs::create_dir_all(&job_dir).unwrap();
    let path = std::env::var("PATH").unwrap();
    machine.env = machine
        .env
        .with("PATH", path)
        .with("TMPDIR", machine.tmp.to_string_lossy())
        .with("ORK_STATE_DIR", machine.tmp.join("state").to_string_lossy())
        .with("ORK_EXE", env!("CARGO_BIN_EXE_ork"));
    let mut config = OrkConfig::default();
    config.sandbox.mode = SandboxMode::Native;
    let tool = Path::new(env!("CARGO_BIN_EXE_ork-testtool"));
    config.sandbox.read = vec![tool.parent().unwrap().display().to_string()];
    let (env, repo, worktree) = (&machine.env, &machine.repo, &machine.worktree);
    let sandbox = prepare(&config, env, repo, worktree, &job_dir)
        .unwrap()
        .unwrap();
    assert!(!sandbox.tmp.starts_with(repo), "{:?}", sandbox.tmp);
    let home = sandbox.home.clone().unwrap();
    let own = home.dir.clone();
    assert!(!own.starts_with(repo), "{own:?}");
    let finish = Finish::new(&sandbox, worktree, None);
    let tmp = sandbox.tmp.clone();
    let runner = ProcessRunner::new(env.clone()).with_sandbox(sandbox);
    let run = async |args: &[&str]| {
        let tool = env!("CARGO_BIN_EXE_ork-testtool");
        let argv = [&[tool], args].concat();
        let spec = ProcessSpec {
            argv: argv.iter().map(|arg| arg.to_string()).collect(),
            cwd: worktree.clone(),
            timeout: Duration::from_secs(20),
        };
        runner.run(spec, &CancellationToken::new()).await.unwrap()
    };

    assert_eq!(run(&["env", "HOME"]).await.output, own.to_str().unwrap());
    let place = |dir: &Path, name: &str| dir.join(name).display().to_string();
    assert_eq!(run(&["write", &place(&own, "new")]).await.exit_code, 0);
    assert_eq!(run(&["write", &place(&tmp, "new")]).await.exit_code, 0);
    assert_eq!(
        run(&["read", &place(&own, "go/pkg/mod/x")]).await.exit_code,
        0
    );
    assert_ne!(
        run(&["write", &place(&own, "go/pkg/new")]).await.exit_code,
        0,
        "yours"
    );
    assert_ne!(
        run(&["read", &place(&machine.home, ".npmrc")])
            .await
            .exit_code,
        0
    );

    // The checks don't see what a command left there. What's beside the two folders isn't the job's.
    let policy = CommandPolicy::new(&[env!("CARGO_BIN_EXE_ork-testtool").to_string()]);
    let checks = CheckRunner::new(policy, runner.clone(), Duration::from_secs(20));
    let check = format!(
        "{} read {}",
        env!("CARGO_BIN_EXE_ork-testtool"),
        place(&own, "new")
    );
    let cancel = CancellationToken::new();
    let found = checks
        .run(&[check], worktree, &CollectSink::default(), &cancel)
        .await
        .unwrap();
    assert!(!found.passed(), "{found:?}");
    assert_ne!(run(&["write", &place(home.root(), "x")]).await.exit_code, 0);

    assert_eq!(finish.close(), Vec::<String>::new());
    assert!(!home.root().exists() && !tmp.exists());
    assert!(machine.home.join("go/pkg/mod/x").is_file());
}

/// The setup's trial runs a test that fails in the sandbox once as you, and then in a new sandbox: with that one's own temp
/// folder, and nothing of either is left.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_trial_gives_a_test_a_whole_new_sandbox_the_second_time() {
    use orkestr8r::config::OrkConfig;
    use orkestr8r::sandbox::trial::{Tried, try_out};
    use tokio_util::sync::CancellationToken;

    if !crate::sandbox::linux::landlock_at_least(2) {
        return;
    }
    let repo = crate::support::temp_repo::TempRepo::with_files(&[("a.txt", "a\n")]);
    let place = |name: &str| {
        let dir = repo.dir.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let (home, tmp, state) = (place("you"), place("tmp"), place("state"));
    let env = Env::from_process()
        .with("HOME", home.to_string_lossy())
        .with("TMPDIR", tmp.to_string_lossy())
        .with("ORK_STATE_DIR", state.to_string_lossy())
        .with("ORK_EXE", env!("CARGO_BIN_EXE_ork"));
    // Fails the first time, and needs the temp folder from then on.
    repo.write(
        "check.sh",
        "if test -e seen; then touch \"$TMPDIR/x\"; else touch seen; exit 1; fi\n",
    );
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "check"]);
    let check = "sh check.sh";
    let config = OrkConfig {
        allow_commands: vec!["sh".into()],
        ..OrkConfig::default()
    };
    let cancel = CancellationToken::new();

    let tried = try_out(&repo.path, &config, &env, &[check.into()], &cancel)
        .await
        .unwrap();

    assert_eq!(tried, [Tried::Works]);
    let left = |dir: PathBuf| std::fs::read_dir(dir).unwrap().count();
    // The one that ran as you left its file there, as it would without ork.
    assert_eq!(left(tmp.clone()), 1);
    assert!(tmp.join("x").is_file());
    assert_eq!(left(state.join("homes")), 0);
}
