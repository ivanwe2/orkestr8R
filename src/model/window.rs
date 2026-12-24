//! How much of a conversation a model on your own machine really keeps.
//!
//! A server's `/v1/models` often says what a model could take, or nothing. What counts is what it was
//! loaded with, and that can be far less: Ollama's own documentation gives a model 4,096 tokens on a card
//! under 24 GB. A small question works with that; a job doesn't, since what's over it is cut off, or refused.
//! So ork asks once the model is loaded, each program in its own words.

use std::time::Duration;

use serde_json::Value;

use super::ModelClient;
use crate::stats::Place;

/// The least a job does well with, and the `context_tokens` of a role that doesn't say.
pub const LEAST_CONTEXT_TOKENS: u32 = 32_768;

/// The program that runs the model: each has its own setting for this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Ollama,
    LmStudio,
    Other,
}

impl Program {
    /// How to give the model more, in one line.
    pub fn how(self) -> &'static str {
        match self {
            Program::Ollama => {
                "In Ollama's app: Settings, Context length, 32k or more. Or OLLAMA_CONTEXT_LENGTH=32768."
            }
            Program::LmStudio => {
                "Unload it, then load it with: lms load MODEL --context-length 32768"
            }
            Program::Other => "Start its server with more context (llama.cpp: -c 32768).",
        }
    }
}

/// What a loaded model runs with, and who says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub tokens: u64,
    pub program: Program,
}

impl ModelClient {
    /// What the server keeps of a conversation with this model, once it's loaded. `None`: it's a provider's, or it
    /// doesn't say.
    pub async fn running_window(&self) -> Option<Window> {
        if Place::of_url(&self.base_url) != Some(Place::Local) {
            return None;
        }
        let root = self.base_url.strip_suffix("/v1")?;
        if let Some(body) = self.look(&format!("{root}/api/ps")).await
            && let Some(tokens) = ollama(&body, &self.model)
        {
            let program = Program::Ollama;
            return Some(Window { tokens, program });
        }
        let body = self.look(&format!("{root}/api/v1/models")).await?;
        let tokens = lm_studio(&body, &self.model)?;
        let program = Program::LmStudio;
        Some(Window { tokens, program })
    }

    /// One quick look, no retries: most servers don't have the page.
    async fn look(&self, url: &str) -> Option<Value> {
        let mut request = self.http.get(url).timeout(Duration::from_secs(5));
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let reply = request.send().await.ok()?.error_for_status().ok()?;
        reply.json().await.ok()
    }
}

/// Ollama's `GET /api/ps`: the models it has loaded. `qwen4` is `qwen4:latest` there.
fn ollama(body: &Value, model: &str) -> Option<u64> {
    let latest = format!("{model}:latest");
    let loaded = body["models"].as_array()?.iter().find(|one| {
        [&one["name"], &one["model"]]
            .into_iter()
            .filter_map(Value::as_str)
            .any(|name| name == model || name == latest)
    })?;
    loaded["context_length"].as_u64().filter(|&n| n > 0)
}

/// LM Studio's `GET /api/v1/models`: every model, each with the instances that are loaded. The smallest
/// counts, since any of them may answer.
fn lm_studio(body: &Value, model: &str) -> Option<u64> {
    let all = body["models"].as_array()?.iter();
    let instances = all.flat_map(|one| {
        let named = one["key"] == model;
        let loaded = one["loaded_instances"].as_array().into_iter().flatten();
        loaded.filter(move |instance| named || instance["id"] == model)
    });
    instances
        .filter_map(|instance| instance["config"]["context_length"].as_u64())
        .filter(|&n| n > 0)
        .min()
}
