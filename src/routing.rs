//! Routing (v0.4): which role an order goes to when it names none. This part answers the two
//! questions routing asks about each role in the pool: is it up, and is it free?
//!
//! - **Up.** A cloud role is up when its key is set: probing a provider on every order would only
//!   add a second to each. A local server is up when it answers `GET /models` within 2 seconds and
//!   lists the role's model (llama-swap lists every model it can load). One probe per server.
//! - **Free.** A server with no limit is always free. One with a limit is free when a slot can be
//!   locked now and nobody is ahead: no waiting ticket, no claim (see `queue`).

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::config::{OrkConfig, ServerConfig};
use crate::env::Env;
use crate::queue::{self, Free, Queue};
use crate::stats::Place;

/// How long a local server has to answer.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether a role can take an order now, and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Up {
    pub up: bool,
    pub detail: String,
}

impl Up {
    fn yes(detail: impl Into<String>) -> Self {
        Self {
            up: true,
            detail: detail.into(),
        }
    }

    fn no(detail: impl Into<String>) -> Self {
        Self {
            up: false,
            detail: detail.into(),
        }
    }
}

/// Each of `roles`: up or not. A local server is asked once, however many roles it serves.
pub async fn probe_all(config: &OrkConfig, roles: &[String], env: &Env) -> BTreeMap<String, Up> {
    // server name → the model ids it lists, or why it couldn't say.
    let mut listed: BTreeMap<String, Result<Vec<String>, String>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for name in roles {
        let Some(role) = config.roles.get(name) else {
            out.insert(name.clone(), Up::no("not in roles"));
            continue;
        };
        let Some(server) = config.servers.get(&role.server) else {
            out.insert(name.clone(), Up::no(format!("no server {}", role.server)));
            continue;
        };
        if let Some(var) = server.key_env.as_deref()
            && env.get(var).is_none_or(str::is_empty)
        {
            out.insert(name.clone(), Up::no(format!("{var} isn't set")));
            continue;
        }
        if Place::of_url(&server.url) != Some(Place::Local) {
            let detail = if server.key_env.is_some() {
                "cloud, key set"
            } else {
                "cloud"
            };
            out.insert(name.clone(), Up::yes(detail));
            continue;
        }
        if !listed.contains_key(&role.server) {
            listed.insert(role.server.clone(), list_models(server, env).await);
        }
        let up = match &listed[&role.server] {
            Ok(models) if models.iter().any(|m| m == &role.model) => {
                Up::yes(format!("answers, has {}", role.model))
            }
            Ok(_) => Up::no(format!("answers, but doesn't list {}", role.model)),
            Err(why) => Up::no(why.clone()),
        };
        out.insert(name.clone(), up);
    }
    out
}

/// Whether the role's server could start a job now; `None` when it has no limit (always free).
pub fn free(config: &OrkConfig, role: &str, env: &Env) -> Option<Free> {
    let server = config.servers.get(&config.roles.get(role)?.server)?;
    let max = queue::limit(server)?;
    let state_dir = queue::state_dir(env)?;
    Some(Queue::new(&state_dir, &server.url).is_free(max))
}

/// The model ids a local server lists, or a short reason it couldn't.
async fn list_models(server: &ServerConfig, env: &Env) -> Result<Vec<String>, String> {
    let client = reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .build()
        .map_err(|err| err.to_string())?;
    let mut request = client.get(format!("{}/models", server.url.trim_end_matches('/')));
    if let Some(key) = server.key_env.as_deref().and_then(|var| env.get(var)) {
        request = request.bearer_auth(key);
    }
    let response = request.send().await.map_err(|err| {
        if err.is_timeout() {
            format!("no answer in {} s", PROBE_TIMEOUT.as_secs())
        } else {
            "doesn't answer".to_string()
        }
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("answers {status}"));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|_| "answers, but not with a model list".to_string())?;
    Ok(body["data"]
        .as_array()
        .map(|models| {
            models
                .iter()
                .filter_map(|m| m["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}
