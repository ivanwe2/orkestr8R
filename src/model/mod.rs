//! The model client: one struct that talks to any OpenAI-compatible server (llama-server,
//! llama-swap, Ollama, vLLM, LM Studio, OpenRouter) and hides nothing.
//!
//! Cancelling: like every Rust future, [`ModelClient::chat`] only runs while it's polled, and
//! dropping it cancels it. Callers race it against the Ctrl+C token in `tokio::select!`; when the
//! token wins, the future is dropped and reqwest closes the connection. So the client takes no
//! token itself.

pub mod fallback;
pub mod think;
pub mod window;
pub mod wire;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Value, json};

pub use window::{LEAST_CONTEXT_TOKENS, Program, Window};
pub use wire::{
    ChatRequest, ModelReply, ToolCall, ToolSchema, WireFunctionCall, WireMessage, WireToolCall,
};

use crate::config::{self, OrkConfig, RoleConfig, ServerConfig};
use crate::env::Env;

/// The most `context_tokens` `ork init` writes from a server's report. Every turn sends the
/// whole conversation again, so a larger window mostly costs more, and jobs do well with this.
pub const MOST_CONTEXT_TOKENS: u32 = 131_072;

/// The context limit the server reports for `model` in its `/models` entries: the first
/// present of `meta.n_ctx`, `context_length` and `max_model_len`.
pub fn reported_context_limit(models: &[Value], model: &str) -> Option<u64> {
    let entry = models
        .iter()
        .find(|entry| entry["id"].as_str() == Some(model))?;
    entry["meta"]["n_ctx"]
        .as_u64()
        .or_else(|| entry["context_length"].as_u64())
        .or_else(|| entry["max_model_len"].as_u64())
}

/// Up to three of the server's model ids that look like `model` (a typo, or a size suffix
/// the user left off), closest first. For "did you mean" when the named model isn't listed.
pub fn similar_models(models: &[Value], model: &str) -> Vec<String> {
    let wanted = model.to_ascii_lowercase();
    let mut scored: Vec<(usize, String)> = models
        .iter()
        .filter_map(|entry| entry["id"].as_str().map(String::from))
        .filter(|id| id.to_ascii_lowercase() != wanted)
        .filter_map(|id| {
            let lower = id.to_ascii_lowercase();
            let distance = crate::text::edit_distance(&wanted, &lower);
            let close = lower.contains(&wanted) || wanted.contains(&lower) || distance <= 2;
            close.then_some((distance, id))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().take(3).map(|(_, id)| id).collect()
}

/// A token count with thousands separators, for people: `1,048,576`.
pub fn format_tokens(tokens: u64) -> String {
    let digits = tokens.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub struct ModelClient {
    http: reqwest::Client,
    /// The server's base URL, without a trailing `/` (it already ends in `/v1`).
    base_url: String,
    /// The server's name in the config (`box`), for `call` events. Empty when built with `new`.
    server_name: String,
    model: String,
    api_key: Option<String>,
    /// How long to wait before each retry; one retry per entry. Tests set these to zero.
    pub retry_delays: Vec<Duration>,
    /// The role's thinking switch and extra body fields (see `request_body`).
    thinking: Option<bool>,
    extra_body: Option<Value>,
    /// The server refused to be asked for less thinking: it isn't asked again.
    no_effort: AtomicBool,
}

impl ModelClient {
    /// The client for a role in the config (`grunt`): its server, its model, the key from the
    /// environment, the config's request timeout. Also returns the role's settings.
    pub fn for_role<'c>(
        config: &'c OrkConfig,
        role: &str,
        env: &Env,
    ) -> anyhow::Result<(Self, &'c RoleConfig)> {
        let role_config = config
            .roles
            .get(role)
            .with_context(|| format!("roles.{role} is missing from the config (run ork init)"))?;
        let server = config.servers.get(&role_config.server).with_context(|| {
            format!(
                "roles.{role}.server: \"{}\" is not in servers",
                role_config.server
            )
        })?;
        let timeout = Duration::from_secs(config.defaults.request_timeout_seconds);
        let mut client = Self::new(server, role_config, config::api_key(server, env), timeout)?;
        client.server_name = role_config.server.clone();
        Ok((client, role_config))
    }

    pub fn new(
        server: &ServerConfig,
        role: &RoleConfig,
        api_key: Option<String>,
        request_timeout: Duration,
    ) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(request_timeout)
            .build()
            .context("building the HTTP client")?;
        Ok(Self {
            http,
            base_url: server.url.trim_end_matches('/').to_string(),
            server_name: String::new(),
            model: role.model.clone(),
            api_key,
            retry_delays: vec![Duration::from_secs(2), Duration::from_secs(5)],
            thinking: role.thinking,
            extra_body: role.extra_body.clone(),
            no_effort: AtomicBool::new(false),
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    /// Whether an API key will be sent.
    pub fn has_key(&self) -> bool {
        self.api_key.is_some()
    }

    /// One chat completion: the whole conversation in, one reply out.
    ///
    /// A server that refuses to be asked for less thinking gets the same request without that, and isn't
    /// asked again. Ollama does for a model that doesn't think, OpenAI for one that doesn't reason.
    pub async fn chat(&self, request: &ChatRequest) -> anyhow::Result<ModelReply> {
        let body = self.request_body(request);
        let url = format!("{}/chat/completions", self.base_url);
        let sent = self.send(|| self.http.post(&url).json(&body)).await;
        let (raw, seconds) = match sent {
            Err(err) if self.asks_for_less(request) && is_about_thinking(&err) => {
                self.no_effort.store(true, Ordering::Relaxed);
                let body = self.request_body(request);
                self.send(|| self.http.post(&url).json(&body)).await?
            }
            sent => sent?,
        };
        parse_reply(&raw, seconds)
    }

    /// Whether the request says "think less": it's wanted, the role doesn't say how much itself, and the
    /// server hasn't refused it.
    fn asks_for_less(&self, request: &ChatRequest) -> bool {
        let own = |key| (self.extra_body.as_ref()).is_some_and(|extra| extra.get(key).is_some());
        request.think_less
            && self.thinking.is_none()
            && !own("reasoning")
            && !own("reasoning_effort")
            && !self.no_effort.load(Ordering::Relaxed)
    }

    /// The ids of the models the server offers (`GET /models`).
    pub async fn list_models(&self) -> anyhow::Result<Vec<String>> {
        Ok(self
            .list_models_raw()
            .await?
            .into_iter()
            .filter_map(|model| model["id"].as_str().map(String::from))
            .collect())
    }

    /// The `data` array entries of `GET /models`, as the server sent them (each with its `id`
    /// and whatever else it reports, e.g. a context limit).
    pub async fn list_models_raw(&self) -> anyhow::Result<Vec<Value>> {
        let url = format!("{}/models", self.base_url);
        let (raw, _) = self.send(|| self.http.get(&url)).await?;
        let body: Value =
            serde_json::from_str(&raw).context("GET /models: the reply is not JSON")?;
        Ok(body["data"].as_array().cloned().unwrap_or_default())
    }

    /// The request body, exactly as it goes over the wire.
    pub fn request_body(&self, request: &ChatRequest) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": request.messages,
            "temperature": request.temperature,
            "max_tokens": request.max_tokens,
            "stream": false,
        });
        if !request.tools.is_empty() {
            let tools: Vec<Value> = request
                .tools
                .iter()
                .map(|tool| json!({ "type": "function", "function": tool }))
                .collect();
            body["tools"] = json!(tools);
            body["tool_choice"] = json!("auto");
        }
        // Thinking on or off, in the words the server understands. OpenRouter has its own
        // `reasoning` object; llama.cpp, llama-swap, vLLM and SGLang pass `chat_template_kwargs`
        // to the model's chat template (Qwen3's reads `enable_thinking`).
        if let Some(thinking) = self.thinking {
            if self.is_openrouter() {
                body["reasoning"] = if thinking {
                    json!({ "enabled": true })
                } else {
                    json!({ "effort": "none" })
                };
            } else {
                body["chat_template_kwargs"] = json!({ "enable_thinking": thinking });
            }
        }
        // How much: OpenRouter has it in the same object, the others take OpenAI's own field (llama.cpp hands
        // it to the model's template, Ollama and vLLM know it too). A server that doesn't know it ignores it.
        if self.asks_for_less(request) {
            if self.is_openrouter() {
                body["reasoning"] = json!({ "effort": "low" });
            } else {
                body["reasoning_effort"] = json!("low");
            }
        }
        // Last, so a role can spell anything its server needs its own way.
        if let Some(extra) = &self.extra_body {
            crate::config::merge(&mut body, extra.clone());
        }
        body
    }

    fn is_openrouter(&self) -> bool {
        crate::openrouter::is_openrouter(&self.base_url)
    }

    /// Sends a request, retrying what might pass on a second try, and returns the body and how
    /// long the successful attempt took.
    ///
    /// - Retried: network errors, 429 (rate limited, or llama-swap still loading a model) and 5xx, also
    ///   when they come inside a `200 OK` ([`error_inside`]).
    /// - Not retried: other 4xx (our request is wrong; it won't get better), timeouts (the model is
    ///   just slow; a retry would double a long wait), and a 5xx that says the server couldn't
    ///   parse the model's own tool call: that's the model's failure, a [`BadToolCall`].
    async fn send(&self, request: impl Fn() -> RequestBuilder) -> anyhow::Result<(String, f64)> {
        let mut attempt = 0;
        loop {
            let started = Instant::now();
            let mut builder = request();
            if let Some(key) = &self.api_key {
                builder = builder.bearer_auth(key);
            }

            let failure = match builder.send().await {
                Ok(response) => {
                    let status = response.status();
                    let text = response.text().await;
                    let status = match &text {
                        Ok(text) if status.is_success() => error_inside(text).unwrap_or(status),
                        _ => status,
                    };
                    match text {
                        Ok(text) if status.is_success() => {
                            return Ok((text, started.elapsed().as_secs_f64()));
                        }
                        Ok(text) if status.is_server_error() && is_bad_tool_call(&text) => {
                            return Err(BadToolCall {
                                detail: snippet(&text),
                            }
                            .into());
                        }
                        Ok(text) if retryable(status) => {
                            anyhow!(server_error(status, &text))
                        }
                        Ok(text) => bail!(server_error(status, &text)),
                        Err(err) => anyhow!(err).context("reading the reply"),
                    }
                }
                Err(err) if err.is_timeout() => {
                    return Err(
                        anyhow!(err).context("the model took longer than request_timeout_seconds")
                    );
                }
                Err(err) => anyhow!(err).context(format!("can't reach {}", self.base_url)),
            };

            let Some(delay) = self.retry_delays.get(attempt) else {
                let tries = attempt + 1;
                return Err(failure.context(format!("gave up after {tries} tries")));
            };
            tokio::time::sleep(*delay).await;
            attempt += 1;
        }
    }
}

/// The server couldn't parse the model's own tool call (#121). llama-server answers 500 when a call
/// was cut off mid-JSON (the reply hit `max_output_tokens`), though nothing is wrong with the server:
/// it's the model's failure, like a malformed call, so the loop tells the model and counts it, and
/// a run of them ends the job `gave_up` (which the ladder climbs), not `error` (infrastructure).
#[derive(Debug)]
pub struct BadToolCall {
    /// What the server said.
    pub detail: String,
}

impl std::fmt::Display for BadToolCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the server couldn't parse the model's tool call: {}",
            self.detail
        )
    }
}

impl std::error::Error for BadToolCall {}

/// Whether a server error's body is about parsing the model's tool call (llama-server: `Failed to
/// parse tool call arguments as JSON: …`, or `The model produced output that does not match the expected peg-native
/// format`, which ended a job after 33 turns).
fn is_bad_tool_call(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let calls = text.contains("tool call") || text.contains("tool_call");
    text.contains("pars") && calls || text.contains("output that does not match the expected")
}

/// The error a service sent inside a `200 OK`. OpenRouter starts to answer before the model does, so
/// a timeout further along can only go into the body: `{"error": {"code": 504, …}}`, no `choices`.
fn error_inside(text: &str) -> Option<StatusCode> {
    // Nearly every reply ends here, without being parsed twice.
    if text.contains("\"choices\"") {
        return None;
    }
    let body: Value = serde_json::from_str(text).ok()?;
    let code = u16::try_from(body["error"]["code"].as_u64()?).ok()?;
    StatusCode::from_u16(code)
        .ok()
        .filter(|status| !status.is_success())
}

/// Whether a refused request was refused for what it said about thinking.
fn is_about_thinking(err: &anyhow::Error) -> bool {
    let said = format!("{err:#}").to_ascii_lowercase();
    let refused = said.contains("answered 400") || said.contains("answered 422");
    refused && (said.contains("reasoning") || said.contains("think"))
}

fn retryable(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

/// The error for a non-success status: the body is left out when it's empty.
fn server_error(status: StatusCode, text: &str) -> String {
    let body = snippet(text);
    let said = if body.is_empty() {
        format!("the server answered {status}")
    } else {
        format!("the server answered {status}: {body}")
    };
    match out_of_money(status, text) {
        true => format!("no money left on this key (add some, or raise its limit): {said}"),
        false => said,
    }
}

/// Whether the provider refused for lack of money: 402, or OpenRouter's 403 for a key at its own limit.
fn out_of_money(status: StatusCode, text: &str) -> bool {
    status == StatusCode::PAYMENT_REQUIRED
        || (status == StatusCode::FORBIDDEN && text.to_ascii_lowercase().contains("limit exceeded"))
}

/// The first 500 characters, for error messages.
fn snippet(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(500) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

/// Reads a chat completion response, tolerantly: it's a `Value`, not strict structs, because
/// servers differ (llama.cpp adds `timings` and `reasoning_content`, vLLM says `reasoning`, some
/// omit `usage` or the call ids). Indexing a `Value` gives `Null` for anything missing, so an odd
/// reply degrades to defaults instead of failing the turn.
pub fn parse_reply(raw: &str, seconds: f64) -> anyhow::Result<ModelReply> {
    let body: Value = serde_json::from_str(raw)
        .with_context(|| format!("the server's reply is not JSON: {}", snippet(raw)))?;
    let choice = &body["choices"][0];
    if choice.is_null() {
        bail!("the server's reply has no choices: {}", snippet(raw));
    }
    let message = &choice["message"];
    let mut warnings = Vec::new();

    let mut tool_calls: Vec<ToolCall> = message["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, call)| ToolCall {
            // Every call needs an id: its result is tied to it. Some servers leave it out.
            id: call["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map_or_else(|| format!("call_{}", i + 1), String::from),
            name: call["function"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            arguments: fallback::arguments_string(&call["function"]["arguments"]),
        })
        .collect();

    let mut content = message["content"].as_str().map(|text| {
        let (text, stripped) = think::strip(text);
        if stripped {
            warnings.push("think_stripped".to_string());
        }
        text
    });

    // Strip thinking first: a model may "think about" a call it then doesn't make.
    if tool_calls.is_empty()
        && let Some(text) = &content
    {
        let (calls, rest) = fallback::parse(text);
        if !calls.is_empty() {
            warnings.push("tool_calls_in_content".to_string());
            tool_calls = calls;
            content = Some(rest);
        }
    }

    let tokens_in = body["usage"]["prompt_tokens"].as_u64().unwrap_or(0);
    let tokens_out = body["usage"]["completion_tokens"].as_u64().unwrap_or(0);
    let tokens_per_second = body["timings"]["predicted_per_second"]
        .as_f64()
        .or_else(|| (tokens_out > 0 && seconds > 0.0).then(|| tokens_out as f64 / seconds));
    let cost = body["usage"]["cost"].as_f64();
    let reasoning = message["reasoning_content"]
        .as_str()
        .or_else(|| message["reasoning"].as_str())
        .map(String::from);

    Ok(ModelReply {
        content: content.filter(|text| !text.is_empty()),
        reasoning,
        tool_calls,
        finish_reason: choice["finish_reason"].as_str().map(String::from),
        tokens_in,
        tokens_out,
        seconds,
        tokens_per_second,
        cost,
        warnings,
        raw_json: raw.to_string(),
    })
}
