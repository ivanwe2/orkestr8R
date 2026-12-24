//! `ork drain`: the switch, what still runs there, and `--now`.

use orkestr8r::jobs::JobStore;
use serde_json::json;

use crate::drain_move::{at_work, finishes, writes_then_hangs};
use crate::drain_start::{ork, result, run_args, two_servers};
use crate::plans::{order, writes};
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

#[tokio::test(flavor = "multi_thread")]
async fn it_marks_the_server_and_off_takes_it_back() {
    let (ws, _servers) = two_servers(Script::new(), Script::new()).await;
    assert!(
        ork(&ws, &["drain"])
            .await
            .stdout
            .contains("no server is drained")
    );

    let drained = result(&ws, &["drain", "box", "--wait"]).await;

    let expected = json!({ "server": "box", "drained": true, "running": [] });
    assert_eq!(drained["data"], expected);
    let list = result(&ws, &["drain"]).await;
    let expected = json!({ "servers": [{ "server": "box", "running": [] }] });
    assert_eq!(list["data"], expected);

    let back = result(&ws, &["drain", "box", "--off"]).await;

    assert_eq!(back["data"], json!({ "server": "box", "drained": false }));
    let list = result(&ws, &["drain"]).await;
    assert_eq!(list["data"], json!({ "servers": [] }));
    let unknown = result(&ws, &["drain", "nobody"]).await;
    let error = unknown["error"].as_str().unwrap();
    assert!(error.contains("it has: box, other"), "{error}");
    assert_eq!(ork(&ws, &["drain", "box", "--off", "--now"]).await.code, 1);
    assert_eq!(ork(&ws, &["drain", "--now"]).await.code, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_what_still_runs_there() {
    let (ws, _servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), Script::new()).await;
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = at_work(&ws, "src/a.txt").await;

    let drained = ork(&ws, &["drain", "box"]).await;

    let left = format!("still running there: {job} · ork drain box --now moves it");
    assert!(drained.stdout.contains(&left), "{}", drained.stdout);
    let list = result(&ws, &["drain"]).await;
    assert_eq!(list["data"]["servers"][0]["running"], json!([job]));
    ork(&ws, &["cancel", &job]).await;
}

/// The mark of v0.9.5: the server is taken away in the middle of a plan, and the plan finishes.
#[tokio::test(flavor = "multi_thread")]
async fn a_plan_finishes_with_its_server_drained_in_the_middle() {
    // `a` is half way on the box, with its file written. `b` runs elsewhere. `c` needs `a` and is named for
    // the box too: it starts after the drain.
    let (ws, servers) = two_servers(
        writes_then_hangs("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n")
            .then(finishes())
            .then(writes("src/c.txt", "CCC\n")),
    )
    .await;
    let plan = json!({ "orders": [
        order("a", "grunt", "src/a.txt", "AAA", &[]),
        order("b", "b", "src/b.txt", "BBB", &[]),
        order("c", "grunt", "src/c.txt", "CCC", &["a", "b"]),
    ]});
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan.to_string()).unwrap();
    let started = result(&ws, &["plan", "run", file.to_str().unwrap(), "--detach"]).await;
    let id = started["data"]["plan"]["id"].as_str().unwrap().to_string();
    let old = at_work(&ws, "src/a.txt").await;
    let store = JobStore::new(&ws.repo);
    crate::background::wait_until(30, "b to be done", || servers[1].requests().len() >= 2).await;
    let asked_before = servers[0].requests().len();

    let drained = result(&ws, &["drain", "box", "--now", "--wait"]).await;

    assert_eq!(drained["status"], "ok", "{drained:#}");
    assert_eq!(
        drained["data"]["moved"][0]["from"],
        json!(old),
        "{drained:#}"
    );
    assert_eq!(drained["data"]["stayed"], json!([]));
    let done = result(&ws, &["plan", "wait", &id, "--timeout", "90"]).await;
    assert_eq!(done["status"], "done", "{done:#}");
    let orders = done["data"]["plan"]["orders"].as_array().unwrap();
    assert!(orders.iter().all(|o| o["status"] == "merged"), "{done:#}");
    let c = store.load(orders[2]["job"].as_str().unwrap()).unwrap();
    assert_eq!(
        c.role.as_deref(),
        Some("b"),
        "named for the box, done elsewhere"
    );
    assert_eq!(
        servers[0].requests().len(),
        asked_before,
        "nothing new there"
    );
}

/// Whoever wants the card back wants it from every job at once: one after another, the last goes on asking the
/// server while the others are moved (seen on 2026-12-24: 12 seconds more).
#[tokio::test(flavor = "multi_thread")]
async fn every_job_is_told_to_stop_before_the_first_has_moved() {
    // Each writes its file and then waits for an answer.
    let work = json!({ "path": "src/a.txt", "content": "AAA\n" });
    let writes_and_waits = || {
        let writes = Script::new().tool_call("write_file", work.clone());
        writes.delay(30_000)
    };
    let first = FakeModelServer::with_models(
        writes_and_waits().then(writes_and_waits()).then(finishes()),
        &["m0"],
    )
    .await;
    let second = FakeModelServer::with_models(finishes().then(finishes()), &["m1"]).await;
    let ws = Workspace::with_config(json!({
        "servers": {
            "box": { "url": first.base_url(), "max_concurrent": 2 },
            "other": { "url": second.base_url(), "max_concurrent": 2 },
        },
        "roles": {
            "grunt": { "server": "box", "model": "m0" },
            "b": { "server": "other", "model": "m1" },
        },
        "routing": { "pool": ["grunt", "b"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/base.txt", "base\n");
    ws.commit("initial");
    for asked in [2, 4] {
        result(&ws, &run_args("grunt", &["--detach"])).await;
        let what = "a job with work to keep";
        crate::background::wait_until(30, what, || first.requests().len() == asked).await;
    }
    let store = JobStore::new(&ws.repo);

    let drained = result(&ws, &["drain", "box", "--now"]).await;

    let moved = drained["data"]["moved"].as_array().unwrap();
    assert_eq!(moved.len(), 2, "{drained:#}");
    // A job is told to stop right after its next one is made.
    let made = moved.iter().map(|one| {
        let next = store.load(one["to"].as_str().unwrap()).unwrap();
        next.created_at
    });
    let gone = moved.iter().map(|one| {
        let log = store.paths(one["from"].as_str().unwrap()).events;
        let log = json_lines(&std::fs::read_to_string(log).unwrap());
        let event = log.iter().find(|line| line["event"] == "moved").unwrap();
        let at = chrono::DateTime::parse_from_rfc3339(event["ts"].as_str().unwrap()).unwrap();
        at.with_timezone(&chrono::Utc)
    });
    let (made, gone) = (made.max().unwrap(), gone.min().unwrap());
    assert!(made < gone, "{made} {gone}");
}

/// `ORK_CONFIG` belongs to the repo it was set for: another repo's job isn't restarted under it (its
/// sandbox would be this one's), and the command says that it still runs.
#[tokio::test(flavor = "multi_thread")]
async fn another_repos_job_doesnt_go_on_under_this_ones_config() {
    let (ws, _servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), Script::new()).await;
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = at_work(&ws, "src/a.txt").await;
    let elsewhere = crate::support::temp_repo::TempRepo::new();
    let home = elsewhere.dir.path().display().to_string();
    let env = ws.env.clone();
    let env = env.with("APPDATA", &home).with("XDG_CONFIG_HOME", &home);

    let args = ["drain", "box", "--now", "--json"];
    let out = crate::support::cli::run_cli(&args, &elsewhere.path, env).await;

    let drained = crate::support::workspace::json_lines(&out.stdout);
    let data = &drained.last().unwrap()["data"];
    assert_eq!(data["moved"], json!([]), "{data:#}");
    assert_eq!(data["stayed"][0]["job"], json!(job), "{data:#}");
    let why = data["stayed"][0]["why"].as_str().unwrap();
    assert!(why.contains("ORK_CONFIG"), "{why}");
    let state = JobStore::new(&ws.repo).load(&job).unwrap();
    assert_eq!(state.escalated_to, None);
    ork(&ws, &["cancel", &job]).await;
}

/// With the repo's own config, its job moves from wherever the command was given.
#[tokio::test(flavor = "multi_thread")]
async fn another_repos_job_moves_under_its_own_config() {
    let (mut ws, _servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), finishes()).await;
    // The same config as the user's file, for both repos.
    let home = ws.dir().join("home");
    std::fs::create_dir_all(home.join("orkestr8r")).unwrap();
    std::fs::copy(&ws.config_path, home.join("orkestr8r/ork.json")).unwrap();
    let home = home.display().to_string();
    let env = ws.env.clone().without("ORK_CONFIG");
    ws.env = env.with("APPDATA", &home).with("XDG_CONFIG_HOME", &home);
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = at_work(&ws, "src/a.txt").await;
    let elsewhere = crate::support::temp_repo::TempRepo::new();

    let args = ["drain", "box", "--now", "--json"];
    let out = crate::support::cli::run_cli(&args, &elsewhere.path, ws.env.clone()).await;

    let drained = crate::support::workspace::json_lines(&out.stdout);
    let data = &drained.last().unwrap()["data"];
    assert_eq!(data["moved"][0]["from"], json!(job), "{data:#}");
    let done = result(&ws, &["wait", &job, "--timeout", "60"]).await;
    assert_eq!(done["status"], "passed", "{done:#}");
}

/// The same name in both configs isn't enough: the job was started with another file, which may sandbox
/// it otherwise. Neither the drain nor `ork move` changes that.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_isnt_moved_to_another_config_than_it_was_started_with() {
    let (ws, _servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), Script::new()).await;
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = at_work(&ws, "src/a.txt").await;
    // The user's own file knows the same servers and roles.
    let home = ws.dir().join("home");
    std::fs::create_dir_all(home.join("orkestr8r")).unwrap();
    std::fs::copy(&ws.config_path, home.join("orkestr8r/ork.json")).unwrap();
    let home = home.display().to_string();
    let env = ws.env.clone().without("ORK_CONFIG");
    let env = env.with("APPDATA", &home).with("XDG_CONFIG_HOME", &home);
    let elsewhere = crate::support::temp_repo::TempRepo::new();
    let started_with = format!("{:?}", ws.config_path.display().to_string());
    let last = |out: crate::support::cli::CliOutput| {
        crate::support::workspace::json_lines(&out.stdout)
            .pop()
            .unwrap()
    };

    let args = ["drain", "box", "--now", "--json"];
    let drained = last(crate::support::cli::run_cli(&args, &elsewhere.path, env.clone()).await);
    let args = ["move", &job, "--role", "b", "--json"];
    let moved = last(crate::support::cli::run_cli(&args, &ws.repo, env).await);

    assert_eq!(drained["data"]["moved"], json!([]), "{drained:#}");
    let why = drained["data"]["stayed"][0]["why"].as_str().unwrap();
    assert!(why.contains(&started_with), "{why}");
    let why = moved["error"].as_str().unwrap();
    assert!(why.contains(&started_with), "{why}");
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&job).unwrap().escalated_to, None);
    ork(&ws, &["cancel", &job]).await;
}

/// One that stands in line is held to the same rule, and one whose worker hasn't said yet stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_queued_job_isnt_moved_to_another_config_either() {
    use orkestr8r::queue::{Queue, ticket_name};
    let (ws, servers) = two_servers(Script::new(), Script::new()).await;
    let queue = Queue::new(&ws.dir().join("state"), &servers[0].base_url());
    let ticket = ticket_name(&ws.repo, "held");
    let cancel = tokio_util::sync::CancellationToken::new();
    let _held = queue.acquire(1, &ticket, &cancel, |_| {}).await.unwrap();
    let started = result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = started["job"].as_str().unwrap().to_string();
    let store = JobStore::new(&ws.repo);
    crate::background::wait_until(20, "its worker to begin", || {
        store.load(&job).unwrap().ork_config.is_some()
    })
    .await;
    let other = ws.dir().join("other.json");
    std::fs::copy(&ws.config_path, &other).unwrap();
    let env = ws
        .env
        .clone()
        .with("ORK_CONFIG", other.display().to_string());
    let args = ["move", &job, "--role", "b", "--json"];

    let out = crate::support::cli::run_cli(&args, &ws.repo, env).await;

    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(out.stdout.contains("another config"), "{}", out.stdout);
    // A record that says nothing isn't taken for "without one".
    let path = store.paths(&job).state;
    let text = std::fs::read_to_string(&path).unwrap();
    let mut state: serde_json::Value = serde_json::from_str(&text).unwrap();
    state.as_object_mut().unwrap().remove("ork_config");
    std::fs::write(&path, state.to_string()).unwrap();
    let out = ork(&ws, &args).await;
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(out.stdout.contains("hasn't begun yet"), "{}", out.stdout);
    assert_eq!(store.load(&job).unwrap().escalated_to, None);
    ork(&ws, &["cancel", &job]).await;
}

/// Job files that came with a clone aren't the user's: no job is started from them.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_whose_files_are_in_git_isnt_moved() {
    let (ws, _servers) = two_servers(writes_then_hangs("src/a.txt", "AAA\n"), Script::new()).await;
    result(&ws, &run_args("grunt", &["--detach"])).await;
    let job = at_work(&ws, "src/a.txt").await;
    let git = |args: &[&str]| crate::support::temp_repo::git(&ws.repo, args);
    let refused = async || {
        let moved = result(&ws, &["move", &job, "--role", "b"]).await;
        let error = moved["error"].as_str().unwrap();
        assert!(error.contains(".ork files in git"), "{error}");
    };
    // Under a name that Windows takes for `.ork`, too: the rule that `ork run` has.
    let blob = git(&["hash-object", "-w", "src/base.txt"]);
    let entry = format!("100644,{},ORK~1/jobs/x", blob.trim());
    let protect = "core.protectNTFS=false";
    git(&[
        "-c",
        protect,
        "update-index",
        "--add",
        "--cacheinfo",
        &entry,
    ]);
    git(&[
        "-c",
        protect,
        "commit",
        "-qm",
        "a folder under another name",
    ]);
    refused().await;
    git(&["reset", "-q", "--soft", "HEAD~1"]);
    git(&["rm", "-q", "--cached", "ORK~1/jobs/x"]);
    git(&["add", "-f", &format!(".ork/jobs/{job}/order.json")]);
    refused().await;
    let state = JobStore::new(&ws.repo).load(&job).unwrap();
    assert_eq!(state.escalated_to, None);
    ork(&ws, &["cancel", &job]).await;
}
