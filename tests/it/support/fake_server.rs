//! A fake OpenAI-compatible model server: replies from a script, records every request.
//!
//! ```ignore
//! let server = FakeModelServer::start(
//!     Script::new()
//!         .tool_call("read_file", json!({ "path": "src/calc.rs" }))
//!         .tool_call("finish", json!({ "summary": "done" })),
//! )
//! .await;
//! let client = server.client();
//! ```

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use orkestr8r::config::{RoleConfig, ServerConfig};
use orkestr8r::model::ModelClient;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

/// What the server answers, one step per chat request, in order.
#[derive(Debug, Clone, Default)]
pub struct Script {
    steps: Vec<Step>,
    calls: usize,
}

#[derive(Debug, Clone)]
enum Step {
    Json(Value),
    Raw(String),
    Status(u16),
    /// A status with a body of its own (a server error that says what went wrong).
    StatusBody(u16, String),
    /// Hold the next step's reply back this long (a slow model, for cancel and queue tests).
    Delay(Duration),
    /// Hold it back until this is set.
    Until(Signal),
}

/// Set by a test once something has happened that a reply waits for.
pub type Signal = Arc<AtomicBool>;

impl Script {
    pub fn new() -> Self {
        Self::default()
    }

    /// A reply with one tool call.
    pub fn tool_call(self, name: &str, args: Value) -> Self {
        self.tool_calls(vec![(name, args)])
    }

    /// A reply with several tool calls (ids `call_1`, `call_2`, … across the whole script).
    pub fn tool_calls(mut self, calls: Vec<(&str, Value)>) -> Self {
        let calls = calls
            .into_iter()
            .map(|(name, args)| self.call(name, args.to_string()))
            .collect();
        self.reply(Value::Null, calls, "tool_calls")
    }

    /// A reply with one tool call whose `arguments` string is `raw`, as is (broken JSON, say).
    pub fn malformed_args(mut self, name: &str, raw: &str) -> Self {
        let call = self.call(name, raw.to_string());
        self.reply(Value::Null, vec![call], "tool_calls")
    }

    /// A text reply, no tool calls.
    pub fn text(self, text: &str) -> Self {
        self.reply(json!(text), vec![], "stop")
    }

    /// A reply with exactly this body (status 200).
    pub fn raw(mut self, body: &str) -> Self {
        self.steps.push(Step::Raw(body.to_string()));
        self
    }

    /// An error status, with the body `error {code}`.
    pub fn status(mut self, code: u16) -> Self {
        self.steps.push(Step::Status(code));
        self
    }

    /// The next reply is `code` with `body` (as llama-server says what it couldn't do).
    pub fn error(mut self, code: u16, body: &str) -> Self {
        self.steps.push(Step::StatusBody(code, body.to_string()));
        self
    }

    /// `other`'s replies after these: the script of a second run on the same server. (Its call
    /// ids start again at `call_1`: each run is its own conversation.)
    pub fn then(mut self, other: Script) -> Self {
        self.steps.extend(other.steps);
        self
    }

    /// The next reply comes `ms` milliseconds late.
    pub fn delay(mut self, ms: u64) -> Self {
        self.steps.push(Step::Delay(Duration::from_millis(ms)));
        self
    }

    /// The next reply comes once `signal` is set (or after a minute): for what a slow machine has to have done by then.
    pub fn until(mut self, signal: &Signal) -> Self {
        self.steps.push(Step::Until(signal.clone()));
        self
    }

    /// Every reply in the script says its prompt was `tokens` big.
    pub fn prompt_tokens(mut self, tokens: u64) -> Self {
        for step in &mut self.steps {
            if let Step::Json(value) = step {
                value["usage"]["prompt_tokens"] = json!(tokens);
            }
        }
        self
    }

    /// Every reply in the script reports `usage.cost` = `dollars`, as OpenRouter does.
    pub fn cost(mut self, dollars: f64) -> Self {
        for step in &mut self.steps {
            if let Step::Json(value) = step {
                value["usage"]["cost"] = json!(dollars);
            }
        }
        self
    }

    fn call(&mut self, name: &str, arguments: String) -> Value {
        self.calls += 1;
        json!({
            "id": format!("call_{}", self.calls),
            "type": "function",
            "function": { "name": name, "arguments": arguments },
        })
    }

    fn reply(mut self, content: Value, calls: Vec<Value>, finish_reason: &str) -> Self {
        let mut message = json!({ "role": "assistant", "content": content });
        if !calls.is_empty() {
            message["tool_calls"] = json!(calls);
        }
        self.steps.push(Step::Json(json!({
            "id": "chatcmpl-fake",
            "object": "chat.completion",
            "model": "fake-model",
            "choices": [{ "index": 0, "message": message, "finish_reason": finish_reason }],
            "usage": { "prompt_tokens": 100, "completion_tokens": 20, "total_tokens": 120 },
        })));
        self
    }
}

/// One request the server received.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub path: String,
    pub authorization: Option<String>,
    pub body: Value,
}

struct Shared {
    steps: Mutex<VecDeque<Step>>,
    models: Vec<Value>,
    recorded: Mutex<Vec<Recorded>>,
    /// Pages of its own beside `/v1` (Ollama's `/api/ps`), each with what it says, one after another.
    pages: Mutex<HashMap<String, VecDeque<Value>>>,
    /// Every chat request sleeps this long before answering (0: no delay).
    delay_ms: u64,
    /// When true, the delay holds a gate across the sleep, so N requests take ~N*delay.
    serial: bool,
    gate: tokio::sync::Mutex<()>,
}

impl Shared {
    fn record(&self, path: &str, headers: &HeaderMap, body: &[u8]) {
        let authorization = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .map(String::from);
        let body = serde_json::from_slice(body).unwrap_or(Value::Null);
        self.recorded.lock().unwrap().push(Recorded {
            path: path.into(),
            authorization,
            body,
        });
    }
}

pub struct FakeModelServer {
    base_url: String,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl FakeModelServer {
    /// Starts on 127.0.0.1 on a free port, offering the model `fake-model`.
    pub async fn start(script: Script) -> Self {
        Self::with_models(script, &["fake-model"]).await
    }

    pub async fn with_models(script: Script, models: &[&str]) -> Self {
        Self::with_models_meta(
            script,
            &models
                .iter()
                .map(|id| (*id, Value::Null))
                .collect::<Vec<_>>(),
        )
        .await
    }

    /// Like `with_models`, but each extra `Value` is merged into that model's `/v1/models`
    /// entry (e.g. `json!({ "meta": { "n_ctx": 8192 } })`).
    pub async fn with_models_meta(script: Script, models: &[(&str, Value)]) -> Self {
        let entries: Vec<Value> = models
            .iter()
            .map(|(id, extra)| {
                let mut entry = json!({ "id": id, "object": "model" });
                if !extra.is_null() {
                    orkestr8r::config::merge(&mut entry, extra.clone());
                }
                entry
            })
            .collect();
        Self::serve(script, entries, 0, false).await
    }

    /// Every chat request sleeps `delay_ms` before answering: concurrently when `serial`
    /// is false, holding a gate across the sleep when true, so N requests take ~N*delay.
    pub async fn start_delayed(script: Script, delay_ms: u64, serial: bool) -> Self {
        Self::serve(
            script,
            vec![json!({ "id": "fake-model", "object": "model" })],
            delay_ms,
            serial,
        )
        .await
    }

    async fn serve(script: Script, models: Vec<Value>, delay_ms: u64, serial: bool) -> Self {
        let shared = Arc::new(Shared {
            steps: Mutex::new(script.steps.into()),
            models,
            recorded: Mutex::new(Vec::new()),
            pages: Mutex::default(),
            delay_ms,
            serial,
            gate: tokio::sync::Mutex::new(()),
        });
        let app = Router::new()
            .route("/v1/chat/completions", post(chat))
            .route("/v1/models", get(list_models))
            .fallback(page)
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            shared,
            task,
        }
    }

    /// Has a page at `path`: each time it's asked it says the next of these, and the last one from then on.
    pub fn page(self, path: &str, says: &[Value]) -> Self {
        let says = says.iter().cloned().collect();
        self.shared.pages.lock().unwrap().insert(path.into(), says);
        self
    }

    /// `http://127.0.0.1:{port}/v1`
    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }

    pub fn server_config(&self) -> ServerConfig {
        ServerConfig {
            url: self.base_url(),
            key_env: None,
            ..Default::default()
        }
    }

    /// A client for `fake-model` on this server, with no waiting between retries.
    pub fn client(&self) -> ModelClient {
        self.client_with_key(None)
    }

    pub fn client_with_key(&self, key: Option<&str>) -> ModelClient {
        let role = RoleConfig {
            server: "box".into(),
            model: "fake-model".into(),
            ..Default::default()
        };
        let mut client = ModelClient::new(
            &self.server_config(),
            &role,
            key.map(String::from),
            Duration::from_secs(30),
        )
        .unwrap();
        client.retry_delays = vec![Duration::ZERO; 2];
        client
    }

    /// The body of every chat request, in order.
    pub fn requests(&self) -> Vec<Value> {
        self.recorded()
            .into_iter()
            .filter(|r| r.path.ends_with("/chat/completions"))
            .map(|r| r.body)
            .collect()
    }

    /// Every request, chat or not.
    pub fn recorded(&self) -> Vec<Recorded> {
        self.shared.recorded.lock().unwrap().clone()
    }
}

impl Drop for FakeModelServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A URL where nothing listens: a port that was free a moment ago.
pub async fn unreachable_url() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}/v1")
}

async fn chat(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes) -> Response {
    shared.record("/v1/chat/completions", &headers, &body);
    if shared.delay_ms > 0 {
        if shared.serial {
            let _gate = shared.gate.lock().await;
            tokio::time::sleep(Duration::from_millis(shared.delay_ms)).await;
        } else {
            tokio::time::sleep(Duration::from_millis(shared.delay_ms)).await;
        }
    }
    let mut step = shared.steps.lock().unwrap().pop_front();
    loop {
        match step {
            Some(Step::Delay(wait)) => tokio::time::sleep(wait).await,
            Some(Step::Until(signal)) => {
                for _ in 0..3_000 {
                    if signal.load(Ordering::Relaxed) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
            _ => break,
        }
        step = shared.steps.lock().unwrap().pop_front();
    }
    match step {
        Some(Step::Delay(_) | Step::Until(_)) => unreachable!("taken above"),
        Some(Step::Json(reply)) => axum::Json(reply).into_response(),
        Some(Step::Raw(body)) => {
            ([(header::CONTENT_TYPE, "application/json")], body).into_response()
        }
        Some(Step::Status(code)) => {
            let status = StatusCode::from_u16(code).unwrap();
            (status, format!("error {code}")).into_response()
        }
        Some(Step::StatusBody(code, body)) => {
            let status = StatusCode::from_u16(code).unwrap();
            (status, body).into_response()
        }
        None => (StatusCode::INTERNAL_SERVER_ERROR, "script exhausted").into_response(),
    }
}

async fn page(State(shared): State<Arc<Shared>>, uri: Uri) -> Response {
    let mut pages = shared.pages.lock().unwrap();
    let says = pages.get_mut(uri.path()).and_then(|says| match says.len() {
        0 | 1 => says.front().cloned(),
        _ => says.pop_front(),
    });
    match says {
        Some(says) => axum::Json(says).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn list_models(State(shared): State<Arc<Shared>>, headers: HeaderMap) -> Response {
    shared.record("/v1/models", &headers, b"");
    axum::Json(json!({ "object": "list", "data": shared.models })).into_response()
}
