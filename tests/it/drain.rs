//! Drained servers: the marker, routing skipping a drained server, `max_cost`, and the job store's
//! reassign and unlink.

use orkestr8r::config::OrkConfig;
use orkestr8r::drain;
use orkestr8r::env::Env;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::Order;
use orkestr8r::routing;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::support::fake_openrouter::FakeOpenRouter;
use crate::support::fake_server::{FakeModelServer, Script};

/// A local grunt and a cloud twin; the pool lists the cloud one first, so the pick is by price.
fn pool_config(local_url: &str) -> Value {
    json!({
        "servers": {
            "box": { "url": local_url },
            "router": { "url": "https://openrouter.ai/api/v1", "key_env": "ORK_TEST_ROUTER_KEY" },
        },
        "roles": {
            "grunt": { "server": "box", "model": "fake-model", "benchmark": "qwen/qwen4-35b-a3b" },
            "twin": { "server": "router", "model": "qwen/qwen4-35b-a3b" },
            "max": { "server": "router", "model": "qwen/qwen4-max" },
        },
        "routing": { "pool": ["max", "twin", "grunt"] },
    })
}

struct Pool {
    config: OrkConfig,
    env: Env,
    state: TempDir,
    _prices: FakeOpenRouter,
}

async fn pool(local_url: &str) -> Pool {
    let prices = FakeOpenRouter::start(false).await;
    let state = TempDir::new().unwrap();
    let env = Env::from_pairs([
        ("ORK_STATE_DIR", state.path().display().to_string()),
        ("ORK_OPENROUTER_URL", prices.url.clone()),
        ("ORK_TEST_ROUTER_KEY", "k".to_string()),
    ]);
    Pool {
        config: serde_json::from_value(pool_config(local_url)).unwrap(),
        env,
        state,
        _prices: prices,
    }
}

fn why<'a>(routed: &'a routing::Routed, role: &str) -> &'a str {
    &routed.skipped.iter().find(|s| s.role == role).unwrap().why
}

#[tokio::test]
async fn drained_server_is_skipped_by_routing() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let pool = pool(&server.base_url()).await;
    let url = pool.config.servers["box"].url.clone();
    drain::set_drained(pool.state.path(), &url, true).unwrap();

    let decision = routing::decide(&pool.config, &pool.env, None, &[]).await;

    let routed = decision.pick.expect("a pick");
    assert_eq!(routed.role, "twin", "{routed:?}");
    assert_eq!(why(&routed, "grunt"), "not up (drained)");
    let grunt = decision.roles.iter().find(|r| r.role == "grunt").unwrap();
    assert!(grunt.drained);
    assert!(!grunt.up);
    assert_eq!(grunt.detail, "drained");
    assert!(grunt.queue.is_none());
}

#[tokio::test]
async fn drained_marker_is_a_file_under_the_queue_dir() {
    let state = TempDir::new().unwrap();
    let url = "http://127.0.0.1:8080/v1";

    drain::set_drained(state.path(), url, true).unwrap();
    assert!(drain::is_drained(state.path(), url));
    let path = state
        .path()
        .join("queue")
        .join("v1")
        .join(orkestr8r::queue::server_key(url))
        .join("drained");
    assert!(path.is_file(), "{}", path.display());

    drain::set_drained(state.path(), url, false).unwrap();
    assert!(!drain::is_drained(state.path(), url));
    // Removing a missing marker is fine.
    drain::set_drained(state.path(), url, false).unwrap();
    assert!(!drain::is_drained(state.path(), url));
}

#[tokio::test]
async fn decide_within_skips_a_role_over_max_cost() {
    let server = FakeModelServer::with_models(Script::new(), &["fake-model"]).await;
    let pool = pool(&server.base_url()).await;

    // The local grunt is free; the cloud twin costs ~$0.02 a job, the max ~$0.22.
    let decision = routing::decide_within(&pool.config, &pool.env, None, &[], Some(0.01)).await;
    let routed = decision.pick.expect("a pick");
    assert_eq!(routed.role, "grunt", "{routed:?}");
    assert_eq!(why(&routed, "twin"), "over max_cost ($0.02)");
    assert_eq!(why(&routed, "max"), "over max_cost ($0.22)");

    // A budget under the local model's price (0) leaves nothing.
    let decision = routing::decide_within(&pool.config, &pool.env, None, &[], Some(-1.0)).await;
    assert!(decision.pick.is_none(), "{:?}", decision.pick);
    assert!(
        decision
            .error
            .as_deref()
            .is_some_and(|e| e.contains("max_cost")),
        "{:?}",
        decision.error
    );
}

#[test]
fn reassign_writes_the_role_model_and_server() {
    let repo = crate::support::temp_repo::TempRepo::new();
    let store = JobStore::new(&repo.path);
    let order = Order {
        goal: "g".into(),
        role: Some("grunt".into()),
        ..Default::default()
    };
    let job = store.create(&order, "abc").unwrap();

    let state = store
        .reassign(&job.id, "twin", "qwen/qwen4-35b-a3b", "router")
        .unwrap();

    assert_eq!(state.role.as_deref(), Some("twin"));
    assert_eq!(state.model.as_deref(), Some("qwen/qwen4-35b-a3b"));
    assert_eq!(state.server.as_deref(), Some("router"));
    let loaded = store.load(&job.id).unwrap();
    assert_eq!(loaded.role.as_deref(), Some("twin"));
    assert_eq!(loaded.model.as_deref(), Some("qwen/qwen4-35b-a3b"));
    assert_eq!(loaded.server.as_deref(), Some("router"));
    let order = store.load_order(&job.id).unwrap();
    assert_eq!(order.role.as_deref(), Some("twin"));
}

#[test]
fn unlink_escalation_takes_the_link_back() {
    let repo = crate::support::temp_repo::TempRepo::new();
    let store = JobStore::new(&repo.path);
    let order = Order {
        goal: "g".into(),
        ..Default::default()
    };
    let from = store.create(&order, "abc").unwrap();
    let to = store.create(&order, "abc").unwrap();
    store.link_escalation(&from.id, &to.id).unwrap();
    assert_eq!(
        store.load(&from.id).unwrap().escalated_to.as_deref(),
        Some(to.id.as_str())
    );
    assert_eq!(
        store.load(&to.id).unwrap().escalated_from.as_deref(),
        Some(from.id.as_str())
    );

    store.unlink_escalation(&from.id, &to.id).unwrap();

    assert_eq!(store.load(&from.id).unwrap().escalated_to, None);
    assert_eq!(store.load(&to.id).unwrap().escalated_from, None);
}
