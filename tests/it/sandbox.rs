//! The sandbox (v0.5 T02): the policy, the helper, and on Linux a job whose commands can't write
//! outside their worktree, read what's hidden, or reach the network.

use std::path::PathBuf;

use orkestr8r::config::SandboxConfig;
use orkestr8r::env::Env;
use orkestr8r::sandbox::policy_for;
use tempfile::TempDir;

#[test]
fn a_running_plan_keeps_its_containers() {
    // The v0.6 dogfood: a job's start removed the plan's container, as a dead job's.
    use orkestr8r::plans::{Plan, PlanStatus, PlanStore};
    use orkestr8r::sandbox::is_live;
    let temp = TempDir::new().unwrap();
    let plans = PlanStore::new(temp.path());
    let plan: Plan =
        serde_json::from_value(serde_json::json!({ "orders": [{ "id": "a", "goal": "g" }] }))
            .unwrap();
    let mut state = plans.create(&plan, "head", "0").unwrap();
    assert!(is_live(temp.path(), &state.id), "a running plan");
    state.status = PlanStatus::Waiting;
    plans.save(&mut state).unwrap();
    assert!(!is_live(temp.path(), &state.id), "its process has ended");
    assert!(!is_live(temp.path(), "p-zz99"), "no such plan");
    assert!(!is_live(temp.path(), "zz99"), "no such job");
}

#[test]
fn the_policy_has_the_job_folders_and_hides_the_home_folder() {
    let temp = TempDir::new().unwrap();
    // Resolved, as the policy keeps them (a temp folder can sit behind a link).
    let dir = |rel: &str| -> PathBuf {
        let path = temp.path().join(rel);
        std::fs::create_dir_all(&path).unwrap();
        dunce::canonicalize(&path).unwrap()
    };
    let home = dir("home");
    let cargo_bin = dir("home/.cargo/bin");
    let home_bin = dir("home/bin");
    let repo = dir("repo");
    let git = dir("repo/.git");
    let linked = dir("repo/node_modules");
    std::fs::write(repo.join(".env"), "KEY=1\n").unwrap();
    let cargo_home = dir("home/.cargo");
    let registry = dir("home/.cargo/registry");
    std::fs::write(cargo_home.join("credentials.toml"), "token\n").unwrap();
    let worktree = dir("repo/.ork/worktrees/ab12");
    let tmp = dir("repo/.ork/jobs/ab12/tmp");
    let cache = dir("cache/ab12");
    let extra = dir("home/.cache/mine");
    // `~/.cargo/..` is the home folder once resolved.
    let sneaky = home.join(".cargo").join("..");
    let path = std::env::join_paths([&cargo_bin, &home_bin, &home, &sneaky]).unwrap();
    let env = Env::from_pairs([
        ("HOME", home.display().to_string()),
        ("PATH", path.to_string_lossy().into_owned()),
    ]);
    let config = SandboxConfig {
        network: false,
        write: vec![
            "~/.cache/mine".into(),
            "~/not-there".into(),
            "~/".into(),
            "~/.cargo/..".into(),
        ],
        ..SandboxConfig::default()
    };

    let policy = policy_for(
        &config,
        &env,
        &repo,
        &worktree,
        &tmp,
        Some(&cache),
        std::slice::from_ref(&linked),
    );

    assert!(!policy.network);
    assert!(policy.read.contains(&git), "{:?}", policy.read);
    assert!(policy.read.contains(&linked), "{:?}", policy.read);
    assert!(
        !policy.read.contains(&repo),
        "not the whole checkout (its .env): {:?}",
        policy.read
    );
    assert!(policy.read.contains(&cargo_bin), "{:?}", policy.read);
    assert!(
        policy.read.contains(&registry),
        "cargo's registry, through ~/.cargo/bin's parent: {:?}",
        policy.read
    );
    assert!(
        !policy.read.contains(&cargo_home),
        "not all of ~/.cargo (credentials.toml): {:?}",
        policy.read
    );
    assert!(
        !policy.read.iter().any(|p| home.starts_with(p)),
        "never the home folder or above (~/bin's parent, PATH's ~): {:?}",
        policy.read
    );
    for want in [&worktree, &tmp, &cache, &extra] {
        assert!(
            policy.write.contains(want),
            "{want:?} in {:?}",
            policy.write
        );
    }
    assert!(
        !policy.write.iter().any(|p| p.ends_with("not-there")),
        "only folders that exist: {:?}",
        policy.write
    );
    assert!(
        !policy.write.iter().any(|p| home.starts_with(p)),
        "a write entry that is the home folder, however written, is dropped: {:?}",
        policy.write
    );
}

/// `~/Dropbox/bin` or `~/work/scripts` on the PATH doesn't open what else is there; an installed tool needs what's beside its
/// programs. And of `/run` a job sees no disks (`/run/media`) nor network folders (`/run/user`), but it does find who
/// answers for names.
#[test]
fn a_folder_on_the_path_brings_only_what_a_tool_has_beside_it() {
    let temp = TempDir::new().unwrap();
    let dir = |rel: &str| -> PathBuf {
        let path = temp.path().join(rel);
        std::fs::create_dir_all(&path).unwrap();
        dunce::canonicalize(&path).unwrap()
    };
    let mine = [dir("home/Dropbox/bin"), dir("home/work/scripts")];
    dir("home/Dropbox/letters");
    dir("home/work/other-project");
    let tools = [
        dir("home/flutter/bin"),
        dir("home/tools/node_modules/.bin"),
        dir("home/php/vendor/bin"),
    ];
    dir("home/flutter/packages");
    let path = std::env::join_paths(mine.iter().chain(&tools)).unwrap();
    let env = Env::from_pairs([
        ("HOME", dir("home").display().to_string()),
        ("PATH", path.to_string_lossy().into_owned()),
    ]);
    let (repo, worktree) = (dir("repo"), dir("repo/.ork/worktrees/ab12"));

    let config = SandboxConfig::default();
    let read = policy_for(&config, &env, &repo, &worktree, &dir("tmp"), None, &[]).read;

    for bin in &mine {
        assert!(read.contains(bin), "{read:?}");
        assert!(!read.iter().any(|open| *open == bin.parent().unwrap()));
    }
    for bin in &tools {
        assert!(
            read.iter().any(|open| *open == bin.parent().unwrap()),
            "{bin:?}: {read:?}"
        );
    }
    if cfg!(target_os = "linux") {
        assert!(!read.contains(&PathBuf::from("/run")), "{read:?}");
        if let Ok(names) = dunce::canonicalize("/etc/resolv.conf") {
            assert!(read.iter().any(|open| names.starts_with(open)), "{read:?}");
        }
    }
}

/// `worktree.setup` runs as you, outside the native sandbox. But `npm ci` starts the scripts that `package.json` names, and
/// where a model has worked, those may be the model's.
#[cfg(feature = "testtool")]
mod setup_where_a_model_has_worked {
    use serde_json::{Value, json};

    use crate::support::cli::run_cli;
    use crate::support::fake_server::{FakeModelServer, Script};
    use crate::support::workspace::{Workspace, json_lines};

    const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

    fn there_is_a_sandbox() -> bool {
        #[cfg(target_os = "linux")]
        return super::linux::landlock_at_least(orkestr8r::sandbox::MIN_ABI);
        #[cfg(not(target_os = "linux"))]
        true
    }

    fn adds_sum(script: Script) -> Script {
        let sum = json!({ "path": "src/calc.rs", "old": "one", "new": "Sum" });
        script.tool_call("edit_file", sum)
    }

    fn finish(script: Script) -> Script {
        script.tool_call("finish", json!({ "summary": "Done" }))
    }

    struct Project {
        ws: Workspace,
        server: FakeModelServer,
        /// Setup downloads: it reaches this one, also when the job's commands have no network.
        listener: std::net::TcpListener,
    }

    impl Project {
        /// A repo with the native sandbox, whose setup is `ork-testtool write FILE`.
        async fn new(script: Script, file: &str) -> Self {
            let server = FakeModelServer::start(script).await;
            let mut ws = Workspace::new(&server.base_url(), &["git grep", "ork-testtool"]);
            let tool = std::path::Path::new(env!("CARGO_BIN_EXE_ork-testtool"));
            let mut path = vec![tool.parent().unwrap().to_path_buf()];
            path.extend(std::env::split_paths(ws.env.get("PATH").unwrap()));
            let path = std::env::join_paths(path).unwrap();
            ws.env = ws.env.clone().with("PATH", path.to_string_lossy());
            ws.write("src/calc.rs", "pub fn one() {}\n");
            ws.commit("initial");
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let project = Self {
                ws,
                server,
                listener,
            };
            project.sets_up(file);
            project
        }

        fn sets_up(&self, file: &str) {
            let text = std::fs::read_to_string(&self.ws.config_path).unwrap();
            let mut config: Value = serde_json::from_str(&text).unwrap();
            // On Windows the network can't be cut.
            config["sandbox"] = json!({ "mode": "native", "network": cfg!(windows) });
            let addr = self.listener.local_addr().unwrap();
            config["worktree"] = json!({ "setup": [
                format!("ork-testtool connect {addr}"),
                format!("ork-testtool write {file}"),
            ]});
            std::fs::write(&self.ws.config_path, config.to_string()).unwrap();
        }

        async fn ork(&self, args: &[&str]) -> Value {
            let args = [args, &["--json"]].concat();
            let out = run_cli(&args, &self.ws.repo, self.ws.env.clone()).await;
            json_lines(&out.stdout).pop().expect("a result")
        }

        async fn job(&self, base: &str, check: &str) -> Value {
            let what = ["run", "--goal", "Add Sum", "--scope", "src/**"];
            let how = ["--check", check, "--base", base, "--max-repairs", "0"];
            self.ork(&[&what[..], &how].concat()).await
        }

        /// A file beside the repo, which nothing in the sandbox may write; its name with `/`.
        fn outside(ws: &Workspace) -> (std::path::PathBuf, String) {
            let file = ws.dir().join("outside.txt");
            let name = file.display().to_string().replace('\\', "/");
            (file, name)
        }
    }

    #[tokio::test]
    async fn it_runs_in_the_sandbox() {
        if !there_is_a_sandbox() {
            return;
        }
        let script = finish(finish(finish(finish(adds_sum(Script::new())))));
        let project = Project::new(script, "made.txt").await;
        let (outside, name) = Project::outside(&project.ws);
        project.sets_up(&name);

        // Your own commit: as you.
        let first = project.job("head", CHECK).await;
        assert_eq!(first["status"], "passed", "{first:#}");
        assert!(outside.exists());
        std::fs::remove_file(&outside).unwrap();

        // On top of the first one's work: not as you.
        let first = first["job"].as_str().unwrap();
        let asked = project.server.requests().len();
        let second = project.job(first, CHECK).await;
        assert_eq!(second["status"], "error", "{second:#}");
        let why = second["error"].as_str().unwrap();
        assert!(why.contains("exited 1 in the sandbox: "), "{why}");
        assert!(!outside.exists());
        assert_eq!(project.server.requests().len(), asked, "no model was asked");

        // One that stays in the worktree works, for a check on the base commit as well.
        project.sets_up("made.txt");
        let third = project.job(first, CHECK).await;
        assert_eq!(third["status"], "passed", "{third:#}");
        let missing = "ork-testtool read missing.txt";
        let failed = project.job(first, missing).await;
        assert_eq!(failed["status"], "failed_checks", "{failed:#}");
        assert_eq!(failed["report"]["failing_before"], json!([missing]));

        // Applied, it's yours.
        project.sets_up(&name);
        project.ork(&["apply", first]).await;
        let after = project.job("head", CHECK).await;
        assert_eq!(after["status"], "passed", "{after:#}");
        assert!(outside.exists());
    }

    /// The same for a job that says it has a test which fails: nobody has seen it fail.
    #[tokio::test]
    async fn a_proof_whose_checks_cant_be_set_up_proves_nothing() {
        if !there_is_a_sandbox() {
            return;
        }
        let proof = json!({
            "proved": true, "test": "test_sum", "message": "expected 3", "sentence": "It returns 3.", "source": "order",
        });
        let script = Script::new()
            .tool_call("ask", json!({ "question": "Which name?" }))
            .tool_call("finish", json!({ "summary": "Wrote it.", "answer": proof }));
        let project = Project::new(script, "made.txt").await;
        let order = json!({
            "goal": "Prove the finding.", "context": "The order it was made for:\nAdd Sum. It returns 3.",
            "write_scope": ["src/**"], "checks": [CHECK], "answer": "proof", "max_repairs": 0,
        });
        let file = project.ws.dir().join("order.json");
        std::fs::write(&file, order.to_string()).unwrap();
        let asked = project.ork(&["run", file.to_str().unwrap()]).await;
        assert_eq!(asked["status"], "waiting", "{asked:#}");
        let job = asked["job"].as_str().unwrap();
        let paths = orkestr8r::jobs::JobStore::new(&project.ws.repo).paths(job);
        std::fs::create_dir_all(paths.dir.join("sandbox-checks.json")).unwrap();
        project.ork(&["answer", job, "Sum"]).await;

        let done = project.ork(&["wait", job]).await;

        assert_ne!(done["report"]["status"], "passed", "{done:#}");
        assert_ne!(done["report"]["proof"]["proved"], true, "{done:#}");
    }

    /// ork can't make the checks their folder: the disk is full, say, and a job can fill it. No check has run then, so nothing passed.
    #[tokio::test]
    async fn checks_that_cant_be_set_up_are_no_pass() {
        if !there_is_a_sandbox() {
            return;
        }
        let asks = Script::new().tool_call("ask", json!({ "question": "Which name?" }));
        let project = Project::new(finish(adds_sum(asks)), "made.txt").await;
        let asked = project.job("head", CHECK).await;
        let job = asked["job"].as_str().unwrap();
        // Where their sandbox's rules are written to.
        let paths = orkestr8r::jobs::JobStore::new(&project.ws.repo).paths(job);
        std::fs::create_dir_all(paths.dir.join("sandbox-checks.json")).unwrap();
        project.ork(&["answer", job, "Sum"]).await;

        let done = project.ork(&["wait", job]).await;

        assert_eq!(done["report"]["status"], "error", "{done:#}");
        let reason = done["report"]["reason"].as_str().unwrap();
        assert!(reason.starts_with("the checks couldn't run: "), "{reason}");
        let changed = done["report"]["files_changed"].to_string();
        assert!(changed.contains("src/calc.rs"), "{changed}");
        let refused = project.ork(&["apply", job]).await;
        assert_eq!(refused["status"], "error", "{refused:#}");

        // The work is there, and can still be judged.
        std::fs::remove_dir(paths.dir.join("sandbox-checks.json")).unwrap();
        let again = project.ork(&["recheck", job]).await;
        assert_eq!(again["status"], "passed", "{again:#}");
    }

    /// A process that a command leaves behind stays confined. But it's there when ork, which isn't, reads or writes in the worktree,
    /// and could put a link where a file was at that moment: to a key of yours, or to your `.bashrc`.
    #[tokio::test]
    async fn nothing_outlives_its_command() {
        if !there_is_a_sandbox() {
            return;
        }
        let project = Project::new(finish(Script::new()), "made.txt").await;
        // On Windows the command isn't over before all it started is.
        let checks: &[&str] = match cfg!(windows) {
            true => &["ork-testtool linger late.txt", "ork-testtool read late.txt"],
            false => &[
                "ork-testtool linger late.txt",
                "ork-testtool sleep 1.5",
                "ork-testtool not read late.txt",
            ],
        };
        let mut args = vec![
            "run", "--goal", "Nothing", "--scope", "src/**", "--base", "head",
        ];
        args.extend(checks.iter().flat_map(|check| ["--check", check]));
        args.extend(["--max-repairs", "0"]);

        let done = project.ork(&args).await;

        assert_eq!(done["status"], "passed", "{done:#}");
    }

    /// The same when its time is up, and when whoever started it doesn't wait any longer (the job's own time is up): ork goes on in the
    /// folder only once it's settled.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_thats_cut_short_leaves_nothing_either() {
        use orkestr8r::process::{ProcessRunner, ProcessSpec};
        use std::time::Duration;

        if !there_is_a_sandbox() {
            return;
        }
        let project = Project::new(Script::new(), "made.txt").await;
        let ws = &project.ws;
        let config = orkestr8r::config::load(&ws.repo, &ws.env).unwrap().config;
        let (worktree, job_dir) = (ws.dir().join("tree"), ws.dir().join("job"));
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir_all(&job_dir).unwrap();
        let sandbox =
            orkestr8r::sandbox::prepare(&config, &ws.env, &ws.repo, &worktree, &job_dir).unwrap();
        let runner = ProcessRunner::new(ws.env.clone()).with_sandbox(sandbox.unwrap());
        let started = worktree.join("started.txt");
        let line = "ork-testtool linger late.txt; ork-testtool write started.txt; sleep 60";
        let spec = |timeout| ProcessSpec {
            argv: ["sh", "-c", line].map(String::from).to_vec(),
            cwd: worktree.clone(),
            timeout: Duration::from_secs_f64(timeout),
        };
        let nothing_came = async || {
            assert!(started.exists(), "it ran");
            std::fs::remove_file(&started).unwrap();
            tokio::time::sleep(Duration::from_millis(1300)).await;
            !worktree.join("late.txt").exists()
        };
        let cancel = tokio_util::sync::CancellationToken::new();

        let result = runner.run(spec(0.7), &cancel).await.unwrap();
        assert!(result.timed_out && nothing_came().await);

        let short = Duration::from_millis(700);
        let dropped = tokio::time::timeout(short, runner.run(spec(60.0), &cancel)).await;
        assert!(dropped.is_err());
        runner.settled().await.unwrap();
        assert!(nothing_came().await);
        assert!(!cancel.is_cancelled());
    }

    /// ork itself ends in the middle of a command: its runtime drops all it was doing. Killing the supervisor then, as any other command's
    /// process is killed, would leave nobody to end the rest.
    #[cfg(unix)]
    #[test]
    fn a_command_ends_when_ork_does() {
        use orkestr8r::process::{ProcessRunner, ProcessSpec};
        use std::time::Duration;

        if !there_is_a_sandbox() {
            return;
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let project = runtime.block_on(Project::new(Script::new(), "made.txt"));
        let ws = &project.ws;
        let config = orkestr8r::config::load(&ws.repo, &ws.env).unwrap().config;
        let (worktree, job_dir) = (ws.dir().join("tree"), ws.dir().join("job"));
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir_all(&job_dir).unwrap();
        let sandbox =
            orkestr8r::sandbox::prepare(&config, &ws.env, &ws.repo, &worktree, &job_dir).unwrap();
        let runner = ProcessRunner::new(ws.env.clone()).with_sandbox(sandbox.unwrap());
        let line = "ork-testtool linger late.txt; ork-testtool write started.txt; sleep 60";
        let spec = ProcessSpec {
            argv: ["sh", "-c", line].map(String::from).to_vec(),
            cwd: worktree.clone(),
            timeout: Duration::from_secs(60),
        };

        runtime.spawn(async move {
            let cancel = tokio_util::sync::CancellationToken::new();
            runner.run(spec, &cancel).await
        });
        let started = worktree.join("started.txt");
        let began = std::time::Instant::now();
        while !started.exists() && began.elapsed().as_secs() < 20 {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(started.exists());
        runtime.shutdown_background();
        std::thread::sleep(Duration::from_millis(1500));

        assert!(!worktree.join("late.txt").exists());
    }

    /// A job that asked goes on in its worktree, where its model has worked already: its setup has run, and doesn't again.
    #[tokio::test]
    async fn it_runs_once_for_a_job_that_goes_on() {
        if !there_is_a_sandbox() {
            return;
        }
        let asks = Script::new().tool_call("ask", json!({ "question": "Which name?" }));
        let project = Project::new(finish(adds_sum(asks)), "made.txt").await;
        let (outside, name) = Project::outside(&project.ws);
        project.sets_up(&name);

        let asked = project.job("head", CHECK).await;
        assert_eq!(asked["status"], "waiting", "{asked:#}");
        assert!(outside.exists());
        std::fs::remove_file(&outside).unwrap();
        let job = asked["job"].as_str().unwrap();
        project.ork(&["answer", job, "Sum"]).await;
        let done = project.ork(&["wait", job]).await;

        assert_eq!(done["report"]["status"], "passed", "{done:#}");
        assert!(!outside.exists());
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::path::Path;
    use std::process::Command;

    use orkestr8r::sandbox::{Policy, Probe};
    use serde_json::json;
    use tempfile::TempDir;

    const ORK: &str = env!("CARGO_BIN_EXE_ork");

    /// What the helper's bare probe says; `None` (and a note in the output) when Landlock is off
    /// in this kernel, so the test skips.
    fn landlock() -> Option<Probe> {
        let out = Command::new(ORK)
            .args(["__sandbox", "--probe"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let probe: Probe = serde_json::from_slice(&out.stdout).unwrap();
        if probe.enforced == "none" {
            eprintln!("skipped: Landlock is off in this kernel");
            return None;
        }
        eprintln!("Landlock ABI {} ({})", probe.abi, probe.enforced);
        Some(probe)
    }

    /// Whether a test that needs Landlock `abi` or later can run here. On CI (`CI` is set, as on
    /// GitHub's runners) it must: a skip there would hide that the sandbox went untested.
    pub(crate) fn landlock_at_least(abi: u32) -> bool {
        let found = landlock().map_or(0, |p| p.abi);
        if found >= abi {
            return true;
        }
        assert!(
            std::env::var_os("CI").is_none(),
            "CI must test the sandbox: Landlock {found} here, the test needs {abi}"
        );
        eprintln!("skipped: needs Landlock {abi}, found {found}");
        false
    }

    /// Runs `ork-testtool ARGS` through the helper with `policy`; true when it exited 0.
    fn sandboxed(temp: &TempDir, policy: &Policy, args: &[&str]) -> bool {
        let file = temp.path().join("policy.json");
        std::fs::write(&file, serde_json::to_vec(policy).unwrap()).unwrap();
        let tool = env!("CARGO_BIN_EXE_ork-testtool");
        let out = Command::new(ORK)
            .arg("__sandbox")
            .arg("--policy")
            .arg(&file)
            .arg("--")
            .arg(tool)
            .args(args)
            .output()
            .unwrap();
        out.status.success()
    }

    /// The system and the test tool's folder to read; `write` to write.
    fn policy(network: bool, write: &[&Path]) -> Policy {
        let tool_dir = Path::new(env!("CARGO_BIN_EXE_ork-testtool"))
            .parent()
            .unwrap();
        let mut read: Vec<std::path::PathBuf> = ["/usr", "/lib", "/lib64", "/bin", "/etc"]
            .iter()
            .map(std::path::PathBuf::from)
            .filter(|p| p.exists())
            .collect();
        read.push(tool_dir.to_path_buf());
        Policy {
            network,
            read,
            write: write.iter().map(|p| p.to_path_buf()).collect(),
            ..Policy::default()
        }
    }

    /// Where `sandbox.write` opens the folder above one of the job's, the job can put a link in its place.
    #[test]
    fn a_link_where_the_jobs_folder_was_gives_no_right() {
        if !landlock_at_least(1) {
            return;
        }
        let temp = TempDir::new().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let (mine, yours) = (root.join("mine"), root.join("yours"));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&yours).unwrap();
        let policy = policy(true, &[&mine]);
        let file = mine.join("x").display().to_string();
        assert!(sandboxed(&temp, &policy, &["write", &file]));

        std::fs::remove_dir_all(&mine).unwrap();
        std::os::unix::fs::symlink(&yours, &mine).unwrap();

        assert!(!sandboxed(&temp, &policy, &["write", &file]));
        assert!(!yours.join("x").exists());
    }

    /// ork's own variables have your API key, and `/proc` shows a process's to whoever may look into it. A job may read `/proc`, but
    /// Landlock lets nothing look into a process outside.
    #[test]
    fn a_command_cant_read_the_variables_of_a_process_outside() {
        if !landlock_at_least(1) {
            return;
        }
        let temp = TempDir::new().unwrap();
        let mut policy = policy(true, &[]);
        policy.read.push("/proc".into());
        let of_this = format!("/proc/{}/environ", std::process::id());

        assert!(std::fs::read(&of_this).is_ok_and(|vars| !vars.is_empty()));
        assert!(sandboxed(&temp, &policy, &["read", "/proc/self/environ"]));
        assert!(!sandboxed(&temp, &policy, &["read", &of_this]));
    }

    /// `setsid` leaves the process group, and one that forks and ends is a new process every time it's looked at. The supervisor
    /// ends both, and whatever it's told by a closed stdin.
    #[test]
    fn whatever_a_command_starts_ends_with_it() {
        if !landlock_at_least(1) || !Path::new("/usr/bin/perl").is_file() {
            return;
        }
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("policy.json");
        let mine = temp.path().join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        let policy = policy(true, &[&mine, Path::new("/dev/null")]);
        std::fs::write(&file, serde_json::to_vec(&policy).unwrap()).unwrap();
        let start = |line: &str, held: bool| {
            let mut command = Command::new(ORK);
            command.args(["__sandbox", "--policy", file.to_str().unwrap()]);
            command.args(held.then_some("--held"));
            command.args(["--", "/usr/bin/perl", "-MPOSIX", "-e", line]);
            command.stdin(std::process::Stdio::piped()).spawn().unwrap()
        };
        let late = mine.join("late");
        let writes = format!("sleep 1; open(my $f, '>', '{}')", late.display());
        let gone = || {
            std::thread::sleep(std::time::Duration::from_millis(1300));
            !late.exists()
        };

        // Its own session, twice removed: nothing leads from it to the command any more.
        let away = format!("exit 7 if fork; setsid; exit if fork; {writes}");
        assert_eq!(start(&away, false).wait().unwrap().code(), Some(7));
        assert!(gone());

        // What a script does to end all it started: its supervisor isn't meant.
        let all =
            format!("$SIG{{TERM}} = 'IGNORE'; if (!fork) {{ {writes} }} kill 'TERM', 0; exit 5");
        assert_eq!(start(&all, false).wait().unwrap().code(), Some(5));

        let chain = "exit 0 if fork; setsid; while (1) { exit if fork }";
        let began = std::time::Instant::now();
        assert_eq!(start(chain, false).wait().unwrap().code(), Some(0));
        assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());

        // The one who asked for it lets go.
        let mut held = start(&format!("if (!fork) {{ setsid; {writes} }} sleep 60"), true);
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(held.stdin.take());
        held.wait().unwrap();
        assert!(gone());
        assert!(began.elapsed().as_secs() < 20);
    }

    #[test]
    fn the_helper_lets_commands_write_only_where_the_policy_says() {
        if !landlock_at_least(1) {
            return;
        }
        let temp = TempDir::new().unwrap();
        let mine = temp.path().join("mine");
        let other = temp.path().join("other");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("secret.txt"), "s").unwrap();
        let policy = policy(true, &[&mine]);

        let inside = mine.join("a.txt");
        assert!(sandboxed(
            &temp,
            &policy,
            &["write", inside.to_str().unwrap()]
        ));
        let outside = other.join("b.txt");
        assert!(!sandboxed(
            &temp,
            &policy,
            &["write", outside.to_str().unwrap()]
        ));
        assert!(!outside.exists());
        let secret = other.join("secret.txt");
        assert!(!sandboxed(
            &temp,
            &policy,
            &["read", secret.to_str().unwrap()]
        ));
    }

    #[test]
    fn with_the_network_off_a_command_cant_connect() {
        if !landlock_at_least(1) {
            return;
        }
        let temp = TempDir::new().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();

        assert!(sandboxed(&temp, &policy(true, &[]), &["connect", &addr]));
        assert!(!sandboxed(&temp, &policy(false, &[]), &["connect", &addr]));
    }

    #[test]
    fn a_command_cant_open_a_unix_socket_but_can_make_a_pair() {
        if !landlock_at_least(1) {
            return;
        }
        let temp = TempDir::new().unwrap();
        let mine = temp.path().join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        let socket = mine.join("service.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        // The network on: a Unix socket stays out of reach all the same (the Docker socket).
        let policy = policy(true, &[&mine]);

        assert!(!sandboxed(
            &temp,
            &policy,
            &["connect-unix", socket.to_str().unwrap()]
        ));
        assert!(sandboxed(&temp, &policy, &["socketpair", "x"]));
        assert!(!sandboxed(&temp, &policy, &["dgram-pair", "x"]));
    }

    /// Runs a line of Perl through the helper: it calls the kernel directly, and every Debian and Ubuntu has it.
    fn perl(temp: &TempDir, network: bool, line: &str) -> String {
        let file = temp.path().join("policy.json");
        // It reads `/dev/null` when its program is on the command line.
        let policy = policy(network, &[Path::new("/dev/null")]);
        std::fs::write(&file, serde_json::to_vec(&policy).unwrap()).unwrap();
        let out = Command::new(ORK)
            .args(["__sandbox", "--policy", file.to_str().unwrap()])
            .args(["--", "/usr/bin/perl", "-e", line])
            .output()
            .unwrap();
        String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()
    }

    /// Only the internet and netlink, whatever the kernel has: an `AF_VSOCK` socket (40) leads from WSL to Windows.
    #[test]
    fn only_sockets_of_the_internet_can_be_opened() {
        if !landlock_at_least(1) || !Path::new("/usr/bin/perl").is_file() {
            return;
        }
        let temp = TempDir::new().unwrap();
        // The error's number: 13 is EACCES, which nothing but the filter answers here.
        let open = |network, family| {
            let line = format!("print socket(my $s, {family}, 2, 0) ? 0 : $!+0");
            perl(&temp, network, &line)
        };
        for family in [2, 10, 16] {
            assert_ne!(open(true, family), "13", "{family}");
            assert_eq!(open(false, family), "13", "{family}");
        }
        for family in [1, 17, 38, 40] {
            assert_eq!(open(true, family), "13", "{family}");
        }
    }

    /// A kernel for x86_64 may take the calls of x32 too, whose numbers the filter has to know: it answers before the kernel
    /// says that it has none (38).
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_other_numbers_of_a_call_are_refused_too() {
        if !landlock_at_least(1) || !Path::new("/usr/bin/perl").is_file() {
            return;
        }
        let temp = TempDir::new().unwrap();
        let call = |network, args: &str| {
            let line = format!("syscall(0x40000000 | {args}); print $!+0");
            perl(&temp, network, &line)
        };
        for unix in [
            "41, 1, 1, 0",
            "53, 1, 2, 0, 0",
            "425, 1, 0",
            "514, 0, 0x5412, 0",
        ] {
            assert_eq!(call(true, unix), "13", "{unix}");
        }
        assert_ne!(call(true, "41, 2, 1, 0"), "13");
        assert_eq!(call(false, "41, 2, 1, 0"), "13");
    }

    #[test]
    fn the_probe_names_what_an_old_kernel_cant_enforce() {
        assert!(
            orkestr8r::sandbox::linux::missing(1)
                .iter()
                .any(|m| m.starts_with("truncate"))
        );
        assert!(orkestr8r::sandbox::linux::missing(6).is_empty());
    }

    /// rustc writes a library's metadata in a temp folder and moves it into `deps/`: Landlock 1
    /// refuses that move (`EXDEV`), so a job's sandbox needs version 2, where moves inside the
    /// writable folders are allowed. Skipped without cargo or below version 2.
    #[test]
    fn cargo_builds_a_library_in_the_sandbox() {
        if !landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
            return;
        }
        let env = orkestr8r::env::Env::from_process();
        let Some(cargo) = orkestr8r::process::find("cargo", &env, Path::new(".")) else {
            eprintln!("skipped: no cargo on PATH");
            return;
        };
        let temp = TempDir::new().unwrap();
        let krate = temp.path().join("lib");
        std::fs::create_dir_all(krate.join("src")).unwrap();
        std::fs::write(
            krate.join("Cargo.toml"),
            "[package]\nname = \"lib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(krate.join("src/lib.rs"), "pub fn one() -> i32 { 1 }\n").unwrap();
        let target = temp.path().join("target");
        let tmp = temp.path().join("tmp");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&tmp).unwrap();
        let config = orkestr8r::config::SandboxConfig {
            network: false,
            ..Default::default()
        };
        let policy =
            orkestr8r::sandbox::policy_for(&config, &env, &krate, &krate, &tmp, Some(&target), &[]);
        let file = temp.path().join("policy.json");
        std::fs::write(&file, serde_json::to_vec(&policy).unwrap()).unwrap();

        let out = Command::new(ORK)
            .arg("__sandbox")
            .arg("--policy")
            .arg(&file)
            .arg("--")
            .arg(&cargo)
            .args(["build", "--offline", "--quiet"])
            .current_dir(&krate)
            .env("CARGO_TARGET_DIR", &target)
            .env("TMPDIR", &tmp)
            .output()
            .unwrap();

        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// As ork lays it out: the worktree inside the checkout (`.ork/worktrees/<id>`), so cargo,
    /// looking for a workspace, reads the checkout's `Cargo.toml` too, and stopped when it couldn't
    /// (found dogfooding). Only those files above: not the checkout's `.env`, nor its folder.
    #[test]
    fn cargo_builds_in_a_worktree_inside_the_checkout() {
        if !landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
            return;
        }
        let env = orkestr8r::env::Env::from_process();
        let Some(cargo) = orkestr8r::process::find("cargo", &env, Path::new(".")) else {
            eprintln!("skipped: no cargo on PATH");
            return;
        };
        let temp = TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        let worktree = repo.join(".ork").join("worktrees").join("x");
        let manifest = "[package]\nname = \"lib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        for root in [&repo, &worktree] {
            std::fs::create_dir_all(root.join("src")).unwrap();
            std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
            std::fs::write(root.join("src/lib.rs"), "pub fn one() -> i32 { 1 }\n").unwrap();
        }
        // One it names is looked for by its name, in the checkout too (dtolnay/semver, tried with `ork init`).
        for root in [&repo, &worktree] {
            std::fs::create_dir_all(root.join("benches")).unwrap();
            let named = format!("{manifest}\n[[bench]]\nname = \"speed\"\nharness = false\n");
            std::fs::write(root.join("Cargo.toml"), named).unwrap();
            std::fs::write(root.join("benches/speed.rs"), "fn main() {}\n").unwrap();
        }
        std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
        // A `package.json` that is a link to a secret elsewhere, as a cloned repo could commit.
        let secret = temp.path().join("credentials");
        std::fs::write(&secret, "token\n").unwrap();
        std::os::unix::fs::symlink(&secret, repo.join("package.json")).unwrap();
        let target = temp.path().join("target");
        let tmp = temp.path().join("tmp");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&tmp).unwrap();
        let config = orkestr8r::config::SandboxConfig {
            network: false,
            ..Default::default()
        };
        let policy = orkestr8r::sandbox::policy_for(
            &config,
            &env,
            &repo,
            &worktree,
            &tmp,
            Some(&target),
            &[],
        );
        let file = temp.path().join("policy.json");
        std::fs::write(&file, serde_json::to_vec(&policy).unwrap()).unwrap();
        let repo = dunce::canonicalize(&repo).unwrap();
        assert!(policy.read.contains(&repo.join("Cargo.toml")), "{policy:?}");
        assert!(!policy.read.contains(&repo), "{policy:?}");
        assert!(
            !policy.read.iter().any(|p| p.ends_with(".env")),
            "{policy:?}"
        );
        assert!(
            !policy
                .read
                .iter()
                .any(|p| p.ends_with("credentials") || p.ends_with("package.json")),
            "a link above the worktree grants nothing: {policy:?}"
        );

        let run = |args: &[&str]| {
            Command::new(ORK)
                .arg("__sandbox")
                .arg("--policy")
                .arg(&file)
                .arg("--")
                .args(args)
                .current_dir(&worktree)
                .env("CARGO_TARGET_DIR", &target)
                .env("TMPDIR", &tmp)
                .output()
                .unwrap()
        };
        let built = run(&[cargo.to_str().unwrap(), "build", "--offline", "--quiet"]);
        let secret = run(&["cat", repo.join(".env").to_str().unwrap()]);
        let code = run(&["cat", repo.join("benches/speed.rs").to_str().unwrap()]);

        assert!(
            !code.status.success(),
            "its name may be seen, not what's in it"
        );
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        assert!(!secret.status.success(), "the checkout's .env is readable");
    }

    #[cfg(feature = "testtool")]
    #[tokio::test]
    async fn a_sandboxed_job_runs_its_checks_in_the_sandbox() {
        use crate::support::cli::run_cli;
        use crate::support::fake_server::{FakeModelServer, Script};
        use crate::support::workspace::{Workspace, json_lines};
        use orkestr8r::jobs::JobStore;

        // A job's sandbox needs Landlock 2 (Linux 5.19); older ones are refused (and tested
        // below by the helper alone).
        if !landlock_at_least(orkestr8r::sandbox::MIN_ABI) {
            return;
        }
        let server = FakeModelServer::start(
            Script::new().tool_call("finish", json!({ "summary": "Nothing to change" })),
        )
        .await;
        let mut ws = Workspace::with_config(json!({
            "servers": { "box": { "url": server.base_url() } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["ork-testtool"],
            "sandbox": { "mode": "native", "network": false },
        }));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        // Beside the repo, so outside the job's folders: one to write, one to keep secret.
        let outside = ws.dir().join("outside.txt");
        let secret = ws.dir().join("secret.txt");
        std::fs::write(&secret, "s").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let tool_dir = Path::new(env!("CARGO_BIN_EXE_ork-testtool"))
            .parent()
            .unwrap();
        let mut dirs = vec![tool_dir.to_path_buf()];
        dirs.extend(std::env::split_paths(
            &ws.env.get("PATH").unwrap_or_default(),
        ));
        let path = std::env::join_paths(dirs)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        ws.env = ws.env.clone().with("PATH", path);

        // This test's session: ork runs in-process here, so a command in ork's session has it.
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        let ours = stat[stat.rfind(')').unwrap() + 1..]
            .split_whitespace()
            .nth(3)
            .unwrap()
            .to_string();
        let checks = [
            "ork-testtool write inside.txt".to_string(),
            format!("ork-testtool not session-is {ours}"),
            format!("ork-testtool not write {}", outside.display()),
            format!("ork-testtool not read {}", secret.display()),
            format!("ork-testtool not connect {addr}"),
        ];
        let mut args = vec![
            "run", "--goal", "Nothing", "--scope", "src/**", "--base", "head", "--json",
        ];
        for check in &checks {
            args.push("--check");
            args.push(check);
        }
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        assert!(!outside.exists());
        let lines = json_lines(&out.stdout);
        let sandbox = lines
            .iter()
            .find(|l| l["event"] == "sandbox")
            .unwrap_or_else(|| panic!("no sandbox event: {lines:?}"));
        assert_eq!(sandbox["mode"], "native");
        assert_eq!(sandbox["network"], false);
        let job = lines[0]["job"].as_str().unwrap();
        let state = JobStore::new(&ws.repo).load(job).unwrap();
        assert_eq!(state.sandbox.as_deref(), Some("native"));
    }
}

#[cfg(windows)]
mod windows {
    use std::path::Path;
    use std::process::Command;

    use orkestr8r::sandbox::Policy;
    use serde_json::json;
    use tempfile::TempDir;

    const ORK: &str = env!("CARGO_BIN_EXE_ork");

    /// Runs `ork-testtool ARGS` through the helper; true when it exited 0. On Windows the policy
    /// only matters to ork (it labels the write folders); the helper lowers itself.
    fn sandboxed(temp: &TempDir, args: &[&str]) -> bool {
        let file = temp.path().join("policy.json");
        std::fs::write(&file, serde_json::to_vec(&Policy::default()).unwrap()).unwrap();
        let out = Command::new(ORK)
            .arg("__sandbox")
            .arg("--policy")
            .arg(&file)
            .arg("--")
            .arg(env!("CARGO_BIN_EXE_ork-testtool"))
            .args(args)
            .output()
            .unwrap();
        out.status.success()
    }

    /// A folder whose permissions give you Modify but not WRITE_OWNER, as a second drive's do
    /// (`D:\`, found dogfooding): ork grants its owner the right, then labels it.
    #[test]
    fn a_folder_without_write_owner_is_labeled_all_the_same() {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().join("modify-only");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("f.txt"), "x").unwrap();
        let narrowed = Command::new("icacls")
            .arg(&dir)
            .args(["/inheritance:r", "/grant:r", "*S-1-5-11:(OI)(CI)M", "/Q"])
            .output()
            .unwrap();
        assert!(narrowed.status.success(), "{narrowed:?}");

        orkestr8r::sandbox::windows::label_low(&dir).unwrap();

        let labels = Command::new("icacls")
            .arg(dir.join("sub").join("f.txt"))
            .output()
            .unwrap();
        let labels = String::from_utf8_lossy(&labels.stdout);
        assert!(labels.contains("Low Mandatory Level"), "{labels}");
        orkestr8r::sandbox::windows::label_medium(&dir).unwrap();
    }

    #[test]
    fn a_low_command_writes_only_where_it_is_labeled_and_its_children_work() {
        let temp = TempDir::new().unwrap();
        let mine = temp.path().join("mine");
        let other = temp.path().join("other");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        orkestr8r::sandbox::windows::label_low(&mine).unwrap();

        let inside = mine.join("a.txt");
        assert!(sandboxed(&temp, &["write", inside.to_str().unwrap()]));
        let outside = other.join("b.txt");
        assert!(!sandboxed(&temp, &["write", outside.to_str().unwrap()]));
        assert!(!outside.exists());
        // A child with piped output: what a restricted token broke (named pipes).
        assert!(sandboxed(&temp, &["pipe-child", "x"]));
        // The whole exit code comes through: 256 cut to a byte would be 0, a pass.
        assert!(!sandboxed(&temp, &["exit", "256"]));
    }

    #[cfg(feature = "testtool")]
    #[tokio::test]
    async fn a_sandboxed_job_runs_its_checks_at_the_low_integrity_level() {
        use crate::support::cli::run_cli;
        use crate::support::fake_server::{FakeModelServer, Script};
        use crate::support::workspace::{Workspace, json_lines};
        use orkestr8r::jobs::JobStore;

        let server = FakeModelServer::start(
            Script::new().tool_call("finish", json!({ "summary": "Nothing to change" })),
        )
        .await;
        let mut ws = Workspace::with_config(json!({
            "servers": { "box": { "url": server.base_url() } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["ork-testtool", "icacls"],
            "sandbox": { "mode": "native" },
        }));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        let outside = ws.dir().join("outside.txt");
        let tool_dir = Path::new(env!("CARGO_BIN_EXE_ork-testtool"))
            .parent()
            .unwrap();
        let mut dirs = vec![tool_dir.to_path_buf()];
        dirs.extend(std::env::split_paths(
            &ws.env.get("PATH").unwrap_or_default(),
        ));
        let path = std::env::join_paths(dirs)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        ws.env = ws.env.clone().with("PATH", path);

        let checks = [
            "ork-testtool write inside.txt".to_string(),
            format!("ork-testtool not write {}", outside.display()),
            "ork-testtool pipe-child x".to_string(),
            // A label of its own, explicit: what a relabel by inheritance alone would miss.
            "ork-testtool write explicit.txt".to_string(),
            "icacls explicit.txt /setintegritylevel low".to_string(),
        ];
        let mut args = vec![
            "run", "--goal", "Nothing", "--scope", "src/**", "--base", "head", "--json",
        ];
        for check in &checks {
            args.push("--check");
            args.push(check);
        }
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        assert!(!outside.exists());
        let lines = json_lines(&out.stdout);
        let sandbox = lines
            .iter()
            .find(|l| l["event"] == "sandbox")
            .unwrap_or_else(|| panic!("no sandbox event: {lines:?}"));
        assert_eq!(sandbox["mode"], "native");
        assert_eq!(sandbox["enforced"], "partial");
        let job = lines[0]["job"].as_str().unwrap();
        let state = JobStore::new(&ws.repo).load(job).unwrap();
        assert_eq!(state.sandbox.as_deref(), Some("native"));
        assert!(
            !ws.repo.join(".ork/jobs").join(job).join("tmp").exists(),
            "the temp dir goes with the run"
        );
        // The finished job's worktree is medium again: no low process may change it now.
        let file = ws.repo.join(".ork/worktrees").join(job).join("inside.txt");
        let labels = Command::new("icacls").arg(&file).output().unwrap();
        let labels = String::from_utf8_lossy(&labels.stdout);
        assert!(!labels.contains("Low Mandatory Level"), "{labels}");
        let explicit = ws
            .repo
            .join(".ork/worktrees")
            .join(job)
            .join("explicit.txt");
        let labels = Command::new("icacls").arg(&explicit).output().unwrap();
        let labels = String::from_utf8_lossy(&labels.stdout);
        assert!(
            !labels.contains("Low Mandatory Level"),
            "the reset replaces an explicit label: {labels}"
        );
    }

    /// A check the job broke runs on the base commit too, to see whether it failed before: in a
    /// base worktree labeled low like the job's, or it can't write and "fails on the base" for
    /// the wrong reason. Then a recheck, which must leave the worktree medium as a run does.
    #[cfg(feature = "testtool")]
    #[tokio::test]
    async fn the_base_run_and_a_recheck_are_labeled_like_the_job() {
        use crate::support::cli::run_cli;
        use crate::support::fake_server::{FakeModelServer, Script};
        use crate::support::workspace::Workspace;
        use orkestr8r::jobs::JobStore;

        // The model makes out.txt a folder: `write out.txt` fails in the job, and passes on the
        // base, where there's no out.txt, if its worktree is writable.
        let server = FakeModelServer::start(
            Script::new()
                .tool_call(
                    "write_file",
                    json!({ "path": "out.txt/keep", "content": "x" }),
                )
                .tool_call("finish", json!({ "summary": "Made a folder" })),
        )
        .await;
        let mut ws = Workspace::with_config(json!({
            "servers": { "box": { "url": server.base_url() } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["ork-testtool"],
            "sandbox": { "mode": "native" },
        }));
        ws.write(
            "README.md",
            "hello
",
        );
        ws.commit("initial");
        let tool_dir = Path::new(env!("CARGO_BIN_EXE_ork-testtool"))
            .parent()
            .unwrap();
        let mut dirs = vec![tool_dir.to_path_buf()];
        dirs.extend(std::env::split_paths(
            &ws.env.get("PATH").unwrap_or_default(),
        ));
        let path = std::env::join_paths(dirs)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        ws.env = ws.env.clone().with("PATH", path);

        let out = run_cli(
            &[
                "run",
                "--goal",
                "Nothing",
                "--scope",
                "**",
                "--base",
                "head",
                "--max-repairs",
                "0",
                "--check",
                "ork-testtool write out.txt",
                "--json",
            ],
            &ws.repo,
            ws.env.clone(),
        )
        .await;

        assert_eq!(
            out.code,
            orkestr8r::cli::exit::CHECKS_FAILED,
            "{}{}",
            out.stdout,
            out.stderr
        );
        let lines = crate::support::workspace::json_lines(&out.stdout);
        let job = lines[0]["job"].as_str().unwrap().to_string();
        let store = JobStore::new(&ws.repo);
        let report = store.load_report(&job).unwrap().unwrap();
        assert!(
            report.failing_before.is_empty(),
            "the write passes on the base: {report:?}"
        );

        // A recheck in the sandbox writes, then leaves the worktree medium.
        let out = run_cli(
            &[
                "recheck",
                &job,
                "--check",
                "ork-testtool write again.txt",
                "--json",
            ],
            &ws.repo,
            ws.env.clone(),
        )
        .await;
        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        let file = ws.repo.join(".ork/worktrees").join(&job).join("again.txt");
        assert!(file.exists());
        let labels = Command::new("icacls").arg(&file).output().unwrap();
        let labels = String::from_utf8_lossy(&labels.stdout);
        assert!(!labels.contains("Low Mandatory Level"), "{labels}");
    }

    #[tokio::test]
    async fn the_network_off_is_refused_on_windows() {
        use crate::support::cli::run_cli;
        use crate::support::fake_server::{FakeModelServer, Script};
        use crate::support::workspace::{Workspace, json_lines};

        let server = FakeModelServer::start(Script::new()).await;
        let ws = Workspace::with_config(json!({
            "servers": { "box": { "url": server.base_url() } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["git grep"],
            "sandbox": { "mode": "native", "network": false },
        }));
        ws.write(
            "README.md",
            "hello
",
        );
        ws.commit("initial");

        let out = run_cli(
            &[
                "run",
                "--goal",
                "Nothing",
                "--scope",
                "src/**",
                "--check",
                "git grep -q hello",
                "--json",
            ],
            &ws.repo,
            ws.env.clone(),
        )
        .await;

        assert_eq!(out.code, orkestr8r::cli::exit::ERROR, "{}", out.stderr);
        let error = json_lines(&out.stdout).last().unwrap()["error"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(error.contains("can't cut the"), "{error}");
    }
}

/// Docker mode (T04). The plan tests run everywhere; the engine tests need docker with Linux
/// images (Linux CI has it and they don't skip there; Windows runners only run Windows images).
pub mod docker {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    use orkestr8r::config::{OrkConfig, SandboxConfig, SandboxMode};
    use orkestr8r::process::{ProcessRunner, ProcessSpec};
    use orkestr8r::sandbox::container::{self, Inputs, Plan, Role};
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use crate::support::cli::run_cli;
    use crate::support::fake_server::{FakeModelServer, Script};
    use crate::support::workspace::{Workspace, json_lines};

    fn inputs(role: Role, windows: bool) -> Inputs {
        Inputs {
            config: SandboxConfig {
                mode: SandboxMode::Docker,
                network: false,
                image: Some("alpine:3.20".into()),
                cache: vec!["/usr/local/cargo/registry".into()],
                ..SandboxConfig::default()
            },
            repo: PathBuf::from("/r"),
            worktree: PathBuf::from("/r/.ork/worktrees/j1"),
            job: "j1".into(),
            role,
            git_dir: Some(PathBuf::from("/r/.git/worktrees/j1")),
            scratch: PathBuf::from("/r/.ork/jobs/j1"),
            links: vec![("node_modules".into(), PathBuf::from("/r/node_modules"))],
            autocrlf: Some("true".into()),
            user: Some((1000, 1000)),
            keep_id: false,
            windows,
            seed: None,
        }
    }

    fn has(args: &[String], want: &str) -> bool {
        args.iter().any(|arg| arg == want)
    }

    fn var<'a>(plan: &'a Plan, name: &str) -> Option<&'a str> {
        plan.env
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn cache() -> String {
        container::cache_volume(
            &orkestr8r::queue::repo_key(Path::new("/r")),
            "/usr/local/cargo/registry",
        )
    }

    #[test]
    fn the_job_container_sees_its_worktree_and_git_read_only_without_the_network() {
        let plan = container::plan(&inputs(Role::Job, false)).unwrap();
        let run = &plan.run;

        assert!(
            plan.name.starts_with("ork-") && plan.name.ends_with("-j1"),
            "{}",
            plan.name
        );
        assert!(
            run.windows(2).any(|w| w == ["--network", "none"]),
            "{run:?}"
        );
        assert!(
            has(
                run,
                "type=bind,src=/r/.ork/worktrees/j1,dst=/r/.ork/worktrees/j1"
            ),
            "{run:?}"
        );
        let git = Path::new("/r").join(".git");
        assert!(
            has(
                run,
                &format!("type=bind,src={},dst=/r/.git,readonly", git.display())
            ),
            "{run:?}"
        );
        let volume = plan.volume.clone().unwrap();
        assert!(
            has(run, &format!("type=volume,src={volume},dst=/ork/target")),
            "{run:?}"
        );
        assert!(
            has(
                run,
                &format!(
                    "type=volume,src={},dst=/usr/local/cargo/registry,readonly",
                    cache()
                )
            ),
            "the job only reads the cache: {run:?}"
        );
        assert!(
            has(
                run,
                "type=bind,src=/r/node_modules,dst=/r/.ork/worktrees/j1/node_modules,readonly"
            ),
            "{run:?}"
        );
        assert_eq!(
            &run[run.len() - 4..],
            ["alpine:3.20", "tail", "-f", "/dev/null"]
        );
        // Nothing that would take over the git of every command (a test suite's temp repos): on
        // Linux the worktree's own `.git` file leads to the repo, at its own path.
        assert_eq!(var(&plan, "GIT_DIR"), None, "{:?}", plan.env);
        assert_eq!(var(&plan, "GIT_WORK_TREE"), None, "{:?}", plan.env);
        assert_eq!(plan.git_file, None);
        assert_eq!(var(&plan, "CARGO_TARGET_DIR"), Some("/ork/target"));
        assert_eq!(var(&plan, "HOME"), Some("/tmp"));
        assert_eq!(var(&plan, "GIT_CONFIG_COUNT"), Some("1"), "{:?}", plan.env);
        assert_eq!(var(&plan, "GIT_CONFIG_KEY_0"), Some("core.autocrlf"));
        assert_eq!(var(&plan, "GIT_CONFIG_VALUE_0"), Some("true"));
        assert_eq!(plan.user.as_deref(), Some("1000:1000"));
        assert_eq!(
            plan.chown,
            ["/ork/target"],
            "the cache isn't the job's to write"
        );
    }

    #[test]
    fn on_windows_the_worktree_is_at_work_and_git_at_ork_git() {
        let plan = container::plan(&inputs(Role::Job, true)).unwrap();

        assert_eq!(var(&plan, "GIT_DIR"), None, "{:?}", plan.env);
        // The worktree's `.git` file names a Windows path: one of ork's goes over it.
        let (file, text) = plan.git_file.clone().unwrap();
        assert_eq!(text, "gitdir: /ork/git/worktrees/j1\n");
        assert_eq!(file, Path::new("/r/.ork/jobs/j1").join("container.git"));
        assert!(
            has(
                &plan.run,
                &format!(
                    "type=bind,src={},dst=/work/repo/.git,readonly",
                    file.display()
                )
            ),
            "{:?}",
            plan.run
        );
        assert!(
            plan.run
                .iter()
                .any(|arg| arg.ends_with("dst=/work/repo/node_modules,readonly")),
            "{:?}",
            plan.run
        );
        let cwd = Path::new("/r/.ork/worktrees/j1").join("src");
        let args = plan
            .exec_args(&cwd, &["cargo".into(), "test".into()], "7")
            .unwrap();
        assert_eq!(&args[..3], ["exec", "-w", "/work/repo/src"]);
        assert!(
            args.windows(2).any(|w| w == ["-u", "1000:1000"]),
            "{args:?}"
        );
        // `NAME sh -c SCRIPT sh cargo test`: the program as "$@", then the sweep, sparing 1 and 7.
        let at = args.iter().position(|arg| *arg == plan.name).unwrap();
        assert_eq!(&args[at + 1..at + 3], ["sh", "-c"]);
        assert!(
            args[at + 3].starts_with("\"$@\"; c=$?;"),
            "{}",
            args[at + 3]
        );
        assert!(args[at + 3].contains("1|7|$$)"), "{}", args[at + 3]);
        assert_eq!(&args[at + 4..], ["sh", "cargo", "test"]);
        assert!(
            plan.exec_args(Path::new("/elsewhere"), &["ls".into()], "7")
                .is_err(),
            "only the worktree is inside"
        );
    }

    #[test]
    fn setup_has_the_network_and_writes_the_cache_and_the_base_run_has_its_own_build() {
        let setup = container::plan(&inputs(Role::Setup, false)).unwrap();
        let job = container::plan(&inputs(Role::Job, false)).unwrap();
        let base = container::plan(&inputs(Role::Base, false)).unwrap();

        assert!(setup.name.ends_with("-j1-setup"), "{}", setup.name);
        assert!(!has(&setup.run, "none"), "setup downloads: {:?}", setup.run);
        // With an image's `sudo` a model's command could leave files of root's in your worktree.
        let as_it_is = ["--security-opt", "no-new-privileges"];
        for (plan, kept) in [(&setup, false), (&job, true), (&base, true)] {
            let there = plan.run.windows(2).any(|w| w == as_it_is);
            assert_eq!(there, kept, "{:?}", plan.run);
        }
        assert_eq!(
            setup.volume, job.volume,
            "one build cache for the job's setup and its own"
        );
        assert!(
            has(
                &setup.run,
                &format!("type=volume,src={},dst=/usr/local/cargo/registry", cache())
            ),
            "{:?}",
            setup.run
        );
        assert!(
            setup
                .chown
                .contains(&"/usr/local/cargo/registry".to_string())
        );
        assert!(base.name.ends_with("-j1-base"), "{}", base.name);
        assert_eq!(base.volume, None);
        assert!(
            has(&base.run, "type=volume,dst=/ork/target"),
            "{:?}",
            base.run
        );
        assert!(base.run.windows(2).any(|w| w == ["--network", "none"]));
    }

    #[test]
    fn a_path_with_a_comma_is_quoted_in_its_mount() {
        let mut with_comma = inputs(Role::Job, false);
        with_comma.links = vec![("a,b".into(), PathBuf::from("/r/a,b"))];

        let plan = container::plan(&with_comma).unwrap();

        assert!(
            plan.run.iter().any(|arg| arg.contains("\"src=/r/a,b\"")),
            "{:?}",
            plan.run
        );
    }

    #[test]
    fn a_cache_volume_is_the_repos_own() {
        assert_ne!(
            container::cache_volume("aaaaaaaa", "/x"),
            container::cache_volume("bbbbbbbb", "/x")
        );
        assert_eq!(
            container::cache_volume("aaaaaaaa", "/x"),
            container::cache_volume("aaaaaaaa", "/x")
        );
    }

    /// Docker with Linux images here? On Linux CI it must be: the tests don't skip there. GitHub's own
    /// variable, not `CI`: ork sets that for every command, and a job's sandbox has no docker.
    pub fn engine_ready() -> bool {
        let ready = Command::new("docker")
            .args(["info", "--format", "{{.OSType}}"])
            .output()
            .is_ok_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "linux"
            });
        if !ready {
            assert!(
                !(cfg!(target_os = "linux") && std::env::var_os("GITHUB_ACTIONS").is_some()),
                "Linux CI needs docker for the docker-mode tests"
            );
            eprintln!("skipped: no docker with Linux images here");
        }
        ready
    }

    pub fn docker(args: &[&str]) -> String {
        let out = Command::new("docker").args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// This repo's containers and volumes, by name.
    pub fn left(key: &str) -> Vec<String> {
        let filter = format!("label=ork.repo={key}");
        let mut names: Vec<String> = Vec::new();
        for listed in [
            docker(&["ps", "-a", "--filter", &filter, "--format", "{{.Names}}"]),
            docker(&["volume", "ls", "--filter", &filter, "--format", "{{.Name}}"]),
        ] {
            names.extend(listed.lines().map(str::to_string));
        }
        names
    }

    pub fn config(ws_url: &str) -> serde_json::Value {
        json!({
            "servers": { "box": { "url": ws_url } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["grep", "mkdir", "sh", "touch"],
            "sandbox": { "mode": "docker", "image": "alpine:3.20", "network": false },
        })
    }

    #[tokio::test]
    async fn a_docker_job_runs_in_its_container_and_leaves_nothing_behind() {
        if !engine_ready() {
            return;
        }
        let server = FakeModelServer::start(
            Script::new().tool_call("finish", json!({ "summary": "Nothing to change" })),
        )
        .await;
        let ws = Workspace::with_config(config(&server.base_url()));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        let key = orkestr8r::queue::repo_key(&ws.repo);
        // What a killed ork leaves: a container of a job that isn't running.
        let stale = format!("ork-{key}-zz99");
        docker(&[
            "run",
            "-d",
            "--rm",
            "--label",
            &format!("ork.repo={key}"),
            "--name",
            &stale,
            "alpine:3.20",
            "tail",
            "-f",
            "/dev/null",
        ]);
        // Not under the workspace: its folders are on the worktree's mount path, which Docker
        // makes inside as root's.
        let outside = std::env::temp_dir().join(format!("ork-outside-{key}"));
        let git = dunce::canonicalize(ws.repo.join(".git")).unwrap();
        let checks = [
            // In the image: the runner isn't Alpine.
            "grep -qi alpine /etc/os-release".to_string(),
            // A folder outside the mounts is made in the container, not here.
            format!("mkdir -p {}", outside.display()),
            "touch inside.txt".to_string(),
            format!("sh -c \"! touch {}/ork-probe\"", git.display()),
            "sh -c \"! wget -q -T 3 -O /dev/null http://1.1.1.1\"".to_string(),
        ];
        let mut args = vec![
            "run", "--goal", "Nothing", "--scope", "src/**", "--base", "head", "--json",
        ];
        for check in &checks {
            args.push("--check");
            args.push(check);
        }

        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        let lines = json_lines(&out.stdout);
        let sandbox = lines
            .iter()
            .find(|l| l["event"] == "sandbox")
            .unwrap_or_else(|| panic!("no sandbox event: {lines:?}"));
        assert_eq!(sandbox["mode"], "docker");
        assert_eq!(sandbox["enforced"], "full");
        assert_eq!(sandbox["network"], false);
        assert!(
            !outside.exists(),
            "a write outside the mounts reached the host"
        );
        assert!(!git.join("ork-probe").exists(), ".git is read-only inside");
        let job = lines[0]["job"].as_str().unwrap().to_string();
        let worktree = ws.repo.join(".ork/worktrees").join(&job);
        let inside = worktree.join("inside.txt");
        assert!(inside.exists(), "a write in the worktree reaches it");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let mine = std::fs::metadata(&worktree).unwrap().uid();
            assert_eq!(
                std::fs::metadata(&inside).unwrap().uid(),
                mine,
                "the file is yours"
            );
        }
        assert!(left(&key).is_empty(), "left behind: {:?}", left(&key));

        // `ork discard` removes a container a killed ork left for the job.
        let leftover = format!("ork-{key}-{job}");
        docker(&[
            "run",
            "-d",
            "--rm",
            "--label",
            &format!("ork.repo={key}"),
            "--name",
            &leftover,
            "alpine:3.20",
            "tail",
            "-f",
            "/dev/null",
        ]);
        let out = run_cli(&["discard", &job, "--json"], &ws.repo, ws.env.clone()).await;
        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        assert!(left(&key).is_empty(), "left behind: {:?}", left(&key));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_docker_plan_runs_its_checks_in_its_own_container() {
        // The v0.6 dogfood: the order's job, started after the plan's container, removed it as a
        // dead job's, and every plan check failed with "No such container".
        if !engine_ready() {
            return;
        }
        let server = FakeModelServer::start(
            Script::new()
                .tool_call(
                    "write_file",
                    json!({ "path": "src/a.txt", "content": "AAA\n" }),
                )
                .tool_call("finish", json!({ "summary": "done" })),
        )
        .await;
        let ws = Workspace::with_config(config(&server.base_url()));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        let plan = json!({
            "checks": ["grep -q AAA src/a.txt"],
            "orders": [{
                "id": "a", "role": "grunt", "goal": "Write src/a.txt",
                "write_scope": ["src/a.txt"], "checks": ["grep -q AAA src/a.txt"],
                "max_repairs": 0,
            }],
        });
        let file = ws.dir().join("plan.json");
        std::fs::write(&file, plan.to_string()).unwrap();

        let out = run_cli(
            &["plan", "run", file.to_str().unwrap(), "--json"],
            &ws.repo,
            ws.env.clone(),
        )
        .await;

        let result = json_lines(&out.stdout).pop().unwrap();
        assert_eq!(out.code, 0, "{result:#}\n{}", out.stderr);
        assert_eq!(result["status"], "done", "{result:#}");
    }

    #[tokio::test]
    async fn a_container_a_killed_plan_left_is_replaced_when_it_resumes() {
        if !engine_ready() {
            return;
        }
        use orkestr8r::plans::{Plan, PlanStore};
        let ws = Workspace::with_config(config("http://127.0.0.1:9/v1"));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        let key = orkestr8r::queue::repo_key(&ws.repo);
        let plans = PlanStore::new(&ws.repo);
        let plan: Plan =
            serde_json::from_value(json!({ "orders": [{ "id": "a", "goal": "g" }] })).unwrap();
        let state = plans.create(&plan, "head", "0").unwrap();
        // What a killed plan process leaves: its container, and its plan still `running`, so the
        // stale sweep keeps it.
        let leftover = format!("ork-{key}-{}", state.id);
        docker(&[
            "run",
            "-d",
            "--rm",
            "--label",
            &format!("ork.repo={key}"),
            "--name",
            &leftover,
            "alpine:3.20",
            "tail",
            "-f",
            "/dev/null",
        ]);
        let config: OrkConfig = serde_json::from_value(config("http://127.0.0.1:9/v1")).unwrap();

        let sandbox = orkestr8r::sandbox::prepare(
            &config,
            &ws.env,
            &ws.repo,
            &ws.repo,
            &plans.paths(&state.id).dir,
        );

        assert!(sandbox.is_ok(), "{:#}", sandbox.err().unwrap());
        drop(sandbox);
        let _ = docker(&["rm", "-f", "-v", &leftover]);
        let _ = docker(&["volume", "rm", "-f", &format!("{leftover}-target")]);
    }

    #[tokio::test]
    async fn nothing_outlives_its_command_in_the_container() {
        if !engine_ready() {
            return;
        }
        let ws = Workspace::with_config(config("http://127.0.0.1:9/v1"));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        let key = orkestr8r::queue::repo_key(&ws.repo);
        // A job's worktree and folder, as ork makes them.
        let worktree = ws.repo.join(".ork/worktrees/k1");
        let added = Command::new("git")
            .arg("-C")
            .arg(&ws.repo)
            .args(["worktree", "add", "-q", "-b", "ork/k1"])
            .arg(&worktree)
            .status()
            .unwrap();
        assert!(added.success());
        let job_dir = ws.repo.join(".ork/jobs/k1");
        std::fs::create_dir_all(&job_dir).unwrap();
        let config: OrkConfig = serde_json::from_value(config("http://127.0.0.1:9/v1")).unwrap();
        let sandbox = orkestr8r::sandbox::prepare(&config, &ws.env, &ws.repo, &worktree, &job_dir)
            .unwrap()
            .unwrap();
        let runner = ProcessRunner::new(ws.env.clone()).with_sandbox(sandbox);
        let cancel = CancellationToken::new();
        let spec = |argv: &[&str], seconds: u64| ProcessSpec {
            argv: argv.iter().map(|arg| arg.to_string()).collect(),
            cwd: worktree.clone(),
            timeout: Duration::from_secs(seconds),
        };

        let slept = runner
            .run(spec(&["sleep", "60"], 2), &cancel)
            .await
            .unwrap();
        let after_kill = runner
            .run(spec(&["sh", "-c", "! pgrep -x sleep"], 30), &cancel)
            .await
            .unwrap();
        // A command that ends by itself and leaves something running in the background, its
        // environment cleared: its shell sweeps it up.
        let left_one = runner
            .run(
                spec(&["sh", "-c", "env -i sleep 300 & echo started"], 30),
                &cancel,
            )
            .await
            .unwrap();
        let after_exit = runner
            .run(spec(&["sh", "-c", "! pgrep -x sleep"], 30), &cancel)
            .await
            .unwrap();
        let three = runner
            .run(spec(&["sh", "-c", "exit 3"], 30), &cancel)
            .await
            .unwrap();
        // No GIT_DIR: it would take over the git of every command, a test suite's repos included.
        let no_git_dir = runner
            .run(
                spec(&["sh", "-c", "test -z \"$GIT_DIR$GIT_WORK_TREE\""], 30),
                &cancel,
            )
            .await
            .unwrap();

        assert!(slept.timed_out, "{slept:?}");
        assert_eq!(
            after_kill.exit_code, 0,
            "sleep outlived its kill: {}",
            after_kill.output
        );
        assert_eq!(left_one.exit_code, 0, "{}", left_one.output);
        assert_eq!(
            after_exit.exit_code, 0,
            "the background sleep outlived its command: {}",
            after_exit.output
        );
        assert_eq!(three.exit_code, 3, "the program's exit code is passed on");
        assert_eq!(no_git_dir.exit_code, 0, "{}", no_git_dir.output);
        drop(runner);
        assert!(
            left(&key).is_empty(),
            "the container goes with its last handle: {:?}",
            left(&key)
        );
    }
}

/// macOS's profile is text, so what it says is tested on every system.
#[test]
fn the_macos_profile_hides_first_and_lets_the_job_back_in() {
    use orkestr8r::sandbox::{Policy, macos::profile};
    let at = |text: &str, part: &str| {
        text.find(part)
            .unwrap_or_else(|| panic!("{part} in {text}"))
    };
    let mut policy = Policy {
        network: false,
        read: vec!["/Users/me/.rustup".into()],
        write: vec!["/Users/me/repo/.ork/worktrees/ab12".into()],
        list: vec!["/work/repo/benches".into()],
        hide: vec!["/Users/me".into(), "/work/repo".into()],
    };

    let text = profile(&policy);

    // The last rule that matches counts.
    let all = at(&text, "(allow file-read*)\n");
    let hidden = at(&text, "(deny file-read*\n  (subpath \"/Users\")");
    let ours = at(
        &text,
        "(allow file-read*\n  (subpath \"/Users/me/.rustup\")",
    );
    assert!(all < hidden && hidden < ours, "{text}");
    assert!(at(&text, "(subpath \"/work/repo\")") < ours, "{text}");
    let names = "(allow file-read-data (require-all (vnode-type DIRECTORY) (subpath \"/work/repo/benches\")))";
    assert!(hidden < at(&text, names), "{text}");
    let writes = &text[at(&text, "(allow file-write* file-ioctl\n")..];
    assert!(writes.starts_with(
        "(allow file-write* file-ioctl\n  (subpath \"/Users/me/repo/.ork/worktrees/ab12\"))"
    ));
    let stays = "(deny file-write-unlink (literal \"/Users/me/repo/.ork/worktrees/ab12\"))";
    assert!(writes.contains(stays), "{text}");
    assert!(text.starts_with("(version 1)\n(deny default)"), "{text}");
    assert!(!text.contains("(allow network-outbound"), "{text}");
    assert_eq!(
        text.matches('(').count(),
        text.matches(')').count(),
        "{text}"
    );
    // Agents keep their logins in the keychain.
    policy.network = true;
    let text = profile(&policy);
    assert!(
        text.contains("(allow network-outbound (remote ip"),
        "{text}"
    );
    for never in [
        "SecurityServer",
        "securityd",
        "appleevent",
        "launchservices",
        "pasteboard",
    ] {
        assert!(!text.contains(never), "{never}");
    }

    // A folder's name can't end its string and go on as a rule.
    policy.write = vec!["/tmp/a\") (allow default) (\"\\\n".into()];
    let text = profile(&policy);
    let name = "(subpath \"/tmp/a\\\") (allow default) (\\\"\\\\\\n\"))";
    assert!(text.contains(name), "{text}");
    // Nothing to write: no rule, since one without a filter holds for everything.
    policy.write = vec![];
    assert!(!profile(&policy).contains("(allow file-write* file-ioctl\n"));
}

/// On macOS a right goes by the path. A folder that has become a link since the job began, maybe by the job, gives none.
#[cfg(unix)]
#[test]
fn a_folder_that_became_a_link_gives_no_right() {
    use orkestr8r::sandbox::{Policy, macos::resolved};
    let temp = tempfile::TempDir::new().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let dir = |name: &str| {
        std::fs::create_dir_all(root.join(name)).unwrap();
        root.join(name)
    };
    let (cache, home, yours) = (dir("cache"), dir("home"), dir("yours"));
    let policy = Policy {
        write: vec![cache.clone(), home.clone()],
        hide: vec![yours.clone()],
        ..Policy::default()
    };
    assert_eq!(resolved(&policy).write, [cache.clone(), home.clone()]);

    std::fs::remove_dir(&cache).unwrap();
    std::os::unix::fs::symlink(&yours, &cache).unwrap();

    let now = resolved(&policy);
    assert_eq!(now.write, [home]);
    assert!(now.hide.contains(&yours));
}

/// The same promises as on Linux, on a real Mac: GitHub's, since none of us has one (#143).
#[cfg(target_os = "macos")]
mod macos {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    use orkestr8r::config::SandboxConfig;
    use orkestr8r::env::Env;
    use orkestr8r::sandbox::{Policy, policy_for};
    use serde_json::json;
    use tempfile::TempDir;

    const ORK: &str = env!("CARGO_BIN_EXE_ork");
    const TOOL: &str = env!("CARGO_BIN_EXE_ork-testtool");

    /// Runs `program` through the helper with `policy`, in `dir`.
    fn run(
        temp: &TempDir,
        policy: &Policy,
        dir: &Path,
        program: &[&str],
        env: &[(&str, &str)],
    ) -> Output {
        let file = temp.path().join("policy.json");
        std::fs::write(&file, serde_json::to_vec(policy).unwrap()).unwrap();
        Command::new(ORK)
            .args(["__sandbox", "--policy"])
            .arg(&file)
            .arg("--")
            .args(program)
            .current_dir(dir)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// Whether `ork-testtool ARGS` worked in the sandbox. It says what stopped it, for whoever reads the test's output.
    fn works(temp: &TempDir, policy: &Policy, args: &[&str]) -> bool {
        let mut program = vec![TOOL];
        program.extend(args);
        let out = run(temp, policy, temp.path(), &program, &[]);
        eprintln!(
            "{args:?}: {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
        out.status.success()
    }

    /// What the kernel refused in the last minute: on a Mac we can't touch, the only way to see why.
    fn refusals() -> String {
        let filter = r#"sender == "Sandbox" AND eventMessage CONTAINS "deny""#;
        let args = [
            "show",
            "--last",
            "1m",
            "--style",
            "compact",
            "--predicate",
            filter,
        ];
        let out = Command::new("/usr/bin/log").args(args).output();
        let text = out.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
        let mut lines: Vec<String> = (text.unwrap_or_default().lines())
            .filter_map(|line| Some(line.split_once("deny(")?.1.to_string()))
            .collect();
        lines.sort();
        lines.dedup();
        lines.truncate(80);
        lines.join("\n")
    }

    /// As ork puts a path into a policy: `/var` is a link here.
    fn real(path: &Path) -> PathBuf {
        path.canonicalize().unwrap()
    }

    /// A job that could take one of its folders away could put a link to one of yours there, for the next command.
    #[test]
    fn a_job_cant_take_its_folders_away() {
        let temp = TempDir::new().unwrap();
        let (mine, yours) = (temp.path().join("mine"), temp.path().join("yours"));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&yours).unwrap();
        let policy = policy(true, &[&mine]);
        let done = |program: &[&str]| {
            let out = run(&temp, &policy, temp.path(), program, &[]);
            eprintln!("{program:?}: {out:?}");
            out.status.success()
        };
        let at = |path: &Path| path.to_str().unwrap().to_string();

        assert!(!done(&["/bin/rmdir", &at(&mine)]));
        assert!(!done(&[
            "/bin/mv",
            &at(&mine),
            &at(&temp.path().join("away"))
        ]));
        assert!(mine.is_dir());
        // In it, it does as it likes.
        let inner = mine.join("a");
        assert!(done(&["/bin/mkdir", &at(&inner)]), "{}", refusals());
        assert!(done(&["/bin/rmdir", &at(&inner)]), "{}", refusals());

        // Had it managed to, the link would give nothing.
        std::fs::remove_dir(&mine).unwrap();
        std::os::unix::fs::symlink(&yours, &mine).unwrap();
        assert!(!works(&temp, &policy, &["write", &at(&mine.join("x"))]));
        assert!(!yours.join("x").exists());
    }

    fn policy(network: bool, write: &[&Path]) -> Policy {
        Policy {
            network,
            read: vec![real(Path::new(TOOL).parent().unwrap())],
            write: write.iter().map(|p| real(p)).collect(),
            ..Policy::default()
        }
    }

    /// A session of its own, twice removed: neither the group nor the parent says any more that the command started it. What the
    /// kernel says of its profile does, and another command's is left alone.
    #[test]
    fn whatever_a_command_starts_ends_with_it() {
        let temp = TempDir::new().unwrap();
        let mine = temp.path().join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        let policy = policy(true, &[&mine]);
        let (late, others) = (mine.join("late"), mine.join("others"));
        let perl = |line: &str| {
            run(
                &temp,
                &policy,
                &mine,
                &["/usr/bin/perl", "-MPOSIX", "-e", line],
                &[],
            )
        };
        let writes = |file: &Path| {
            format!(
                "sleep 2; open(my $f, '>', '{}')",
                real(&mine).join(file.file_name().unwrap()).display()
            )
        };

        std::thread::scope(|scope| {
            // Beside it, one that takes its time, with the same policy.
            let other = scope.spawn(|| perl(&writes(&others)));
            let away = format!("exit 7 if fork; setsid; exit if fork; {}", writes(&late));
            let out = perl(&away);
            assert_eq!(out.status.code(), Some(7), "{out:?}\n{}", refusals());
            assert!(other.join().unwrap().status.success());
        });
        std::thread::sleep(std::time::Duration::from_secs(1));

        assert!(others.exists(), "{}", refusals());
        assert!(!late.exists());
    }

    #[test]
    fn a_command_writes_and_reads_only_where_the_policy_says() {
        let temp = TempDir::new().unwrap();
        let (mine, other) = (temp.path().join("mine"), temp.path().join("other"));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let secret = other.join("secret.txt");
        std::fs::write(&secret, "s").unwrap();
        let policy = policy(true, &[&mine]);
        let at = |path: &Path| path.to_str().unwrap().to_string();

        assert!(
            works(&temp, &policy, &["write", &at(&mine.join("a.txt"))]),
            "{}",
            refusals()
        );
        assert!(works(&temp, &policy, &["read", &at(&mine.join("a.txt"))]));
        let outside = other.join("b.txt");
        assert!(!works(&temp, &policy, &["write", &at(&outside)]));
        assert!(!outside.exists());
        assert!(!works(&temp, &policy, &["read", &at(&secret)]));
        // Nor by another way there: a link of its own, or the volume underneath.
        let link = mine.join("link");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(!works(&temp, &policy, &["read", &at(&link)]));
        let real = secret.canonicalize().unwrap();
        let below = format!("/System/Volumes/Data{}", real.display());
        assert!(Path::new(&below).exists(), "{below}");
        assert!(!works(&temp, &policy, &["read", &below]));
        // Your home folder, whoever you are.
        let home = PathBuf::from(std::env::var("HOME").unwrap()).join(".ork-sandbox-test");
        std::fs::write(&home, "s").unwrap();
        let read = works(&temp, &policy, &["read", &at(&home)]);
        let wrote = works(&temp, &policy, &["write", &at(&home)]);
        std::fs::remove_file(&home).unwrap();
        assert!(!read && !wrote);
    }

    #[test]
    fn the_network_is_on_or_off_and_unix_sockets_are_out_of_reach() {
        let temp = TempDir::new().unwrap();
        let mine = temp.path().join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        // Its path has room for about 100 characters here.
        let socket = PathBuf::from(format!("/tmp/ork-{}.sock", std::process::id()));
        let _service = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let on = policy(true, &[&mine]);

        let connected = works(&temp, &on, &["connect", &addr]);
        let cut = !works(&temp, &policy(false, &[&mine]), &["connect", &addr]);
        let kept_out = !works(&temp, &on, &["connect-unix", socket.to_str().unwrap()]);
        // How a program talks to its children.
        let pair = works(&temp, &policy(false, &[&mine]), &["socketpair", "x"]);
        let child = works(&temp, &policy(false, &[&mine]), &["pipe-child", "x"]);

        let _ = std::fs::remove_file(&socket);
        let found = format!(
            "connected {connected}, cut {cut}, kept out {kept_out}, pair {pair}, child {child}"
        );
        assert!(
            connected && cut && kept_out && pair && child,
            "{found}\n{}",
            refusals()
        );
    }

    /// Agents keep their logins in the keychain, and `security` hands them out without a question.
    #[test]
    fn a_command_cant_read_the_keychain() {
        if std::env::var_os("CI").is_none() {
            return; // it puts something into the keychain, and yours is none of a test's business
        }
        let temp = TempDir::new().unwrap();
        let name = format!("ork-sandbox-test-{}", std::process::id());
        let security = |args: &[&str]| {
            Command::new("/usr/bin/security")
                .args(args)
                .output()
                .unwrap()
        };
        let added = security(&[
            "add-generic-password",
            "-a",
            "ork",
            "-s",
            &name,
            "-w",
            "hidden-word",
        ]);
        assert!(added.status.success(), "{added:?}");
        let look = [
            "/usr/bin/security",
            "find-generic-password",
            "-s",
            &name,
            "-w",
        ];

        let outside = security(&look[1..]);
        let inside = run(
            &temp,
            &policy(true, &[temp.path()]),
            temp.path(),
            &look,
            &[],
        );
        security(&["delete-generic-password", "-s", &name]);

        assert!(
            String::from_utf8_lossy(&outside.stdout).contains("hidden-word"),
            "{outside:?}"
        );
        assert!(
            !String::from_utf8_lossy(&inside.stdout).contains("hidden-word"),
            "{inside:?}"
        );
    }

    /// What people run in checks, with the policy a job gets: each has to work with the network off.
    #[test]
    fn everyday_tools_work_in_a_jobs_sandbox() {
        let env = Env::from_process();
        let temp = TempDir::new().unwrap();
        let repo = temp.path().join("repo");
        let worktree = repo.join(".ork/worktrees/x");
        let (target, tmp) = (temp.path().join("target"), temp.path().join("tmp"));
        for dir in [&worktree.join("src"), &repo.join("src"), &target, &tmp] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let manifest = "[package]\nname = \"lib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
            [[bench]]\nname = \"speed\"\nharness = false\n";
        for root in [&repo, &worktree] {
            std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
            std::fs::create_dir_all(root.join("benches")).unwrap();
            std::fs::write(root.join("benches/speed.rs"), "fn main() {}\n").unwrap();
            std::fs::write(root.join("src/lib.rs"), "#[test]\nfn one() {}\n").unwrap();
        }
        std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(worktree.join("a.c"), "int main(void) { return 0; }\n").unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&worktree)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        git(&["init", "-q"]);
        let config = SandboxConfig {
            network: false,
            ..SandboxConfig::default()
        };
        let policy = policy_for(&config, &env, &repo, &worktree, &tmp, Some(&target), &[]);
        let vars = [
            ("CARGO_TARGET_DIR", target.to_str().unwrap()),
            ("TMPDIR", tmp.to_str().unwrap()),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ];
        let secret = repo.join(".env");
        let secret = secret.to_str().unwrap();
        let python = "import subprocess, tempfile, multiprocessing as m\n\
            open(tempfile.mktemp(), 'w').write('x')\n\
            assert subprocess.check_output(['/bin/echo', 'hi']) == b'hi\\n'\n\
            m.Lock()";
        let node = "const c = require('child_process'), fs = require('fs'), os = require('os');\n\
            fs.writeFileSync(os.tmpdir() + '/x', 'x');\n\
            if (c.execSync('echo hi').toString() !== 'hi\\n') process.exit(1);\n\
            c.fork('-e', ['process.send(1)'], { execArgv: [] }).on('message', () => process.exit(0)).on('error', () => process.exit(2));";
        let cases: &[(&str, &[&str])] = &[
            ("cargo", &["test", "--offline", "--quiet"]),
            ("git", &["status", "--short"]),
            ("cc", &["a.c", "-o", "a.out"]),
            ("python3", &["-c", python]),
            ("node", &["-e", node]),
            ("npm", &["--version"]),
            ("go", &["version"]),
            ("swift", &["--version"]),
        ];
        let mut failed = Vec::new();
        for (program, args) in cases {
            let Some(path) = orkestr8r::process::find(program, &env, Path::new(".")) else {
                eprintln!("{program}: not here");
                continue;
            };
            let mut argv = vec![path.to_str().unwrap()];
            argv.extend(*args);
            let out = run(&temp, &policy, &worktree, &argv, &vars);
            let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
            eprintln!("{program}: {} {said}", out.status);
            if !out.status.success() {
                failed.push(format!("{program} ({}): {said}", path.display()));
            }
        }
        let peek = run(&temp, &policy, &worktree, &["/bin/cat", secret], &[]);
        if peek.status.success() {
            failed.push("the checkout's .env is readable".into());
        }
        assert!(
            failed.is_empty(),
            "{}\n--- refused:\n{}",
            failed.join("\n"),
            refusals()
        );
    }

    #[cfg(feature = "testtool")]
    #[tokio::test]
    async fn a_sandboxed_job_runs_its_checks_in_the_sandbox() {
        use crate::support::cli::run_cli;
        use crate::support::fake_server::{FakeModelServer, Script};
        use crate::support::workspace::{Workspace, json_lines};
        use orkestr8r::jobs::JobStore;

        let done = Script::new().tool_call("finish", json!({ "summary": "Nothing to change" }));
        let server = FakeModelServer::start(done).await;
        let mut ws = Workspace::with_config(json!({
            "servers": { "box": { "url": server.base_url() } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["ork-testtool"],
            "sandbox": { "mode": "native", "network": false },
        }));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        let outside = ws.dir().join("outside.txt");
        let secret = ws.dir().join("secret.txt");
        std::fs::write(&secret, "s").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let mut dirs = vec![Path::new(TOOL).parent().unwrap().to_path_buf()];
        dirs.extend(std::env::split_paths(
            &ws.env.get("PATH").unwrap_or_default(),
        ));
        let path = std::env::join_paths(dirs)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        ws.env = ws.env.clone().with("PATH", path);
        let checks = [
            "ork-testtool write inside.txt".to_string(),
            format!("ork-testtool not write {}", outside.display()),
            format!("ork-testtool not read {}", secret.display()),
            format!("ork-testtool not connect {addr}"),
        ];
        let mut args = vec![
            "run", "--goal", "Nothing", "--scope", "src/**", "--base", "head", "--json",
        ];
        for check in &checks {
            args.extend(["--check", check]);
        }

        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

        assert_eq!(out.code, 0, "{}{}\n{}", out.stdout, out.stderr, refusals());
        assert!(!outside.exists());
        let lines = json_lines(&out.stdout);
        let sandbox = lines
            .iter()
            .find(|l| l["event"] == "sandbox")
            .expect("a sandbox event");
        assert_eq!(sandbox["mode"], "native");
        assert_eq!(sandbox["enforced"], "full");
        let job = lines[0]["job"].as_str().unwrap();
        let state = JobStore::new(&ws.repo).load(job).unwrap();
        assert_eq!(state.sandbox.as_deref(), Some("native"));
    }
}
