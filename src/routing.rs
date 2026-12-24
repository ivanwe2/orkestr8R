//! Routing (v0.4): which role an order goes to when it names none, or names `auto`.
//!
//! **The rule**, fixed and readable like the escalation ladder: of the roles in `routing.pool`,
//! the cheapest one that is up and free. A local server is free of charge, so a local model comes
//! first; when it's busy or off, the next one by price, its cloud twin. Ties go to the stronger
//! model (the Intelligence Index, `openrouter`), then to the pool's order. When every role that is
//! up is busy, the order queues on the cheapest of them. Price before strength: a cheap model that
//! isn't enough fails, and the ladder (`escalate`) climbs from there.
//!
//! Each role is asked two things:
//!
//! - **Up.** A cloud role is up when its key is set: probing a provider on every order would only
//!   add a second to each. A local server is up when it answers `GET /models` within 2 seconds and
//!   lists the role's model (llama-swap lists every model it can load). One probe per server.
//! - **Free.** A server with no limit is always free. One with a limit is free when a slot can be
//!   locked now and nobody is ahead: no waiting ticket, no claim (see `queue`).

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{OrkConfig, ServerConfig};
use crate::env::Env;
use crate::openrouter::Catalog;
use crate::queue::{self, Free, Queue};
use crate::stats::{GroupBy, Place, Scoreboard, money};

/// The role name that asks for routing; an order with no role asks for it too.
pub const AUTO: &str = "auto";

/// Whether an order's role asks ork to pick: none, or `auto`.
pub fn wants_routing(role: Option<&str>) -> bool {
    role.is_none_or(|role| role == AUTO)
}

/// A role routing passed over, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    pub role: String,
    pub why: String,
}

/// Where an order goes, and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Routed {
    pub role: String,
    pub reason: String,
    pub skipped: Vec<Skipped>,
}

/// One role in the pool, as routing saw it (`ork route` shows them all).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Seen {
    pub role: String,
    pub up: bool,
    pub detail: String,
    /// `None`: its server has no limit, so it's always free.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Free>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strength: Option<f64>,
    /// Why it wasn't picked; `None` for the pick.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// Its own record on the order's kind (`3/12 passed on test`); `None` without a kind or
    /// without finished jobs of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// Its server is drained: treated as not up, and never picked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drained: bool,
}

impl Seen {
    fn free(&self) -> bool {
        self.up && self.queue.is_none_or(|q| q.free)
    }
}

/// What routing decided, with what it saw.
#[derive(Debug, Clone, Default)]
pub struct Decision {
    /// `None` when no role in the pool is up: `error` says so.
    pub pick: Option<Routed>,
    pub error: Option<String>,
    pub roles: Vec<Seen>,
    /// Things people should know: a warning code and its message (fetching the benchmarks and
    /// prices, `openrouter_stale`; a record ignored, `routing_record_ignored`).
    pub warnings: Vec<(&'static str, String)>,
}

/// Picks a role from `routing.pool` for an order of `kind` (T04 uses it). Asks each role's
/// server whether it's up (local ones only), reads its queue, and the day's prices and strengths.
/// `records` are the finished jobs (`known_records`): a role's own record on `kind` can rule it
/// out.
pub async fn decide(
    config: &OrkConfig,
    env: &Env,
    kind: Option<&str>,
    records: &[crate::stats::JobRecord],
) -> Decision {
    decide_within(config, env, kind, records, None).await
}

/// As [`decide`], but a role whose known price per job is above `max_cost` is skipped too.
pub async fn decide_within(
    config: &OrkConfig,
    env: &Env,
    kind: Option<&str>,
    records: &[crate::stats::JobRecord],
    max_cost: Option<f64>,
) -> Decision {
    let pool = &config.routing.pool;
    let catalog = Catalog::load(env, config, false).await;
    let state_dir = queue::state_dir(env);
    // Nobody asks a drained server anything: someone wants it for themselves.
    let asked: Vec<String> = pool
        .iter()
        .filter(|role| !crate::drain::role_drained(config, env, role))
        .cloned()
        .collect();
    let up = probe_all(config, &asked, env).await;
    let mut roles: Vec<Seen> = pool
        .iter()
        .map(|name| {
            let facts = config
                .roles
                .get(name)
                .map(|role| catalog.catalog.facts(config, role))
                .unwrap_or_default();
            let drained = state_dir.as_deref().is_some_and(|dir| {
                crate::drain::server_of(config, name)
                    .is_some_and(|(_, server)| crate::drain::is_drained(dir, &server.url))
            });
            let up = if drained {
                Up::no("drained")
            } else {
                up.get(name)
                    .cloned()
                    .unwrap_or_else(|| Up::no("not probed"))
            };
            Seen {
                role: name.clone(),
                queue: if up.up { free(config, name, env) } else { None },
                up: up.up,
                detail: up.detail,
                price: facts.price,
                strength: facts.strength,
                skipped: None,
                record: None,
                drained,
            }
        })
        .collect();

    // Over the order's budget: a role whose known price per job is above `max_cost` is skipped.
    let over_cost: Vec<bool> = roles
        .iter()
        .map(|seen| max_cost.is_some_and(|c| seen.price.is_some_and(|p| p > c)))
        .collect();

    // Your own record (T04): a role that keeps failing this kind of order is skipped for it.
    let mut ruled_out: Vec<bool> = vec![false; roles.len()];
    let mut warnings: Vec<(&'static str, String)> = catalog
        .warnings
        .into_iter()
        .map(|w| ("openrouter_stale", w))
        .collect();
    if let Some(kind) = kind {
        let board = Scoreboard::from_jobs(records, GroupBy::Role, Some(kind));
        for (i, seen) in roles.iter_mut().enumerate() {
            let Some(row) = board
                .rows
                .iter()
                .find(|row| row.key == seen.role && row.kind.as_deref() == Some(kind))
            else {
                continue;
            };
            seen.record = Some(format!(
                "{}/{} passed on {kind}",
                (row.passed.unwrap_or(1.0) * row.n as f64).round() as u32,
                row.n
            ));
            if row.n >= config.routing.min_jobs
                && row.passed.unwrap_or(1.0) < config.routing.min_pass_rate
            {
                ruled_out[i] = true;
            }
        }
        // Skipping them all would leave nothing: the record is ignored, and said so.
        let any_within = roles.iter().enumerate().any(|(i, s)| s.up && !over_cost[i]);
        let any_left = roles
            .iter()
            .enumerate()
            .any(|(i, s)| s.up && !over_cost[i] && !ruled_out[i]);
        if any_within && !any_left {
            ruled_out.fill(false);
            warnings.push((
                "routing_record_ignored",
                format!("every role that is up has a poor record on {kind}; picked by price"),
            ));
        }
    }

    // The order of preference: price (unknown last), then strength (unknown last), then the pool.
    let mut order: Vec<usize> = (0..roles.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&roles[a], &roles[b]);
        let price = |s: &Seen| s.price.unwrap_or(f64::INFINITY);
        let strength = |s: &Seen| s.strength.unwrap_or(f64::NEG_INFINITY);
        price(a)
            .total_cmp(&price(b))
            .then(strength(b).total_cmp(&strength(a)))
    });
    let picked = order
        .iter()
        .copied()
        .filter(|&i| !ruled_out[i] && !over_cost[i])
        .find(|&i| roles[i].free())
        .map(|i| (i, true))
        .or_else(|| {
            order
                .iter()
                .copied()
                .filter(|&i| !ruled_out[i] && !over_cost[i])
                .find(|&i| roles[i].up)
                .map(|i| (i, false))
        });

    let Some((pick, free)) = picked else {
        let why: Vec<String> = roles
            .iter()
            .map(|s| format!("{} ({})", s.role, s.detail))
            .collect();
        let error = match max_cost {
            Some(c) if roles.iter().any(|s| s.up) => format!(
                "no role in routing.pool is up within max_cost ({}): {}",
                money(c),
                why.join(", ")
            ),
            _ => format!("no role in routing.pool is up: {}", why.join(", ")),
        };
        return Decision {
            pick: None,
            error: Some(error),
            roles,
            warnings,
        };
    };

    let chosen = roles[pick].clone();
    for (i, seen) in roles.iter_mut().enumerate() {
        if i == pick {
            continue;
        }
        seen.skipped = Some(if !seen.up {
            format!("not up ({})", seen.detail)
        } else if over_cost[i] {
            format!("over max_cost ({})", money(seen.price.unwrap_or_default()))
        } else if ruled_out[i] {
            format!("record: {}", seen.record.as_deref().unwrap_or_default())
        } else if let Some(q) = seen.queue.filter(|q| !q.free) {
            format!("busy ({} running, {} waiting)", q.running, q.waiting)
        } else if seen.price.unwrap_or(f64::INFINITY) > chosen.price.unwrap_or(f64::INFINITY) {
            "pricier".to_string()
        } else if seen.strength.unwrap_or(f64::NEG_INFINITY)
            < chosen.strength.unwrap_or(f64::NEG_INFINITY)
        {
            "weaker".to_string()
        } else {
            "later in the pool".to_string()
        });
    }
    let price = match chosen.price {
        Some(0.0) => "no charge".to_string(),
        Some(p) => format!("~{} a job", money(p)),
        None => "price unknown".to_string(),
    };
    let strength = chosen
        .strength
        .map(|s| format!(", strength {s:.0}"))
        .unwrap_or_default();
    let reason = if free {
        format!("the cheapest free role ({price}{strength})")
    } else {
        format!("every role that is up is busy: it waits for the cheapest ({price}{strength})")
    };
    let skipped = roles
        .iter()
        .filter_map(|s| {
            Some(Skipped {
                role: s.role.clone(),
                why: s.skipped.clone()?,
            })
        })
        .collect();
    Decision {
        pick: Some(Routed {
            role: chosen.role,
            reason,
            skipped,
        }),
        error: None,
        roles,
        warnings,
    }
}

/// Where a failed job of `failed` climbs when its role has no `escalate_to` (v0.4 T05): the
/// cheapest role in the pool that is up and stronger than `failed` by the Intelligence Index, ties
/// to the stronger, then the pool's order. A step in strength, not the next name in a list: a local
/// model and its cloud twin score the same, so the twin isn't a rung. Free doesn't matter: a climb
/// waits for its slot if it has to. `None` when `failed` has no strength or nothing stronger is
/// up. Returns the role and the two strengths.
pub async fn climb_target(
    config: &OrkConfig,
    env: &Env,
    failed: &str,
) -> Option<(String, f64, f64)> {
    let catalog = Catalog::load(env, config, false).await.catalog;
    let strength = |name: &str| {
        config
            .roles
            .get(name)
            .and_then(|role| catalog.facts(config, role).strength)
    };
    let from = strength(failed)?;
    let stronger: Vec<String> = config
        .routing
        .pool
        .iter()
        .filter(|name| strength(name).is_some_and(|s| s > from))
        .cloned()
        .collect();
    let up = probe_all(config, &stronger, env).await;
    let price = |name: &str| {
        config
            .roles
            .get(name)
            .and_then(|role| catalog.facts(config, role).price)
            .unwrap_or(f64::INFINITY)
    };
    // `stronger` is in pool order, and the sort is stable: ties keep it.
    let mut candidates: Vec<&String> = stronger.iter().filter(|name| up[*name].up).collect();
    candidates.sort_by(|a, b| {
        price(a).total_cmp(&price(b)).then(
            strength(b)
                .unwrap_or(0.0)
                .total_cmp(&strength(a).unwrap_or(0.0)),
        )
    });
    let to = candidates.first()?;
    Some(((*to).clone(), from, strength(to)?))
}

/// The finished jobs of `repo` (when given) and of every repo that has run a job on this machine
/// (`jobs::known_repos`), each repo once: what [`decide`] judges the roles by. A repo that can't
/// be read is skipped, not an error.
///
/// Only jobs ork made count: a repo whose git tracks files under `.ork/` could ship job records
/// (fake failures to rule out your local model and send your orders to a paid one), so such a
/// repo's records are skipped. `.ork/` is only excluded from git's untracked files; a commit can
/// still carry it.
pub async fn known_records(
    env: &Env,
    repo: Option<&std::path::Path>,
) -> Vec<crate::stats::JobRecord> {
    let mut repos: Vec<std::path::PathBuf> = Vec::new();
    if let Some(repo) = repo.filter(|repo| repo.is_dir()) {
        repos.push(repo.to_path_buf());
    }
    if let Some(state_dir) = queue::state_dir(env) {
        for repo in crate::jobs::known_repos(&state_dir) {
            if repo.is_dir() && !repos.iter().any(|r| r == &repo) {
                repos.push(repo);
            }
        }
    }
    let mut records = Vec::new();
    for repo in &repos {
        if ships_ork_files(env, repo).await {
            continue; // not trusted
        }
        let store = crate::jobs::JobStore::new(repo);
        let Ok(jobs) = store.list() else {
            continue;
        };
        for job in jobs {
            records.push(crate::stats::JobRecord {
                order: store.load_order(&job.id).ok(),
                report: store.load_report(&job.id).ok().flatten(),
                state: job,
            });
        }
    }
    records
}

/// Whether git tracks something in `repo`'s `.ork/` (`Git::shipped_ork_file`), or can't say: its job
/// records could have come with a commit.
pub async fn ships_ork_files(env: &Env, repo: &std::path::Path) -> bool {
    let git = crate::git::Git::new(crate::process::ProcessRunner::new(env.clone()));
    !matches!(git.shipped_ork_file(repo).await, Ok(None))
}

/// Marks the role's server as taken by job `id` until its worker holds the claim (`queue`).
/// Nothing to do for a server with no limit.
pub fn claim(
    config: &OrkConfig,
    role: &str,
    env: &Env,
    repo: &std::path::Path,
    id: &str,
) -> anyhow::Result<()> {
    let Some(server) = config
        .roles
        .get(role)
        .and_then(|r| config.servers.get(&r.server))
    else {
        return Ok(());
    };
    if queue::limit(server).is_none() {
        return Ok(());
    }
    let Some(state_dir) = queue::state_dir(env) else {
        return Ok(());
    };
    Queue::new(&state_dir, &server.url).claim(&queue::claim_name(repo, id))
}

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
        let has_key = crate::config::api_key(server, env).is_some();
        let missing = match server.key_env.as_deref() {
            _ if has_key => None,
            Some(var) => Some(format!("{var} isn't set")),
            None => crate::openrouter::is_openrouter(&server.url)
                .then(|| format!("no key (ork key set {})", role.server)),
        };
        if let Some(missing) = missing {
            out.insert(name.clone(), Up::no(missing));
            continue;
        }
        if Place::of_url(&server.url) != Some(Place::Local) {
            let detail = if has_key { "cloud, key set" } else { "cloud" };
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
    if let Some(key) = crate::config::api_key(server, env) {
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
