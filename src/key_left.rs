//! What an API key has left to spend, where the provider says it (OpenRouter does): #255. A plan of seven
//! orders was once started on a key with $0.27 left, since ork adds up what its own jobs cost and never
//! asked.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::config::{self, OrkConfig, RoleConfig, ServerConfig};
use crate::env::Env;
use crate::openrouter;
use crate::plans::{self, Plan};
use crate::stats::money;

/// A question on the side: nobody waits long for it.
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KeyLeft {
    pub left: f64,
    pub limit: f64,
    /// `monthly`, `weekly`, `daily`; `None`: it isn't filled up again.
    pub reset: Option<String>,
}

impl KeyLeft {
    /// `$0.27 left of $10.00 this month`
    pub fn words(&self) -> String {
        let when = match self.reset.as_deref() {
            Some("monthly") => " this month",
            Some("weekly") => " this week",
            Some("daily") => " today",
            _ => "",
        };
        format!("{} left of {}{when}", money(self.left), money(self.limit))
    }

    fn from_reply(reply: &Value) -> Option<Self> {
        let data = &reply["data"];
        Some(Self {
            left: data["limit_remaining"].as_f64()?.max(0.0),
            limit: data["limit"].as_f64()?,
            reset: data["limit_reset"].as_str().map(str::to_string),
        })
    }
}

/// What's left on the server's key; `None` when it isn't OpenRouter, has no key, sets no limit, or
/// doesn't answer.
pub async fn of(server: &ServerConfig, env: &Env) -> Option<KeyLeft> {
    if !openrouter::is_openrouter(&server.url) {
        return None;
    }
    let key = config::api_key(server, env)?;
    let client = reqwest::Client::builder().timeout(TIMEOUT).build().ok()?;
    let url = format!("{}/key", openrouter::base_url(env));
    let reply = client.get(url).bearer_auth(key).send().await.ok()?;
    let reply = reply.error_for_status().ok()?;
    KeyLeft::from_reply(&reply.json().await.ok()?)
}

/// The same for each server that a role of the config is on, by name.
pub async fn by_server(config: &OrkConfig, env: &Env) -> BTreeMap<String, KeyLeft> {
    let mut out = BTreeMap::new();
    for (name, server) in &config.servers {
        if config.roles.values().any(|role| role.server == *name)
            && let Some(left) = of(server, env).await
        {
            out.insert(name.clone(), left);
        }
    }
    out
}

/// A plan and the keys it spends from: a line per server for whoever reads the plan, and a warning when
/// less is left than such jobs usually cost. Not when it's less than the plan may cost at the very most:
/// that's nearly always so, and nobody would read it any more.
#[derive(Debug, Default)]
pub struct PlanMoney {
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
}

pub async fn for_plan(plan: &Plan, config: &OrkConfig, env: &Env) -> PlanMoney {
    let mut found = PlanMoney::default();
    // The jobs whose role is known now: each order's, its reviewer's, its verifier's.
    let mut roles: Vec<String> = Vec::new();
    for order in &plan.orders {
        roles.extend(order.order.role.clone());
        roles.extend(plans::wants_reviewer(plan, &order.id).flatten());
        roles.extend(plans::wants_verifier(plan, &order.id).flatten());
    }
    let mut catalog = None;
    for (name, server) in &config.servers {
        let jobs: Vec<&RoleConfig> = roles
            .iter()
            .filter_map(|role| config.roles.get(role))
            .filter(|role| role.server == *name)
            .collect();
        if jobs.is_empty() {
            continue;
        }
        let Some(left) = of(server, env).await else {
            continue;
        };
        found.notes.push(format!("{name}: {}", left.words()));
        if catalog.is_none() {
            catalog = Some(openrouter::Catalog::load(env, config, false).await.catalog);
        }
        let price = |role: &&RoleConfig| catalog.as_ref()?.facts(config, role).price;
        let usual: f64 = jobs.iter().filter_map(price).sum();
        if left.left < usual {
            found.warnings.push(format!(
                "{name}'s key has {}, and this plan's jobs there ({}) usually cost about {}: once it's \
                 gone, each of them fails",
                left.words(),
                jobs.len(),
                money(usual)
            ));
        }
    }
    found
}
