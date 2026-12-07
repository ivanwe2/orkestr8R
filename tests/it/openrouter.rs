//! The OpenRouter catalog (v0.4 T01): prices and the Intelligence Index, cached for a day, and what
//! they say about each role.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::openrouter::Catalog;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::support::cli::run_cli;
use crate::support::workspace::{Workspace, json_lines};

const CITATION: &str =
    "Source: Artificial Analysis (artificialanalysis.ai) via OpenRouter (openrouter.ai/rankings).";

#[derive(Default)]
struct Hits {
    models: AtomicUsize,
    benchmarks: AtomicUsize,
    /// The `Authorization` header of the last /benchmarks request.
    auth: std::sync::Mutex<Option<String>>,
}

struct FakeOpenRouter {
    url: String,
    hits: Arc<Hits>,
}

impl FakeOpenRouter {
    /// Serves /models and /benchmarks, or answers 500 to both when `fail`.
    async fn start(fail: bool) -> Self {
        let hits = Arc::new(Hits::default());
        let app = Router::new()
            .route("/api/v1/models", get(models))
            .route("/api/v1/benchmarks", get(benchmarks))
            .with_state((hits.clone(), fail));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            url: format!("http://{addr}/api/v1"),
            hits,
        }
    }

    fn models(&self) -> usize {
        self.hits.models.load(Ordering::SeqCst)
    }

    fn benchmarks(&self) -> usize {
        self.hits.benchmarks.load(Ordering::SeqCst)
    }
}

async fn models(State((hits, fail)): State<(Arc<Hits>, bool)>) -> Response {
    hits.models.fetch_add(1, Ordering::SeqCst);
    if fail {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    axum::Json(json!({ "data": [
        { "id": "qwen/qwen4-35b-a3b", "canonical_slug": "qwen/qwen4-35b-a3b-20261203",
          "pricing": { "prompt": "0.0000001", "completion": "0.0000008" } },
        { "id": "qwen/qwen4-max", "pricing": { "prompt": "0.000001", "completion": "0.000005" } },
    ]}))
    .into_response()
}

async fn benchmarks(State((hits, fail)): State<(Arc<Hits>, bool)>, headers: HeaderMap) -> Response {
    hits.benchmarks.fetch_add(1, Ordering::SeqCst);
    *hits.auth.lock().unwrap() = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if fail {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    axum::Json(json!({
        "data": [
            { "model_permaslug": "qwen/qwen4-35b-a3b-20261203", "intelligence_index": 25 },
            { "model_permaslug": "qwen/qwen4-max-20260901", "intelligence_index": 30 },
            { "model_permaslug": "qwen/qwen4-max-20261115", "intelligence_index": 43 },
            // Not a date after the name: another model, never the max's row.
            { "model_permaslug": "qwen/qwen4-max-preview-20261001", "intelligence_index": 99 },
        ],
        "meta": { "as_of": "2026-12-07T12:00:32Z", "citation": CITATION },
    }))
    .into_response()
}

/// A local grunt with a benchmark, a local role without one, and two roles on OpenRouter.
fn config_json() -> Value {
    json!({
        "servers": {
            "box": { "url": "http://127.0.0.1:1/v1" },
            "openrouter": { "url": "https://openrouter.ai/api/v1", "key_env": "ORK_TEST_OR_KEY" },
        },
        "roles": {
            "grunt": { "server": "box", "model": "qwen4", "benchmark": "qwen/qwen4-35b-a3b" },
            "plain": { "server": "box", "model": "other" },
            "twin": { "server": "openrouter", "model": "qwen/qwen4-35b-a3b" },
            "max": { "server": "openrouter", "model": "qwen/qwen4-max" },
        },
    })
}

fn config() -> OrkConfig {
    serde_json::from_value(config_json()).unwrap()
}

fn env(url: &str, state: &Path, key: bool) -> Env {
    let mut env = Env::from_pairs([
        ("ORK_OPENROUTER_URL", url.to_string()),
        ("ORK_STATE_DIR", state.display().to_string()),
    ]);
    if key {
        env.set("ORK_TEST_OR_KEY", "k-test");
    }
    env
}

fn close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-9)
}

/// Moves a cached file's `fetched_at` two days back.
fn age(state: &Path, name: &str) {
    let path = state.join("openrouter").join("v1").join(name);
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let old = chrono::Utc::now() - chrono::Duration::days(2);
    file["fetched_at"] = json!(old.to_rfc3339());
    std::fs::write(&path, file.to_string()).unwrap();
}

#[tokio::test]
async fn roles_map_to_their_strength_and_price() {
    let server = FakeOpenRouter::start(false).await;
    let state = TempDir::new().unwrap();
    let config = config();

    let loaded = Catalog::load(&env(&server.url, state.path(), true), &config, false).await;

    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    let facts = |role: &str| loaded.catalog.facts(&config, &config.roles[role]);
    // A local role is free; its benchmark names the model that stands for it.
    let grunt = facts("grunt");
    assert_eq!(grunt.strength, Some(25.0));
    assert_eq!(grunt.price, Some(0.0));
    assert_eq!(
        grunt.benchmark.as_deref(),
        Some("qwen/qwen4-35b-a3b-20261203")
    );
    let plain = facts("plain");
    assert_eq!((plain.strength, plain.price), (None, Some(0.0)));
    // On OpenRouter: through the canonical slug, and a typical job (200k in, 5k out) at its price.
    let twin = facts("twin");
    assert_eq!(twin.strength, Some(25.0));
    assert!(close(twin.price, 0.024), "{twin:?}");
    // No canonical slug: the newest row named after it with a date.
    let max = facts("max");
    assert_eq!(max.strength, Some(43.0));
    assert_eq!(max.benchmark.as_deref(), Some("qwen/qwen4-max-20261115"));
    assert!(close(max.price, 0.225), "{max:?}");
    assert_eq!(
        server.hits.auth.lock().unwrap().as_deref(),
        Some("Bearer k-test")
    );
}

#[tokio::test]
async fn the_files_are_cached_for_a_day() {
    let server = FakeOpenRouter::start(false).await;
    let state = TempDir::new().unwrap();
    let (config, env) = (config(), env(&server.url, state.path(), true));

    Catalog::load(&env, &config, false).await;
    Catalog::load(&env, &config, false).await;
    assert_eq!((server.models(), server.benchmarks()), (1, 1));

    age(state.path(), "models.json");
    Catalog::load(&env, &config, false).await;
    assert_eq!((server.models(), server.benchmarks()), (2, 1));

    Catalog::load(&env, &config, true).await;
    assert_eq!((server.models(), server.benchmarks()), (3, 2));
}

#[tokio::test]
async fn a_failed_fetch_keeps_the_old_file_with_a_warning() {
    let good = FakeOpenRouter::start(false).await;
    let failing = FakeOpenRouter::start(true).await;
    let state = TempDir::new().unwrap();
    let config = config();
    Catalog::load(&env(&good.url, state.path(), true), &config, false).await;
    age(state.path(), "models.json");
    age(state.path(), "benchmarks.json");

    let loaded = Catalog::load(&env(&failing.url, state.path(), true), &config, false).await;

    assert_eq!((failing.models(), failing.benchmarks()), (1, 1));
    assert_eq!(loaded.warnings.len(), 2, "{:?}", loaded.warnings);
    assert!(
        loaded.warnings.iter().all(|w| w.contains("older copy")),
        "{:?}",
        loaded.warnings
    );
    let twin = loaded.catalog.facts(&config, &config.roles["twin"]);
    assert_eq!(twin.strength, Some(25.0));
}

#[tokio::test]
async fn no_key_means_no_strengths_and_no_failure() {
    let server = FakeOpenRouter::start(false).await;
    let state = TempDir::new().unwrap();
    let config = config();

    let loaded = Catalog::load(&env(&server.url, state.path(), false), &config, false).await;

    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    assert_eq!(server.benchmarks(), 0, "the benchmarks need a key");
    assert!(loaded.catalog.benchmarks.is_none());
    let twin = loaded.catalog.facts(&config, &config.roles["twin"]);
    assert_eq!(twin.strength, None);
    assert!(close(twin.price, 0.024), "the prices don't need one");
}

#[tokio::test]
async fn a_config_without_openrouter_never_calls_it() {
    let server = FakeOpenRouter::start(false).await;
    let state = TempDir::new().unwrap();
    let config: OrkConfig = serde_json::from_value(json!({
        "servers": { "box": { "url": "http://127.0.0.1:1/v1" } },
        "roles": { "grunt": { "server": "box", "model": "qwen4" } },
    }))
    .unwrap();

    let loaded = Catalog::load(&env(&server.url, state.path(), true), &config, false).await;

    assert_eq!((server.models(), server.benchmarks()), (0, 0));
    assert_eq!(loaded.catalog, Catalog::default());
}

#[tokio::test]
async fn models_shows_strength_price_and_the_source() {
    let server = FakeOpenRouter::start(false).await;
    let ws = Workspace::with_config(config_json());
    let env = ws
        .env
        .clone()
        .with("ORK_OPENROUTER_URL", server.url.clone())
        .with("ORK_TEST_OR_KEY", "k-test");

    let out = run_cli(&["models", "--json"], &ws.repo, env.clone()).await;

    assert_eq!(out.code, 0, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    let role = |name: &str| {
        result["data"]["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["role"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(role("twin")["strength"], 25.0);
    assert!(close(role("twin")["price"].as_f64(), 0.024));
    assert_eq!(role("grunt")["price"], 0.0);
    assert!(role("plain").get("strength").is_none());
    assert_eq!(result["data"]["benchmarks"]["citation"], CITATION);

    // For people: the columns, the source, and the hint for a local role with no benchmark.
    let out = run_cli(&["models"], &ws.repo, env).await;
    let text = format!("{}{}", out.stdout, out.stderr);
    assert!(text.contains("strength 43"), "{text}");
    assert!(text.contains("~$0.02/job"), "{text}");
    assert!(text.contains(CITATION), "{text}");
    assert!(text.contains("set roles.plain.benchmark"), "{text}");
}
