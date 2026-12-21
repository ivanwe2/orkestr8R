//! The warm build cache (v0.7 T05): the seed's key, the dating of a worktree's files, and whole jobs
//! in docker starting on one seed. `cp`, `grep` and `test` stand in for a compiler: the seed is a
//! file the warm command leaves in the build cache.

use std::time::{Duration, SystemTime};

use orkestr8r::warm::{freshen, key};
use serde_json::{Value, json};

use crate::sandbox::docker::{config, docker, engine_ready, left};
use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::TempRepo;
use crate::support::workspace::{Workspace, json_lines};

const TREE: &str = "100644 blob aaaa\tCargo.lock\n100644 blob bbbb\tREADME.md\n\
                    040000 tree cccc\tsrc\n100644 blob dddd\trust-toolchain.toml\n";

#[test]
fn the_key_follows_what_decides_the_build_and_nothing_else() {
    let warm = ["cargo test --no-run".to_string()];
    let of = |image: &str, tree: &str| key(&[], &warm, image, tree);
    let first = of("rust:1", TREE);
    assert_eq!(first.len(), 8);

    // Your code and your README move on: the same seed.
    let moved = TREE.replace("bbbb", "b2").replace("cccc", "c2");
    assert_eq!(of("rust:1", &moved), first);

    // A dependency, the toolchain, the image or the commands: another.
    assert_ne!(of("rust:1", &TREE.replace("aaaa", "a2")), first);
    assert_ne!(of("rust:1", &TREE.replace("dddd", "d2")), first);
    assert_ne!(of("rust:2", TREE), first);
    let build = ["cargo build".to_string()];
    assert_ne!(key(&[], &build, "rust:1", TREE), first);
    assert_ne!(key(&warm, &warm, "rust:1", TREE), first);
}

#[test]
fn every_file_of_a_worktree_is_dated_and_nothing_behind_a_link() {
    let repo = TempRepo::with_files(&[("src/deep/a.rs", "a"), ("b.txt", "b")]);
    let outside = repo.dir.path().join("yours");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("c.txt"), "c").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, repo.path.join("linked")).unwrap();
    #[cfg(windows)]
    junction::create(&outside, repo.path.join("linked")).unwrap();
    let modified = |path: &std::path::Path| std::fs::metadata(path).unwrap().modified().unwrap();
    let head = repo.path.join(".git/HEAD");
    let (yours, git) = (modified(&outside.join("c.txt")), modified(&head));
    let at = SystemTime::now() + Duration::from_secs(3600);

    freshen(&repo.path, at).unwrap();

    for file in ["src/deep/a.rs", "b.txt"] {
        let off = at.duration_since(modified(&repo.path.join(file)));
        assert!(off.unwrap_or_default() < Duration::from_secs(1), "{file}");
    }
    assert_eq!(modified(&outside.join("c.txt")), yours);
    assert_eq!(modified(&head), git);
}

// --- In docker -----------------------------------------------------------------------------------

/// A repo in docker mode whose warm commands are `warm`, with a model that changes nothing in each
/// of `jobs` jobs.
async fn warmed(warm: &[&str], jobs: usize) -> (Warmed, FakeModelServer) {
    let done = || Script::new().tool_call("finish", json!({ "summary": "done" }));
    let script = (1..jobs).fold(done(), |script, _| script.then(done()));
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::with_config(with_warm(&server.base_url(), warm));
    ws.write("seed.txt", "from your code\n");
    ws.write("Cargo.lock", "one\n");
    ws.commit("initial");
    (Warmed(ws), server)
}

/// The workspace, whose seeds leave docker with it: nothing else would remove a deleted repo's.
struct Warmed(Workspace);

impl std::ops::Deref for Warmed {
    type Target = Workspace;

    fn deref(&self) -> &Workspace {
        &self.0
    }
}

impl Drop for Warmed {
    fn drop(&mut self) {
        for volume in volumes(&self.0) {
            docker(&["volume", "rm", "-f", &volume]);
        }
    }
}

fn with_warm(url: &str, warm: &[&str]) -> Value {
    let mut config = config(url);
    config["allow_commands"] = json!(["grep", "cp", "test", "sh"]);
    config["worktree"] = json!({ "warm": warm });
    config
}

const WARM: &str = "cp seed.txt /ork/target/seed.txt";
const HAS_SEED: &str = "grep -q your.code /ork/target/seed.txt";

/// Runs a job with `checks`; its exit code and its events.
async fn job(ws: &Workspace, checks: &[&str]) -> (i32, Vec<Value>) {
    let mut args = vec!["run", "--goal", "Nothing", "--scope", "src/**", "--json"];
    args.extend(["--base", "head", "--max-repairs", "0"]);
    args.extend(checks.iter().flat_map(|check| ["--check", check]));
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout))
}

/// What the job was told of the warm cache: `building`, `built`, `reused`.
fn warm(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .filter(|event| event["event"] == "warm")
        .map(|event| event["status"].as_str().unwrap())
        .collect()
}

fn warnings<'a>(events: &'a [Value], code: &str) -> Vec<&'a str> {
    events
        .iter()
        .filter(|event| event["event"] == "warning" && event["code"] == code)
        .map(|event| event["message"].as_str().unwrap())
        .collect()
}

/// This repo's volumes in docker.
fn volumes(ws: &Workspace) -> Vec<String> {
    left(&orkestr8r::queue::repo_key(&ws.repo))
}

#[tokio::test]
async fn jobs_start_on_one_seed_and_none_can_change_it() {
    if !engine_ready() {
        return;
    }
    let (ws, _server) = warmed(&[WARM], 3).await;

    // The first job builds it. Its worktree was made before the seed, so without the new dates its
    // sources would be older than the outputs, and a build tool would take them as built (#83).
    let (code, events) = job(
        &ws,
        &[
            HAS_SEED,
            "test seed.txt -nt /ork/target/seed.txt",
            // It writes over the seed's file, and finds what it wrote.
            "cp Cargo.lock /ork/target/seed.txt",
            "grep -q one /ork/target/seed.txt",
            "sh -c \"! cp Cargo.lock /ork/seed/seed.txt\"",
        ],
    )
    .await;
    assert_eq!(code, 0, "{events:#?}");
    assert_eq!(warm(&events), ["building", "built"]);
    assert_eq!(warnings(&events, "warm_failed"), Vec::<&str>::new());
    // The seed stays; the job's layer went with it.
    let seed = volumes(&ws);
    assert_eq!(seed.len(), 1, "{seed:?}");
    assert!(seed[0].contains("-seed-"), "{seed:?}");
    assert_eq!(
        std::fs::read_dir(ws.repo.join(".ork/worktrees"))
            .unwrap()
            .count(),
        1
    );

    // The next one finds the seed as it was built.
    let newer = "test seed.txt -nt /ork/target/seed.txt";
    let (code, events) = job(&ws, &[HAS_SEED, newer]).await;
    assert_eq!(code, 0, "{events:#?}");
    assert_eq!(warm(&events), ["reused"]);
    assert_eq!(volumes(&ws), seed);

    // A dependency changes: a new seed. The old one goes, once nothing runs on it.
    ws.write("Cargo.lock", "two\n");
    ws.commit("a dependency");
    let (code, events) = job(&ws, &[HAS_SEED]).await;
    assert_eq!(code, 0, "{events:#?}");
    assert_eq!(warm(&events), ["building", "built"]);
    let now = volumes(&ws);
    assert_eq!(now.len(), 1, "{now:?}");
    assert_ne!(now, seed);
}

#[tokio::test]
async fn a_warm_command_that_fails_starts_jobs_cold_and_isnt_run_for_each() {
    if !engine_ready() {
        return;
    }
    let (ws, server) = warmed(&["grep -q nothing.like.it seed.txt"], 3).await;
    let empty = "test ! -e /ork/target/seed.txt";

    let (code, events) = job(&ws, &[empty]).await;
    assert_eq!(code, 0, "{events:#?}");
    assert_eq!(warm(&events), ["building"]);
    let said = warnings(&events, "warm_failed");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("grep -q nothing.like.it"), "{said:?}");

    // Your HEAD is the same, so it would fail again.
    let (code, events) = job(&ws, &[empty]).await;
    assert_eq!(code, 0, "{events:#?}");
    assert_eq!(warm(&events), Vec::<&str>::new());
    assert_eq!(warnings(&events, "warm_failed").len(), 1);

    // No warm commands any more: nothing of it is left.
    let config = with_warm(&server.base_url(), &[]);
    std::fs::write(&ws.config_path, config.to_string()).unwrap();
    let (code, events) = job(&ws, &[empty]).await;
    assert_eq!(code, 0, "{events:#?}");
    assert_eq!(volumes(&ws), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plans_checks_and_a_base_run_start_on_the_seed_too() {
    if !engine_ready() {
        return;
    }
    let (ws, _server) = warmed(&[WARM], 2).await;
    let plan = json!({
        "checks": [HAS_SEED, "test seed.txt -nt /ork/target/seed.txt"],
        "orders": [{
            "id": "a", "goal": "Nothing", "write_scope": ["src/**"], "checks": [HAS_SEED],
        }],
    });
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan.to_string()).unwrap();

    let args = ["plan", "run", file.to_str().unwrap(), "--json"];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let events = json_lines(&out.stdout);
    let result = events.last().unwrap();
    assert_eq!(out.code, 0, "{result:#}\n{}", out.stderr);
    assert_eq!(result["status"], "done", "{result:#}");
    // The plan builds it, for its own container; its job finds it there.
    assert_eq!(warm(&events), ["building", "built"]);
    assert_eq!(volumes(&ws).len(), 1, "{:?}", volumes(&ws));

    // A check that fails is run on the base commit as well, in a container of its own: `grep` exits
    // 1 for no match there too, and would exit 2 without the file.
    let (code, events) = job(&ws, &["grep -q no.such.line /ork/target/seed.txt"]).await;
    assert_eq!(code, 4, "{events:#?}");
    assert_eq!(warnings(&events, "already_failing").len(), 1);
    assert_eq!(warnings(&events, "warm_failed"), Vec::<&str>::new());
    assert_eq!(volumes(&ws).len(), 1, "{:?}", volumes(&ws));
}

#[tokio::test]
async fn a_read_only_job_doesnt_wait_for_a_build() {
    if !engine_ready() {
        return;
    }
    let (ws, _server) = warmed(&[WARM], 1).await;
    let args = ["run", "--readonly", "--goal", "Look", "--json"];

    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let events = json_lines(&out.stdout);
    assert_eq!(out.code, 0, "{events:#?}");
    assert_eq!(warm(&events), Vec::<&str>::new());
}

#[tokio::test]
async fn a_cache_whose_volume_was_pruned_is_built_again() {
    if !engine_ready() {
        return;
    }
    let (ws, _server) = warmed(&[WARM], 2).await;
    let (code, events) = job(&ws, &[HAS_SEED]).await;
    assert_eq!(code, 0, "{events:#?}");
    for volume in volumes(&ws) {
        docker(&["volume", "rm", "-f", &volume]);
    }
    assert_eq!(volumes(&ws), Vec::<String>::new());

    let (code, events) = job(&ws, &[HAS_SEED]).await;

    assert_eq!(code, 0, "{events:#?}");
    assert_eq!(warm(&events), ["building", "built"]);
}

#[tokio::test]
async fn without_docker_mode_a_job_says_it_has_no_warm_cache() {
    let done = Script::new().tool_call("finish", json!({ "summary": "done" }));
    let server = FakeModelServer::start(done).await;
    let mut config = with_warm(&server.base_url(), &["grep -q x seed.txt"]);
    config["sandbox"] = json!({ "mode": "off" });
    config["allow_commands"] = json!(["git grep", "grep"]);
    config["worktree"] = json!({ "warm": ["git grep -q x"] });
    let ws = Workspace::with_config(config);
    ws.write("seed.txt", "x\n");
    ws.commit("initial");

    let (code, events) = job(&ws, &["git grep -q x"]).await;

    assert_eq!(code, 0, "{events:#?}");
    let said = warnings(&events, "warm_failed");
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("docker mode only"), "{said:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_jobs_at_once_build_it_once() {
    if !engine_ready() {
        return;
    }
    let (ws, _server) = warmed(&["sh -c \"sleep 3\"", WARM], 2).await;

    let (one, two) = tokio::join!(job(&ws, &[HAS_SEED]), job(&ws, &[HAS_SEED]));

    assert_eq!((one.0, two.0), (0, 0), "{one:#?}\n{two:#?}");
    let mut told = [warm(&one.1), warm(&two.1)];
    told.sort();
    assert_eq!(told, [vec!["building", "built"], vec!["waiting", "reused"]]);
    assert_eq!(volumes(&ws).len(), 1, "{:?}", volumes(&ws));
}
