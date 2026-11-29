//! #83: with `CARGO_TARGET_DIR` set, each worktree builds in its own dir under it. A shared one
//! let a job's check run another worktree's build (cargo names outputs by workspace-relative paths
//! and trusts an output newer than the sources).

use std::path::{Path, PathBuf};

use orkestr8r::env::Env;
use orkestr8r::process::ProcessRunner;
use orkestr8r::worktree::{cargo_env, cargo_target, record_cache, recorded_cache};
use tempfile::TempDir;

fn env_with_target(dir: &Path) -> Env {
    Env::from_pairs([("CARGO_TARGET_DIR".to_string(), dir.display().to_string())])
}

/// A temp dir holding a shared target dir and two worktree-like dirs, all existing.
fn dirs() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let temp = TempDir::new().unwrap();
    let shared = temp.path().join("shared");
    let a = temp.path().join("worktrees").join("a1b2");
    let b = temp.path().join("worktrees").join("c3d4");
    for dir in [&shared, &a, &b] {
        std::fs::create_dir_all(dir).unwrap();
    }
    (temp, shared, a, b)
}

#[test]
fn each_worktree_gets_its_own_dir_under_yours() {
    let (_temp, shared, a, b) = dirs();
    let env = env_with_target(&shared);

    let dir_a = cargo_target(&env, &a).unwrap();
    let dir_b = cargo_target(&env, &b).unwrap();

    assert_ne!(dir_a, dir_b);
    for (dir, name) in [(&dir_a, "a1b2-"), (&dir_b, "c3d4-")] {
        assert_eq!(
            dir.parent().unwrap(),
            shared.join("ork"),
            "{}",
            dir.display()
        );
        let file = dir.file_name().unwrap().to_string_lossy();
        assert!(file.starts_with(name), "{file}");
    }
}

#[test]
fn without_an_absolute_cargo_target_dir_cargo_already_uses_the_worktree() {
    let (_temp, _shared, a, _b) = dirs();
    let none = Env::from_pairs(Vec::<(String, String)>::new());
    let empty = Env::from_pairs([("CARGO_TARGET_DIR".to_string(), String::new())]);
    let relative = Env::from_pairs([("CARGO_TARGET_DIR".to_string(), "target".to_string())]);

    for env in [&none, &empty, &relative] {
        assert_eq!(cargo_target(env, &a), None);
        assert_eq!(
            cargo_env(env, &a).get("CARGO_TARGET_DIR"),
            env.get("CARGO_TARGET_DIR"),
            "left as it was"
        );
    }
}

#[test]
fn a_jobs_env_still_knows_your_dir() {
    // The checks run with a job's env; the check on the base commit, and the removal, compute
    // from it too. They must land under your dir, not nested under the job's.
    let (_temp, shared, a, b) = dirs();
    let yours = env_with_target(&shared);
    let jobs = cargo_env(&yours, &a);

    assert_eq!(
        jobs.get("CARGO_TARGET_DIR").map(PathBuf::from),
        cargo_target(&yours, &a)
    );
    assert_eq!(cargo_target(&jobs, &a), cargo_target(&yours, &a));
    assert_eq!(cargo_target(&jobs, &b), cargo_target(&yours, &b));
}

#[test]
fn commands_get_the_worktrees_dir_and_nothing_of_orks_own() {
    let (_temp, shared, a, _b) = dirs();
    let runner = ProcessRunner::new(cargo_env(&env_with_target(&shared), &a));

    let vars = runner.child_env();

    let target: Vec<&str> = vars
        .iter()
        .filter(|(name, _)| name == "CARGO_TARGET_DIR")
        .map(|(_, value)| value.as_str())
        .collect();
    let expected = cargo_target(&env_with_target(&shared), &a).unwrap();
    assert_eq!(target, vec![expected.display().to_string().as_str()]);
    assert!(
        !vars.iter().any(|(name, _)| name.starts_with("ORK_")),
        "{vars:?}"
    );
}

#[test]
fn the_record_finds_the_cache_whatever_the_removers_env_says() {
    let (temp, shared, a, _b) = dirs();
    let record = temp.path().join("cache");

    record_cache(&record, &cargo_env(&env_with_target(&shared), &a)).unwrap();

    assert_eq!(
        recorded_cache(&record, &a),
        cargo_target(&env_with_target(&shared), &a)
    );
}

#[test]
fn no_cargo_target_dir_records_nothing() {
    let (temp, _shared, a, _b) = dirs();
    let record = temp.path().join("cache");

    record_cache(&record, &Env::default()).unwrap();

    assert!(!record.exists());
    assert_eq!(recorded_cache(&record, &a), None);
}

#[test]
fn a_doctored_record_can_only_name_the_dir_the_cache_is_under() {
    // A cloned repo could ship a `.ork/jobs/<id>/cache`: it may move the cache's parent, never
    // make the removal hit anything but `<dir>/ork/<worktree>-<hash>`.
    let (temp, _shared, a, _b) = dirs();
    let record = temp.path().join("cache");
    let elsewhere = temp.path().join("precious");

    std::fs::write(&record, elsewhere.display().to_string()).unwrap();
    let cache = recorded_cache(&record, &a).unwrap();
    assert_eq!(cache.parent().unwrap(), elsewhere.join("ork"));
    assert!(
        cache
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("a1b2-")
    );

    for junk in ["", "relative/path", "   "] {
        std::fs::write(&record, junk).unwrap();
        assert_eq!(recorded_cache(&record, &a), None, "{junk:?}");
    }
}

// Runs ork-testtool, which is only built with --features testtool.
#[cfg(feature = "testtool")]
mod e2e {
    use std::path::{Path, PathBuf};

    use orkestr8r::env::Env;
    use serde_json::{Value, json};

    use crate::support::cli::run_cli;
    use crate::support::fake_server::{FakeModelServer, Script};
    use crate::support::workspace::{Workspace, json_lines};

    /// The test tool on PATH, so a check can print the variable it got.
    fn path_with_testtool(env: &Env) -> String {
        let tool_dir = Path::new(env!("CARGO_BIN_EXE_ork-testtool"))
            .parent()
            .unwrap()
            .to_path_buf();
        let mut dirs = vec![tool_dir];
        dirs.extend(std::env::split_paths(env.get("PATH").unwrap_or_default()));
        std::env::join_paths(dirs)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    #[tokio::test]
    async fn a_jobs_check_builds_in_its_own_dir_and_discard_removes_it() {
        let server = FakeModelServer::start(
            Script::new().tool_call("finish", json!({ "summary": "Nothing to change" })),
        )
        .await;
        let mut ws = Workspace::with_config(json!({
            "servers": { "box": { "url": server.base_url() } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["ork-testtool"],
        }));
        ws.write("README.md", "hello\n");
        ws.commit("initial");
        let shared = ws.dir().join("shared-target");
        std::fs::create_dir_all(&shared).unwrap();
        let path = path_with_testtool(&ws.env);
        ws.env = ws
            .env
            .clone()
            .with("CARGO_TARGET_DIR", shared.display().to_string())
            .with("PATH", path);

        let out = run_cli(
            &[
                "run",
                "--goal",
                "Nothing",
                "--scope",
                "src/**",
                "--check",
                "ork-testtool env CARGO_TARGET_DIR",
                "--base",
                "head",
                "--json",
            ],
            &ws.repo,
            ws.env.clone(),
        )
        .await;
        let events = json_lines(&out.stdout);
        let result: &Value = events.last().unwrap();
        assert_eq!(result["status"], "passed", "{}", out.stdout);
        let job = result["job"].as_str().unwrap().to_string();

        // The check got the job's own dir, under the shared one, named after the job.
        let got = PathBuf::from(
            result["report"]["checks"][0]["tail"]
                .as_str()
                .unwrap()
                .trim(),
        );
        assert_eq!(
            got.parent().unwrap(),
            shared.join("ork"),
            "{}",
            got.display()
        );
        assert!(
            got.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!("{job}-")),
            "{}",
            got.display()
        );

        // What cargo would have built there goes with the worktree; the shared dir stays. The
        // discard comes from a shell without CARGO_TARGET_DIR (another terminal, the dashboard):
        // the job's record says where the cache is.
        std::fs::create_dir_all(got.join("debug")).unwrap();
        std::fs::write(got.join("debug").join("it"), "a build").unwrap();
        let mut elsewhere = ws.env.clone();
        elsewhere.set("CARGO_TARGET_DIR", "");
        let out = run_cli(&["discard", &job, "--json"], &ws.repo, elsewhere).await;
        assert_eq!(out.code, 0, "{}", out.stdout);
        assert!(!got.exists(), "{} is still there", got.display());
        assert!(shared.exists());
    }
}
