//! `ork models`: which model does each role, on which server, how strong and what a job costs;
//! `--test` sends each a tiny request.

use clap::Args;
use serde::Serialize;
use serde_json::json;

use crate::cli::commands::load_config;
use crate::cli::{CliContext, CommandResult};
use crate::config::KeySource;
use crate::events::OrkEvent;
use crate::model::{ChatRequest, ModelClient, WireMessage};
use crate::openrouter::{Catalog, RoleFacts};

#[derive(Debug, Args)]
pub struct ModelsArgs {
    /// Send each role's model a tiny request and report the speed
    #[arg(long)]
    pub test: bool,
    /// Fetch the benchmarks and prices from OpenRouter now, not from the day's cache
    #[arg(long)]
    pub refresh: bool,
}

#[derive(Debug, Serialize)]
struct RoleLine {
    role: String,
    /// The role an order runs on when it names none.
    default: bool,
    server: String,
    url: String,
    model: String,
    key_set: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<bool>,
    /// Its strength (the Intelligence Index), the price of a typical job, the benchmark row.
    #[serde(flatten)]
    facts: RoleFacts,
    #[serde(skip_serializing_if = "Option::is_none")]
    test: Option<TestResult>,
}

#[derive(Debug, Serialize)]
struct TestResult {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens_in: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens_out: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens_per_second: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub async fn run(ctx: &CliContext, args: ModelsArgs) -> anyhow::Result<CommandResult> {
    let loaded = load_config(ctx)?;
    let config = &loaded.config;
    let catalog = Catalog::load(&ctx.env, config, args.refresh).await;
    for message in catalog.warnings {
        ctx.emit(OrkEvent::Warning {
            code: "openrouter_stale".into(),
            message,
        });
    }
    let catalog = catalog.catalog;
    let strengths = catalog.benchmarks.is_some();
    let mut lines = Vec::new();

    for name in config.roles.keys() {
        let (mut client, role) = ModelClient::for_role(config, name, &ctx.env)?;
        client.retry_delays.clear();
        // Someone wants that server for themselves: it isn't asked anything.
        let drained = crate::drain::role_drained(config, &ctx.env, name);
        let test = if args.test && !drained {
            Some(test_role(&client, role.temperature).await)
        } else {
            None
        };

        let key = match crate::config::key_source(&config.servers[&role.server], &ctx.env)? {
            KeySource::Unset(var) if crate::user_env::user_has_var(&var) => {
                format!("key: {var} (NOT set here, but set for your user: open a new terminal)")
            }
            source => source.words(),
        };
        let default = name == crate::orders::DEFAULT_ROLE;
        let mut human = format!(
            "{name}{}  {}  {}  {}  {key}",
            if default { " (default)" } else { "" },
            role.server,
            client.base_url(),
            role.model
        );
        match role.thinking {
            Some(true) => human += "  thinking on",
            Some(false) => human += "  thinking off",
            None => {}
        }
        if drained {
            human += "  drained";
        }
        let facts = catalog.facts(config, role);
        if strengths {
            match facts.strength {
                Some(strength) => human += &format!("  strength {strength:.0}"),
                None => human += "  strength -",
            }
        }
        if let Some(price) = facts.price {
            human += &if price == 0.0 {
                "  free".to_string()
            } else {
                format!("  ~{}/job", crate::stats::money(price))
            };
        }
        match &test {
            Some(TestResult {
                ok: true,
                seconds: Some(s),
                tokens_in: Some(i),
                tokens_out: Some(o),
                tokens_per_second,
                ..
            }) => {
                human += &format!("  ok {s:.1}s {i}→{o} tok");
                if let Some(tps) = tokens_per_second {
                    human += &format!(" {tps:.0} t/s");
                }
            }
            Some(TestResult {
                error: Some(error), ..
            }) => human += &format!("  failed: {error}"),
            _ => {}
        }
        ctx.say(&human);
        if strengths && facts.strength.is_none() && role.benchmark.is_none() {
            ctx.note(&format!(
                "  set roles.{name}.benchmark to an OpenRouter model id for its strength"
            ));
        }

        lines.push(RoleLine {
            role: name.clone(),
            default,
            server: role.server.clone(),
            url: client.base_url().to_string(),
            model: role.model.clone(),
            key_set: client.has_key(),
            thinking: role.thinking,
            facts,
            test,
        });
    }

    let failed = lines
        .iter()
        .filter(|line| line.test.as_ref().is_some_and(|t| !t.ok))
        .count();
    // The servers, how many jobs each runs at once (the rest wait their turn), what its key has left.
    let left = crate::key_left::by_server(config, &ctx.env).await;
    let mut servers = Vec::new();
    for (name, server) in &config.servers {
        let place = crate::stats::Place::of_url(&server.url).map(|p| p.as_str());
        let max = crate::queue::limit(server);
        let default = server.max_concurrent.is_none();
        let drained = crate::queue::state_dir(&ctx.env)
            .is_some_and(|dir| crate::drain::is_drained(&dir, &server.url));
        ctx.say(&format!(
            "server {name}  {}  {}  {}{}{}{}",
            server.url,
            place.unwrap_or("?"),
            max.map_or("no limit".to_string(), |m| format!("max {m}")),
            if default { " (default)" } else { "" },
            match drained {
                true => format!("  drained: ork drain {name} --off uses it again"),
                false => String::new(),
            },
            left.get(name)
                .map(|left| format!("  {}", left.words()))
                .unwrap_or_default()
        ));
        servers.push(json!({
            "name": name,
            "url": server.url,
            "place": place,
            "max_concurrent": max,
            "default": default,
            "drained": drained,
            "left": left.get(name),
        }));
    }
    // The scores' source, as OpenRouter's terms ask.
    let benchmarks = catalog.benchmarks.as_ref().map(|b| {
        ctx.say(&format!(
            "strength: the Intelligence Index{}. {}",
            b.as_of
                .as_deref()
                .map(|d| format!(" as of {}", d.get(..10).unwrap_or(d)))
                .unwrap_or_default(),
            b.citation.as_deref().unwrap_or("Source: OpenRouter.")
        ));
        json!({ "as_of": b.as_of, "citation": b.citation, "fetched_at": b.fetched_at })
    });
    if catalog.prices.is_some() {
        ctx.say(&format!(
            "~/job: a typical job ({}k tokens in, {}k out) at the OpenRouter price",
            crate::openrouter::TYPICAL_TOKENS_IN / 1000.0,
            crate::openrouter::TYPICAL_TOKENS_OUT / 1000.0
        ));
    }
    let data = json!({ "roles": lines, "servers": servers, "benchmarks": benchmarks });
    Ok(if failed == 0 {
        CommandResult::ok_with(data)
    } else {
        CommandResult::error(format!("{failed} role(s) failed the test")).with_data(data)
    })
}

async fn test_role(client: &ModelClient, temperature: f64) -> TestResult {
    let request = ChatRequest {
        messages: vec![WireMessage::user("Reply with OK.")],
        tools: vec![],
        think_less: false,
        temperature,
        max_tokens: 256,
    };
    match client.chat(&request).await {
        Ok(reply) => TestResult {
            ok: true,
            seconds: Some(reply.seconds),
            tokens_in: Some(reply.tokens_in),
            tokens_out: Some(reply.tokens_out),
            tokens_per_second: reply.tokens_per_second,
            error: None,
        },
        Err(err) => TestResult {
            ok: false,
            seconds: None,
            tokens_in: None,
            tokens_out: None,
            tokens_per_second: None,
            error: Some(format!("{err:#}")),
        },
    }
}
