//! What OpenRouter publishes about models: their prices (`GET /models`) and the Artificial
//! Analysis Intelligence Index (`GET /benchmarks`), cached in the state dir for a day. Routing reads
//! a role's strength and the price of a typical job from here; `ork models` shows them.
//!
//! The index is a general score (0–100) for a model as its maker serves it: a prior, not a verdict.
//! A quantized local model isn't what was measured, and your own record (`ork stats`) is what
//! counts once there is enough of it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{OrkConfig, RoleConfig};
use crate::env::Env;
use crate::stats::Place;

/// OpenRouter's API. `ORK_OPENROUTER_URL` replaces it (tests point it at a fake server).
pub const DEFAULT_URL: &str = "https://openrouter.ai/api/v1";
/// A cached file older than this is fetched again.
const MAX_AGE_HOURS: i64 = 24;
const TIMEOUT: Duration = Duration::from_secs(5);
/// A typical job, from the v0.3 dogfood's jobs: most of the tokens are the context read back in
/// on every turn.
pub const TYPICAL_TOKENS_IN: f64 = 200_000.0;
pub const TYPICAL_TOKENS_OUT: f64 = 5_000.0;

/// `models.json`: what each model costs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prices {
    pub fetched_at: DateTime<Utc>,
    pub models: Vec<ModelPrice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelPrice {
    pub id: String,
    /// The dated id the benchmarks use (`qwen/qwen4-35b-a3b-20261203`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_slug: Option<String>,
    /// USD per token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<f64>,
}

/// `benchmarks.json`: the Intelligence Index per model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Benchmarks {
    pub fetched_at: DateTime<Utc>,
    /// When the source last updated it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    /// The attribution, shown wherever the scores are (OpenRouter's terms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation: Option<String>,
    pub models: Vec<Score>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub permaslug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intelligence: Option<f64>,
}

/// Both files, when there are any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Catalog {
    pub prices: Option<Prices>,
    pub benchmarks: Option<Benchmarks>,
}

/// What the catalog says about one role.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RoleFacts {
    /// The Intelligence Index of the model that stands for the role.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strength: Option<f64>,
    /// What a typical job costs on it, in USD; 0 on a local server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    /// The benchmark row it was matched to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub benchmark: Option<String>,
}

/// In dollars, without the discount for what the provider has seen before.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenPrice {
    pub read: f64,
    pub written: f64,
}

/// A catalog, and the warnings from fetching it (`openrouter_stale`).
#[derive(Debug, Default)]
pub struct Loaded {
    pub catalog: Catalog,
    pub warnings: Vec<String>,
}

impl Catalog {
    /// The cached files, fetched again when older than a day (or now, with `refresh`). Only when
    /// the config has a role on OpenRouter or a role with `benchmark`: anyone else never talks to
    /// OpenRouter. The benchmarks need a key; the prices don't. A failed fetch keeps the old file,
    /// with a warning.
    pub async fn load(env: &Env, config: &OrkConfig, refresh: bool) -> Loaded {
        let mut loaded = Loaded::default();
        if !wanted(config) {
            return loaded;
        }
        let base = base_url(env);
        let dir = crate::queue::state_dir(env).map(|d| d.join("openrouter").join("v1"));
        let key = key(env, config);
        let client = match reqwest::Client::builder().timeout(TIMEOUT).build() {
            Ok(client) => client,
            Err(err) => {
                loaded.warnings.push(format!("openrouter: {err}"));
                return loaded;
            }
        };

        loaded.catalog.prices = cached(
            dir.as_deref(),
            "models.json",
            refresh,
            |p: &Prices| p.fetched_at,
            || fetch_prices(&client, &base, key.as_deref()),
            &mut loaded.warnings,
        )
        .await;
        if key.is_some() {
            loaded.catalog.benchmarks = cached(
                dir.as_deref(),
                "benchmarks.json",
                refresh,
                |b: &Benchmarks| b.fetched_at,
                || fetch_benchmarks(&client, &base, key.as_deref().unwrap_or_default()),
                &mut loaded.warnings,
            )
            .await;
        } else {
            // Without a key, a file fetched earlier still counts.
            loaded.catalog.benchmarks = dir
                .as_deref()
                .and_then(|d| read(&d.join("benchmarks.json")));
        }
        loaded
    }

    /// The role's strength, the price of a typical job on it, and the benchmark row it matched.
    pub fn facts(&self, config: &OrkConfig, role: &RoleConfig) -> RoleFacts {
        let url = config
            .servers
            .get(&role.server)
            .map(|s| s.url.as_str())
            .unwrap_or_default();
        let local = Place::of_url(url) == Some(Place::Local);
        let on_openrouter = is_openrouter(url);
        let price = if local {
            Some(0.0)
        } else if on_openrouter {
            self.typical_price(&role.model)
        } else {
            None
        };
        // The model whose scores stand for the role: its own on OpenRouter, else `benchmark`.
        let id = role
            .benchmark
            .as_deref()
            .or(on_openrouter.then_some(role.model.as_str()));
        let benchmark = id.and_then(|id| self.permaslug(id));
        let strength = benchmark.as_deref().and_then(|slug| {
            self.benchmarks
                .as_ref()?
                .models
                .iter()
                .find(|s| s.permaslug == slug)?
                .intelligence
        });
        RoleFacts {
            strength,
            price,
            benchmark,
        }
    }

    /// What a typical job costs on the model `id` at its OpenRouter price.
    pub fn typical_price(&self, id: &str) -> Option<f64> {
        let model = self.price_entry(id)?;
        Some(TYPICAL_TOKENS_IN * model.prompt? + TYPICAL_TOKENS_OUT * model.completion?)
    }

    /// What a token costs on the model `id`, read and written.
    pub fn token_price(&self, id: &str) -> Option<TokenPrice> {
        let model = self.price_entry(id)?;
        Some(TokenPrice {
            read: model.prompt?,
            written: model.completion?,
        })
    }

    fn price_entry(&self, id: &str) -> Option<&ModelPrice> {
        let models = &self.prices.as_ref()?.models;
        let plain = without_variant(id);
        models
            .iter()
            .find(|m| m.id == id)
            .or_else(|| models.iter().find(|m| m.id == plain))
    }

    /// The benchmark row for the model `id`: through its `canonical_slug`, else the id itself,
    /// else the newest row named `id-<date>`.
    fn permaslug(&self, id: &str) -> Option<String> {
        let rows = &self.benchmarks.as_ref()?.models;
        let plain = without_variant(id);
        let canonical = self
            .price_entry(id)
            .and_then(|m| m.canonical_slug.as_deref());
        for candidate in [canonical, Some(id), Some(plain)].into_iter().flatten() {
            if let Some(row) = rows.iter().find(|r| r.permaslug == candidate) {
                return Some(row.permaslug.clone());
            }
        }
        let prefix = format!("{plain}-");
        rows.iter()
            .filter(|r| {
                r.permaslug
                    .strip_prefix(&prefix)
                    .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
            })
            .map(|r| r.permaslug.clone())
            .max()
    }
}

/// `qwen/qwen4-35b-a3b:free` → `qwen/qwen4-35b-a3b`.
fn without_variant(id: &str) -> &str {
    id.split_once(':').map_or(id, |(model, _)| model)
}

pub fn is_openrouter(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| {
            let host = url.host_str()?;
            // Not `evilopenrouter.ai`.
            Some(host == "openrouter.ai" || host.ends_with(".openrouter.ai"))
        })
        .unwrap_or(false)
}

/// Where OpenRouter's API is, without a `/` at the end.
pub fn base_url(env: &Env) -> String {
    env.get("ORK_OPENROUTER_URL")
        .filter(|url| !url.is_empty())
        .unwrap_or(DEFAULT_URL)
        .trim_end_matches('/')
        .to_string()
}

/// Whether anything in the config needs the catalog.
fn wanted(config: &OrkConfig) -> bool {
    config.roles.values().any(|role| {
        role.benchmark.is_some()
            || config
                .servers
                .get(&role.server)
                .is_some_and(|s| is_openrouter(&s.url))
    })
}

/// The key of the first OpenRouter server that has one set, else `OPENROUTER_API_KEY`.
fn key(env: &Env, config: &OrkConfig) -> Option<String> {
    config
        .servers
        .values()
        .filter(|s| is_openrouter(&s.url))
        .find_map(|s| crate::config::api_key(s, env))
        .or_else(|| {
            let key = env.get("OPENROUTER_API_KEY")?;
            (!key.is_empty()).then(|| key.to_string())
        })
}

/// A cached file, fetched again when it's missing, older than a day, or `refresh` asks; a failed
/// fetch keeps what was there, with a warning.
async fn cached<T, Fut>(
    dir: Option<&Path>,
    name: &str,
    refresh: bool,
    fetched_at: impl Fn(&T) -> DateTime<Utc>,
    fetch: impl FnOnce() -> Fut,
    warnings: &mut Vec<String>,
) -> Option<T>
where
    T: Serialize + DeserializeOwned,
    Fut: std::future::Future<Output = anyhow::Result<T>>,
{
    let path: Option<PathBuf> = dir.map(|d| d.join(name));
    let old: Option<T> = path.as_deref().and_then(read);
    let fresh = old.as_ref().is_some_and(|old| {
        Utc::now().signed_duration_since(fetched_at(old)) < chrono::Duration::hours(MAX_AGE_HOURS)
    });
    if fresh && !refresh {
        return old;
    }
    match fetch().await {
        Ok(new) => {
            if let Some(path) = &path
                && let Err(err) = write(path, &new)
            {
                warnings.push(format!(
                    "openrouter: couldn't save {}: {err:#}",
                    path.display()
                ));
            }
            Some(new)
        }
        Err(err) => {
            warnings.push(format!(
                "couldn't fetch OpenRouter's {name}{}: {err:#}",
                if old.is_some() {
                    " (using the older copy)"
                } else {
                    ""
                }
            ));
            old
        }
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn write<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // Written next to it, then renamed: a reader never sees half a file.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(value)?)?;
    crate::jobs::replace(&tmp, path)?;
    Ok(())
}

async fn get(client: &reqwest::Client, url: &str, key: Option<&str>) -> anyhow::Result<Value> {
    let mut request = client.get(url);
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let response = request.send().await?;
    let status = response.status();
    let text = response.text().await?;
    if !status.is_success() {
        let short: String = text.chars().take(200).collect();
        bail!("{status}: {short}");
    }
    Ok(serde_json::from_str(&text)?)
}

async fn fetch_prices(
    client: &reqwest::Client,
    base: &str,
    key: Option<&str>,
) -> anyhow::Result<Prices> {
    let body = get(client, &format!("{base}/models"), key).await?;
    let per_token = |v: &Value| -> Option<f64> {
        let n = match v {
            Value::String(s) => s.parse().ok()?,
            Value::Number(n) => n.as_f64()?,
            _ => return None,
        };
        (n >= 0.0).then_some(n)
    };
    let models = body["data"]
        .as_array()
        .context("no `data` list in /models")?
        .iter()
        .filter_map(|m| {
            Some(ModelPrice {
                id: m["id"].as_str()?.to_string(),
                canonical_slug: m["canonical_slug"].as_str().map(str::to_string),
                prompt: per_token(&m["pricing"]["prompt"]),
                completion: per_token(&m["pricing"]["completion"]),
            })
        })
        .collect();
    Ok(Prices {
        fetched_at: Utc::now(),
        models,
    })
}

async fn fetch_benchmarks(
    client: &reqwest::Client,
    base: &str,
    key: &str,
) -> anyhow::Result<Benchmarks> {
    let url = format!("{base}/benchmarks?source=artificial-analysis&task_type=intelligence");
    let body = get(client, &url, Some(key)).await?;
    let models = body["data"]
        .as_array()
        .context("no `data` list in /benchmarks")?
        .iter()
        .filter_map(|row| {
            Some(Score {
                permaslug: row["model_permaslug"].as_str()?.to_string(),
                intelligence: row["intelligence_index"].as_f64(),
            })
        })
        .collect();
    Ok(Benchmarks {
        fetched_at: Utc::now(),
        as_of: body["meta"]["as_of"].as_str().map(str::to_string),
        citation: body["meta"]["citation"].as_str().map(str::to_string),
        models,
    })
}
