//! Routing (v0.4): whether a role is up and free (T02).

use std::time::{Duration, Instant};

use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::routing;
use serde_json::json;
use tempfile::TempDir;

use crate::support::fake_server::{FakeModelServer, Script};

fn config(local_url: &str) -> OrkConfig {
    serde_json::from_value(json!({
        "servers": {
            "box": { "url": local_url },
            "router": { "url": "https://openrouter.ai/api/v1", "key_env": "ORK_TEST_ROUTER_KEY" },
        },
        "roles": {
            "grunt": { "server": "box", "model": "fake-model" },
            "other": { "server": "box", "model": "not-loaded" },
            "twin": { "server": "router", "model": "qwen/qwen4-35b-a3b" },
        },
    }))
    .unwrap()
}

/// A refused connection: at once on Linux; on Windows, connecting to a closed port is retried for
/// about two seconds, so the probe's timeout ends it first.
fn refused(detail: &str) -> bool {
    detail == "doesn't answer" || detail == "no answer in 2 s"
}

fn roles(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[tokio::test]
async fn a_local_role_is_up_when_its_server_lists_the_model() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let config = config(&server.base_url());

    let up = routing::probe_all(&config, &roles(&["grunt", "other"]), &Env::default()).await;

    assert!(up["grunt"].up, "{:?}", up["grunt"]);
    assert!(!up["other"].up);
    assert!(
        up["other"].detail.contains("doesn't list not-loaded"),
        "{:?}",
        up["other"]
    );
    let asked = server
        .recorded()
        .iter()
        .filter(|r| r.path == "/v1/models")
        .count();
    assert_eq!(
        asked, 1,
        "one probe per server, however many roles it serves"
    );
}

#[tokio::test]
async fn a_local_server_that_is_down_is_not_up() {
    // Nobody listens on port 1: refused at once.
    let config = config("http://127.0.0.1:1/v1");
    let up = routing::probe_all(&config, &roles(&["grunt"]), &Env::default()).await;
    assert!(!up["grunt"].up);
    assert!(refused(&up["grunt"].detail), "{:?}", up["grunt"]);
}

#[tokio::test]
async fn a_local_server_that_never_answers_is_not_up_within_two_seconds() {
    // It takes the connection and never replies, like a box busy or half asleep.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let config = config(&format!("http://{addr}/v1"));

    let started = Instant::now();
    let up = routing::probe_all(&config, &roles(&["grunt"]), &Env::default()).await;

    assert!(!up["grunt"].up);
    assert_eq!(up["grunt"].detail, "no answer in 2 s");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_cloud_role_is_up_when_its_key_is_set_and_never_probed() {
    let config = config("http://127.0.0.1:1/v1");

    let without = routing::probe_all(&config, &roles(&["twin"]), &Env::default()).await;
    let with = routing::probe_all(
        &config,
        &roles(&["twin"]),
        &Env::from_pairs([("ORK_TEST_ROUTER_KEY", "k")]),
    )
    .await;

    assert!(!without["twin"].up);
    assert_eq!(without["twin"].detail, "ORK_TEST_ROUTER_KEY isn't set");
    assert!(with["twin"].up, "{:?}", with["twin"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn free_follows_the_servers_queue() {
    let state = TempDir::new().unwrap();
    let config = config("http://127.0.0.1:1/v1");
    let env = Env::from_pairs([("ORK_STATE_DIR", state.path().display().to_string())]);

    let idle = routing::free(&config, "grunt", &env).unwrap();
    assert!(idle.free, "{idle:?}");
    // A cloud server has no limit: always free.
    assert!(routing::free(&config, "twin", &env).is_none());

    let queue = orkestr8r::queue::Queue::new(state.path(), "http://127.0.0.1:1/v1");
    let slot = queue
        .acquire(
            1,
            "001-r-a",
            &tokio_util::sync::CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
    let busy = routing::free(&config, "grunt", &env).unwrap();
    assert_eq!((busy.free, busy.running, busy.waiting), (false, 1, 0));
    drop(slot);
}
