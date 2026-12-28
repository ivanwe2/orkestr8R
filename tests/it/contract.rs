//! What stays until 2.0 (docs/cli.md says it for people), held by examples in tests/it/contract/:
//! what's in them has to be there tomorrow, with the same name and type. Something new passes.
//!
//! - **Written by hand:** an order, a plan, a report, an `ork.json` and one of each event, with every field
//!   they have. ork reads each and writes it again: what was there must still be there.
//! - **Recorded:** the commands with their options, what each command's `result` looks like, the MCP tools,
//!   the words that stand for something (`failed_checks`, `held`), and what ork makes of what's left out.
//!   After adding something: `ORK_CONTRACT=record cargo test --all-features --test it contract::`, and read
//!   the diff: a line that's gone or changed is a broken promise.
//! - **Left behind:** fixtures/v0.9 is a repo as the released v0.9.0 left it, with its `.ork/`. Whoever
//!   updates in the middle of their work can go on.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use clap::Command;
use orkestr8r::cli::{self, exit};
use orkestr8r::config;
use orkestr8r::events::OrkEvent;
use orkestr8r::orders::{Order, Report};
use orkestr8r::plan_file::{Format, PlanFile};
use orkestr8r::plans::Plan;
use serde::de::{DeserializeOwned, Visitor};
use serde_json::{Map, Value, json};

use crate::background::wait_until;
use crate::drain_move::{at_work, finishes, writes_then_hangs};
use crate::drain_start::{run_args, two_servers};
use crate::plans::{order, plan_workspace, writes};
use crate::support::cli::{run_cli, run_cli_stdin};
use crate::support::fake_server::Script;
use crate::support::workspace::{Workspace, json_lines};

fn file(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/it/contract");
    dir.join(name)
}

fn read(name: &str) -> Value {
    let path = file(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Compares `now` with what's recorded in `name`, or records it (`ORK_CONTRACT=record`). With `all`, something
/// new has to be recorded too; not in a result, which may say more on one computer than on another.
fn hold(name: &str, now: &Value, all: bool) {
    if std::env::var("ORK_CONTRACT").is_ok_and(|v| v == "record") {
        // By name, so that recording again only shows what's different.
        let mut now = now.clone();
        now.sort_all_objects();
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(file(name), text).unwrap();
        return;
    }
    let mut broken = Vec::new();
    compare(&read(name), now, "", &mut broken);
    assert!(
        broken.is_empty(),
        "{name}: this was promised:\n{}",
        broken.join("\n")
    );
    if !all {
        return;
    }
    let mut new = Vec::new();
    compare(now, &read(name), "", &mut new);
    let how = "ORK_CONTRACT=record cargo test --all-features --test it contract::";
    assert!(
        new.is_empty(),
        "{name}: new, so promise it too ({how}):\n{}",
        new.join("\n")
    );
}

/// Everything in `before` that isn't in `after`, or is something else there.
fn compare(before: &Value, after: &Value, at: &str, broken: &mut Vec<String>) {
    match (before, after) {
        (Value::Object(before), Value::Object(after)) => {
            for (key, value) in before {
                let at = format!("{at}/{key}");
                match after.get(key) {
                    Some(now) => compare(value, now, &at, broken),
                    None => broken.push(format!("{at}: gone")),
                }
            }
        }
        (Value::Array(before), Value::Array(after)) if before.len() == after.len() => {
            for (i, (value, now)) in before.iter().zip(after).enumerate() {
                compare(value, now, &format!("{at}/{i}"), broken);
            }
        }
        (before, after) if before == after || loosened(before, after) => {}
        _ => broken.push(format!("{at}: {before} before, {after} now")),
    }
}

/// The same number written otherwise (5 and 5.0), or something that had to be given and may be left out now.
fn loosened(before: &Value, after: &Value) -> bool {
    if let (Some(before), Some(after)) = (before.as_f64(), after.as_f64()) {
        return before == after;
    }
    let (Some(before), Some(after)) = (before.as_str(), after.as_str()) else {
        return false;
    };
    before.strip_suffix(", required") == Some(after) || (before, after) == ("required", "optional")
}

/// A value without its content: the names of its fields and their types. A list is what its elements have
/// between them, so a field that only a held order has is there too.
fn shape(value: &Value) -> Value {
    match value {
        Value::Null => json!("null"),
        Value::Bool(_) => json!("bool"),
        Value::Number(_) => json!("number"),
        Value::String(_) => json!("string"),
        Value::Array(items) => {
            let all = items.iter().map(shape).reduce(together);
            Value::Array(all.into_iter().collect())
        }
        Value::Object(fields) => {
            let fields = fields.iter();
            Value::Object(fields.map(|(k, v)| (k.clone(), shape(v))).collect())
        }
    }
}

fn together(a: Value, b: Value) -> Value {
    match (a, b) {
        (Value::Object(mut a), Value::Object(b)) => {
            for (name, b) in b {
                let both = match a.remove(&name) {
                    Some(a) => together(a, b),
                    None => b,
                };
                a.insert(name, both);
            }
            Value::Object(a)
        }
        (Value::Array(a), Value::Array(b)) => {
            let all = a.into_iter().chain(b).reduce(together);
            Value::Array(all.into_iter().collect())
        }
        (Value::String(a), Value::String(b)) => {
            let types: BTreeSet<&str> = a.split(" or ").chain(b.split(" or ")).collect();
            json!(types.into_iter().collect::<Vec<_>>().join(" or "))
        }
        // An object in one element and null in another: what's in it counts.
        (a, Value::String(_)) => a,
        (_, b) => b,
    }
}

// --- written by hand ----------------------------------------------------------------------------

/// The names of `T`'s fields, as serde knows them: a deserializer that's only asked for them.
fn fields_of<T: DeserializeOwned>() -> BTreeSet<&'static str> {
    struct Ask<'a>(&'a mut &'static [&'static str]);
    impl<'de> serde::Deserializer<'de> for Ask<'_> {
        type Error = serde::de::value::Error;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(serde::de::Error::custom("not a struct"))
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Self::Error> {
            *self.0 = fields;
            Err(serde::de::Error::custom("that's all"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option
            unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }
    let mut fields: &'static [&'static str] = &[];
    let _ = T::deserialize(Ask(&mut fields));
    fields.iter().copied().collect()
}

/// The example has every field of `T`, but for `without` (old names, and ork's own).
fn complete<T: DeserializeOwned>(what: &str, example: &Value, without: &[&str]) {
    let fields = fields_of::<T>();
    assert!(!fields.is_empty(), "{what}: not a struct");
    let example = example
        .as_object()
        .unwrap_or_else(|| panic!("{what}: not an object"));
    let missing: Vec<_> = fields
        .iter()
        .filter(|field| !example.contains_key(**field) && !without.contains(field))
        .collect();
    assert!(
        missing.is_empty(),
        "{what}: new, so promise it too: {missing:?}"
    );
}

/// Reads the example as a `T` and writes it again: nothing of it may get lost.
fn survives<T: DeserializeOwned + serde::Serialize>(what: &str, example: &Value) {
    let read: T = serde_json::from_value(example.clone())
        .unwrap_or_else(|e| panic!("{what}: ork can't read what was promised: {e}"));
    let mut broken = Vec::new();
    compare(
        example,
        &serde_json::to_value(&read).unwrap(),
        "",
        &mut broken,
    );
    assert!(
        broken.is_empty(),
        "{what}: this was promised:\n{}",
        broken.join("\n")
    );
}

#[test]
fn an_order_keeps_its_fields() {
    let example = read("order.json");
    survives::<Order>("order.json", &example);
    // ork's own, for the jobs that draft, look for places and review: not for an order someone writes. And an old name.
    let own = [
        "answer",
        "draft",
        "critic",
        "critic_role",
        "continues",
        "max_tokens",
    ];
    complete::<Order>("order.json", &example, &own);
}

#[test]
fn a_plan_keeps_its_fields() {
    let example = read("plan.json");
    survives::<Plan>("plan.json", &example);
    complete::<Plan>("plan.json", &example, &["recover"]);
}

/// Names that changed before 1.0: what someone wrote with them means the same until 2.0, also beside today's.
#[test]
fn old_names_are_still_read() {
    let order: Order = serde_json::from_value(json!({ "goal": "g", "max_tokens": 7 })).unwrap();
    assert_eq!(order.max_total_tokens, Some(7));

    let plan = r#"{ "recover": 2, "defaults": { "max_tokens": 7 }, "orders": [
        { "id": "a", "goal": "g" }, { "id": "b", "goal": "g", "max_tokens": 8 },
        { "id": "c", "goal": "g", "max_total_tokens": 9 } ] }"#;
    let plan = PlanFile::parse(plan, Format::Json).unwrap().plan().unwrap();
    assert_eq!(plan.auto_retries, 2);
    let budgets: Vec<_> = plan
        .orders
        .iter()
        .map(|o| o.order.max_total_tokens)
        .collect();
    assert_eq!(budgets, [Some(7), Some(8), Some(9)]);
    // As ork itself wrote it down for a plan that was at work.
    let left: Plan = serde_json::from_value(json!({
        "recover": 1, "orders": [{ "id": "a", "goal": "g", "max_tokens": 7 }],
    }))
    .unwrap();
    assert_eq!(
        (left.auto_retries, left.orders[0].order.max_total_tokens),
        (1, Some(7))
    );

    // Your file has the old name, the repo's today's, or the other way round.
    let dir = tempfile::tempdir().unwrap();
    let (repo, home) = (dir.path().join("repo"), dir.path().join("home"));
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let env = orkestr8r::env::Env::default().with("APPDATA", home.display().to_string());
    let env = env.with("XDG_CONFIG_HOME", home.display().to_string());
    let own = config::user_path(&env).unwrap();
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    for (yours, theirs) in [
        ("max_tokens", "max_total_tokens"),
        ("max_total_tokens", "max_tokens"),
    ] {
        std::fs::write(&own, json!({ "defaults": { yours: 9 } }).to_string()).unwrap();
        std::fs::write(
            repo.join("ork.json"),
            json!({ "defaults": { theirs: 5 } }).to_string(),
        )
        .unwrap();
        let loaded = config::load(&repo, &env).unwrap();
        assert_eq!(loaded.config.defaults.max_total_tokens, Some(5));
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }
}

#[test]
fn a_report_keeps_its_fields() {
    let example = read("report.json");
    survives::<Report>("report.json", &example);
    complete::<Report>("report.json", &example, &[]);
    use orkestr8r::{critic, draft, orders, places, prove, review, verify};
    complete::<orders::FileChange>("files_changed", &example["files_changed"][0], &[]);
    complete::<orders::CheckResult>("checks", &example["checks"][0], &[]);
    complete::<orders::TokenCount>("tokens", &example["tokens"], &[]);
    complete::<verify::Verification>("verification", &example["verification"], &[]);
    complete::<draft::Draft>("draft", &example["draft"], &[]);
    complete::<draft::Checked>("draft/checked", &example["draft"]["checked"], &[]);
    complete::<critic::DraftFinding>("criticism", &example["criticism"][0], &[]);
    complete::<places::Place>("places", &example["places"][0], &[]);
    complete::<review::Finding>("findings", &example["findings"][0], &[]);
    complete::<review::Review>("review", &example["review"], &[]);
    complete::<prove::Proof>("proof", &example["proof"], &[]);
}

#[test]
fn every_event_keeps_its_fields() {
    let examples = read("events.json");
    let mut seen = BTreeSet::new();
    for example in examples.as_array().unwrap() {
        let name = example["event"].as_str().unwrap();
        survives::<OrkEvent>(name, example);
        seen.insert(name.to_string());
    }
    // serde names them all when it's given one that doesn't exist.
    let all = serde_json::from_value::<OrkEvent>(json!({ "event": "?" })).unwrap_err();
    let all = all.to_string();
    let new: Vec<&str> = all
        .split('`')
        .skip(3)
        .step_by(2)
        .filter(|n| !seen.contains(*n))
        .collect();
    assert!(all.contains("expected one of"), "{all}");
    assert!(
        new.is_empty(),
        "events.json: new, so promise it too: {new:?}"
    );
}

#[test]
fn ork_json_keeps_its_keys() {
    let example = read("ork.json");
    let dir = tempfile::tempdir().unwrap();
    let env =
        orkestr8r::env::Env::default().with("ORK_CONFIG", file("ork.json").display().to_string());
    let loaded = config::load(dir.path(), &env).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    assert_eq!(loaded.config.validate(), Vec::<String>::new());
    survives::<config::OrkConfig>("ork.json", &example);

    complete::<config::OrkConfig>("ork.json", &example, &[]);
    complete::<config::ServerConfig>("servers", &example["servers"]["router"], &[]);
    complete::<config::RoleConfig>("roles", &example["roles"]["mercenary"], &[]);
    complete::<config::DefaultsConfig>("defaults", &example["defaults"], &["max_tokens"]);
    complete::<config::SecretsConfig>("secrets", &example["secrets"], &[]);
    complete::<config::WorktreeConfig>("worktree", &example["worktree"], &[]);
    complete::<config::ChiefConfig>("chief", &example["chief"], &[]);
    complete::<config::RoutingConfig>("routing", &example["routing"], &[]);
    complete::<config::SandboxConfig>("sandbox", &example["sandbox"], &[]);
    complete::<config::NotifyConfig>("notify", &example["notify"], &[]);
}

/// The words that `T` is written with, as serde names them when it's given one that doesn't exist.
fn words_of<T: DeserializeOwned>() -> Vec<String> {
    let no = serde_json::from_value::<T>(json!("?")).err().unwrap();
    let words = no.to_string();
    let words = words.split('`').skip(3).step_by(2);
    words.map(str::to_string).collect()
}

/// Scripts compare them. A field that says `failed` where it said `failed_checks` breaks as much as one that's gone.
#[test]
fn the_words_stay() {
    use orkestr8r::{config, jobs, mcp, orders, plans};
    let known = |words: &[&str]| words.iter().map(|w| w.to_string()).collect();
    let held = [
        plans::CONFLICT,
        plans::PLAN_CHECKS,
        plans::VERIFIER,
        plans::ENVIRONMENT,
    ];
    let words = [
        ("a job's status", words_of::<orders::JobStatus>()),
        ("a job's base", words_of::<jobs::Base>()),
        ("an order's mode", words_of::<orders::OrderMode>()),
        ("an order's kind", known(&orders::KINDS)),
        ("a plan's status", words_of::<plans::PlanStatus>()),
        ("its orders' status", words_of::<plans::OrderStatus>()),
        ("why an order is held", known(&held)),
        ("a finding's proof", words_of::<plans::ProofStatus>()),
        ("sandbox.mode", words_of::<config::SandboxMode>()),
        ("ork_delegate, mode", words_of::<mcp::Mode>()),
        ("ork_plan_act, action", words_of::<mcp::PlanAction>()),
        ("ork_apply, mode", words_of::<mcp::ApplyMode>()),
        ("ork_wait, until", words_of::<mcp::Until>()),
    ];
    let words = words.into_iter().map(|(what, words)| {
        assert!(words.len() > 1, "{what}: {words:?}");
        let words = words.into_iter().map(|word| (word, json!("a word")));
        (what.to_string(), Value::Object(words.collect()))
    });
    hold("words.json", &Value::Object(words.collect()), true);
}

/// ork's own numbers may change from version to version, so only that there is one.
fn without_numbers(value: Value) -> Value {
    match value {
        Value::Number(_) => json!("a number of ork's"),
        Value::Array(items) => items.into_iter().map(without_numbers).collect(),
        Value::Object(fields) => {
            let fields = fields.into_iter();
            Value::Object(fields.map(|(k, v)| (k, without_numbers(v))).collect())
        }
        other => other,
    }
}

/// An `ork.json`, an order and a plan with only what they must have: what ork makes of the rest stays.
#[test]
fn what_is_left_out_means_the_same() {
    let config: config::OrkConfig = serde_json::from_value(json!({
        "servers": { "s": { "url": "http://127.0.0.1:9/v1" } },
        "roles": { "r": { "server": "s", "model": "m" } },
    }))
    .unwrap();
    let order: Order = serde_json::from_value(json!({ "goal": "g" })).unwrap();
    let plan: Plan =
        serde_json::from_value(json!({ "orders": [{ "id": "a", "goal": "g" }] })).unwrap();
    let now = json!({ "ork.json": config, "an order": order, "a plan": plan });
    hold("defaults.json", &without_numbers(now), true);
}

#[test]
fn the_exit_codes_stay() {
    let codes = [exit::OK, exit::ERROR, exit::WAITING, exit::CHECKS_FAILED];
    assert_eq!(codes, [0, 1, 3, 4]);
}

// --- recorded -----------------------------------------------------------------------------------

/// Each command by its whole name, with its arguments and options: a `flag`, or one that takes a `value`,
/// and whether it has to be given. An old name that `--help` doesn't show is promised as well.
fn commands(command: &Command, name: &str, into: &mut Map<String, Value>) {
    let mut own = Map::new();
    for arg in command.get_arguments() {
        let id = match arg.get_long() {
            Some(long) => format!("--{long}"),
            None => arg.get_id().to_string().to_uppercase(),
        };
        // Every command has those by itself. `ork update --version 0.9.8` is another one.
        let action = arg.get_action();
        if !action.takes_values() && ["--help", "--version"].contains(&id.as_str()) {
            continue;
        }
        let kind = match action.takes_values() {
            true => "value",
            false => "flag",
        };
        let kind = match arg.is_required_set() {
            true => format!("{kind}, required"),
            false => kind.to_string(),
        };
        for old in arg.get_all_aliases().unwrap_or_default() {
            own.insert(format!("--{old}"), json!(kind));
        }
        own.insert(id, json!(kind));
    }
    into.insert(name.to_string(), Value::Object(own));
    for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
        commands(sub, &format!("{name} {}", sub.get_name()), into);
    }
}

fn all_commands() -> Map<String, Value> {
    let mut all = Map::new();
    commands(&cli::command(), "ork", &mut all);
    all
}

#[test]
fn the_commands_keep_their_options() {
    hold("commands.json", &Value::Object(all_commands()), true);
}

#[tokio::test]
async fn the_mcp_tools_keep_their_fields() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &[]);
    let client = crate::mcp::connect(&ws).await;
    let tools = client.list_all_tools().await.unwrap();
    let tools = tools.iter().map(|tool| {
        let required = tool.input_schema.get("required").cloned();
        let required = required.unwrap_or_default();
        let required: Vec<&str> = required
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let fields = tool
            .input_schema
            .get("properties")
            .and_then(Value::as_object);
        let fields = fields.into_iter().flatten().map(|(name, _)| {
            let kind = if required.contains(&name.as_str()) {
                "required"
            } else {
                "optional"
            };
            (name.clone(), json!(kind))
        });
        (tool.name.to_string(), Value::Object(fields.collect()))
    });
    hold("mcp.json", &Value::Object(tools.collect()), true);
}

/// Commands whose `result` isn't recorded, and why.
const NOT_RECORDED: &[(&str, &str)] = &[
    ("ork", "the dashboard"),
    ("ork tui", "the dashboard"),
    ("ork serve", "runs until it's stopped"),
    ("ork mcp", "the MCP server: mcp.json"),
    ("ork update", "asks GitHub (tests/it/update.rs)"),
    ("ork eval", "a suite of tasks (tests/it/eval.rs)"),
    ("ork plan", "its subcommands"),
    ("ork skill", "its subcommands"),
    (
        "ork skill install",
        "changes the agents' folders (tests/it/skill.rs)",
    ),
    (
        "ork plan fix",
        "needs a plan with findings (tests/it/prove.rs)",
    ),
    (
        "ork plan cancel",
        "needs a plan at work (tests/it/plans.rs)",
    ),
];

/// What the commands said, each by the name it's recorded under.
#[derive(Default)]
struct Said(BTreeMap<String, Value>);

impl Said {
    /// Runs the command and keeps the shape of its result, with its status and exit code as they are.
    async fn ork(&mut self, ws: &Workspace, name: &str, args: &[&str]) -> Value {
        self.typed(ws, name, args, "").await
    }

    async fn typed(&mut self, ws: &Workspace, name: &str, args: &[&str], stdin: &str) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let out = run_cli_stdin(&args, &ws.repo, ws.env.clone(), stdin).await;
        let result = json_lines(&out.stdout).pop();
        let result = result.unwrap_or_else(|| panic!("{args:?}: {}{}", out.stdout, out.stderr));
        assert_eq!(result["exit_code"], out.code);
        let mut kept = shape(&result);
        kept["status"] = result["status"].clone();
        kept["exit_code"] = result["exit_code"].clone();
        let twice = self.0.insert(name.to_string(), kept);
        assert!(twice.is_none(), "{name} twice");
        result
    }
}

fn id_of(result: &Value) -> String {
    let id = result["job"]
        .as_str()
        .unwrap_or_else(|| panic!("no job: {result:#}"));
    id.to_string()
}

async fn setting_up() -> Said {
    let mut said = Said::default();
    let ping = Script::new().tool_call("ping", json!({ "value": "pong" }));
    let (mut ws, _servers) = two_servers(ping, Script::new()).await;
    said.ork(&ws, "ork doctor", &["doctor"]).await;
    said.ork(&ws, "ork models", &["models"]).await;
    said.ork(&ws, "ork route", &["route"]).await;
    said.ork(&ws, "ork guide", &["guide"]).await;
    said.ork(&ws, "ork license", &["license"]).await;
    said.ork(&ws, "ork skill list", &["skill", "list"]).await;
    said.typed(&ws, "ork key set", &["key", "set", "box"], "sk-made-up\n")
        .await;
    said.ork(&ws, "ork key", &["key"]).await;
    said.ork(&ws, "ork key list", &["key", "list"]).await;
    said.ork(&ws, "ork key remove", &["key", "remove", "box"])
        .await;
    said.ork(&ws, "ork drain", &["drain", "box"]).await;
    said.ork(&ws, "ork drain, the list", &["drain"]).await;
    said.ork(&ws, "ork drain --off", &["drain", "box", "--off"])
        .await;

    let home = ws.dir().join("home").display().to_string();
    ws.env = ws
        .env
        .clone()
        .without("ORK_CONFIG")
        .with("HOME", &home)
        .with("USERPROFILE", &home);
    let url = [
        "init",
        "--url",
        "http://127.0.0.1:9/v1",
        "--model",
        "m",
        "--context-tokens",
        "32768",
    ];
    said.ork(&ws, "ork init", &url).await;
    said.ork(&ws, "ork init --allow", &["init", "--allow", "npm test"])
        .await;
    said.ork(&ws, "ork init --sandbox", &["init", "--sandbox", "native"])
        .await;
    said.ork(&ws, "ork init --agent", &["init", "--agent", "codex"])
        .await;
    said
}

async fn a_job() -> Said {
    let mut said = Said::default();
    let wrong = writes("src/a.txt", "nope\n");
    let (ws, _servers) = two_servers(writes("src/a.txt", "AAA\n").then(wrong), Script::new()).await;
    let ran = said.ork(&ws, "ork run", &run_args("grunt", &[])).await;
    let job = id_of(&ran);
    said.ork(&ws, "ork status JOB", &["status", &job]).await;
    said.ork(&ws, "ork status", &["status"]).await;
    said.ork(&ws, "ork jobs", &["jobs"]).await;
    said.ork(&ws, "ork wait", &["wait", &job]).await;
    said.ork(&ws, "ork watch", &["watch", &job]).await;
    said.ork(&ws, "ork diff", &["diff", &job]).await;
    said.ork(&ws, "ork diff --part", &["diff", &job, "--part", "1"])
        .await;
    said.ork(&ws, "ork logs", &["logs", &job]).await;
    // The conversation is the provider's, and it may look otherwise tomorrow: only what's ork's own.
    let logs = said.0.get_mut("ork logs").unwrap();
    logs["data"]["lines"] = json!([{ "role": "string", "turn": "number" }]);
    said.ork(&ws, "ork recheck", &["recheck", &job]).await;
    let failed = run_args("grunt", &["--max-repairs", "0", "--base", "head"]);
    let failed = said.ork(&ws, "ork run, checks failed", &failed).await;
    assert_eq!(failed["status"], "failed_checks", "{failed:#}");
    said.ork(&ws, "ork discard", &["discard", &id_of(&failed)])
        .await;
    ws.write("src/other.txt", "elsewhere\n");
    ws.commit("something else");
    said.ork(&ws, "ork refresh", &["refresh", &job]).await;
    said.ork(&ws, "ork apply", &["apply", &job]).await;
    said.ork(&ws, "ork stats", &["stats"]).await;
    said
}

async fn a_job_in_the_background() -> Said {
    let mut said = Said::default();
    let hangs = || writes_then_hangs("src/a.txt", "AAA\n");
    let (ws, _servers) = two_servers(hangs(), finishes()).await;
    said.ork(&ws, "ork run --detach", &run_args("grunt", &["--detach"]))
        .await;
    let job = at_work(&ws, "src/a.txt").await;
    let wait = ["wait", &job, "--timeout", "1"];
    said.ork(&ws, "ork wait --timeout", &wait).await;
    let moved = said.ork(&ws, "ork move", &["move", &job]).await;
    let next = moved["data"]["to"].as_str().unwrap();
    run_cli(&["wait", next, "--timeout", "60"], &ws.repo, ws.env.clone()).await;

    let (ws, _servers) = two_servers(hangs(), Script::new()).await;
    run_cli(&run_args("grunt", &["--detach"]), &ws.repo, ws.env.clone()).await;
    let job = at_work(&ws, "src/a.txt").await;
    said.ork(&ws, "ork cancel", &["cancel", &job]).await;

    let (ws, _servers) = two_servers(hangs(), finishes()).await;
    run_cli(&run_args("grunt", &["--detach"]), &ws.repo, ws.env.clone()).await;
    at_work(&ws, "src/a.txt").await;
    let now = ["drain", "box", "--now", "--wait"];
    said.ork(&ws, "ork drain --now", &now).await;

    let same = || writes("src/a.txt", "AAA\n");
    let (ws, _servers) = two_servers(same(), same()).await;
    let both = run_args("grunt", &["--role", "b", "--wait"]);
    said.ork(&ws, "ork run, two roles", &both).await;
    said
}

async fn a_question() -> Said {
    let mut said = Said::default();
    let asks = Script::new().tool_call("ask", json!({ "question": "Which word?" }));
    let places = json!({
        "answer": "It's the only line.",
        "places": [{ "path": "src/base.txt", "from": 1, "to": 1, "why": "the word" }],
    });
    let finds = Script::new().tool_call("finish", json!({ "summary": "Found.", "answer": places }));
    let script = asks
        .then(writes("src/a.txt", "AAA\n"))
        .then(finds)
        .text("It says base.");
    let (ws, _servers) = two_servers(script, Script::new()).await;
    let asked = said
        .ork(&ws, "ork run, it asked", &run_args("grunt", &[]))
        .await;
    said.ork(&ws, "ork answer", &["answer", &id_of(&asked), "AAA"])
        .await;
    let find = ["ask", "Where's the word?", "--role", "grunt"];
    said.ork(&ws, "ork ask", &find).await;
    let about = [
        "ask",
        "What does it say?",
        "--path",
        "src/base.txt",
        "--role",
        "grunt",
    ];
    said.ork(&ws, "ork ask --path", &about).await;
    said
}

async fn a_second_model() -> Said {
    let mut said = Said::default();
    let findings = json!({
        "findings": [{ "path": "src/a.txt", "line": 1, "what": "it's short", "case": "someone reads it" }],
        "checked": "src/a.txt",
    });
    let reviews =
        Script::new().tool_call("finish", json!({ "summary": "One.", "answer": findings }));
    let holds = Script::new().tool_call("finish", json!({ "summary": "It holds up." }));
    let (ws, _servers) = two_servers(writes("src/a.txt", "AAA\n"), reviews.then(holds)).await;
    let ran = run_cli(
        &[&run_args("grunt", &[])[..], &["--json"]].concat(),
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let job = id_of(&json_lines(&ran.stdout).pop().unwrap());
    said.ork(&ws, "ork review", &["review", &job, "--role", "b"])
        .await;
    said.ork(&ws, "ork verify", &["verify", &job, "--role", "b"])
        .await;
    said
}

async fn a_plan() -> Said {
    let mut said = Said::default();
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n").then(writes("src/f.txt", "FFF\n")),
        writes("src/g.txt", "GGG\n"),
        writes("src/h.txt", "HHH\n"),
    ])
    .await;
    let plan = json!({ "name": "three files", "orders": [
        order("f", "grunt", "src/f.txt", "FFF", &[]),
        order("g", "b", "src/g.txt", "GGG", &["f"]),
        order("i", "b", "src/i.txt", "III", &["g"]),
    ]});
    let path = ws.dir().join("plan.json");
    std::fs::write(&path, plan.to_string()).unwrap();
    let path = path.to_str().unwrap();
    let more = ws.dir().join("order.json");
    std::fs::write(&more, order("h", "c", "src/h.txt", "HHH", &[]).to_string()).unwrap();
    let more = more.to_str().unwrap();

    said.ork(&ws, "ork plan check", &["plan", "check", path])
        .await;
    said.ork(&ws, "ork plan show", &["plan", "show", path])
        .await;
    let held = said.ork(&ws, "ork plan run", &["plan", "run", path]).await;
    let id = held["data"]["plan"]["id"].as_str().unwrap().to_string();
    said.ork(&ws, "ork plan status", &["plan", "status", &id])
        .await;
    said.ork(&ws, "ork plan wait", &["plan", "wait", &id]).await;
    let change = ["plan", "wait", &id, "--change"];
    said.ork(&ws, "ork plan wait --change", &change).await;
    said.ork(&ws, "ork plan drop", &["plan", "drop", &id, "i"])
        .await;
    said.ork(&ws, "ork plan add", &["plan", "add", &id, more])
        .await;
    said.ork(&ws, "ork plan retry", &["plan", "retry", &id, "f"])
        .await;
    let wait = ["plan", "wait", &id, "--timeout", "90"];
    let done = said.ork(&ws, "ork plan wait, done", &wait).await;
    assert_eq!(done["status"], "done", "{done:#}");
    said.ork(&ws, "ork plan list", &["plan", "list"]).await;
    said.ork(&ws, "ork plan report", &["plan", "report", &id])
        .await;
    said.ork(&ws, "ork plan apply", &["plan", "apply", &id])
        .await;

    let answer = json!({ "orders": [{ "id": "one", "goal": "Write src/one.txt",
        "write_scope": ["src/one.txt"], "checks": ["git grep -q x"] }] });
    let drafts = Script::new().tool_call("finish", json!({ "summary": "One.", "answer": answer }));
    let nope = writes("src/f.txt", "nope\n");
    let (ws, _servers) = plan_workspace(vec![drafts.then(nope)]).await;
    said.ork(
        &ws,
        "ork plan draft",
        &["plan", "draft", "Write one", "--no-check"],
    )
    .await;
    let plan = json!({ "orders": [order("f", "grunt", "src/f.txt", "FFF", &[])] });
    let path = ws.dir().join("plan.json");
    std::fs::write(&path, plan.to_string()).unwrap();
    let args = ["plan", "run", path.to_str().unwrap(), "--detach"];
    let started = said.ork(&ws, "ork plan run --detach", &args).await;
    let id = started["data"]["plan"]["id"].as_str().unwrap().to_string();
    let store = orkestr8r::plans::PlanStore::new(&ws.repo);
    wait_until(60, "the plan to wait", || {
        store.load(&id).unwrap().status != orkestr8r::plans::PlanStatus::Running
    })
    .await;
    said.ork(&ws, "ork plan resume", &["plan", "resume", &id])
        .await;
    let job = store.load(&id).unwrap().orders[0].job.clone().unwrap();
    ws.write(&format!(".ork/worktrees/{job}/src/f.txt"), "FFF\n");
    said.ork(&ws, "ork plan merge", &["plan", "merge", &id, "f"])
        .await;
    let wait = ["plan", "wait", &id, "--timeout", "90"];
    run_cli(&wait, &ws.repo, ws.env.clone()).await;
    said.ork(&ws, "ork plan discard", &["plan", "discard", &id])
        .await;
    said
}

#[tokio::test(flavor = "multi_thread")]
async fn the_results_keep_their_fields() {
    let said = futures::join!(
        setting_up(),
        a_job(),
        a_job_in_the_background(),
        a_question(),
        a_second_model(),
        a_plan(),
    );
    let said = [said.0, said.1, said.2, said.3, said.4, said.5];
    let all: Map<String, Value> = said.into_iter().flat_map(|said| said.0).collect();

    // Every command is here, or in the list that says why not.
    let commands = all_commands();
    let missing: Vec<&String> = commands
        .keys()
        .filter(|name| !NOT_RECORDED.iter().any(|(not, _)| not == name))
        .filter(|name| {
            let longer = [format!("{name} "), format!("{name},")];
            !all.keys()
                .any(|k| k == *name || longer.iter().any(|l| k.starts_with(l)))
        })
        .collect();
    assert!(missing.is_empty(), "nothing recorded for {missing:?}");
    let gone: Vec<_> = NOT_RECORDED
        .iter()
        .filter(|(not, _)| !commands.contains_key(*not))
        .collect();
    assert!(gone.is_empty(), "not commands any more: {gone:?}");
    hold("results.json", &Value::Object(all), false);
}

// --- left behind by v0.9.0 ----------------------------------------------------------------------

fn copy_all(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_all(&entry.path(), &to),
            false => drop(std::fs::copy(entry.path(), &to).unwrap()),
        }
    }
}

/// v0.9.0 had an applied job (s62y), one that passed and waits (b75d), one that failed (axed), and a
/// finished plan (p-pddx) of two orders. Today's ork lists them, reads them and lands them.
#[tokio::test(flavor = "multi_thread")]
async fn a_repo_that_v0_9_left_behind_goes_on() {
    let left = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/it/fixtures/v0.9");
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(left.join("ork.json")).unwrap()).unwrap();
    let ws = Workspace::with_config(config);
    let git = |args: &[&str]| crate::support::temp_repo::git(&ws.repo, args);
    let bundle = left.join("repo.bundle").display().to_string();
    git(&[
        "fetch",
        "-q",
        "--update-head-ok",
        &bundle,
        "refs/heads/*:refs/heads/*",
    ]);
    git(&["checkout", "-q", "main"]);
    copy_all(&left.join("dot-ork"), &ws.repo.join(".ork"));
    std::fs::write(ws.repo.join(".git/info/exclude"), ".ork/\n").unwrap();
    git(&["worktree", "add", "-q", ".ork/worktrees/b75d", "ork/b75d"]);
    git(&[
        "worktree",
        "add",
        "-q",
        ".ork/plans/p-pddx/merge",
        "ork/p-pddx",
    ]);
    let ork = async |args: &[&str]| {
        let args = [args, &["--json"]].concat();
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
        let result = json_lines(&out.stdout).pop();
        result.unwrap_or_else(|| panic!("{args:?}: {}{}", out.stdout, out.stderr))
    };

    let jobs = ork(&["jobs"]).await;
    let jobs = jobs["data"]["jobs"].as_array().unwrap();
    let of = |id: &str| jobs.iter().find(|job| job["id"] == id).unwrap()["status"].clone();
    assert_eq!(jobs.len(), 5);
    assert_eq!(
        [of("s62y"), of("b75d"), of("axed")],
        ["applied", "passed", "failed_checks"]
    );
    let failed = ork(&["status", "axed"]).await;
    assert_eq!(failed["exit_code"], 4, "{failed:#}");
    assert_eq!(failed["report"]["checks"][0]["exit"], 1);
    let diff = ork(&["diff", "b75d"]).await;
    assert!(
        diff["data"]["diff"].as_str().unwrap().contains("+BBB"),
        "{diff:#}"
    );
    let stats = ork(&["stats"]).await;
    assert_eq!(stats["data"]["rows"][0]["n"], 5, "{stats:#}");
    let plan = ork(&["plan", "status", "p-pddx"]).await;
    assert_eq!(plan["status"], "done", "{plan:#}");
    let report = ork(&["plan", "report", "p-pddx"]).await;
    assert_eq!(report["data"]["orders"].as_array().unwrap().len(), 2);
    let open = ork(&["status"]).await;
    let open = open["data"]["open"].to_string();
    assert!(open.contains("b75d") && open.contains("p-pddx"), "{open}");

    let landed = ork(&["apply", "b75d"]).await;
    assert_eq!(landed["status"], "ok", "{landed:#}");
    let landed = ork(&["plan", "apply", "p-pddx"]).await;
    assert_eq!(landed["status"], "ok", "{landed:#}");

    for (file, text) in [
        ("a", "AAA\n"),
        ("b", "BBB\n"),
        ("d", "DDD\n"),
        ("e", "EEE\n"),
    ] {
        let path = ws.repo.join(format!("src/{file}.txt"));
        // Line endings aside: in ork's sandbox git may have a Windows checkout's autocrlf.
        let landed = std::fs::read_to_string(path).unwrap();
        assert_eq!(landed.replace("\r\n", "\n"), text);
    }
    let gone = ork(&["discard", "axed"]).await;
    assert_eq!(gone["status"], "ok", "{gone:#}");
}
