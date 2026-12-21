//! The per-server queue: slots held with file locks, tickets for the order of service, shared by
//! every repo on the machine.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use orkestr8r::queue::{self, Queue};
use serde_json::json;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const URL: &str = "http://127.0.0.1:9/v1";

fn quick(state: &Path) -> Queue {
    let mut queue = Queue::new(state, URL);
    queue.interval = Duration::from_millis(20);
    queue
}

fn server_dir(state: &Path) -> std::path::PathBuf {
    state.join("queue").join("v1").join(queue::server_key(URL))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_server_makes_the_next_job_wait() {
    let state = TempDir::new().unwrap();
    let first = quick(state.path())
        .acquire(1, "001-r-a", &CancellationToken::new(), |_| {})
        .await
        .unwrap();
    assert!(first.waited.is_none(), "a free slot: no wait");

    let path = state.path().to_path_buf();
    let second = tokio::spawn(async move {
        quick(&path)
            .acquire(1, "002-r-b", &CancellationToken::new(), |_| {})
            .await
            .map(|granted| granted.waited.is_some())
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!second.is_finished(), "it waits while the slot is held");

    drop(first);
    let waited = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("it gets the slot once freed")
        .unwrap()
        .unwrap();
    assert!(waited);
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_jobs_are_served_in_the_order_they_came() {
    let state = TempDir::new().unwrap();
    let holder = quick(state.path())
        .acquire(1, "001-r-holder", &CancellationToken::new(), |_| {})
        .await
        .unwrap();
    let served = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    // Started in reverse; their tickets say who came first.
    for name in ["004-r-c", "003-r-b", "002-r-a"] {
        let (path, served) = (state.path().to_path_buf(), served.clone());
        tasks.push(tokio::spawn(async move {
            let granted = quick(&path)
                .acquire(1, name, &CancellationToken::new(), |_| {})
                .await
                .unwrap();
            served.lock().unwrap().push(name);
            tokio::time::sleep(Duration::from_millis(40)).await;
            drop(granted);
        }));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;

    drop(holder);
    for task in tasks {
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(*served.lock().unwrap(), ["002-r-a", "003-r-b", "004-r-c"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_wait_gives_up_its_place() {
    let state = TempDir::new().unwrap();
    let _holder = quick(state.path())
        .acquire(1, "001-r-holder", &CancellationToken::new(), |_| {})
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let aheads = Arc::new(Mutex::new(Vec::new()));
    let (path, token, seen) = (state.path().to_path_buf(), cancel.clone(), aheads.clone());
    let waiter = tokio::spawn(async move {
        quick(&path)
            .acquire(1, "002-r-waiter", &token, |ahead| {
                seen.lock().unwrap().push(ahead)
            })
            .await
            .map(|_| ())
    });
    tokio::time::sleep(Duration::from_millis(150)).await;

    cancel.cancel();
    let result = waiter.await.unwrap();

    assert!(result.unwrap_err().to_string().contains("cancelled"));
    assert_eq!(
        *aheads.lock().unwrap(),
        [0],
        "told once: nobody ahead, all slots taken"
    );
    assert!(!server_dir(state.path()).join("wait/002-r-waiter").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_jobs_ticket_is_cleared() {
    let state = TempDir::new().unwrap();
    let wait = server_dir(state.path()).join("wait");
    std::fs::create_dir_all(&wait).unwrap();
    let stale = std::fs::File::create(wait.join("000-r-dead")).unwrap();
    stale
        .set_modified(SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    drop(stale);

    let granted = tokio::time::timeout(
        Duration::from_secs(5),
        quick(state.path()).acquire(1, "001-r-alive", &CancellationToken::new(), |_| {}),
    )
    .await
    .expect("a dead ticket doesn't hold up the line")
    .unwrap();

    assert!(granted.waited.is_none());
    assert!(!wait.join("000-r-dead").exists());
}

/// The OS frees a slot when its holder dies, however it dies: no timeout.
#[cfg(feature = "testtool")]
#[tokio::test(flavor = "multi_thread")]
async fn a_holder_that_dies_frees_its_slot_at_once() {
    let state = TempDir::new().unwrap();
    let dir = server_dir(state.path());
    std::fs::create_dir_all(&dir).unwrap();
    let mut holder = std::process::Command::new(env!("CARGO_BIN_EXE_ork-testtool"))
        .args(["lock", &dir.join("slot-0").display().to_string(), "60"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // wait until it says it holds the lock
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(holder.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    assert_eq!(line.trim(), "locked");
    let path = state.path().to_path_buf();
    let waiter = tokio::spawn(async move {
        quick(&path)
            .acquire(1, "001-r-next", &CancellationToken::new(), |_| {})
            .await
            .map(|g| g.waited.is_some())
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waiter.is_finished());

    holder.kill().unwrap();
    holder.wait().unwrap();

    let waited = tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .expect("the slot is free once its holder is gone")
        .unwrap()
        .unwrap();
    assert!(waited);
}

#[test]
fn local_servers_default_to_one_job_and_cloud_ones_to_no_limit() {
    let server = |url: &str, max: Option<u32>| orkestr8r::config::ServerConfig {
        url: url.into(),
        max_concurrent: max,
        ..Default::default()
    };
    assert_eq!(
        queue::limit(&server("http://192.168.0.10:9876/v1", None)),
        Some(1)
    );
    assert_eq!(
        queue::limit(&server("https://openrouter.ai/api/v1", None)),
        None
    );
    assert_eq!(
        queue::limit(&server("http://box:9876/v1", Some(4))),
        Some(4)
    );
    assert_eq!(
        queue::server_key("http://Box:9876/v1/"),
        "http___box_9876_v1"
    );
    assert!(queue::server_key(&format!("http://x/{}", "a".repeat(200))).len() <= 80);
}

/// Two orders on one local server, at once: the second waits for the first to finish, so the
/// model's script is consumed in order, not interleaved.
#[tokio::test(flavor = "multi_thread")]
async fn two_runs_on_one_local_server_take_turns() {
    let add_sum = json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" });
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum.clone())
            .delay(600)
            .tool_call("finish", json!({ "summary": "first" }))
            .tool_call("edit_file", add_sum)
            .tool_call("finish", json!({ "summary": "second" })),
    )
    .await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", "pub fn one() -> i32 {\n    1\n}\n");
    ws.commit("initial");
    let run = |goal: &'static str| {
        let (repo, env) = (ws.repo.clone(), ws.env.clone());
        tokio::spawn(async move {
            let args = [
                "run",
                "--goal",
                goal,
                "--scope",
                "src/**",
                "--check",
                "git grep --untracked -q Sum -- src/calc.rs",
                "--json",
            ];
            run_cli(&args, &repo, env).await
        })
    };

    let first = run("first");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let second = run("second");
    let (first, second) = (first.await.unwrap(), second.await.unwrap());

    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(second.code, 0, "{}", second.stderr);
    let first_report = json_lines(&first.stdout).pop().unwrap()["report"]["summary"].clone();
    let second_events = json_lines(&second.stdout);
    assert_eq!(first_report, "first");
    assert_eq!(second_events.last().unwrap()["report"]["summary"], "second");
    let kinds: Vec<&str> = second_events
        .iter()
        .filter_map(|e| e["event"].as_str())
        .collect();
    let queued = kinds
        .iter()
        .position(|k| *k == "queued")
        .expect("it waited");
    let slot = kinds
        .iter()
        .position(|k| *k == "slot")
        .expect("then got a slot");
    let call = kinds.iter().position(|k| *k == "call").unwrap();
    assert!(queued < slot && slot < call, "{kinds:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_slot_or_a_waiting_job_makes_a_server_busy() {
    let state = TempDir::new().unwrap();
    let queue = quick(state.path());
    assert_eq!(
        queue.is_free(1),
        queue::Free {
            free: true,
            running: 0,
            waiting: 0
        }
    );

    let holder = queue
        .acquire(1, "001-r-a", &CancellationToken::new(), |_| {})
        .await
        .unwrap();
    let path = state.path().to_path_buf();
    let cancel = CancellationToken::new();
    let waiter_cancel = cancel.clone();
    let waiter = tokio::spawn(async move {
        quick(&path)
            .acquire(1, "002-r-b", &waiter_cancel, |_| {})
            .await
            .is_ok()
    });
    tokio::time::sleep(Duration::from_millis(200)).await;

    let busy = queue.is_free(1);
    assert_eq!((busy.free, busy.running, busy.waiting), (false, 1, 1));
    // With two slots, one is free, but someone is ahead: still not free.
    assert!(!queue.is_free(2).free);

    cancel.cancel();
    let _ = waiter.await;
    drop(holder);
    // A lock just let go can read as held for an instant: a process forked by another test's
    // thread at that moment holds the file until its exec closes it.
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    while !queue.is_free(1).free && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(queue.is_free(1).free);
}

#[tokio::test]
async fn a_claim_makes_a_server_busy_until_its_job_takes_a_slot() {
    let state = TempDir::new().unwrap();
    let mut queue = quick(state.path());

    queue.claim("r-a").unwrap();
    let claimed = queue.is_free(1);
    assert_eq!((claimed.free, claimed.waiting), (false, 1));

    // The worker holds it: it counts however old it is.
    let held = queue.hold_claim("r-a").expect("the claim is there to hold");
    queue.claim_grace = Duration::ZERO;
    assert!(!queue.is_free(1).free);

    // Dropped once the job has its slot: the claim is gone.
    drop(held);
    assert!(queue.is_free(1).free);
    assert!(!server_dir(state.path()).join("claims").join("r-a").exists());
    assert!(
        queue.hold_claim("r-a").is_none(),
        "nothing to hold any more"
    );
}

#[test]
fn a_claim_nobody_holds_goes_stale() {
    let state = TempDir::new().unwrap();
    let mut queue = quick(state.path());
    queue.claim("r-a").unwrap();
    queue.claim_grace = Duration::ZERO;

    assert!(queue.is_free(1).free, "a worker that never came");
    assert!(!server_dir(state.path()).join("claims").join("r-a").exists());
}

#[test]
fn a_claim_someone_looks_at_for_a_moment_can_still_be_held() {
    let state = TempDir::new().unwrap();
    let queue = quick(state.path());
    queue.claim("r-a").unwrap();
    let path = server_dir(state.path()).join("claims").join("r-a");
    let looking = std::fs::File::options().write(true).open(path).unwrap();
    looking.lock().unwrap();
    let look = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(looking);
    });

    assert!(queue.hold_claim("r-a").is_some());
    look.join().unwrap();
}
