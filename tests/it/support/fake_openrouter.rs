//! A fake OpenRouter for tests: `/models` (two Qwen4 models with prices) and `/benchmarks` (their
//! Intelligence Index), counting the requests, and `/key` (what's left of $10 a month). Point `ORK_OPENROUTER_URL` at `url`.
//!
//! - qwen/qwen4-35b-a3b: strength 25, a typical job ~$0.024 (through its canonical slug);
//! - qwen/qwen4-max: strength 43 (the newest dated row), a typical job ~$0.225.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::json;

pub const CITATION: &str =
    "Source: Artificial Analysis (artificialanalysis.ai) via OpenRouter (openrouter.ai/rankings).";

#[derive(Default)]
pub struct Hits {
    pub models: AtomicUsize,
    pub benchmarks: AtomicUsize,
    /// The `Authorization` header of the last /benchmarks request.
    pub auth: std::sync::Mutex<Option<String>>,
}

pub struct FakeOpenRouter {
    pub url: String,
    pub hits: Arc<Hits>,
}

impl FakeOpenRouter {
    /// Serves /models and /benchmarks, or answers 500 to both when `fail`.
    pub async fn start(fail: bool) -> Self {
        Self::serve(fail, None).await
    }

    /// The same, with a key that has `left` dollars left.
    pub async fn with_left(left: f64) -> Self {
        Self::serve(false, Some(left)).await
    }

    async fn serve(fail: bool, left: Option<f64>) -> Self {
        let hits = Arc::new(Hits::default());
        let app = Router::new()
            .route("/api/v1/models", get(models))
            .route("/api/v1/benchmarks", get(benchmarks))
            .with_state((hits.clone(), fail))
            .route("/api/v1/key", get(move |headers| key(headers, left)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            url: format!("http://{addr}/api/v1"),
            hits,
        }
    }

    pub fn models(&self) -> usize {
        self.hits.models.load(Ordering::SeqCst)
    }

    pub fn benchmarks(&self) -> usize {
        self.hits.benchmarks.load(Ordering::SeqCst)
    }
}

/// Refuses the key `sk-wrong`.
async fn key(headers: HeaderMap, left: Option<f64>) -> Response {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
    if auth.is_none_or(|auth| auth == "Bearer sk-wrong") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(left) = left else {
        return StatusCode::NOT_FOUND.into_response();
    };
    axum::Json(json!({ "data": {
        "label": "sk-or-v1-abc...xyz", "limit": 10, "limit_remaining": left, "limit_reset": "monthly",
    }}))
    .into_response()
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
