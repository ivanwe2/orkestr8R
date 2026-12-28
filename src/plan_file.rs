//! Plan files (v0.9 T03): a plan as someone writes it, in JSON or TOML, with a shared `context`
//! and `defaults`. What's read ([`PlanFile`]) and what runs ([`Plan`]) are two types, so the
//! shared parts are folded in once.

use std::path::Path;

use anyhow::{anyhow, bail};
use serde_json::{Map, Value};

use crate::names;
use crate::plans::{Plan, PlanOrder};

/// The keys an order may take from `defaults`.
pub const DEFAULTS: [&str; 13] = [
    "role",
    "kind",
    "paths",
    "checks",
    "max_turns",
    "max_repairs",
    "max_minutes",
    "max_total_tokens",
    "max_cost",
    "escalate",
    "ask",
    "verify",
    "review",
];

/// The keys of a plan file, in the order [`PlanFile::to_toml`] writes them.
const ROOT_KEYS: [&str; 11] = [
    "name",
    "notes",
    "assumed",
    "base",
    "verify",
    "review",
    "auto_retries",
    "max_parallel",
    "checks",
    "context",
    "defaults",
];

/// The keys of an order, in the order [`PlanFile::to_toml`] writes them.
const ORDER_KEYS: [&str; 11] = [
    "id",
    "each",
    "needs",
    "role",
    "kind",
    "goal",
    "context",
    "paths",
    "write_scope",
    "checks",
    "covers",
];

/// An order's field that `name` was probably meant to be.
pub fn order_field_like(name: &str) -> Option<&'static str> {
    let all = ORDER_KEYS.into_iter().chain(DEFAULTS);
    let near = all.map(|key| (crate::text::edit_distance(name, key), key));
    // One or two letters off, and not most of a short name.
    let close = |distance: usize| distance <= 2 && 2 * distance < name.len();
    near.min()
        .filter(|(distance, _)| close(*distance))
        .map(|(_, key)| key)
}

/// How a plan file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Toml,
}

impl Format {
    /// TOML for a `.toml` file; on stdin (`-`), TOML unless it starts with `{`; else JSON.
    pub fn of(path: &Path, text: &str) -> Format {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            return Format::Toml;
        }
        if path == Path::new("-") && !text.trim_start().starts_with('{') {
            return Format::Toml;
        }
        Format::Json
    }
}

/// Plain data from `text`, in `format`. The error keeps the parser's own text, which names the
/// line.
pub fn parse_value(text: &str, format: Format) -> anyhow::Result<Value> {
    match format {
        Format::Json => {
            serde_json::from_str(text).map_err(|err| anyhow!("isn't valid JSON: {err}"))
        }
        Format::Toml => toml::from_str(text).map_err(|err| anyhow!("isn't valid TOML: {err}")),
    }
}

/// A plan as someone writes it: plain data, with a shared `context` and `defaults` that
/// [`PlanFile::plan`] folds into each order.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanFile(Map<String, Value>);

impl PlanFile {
    /// Reads a plan file. The error keeps the parser's own text, which names the line.
    pub fn parse(text: &str, format: Format) -> anyhow::Result<PlanFile> {
        match parse_value(text, format)? {
            Value::Object(mut map) => {
                names::renew(&mut map, names::PLAN);
                names::renew_defaults(&mut map);
                Ok(PlanFile(map))
            }
            _ => bail!("a plan file is an object"),
        }
    }

    /// What the draft was asked for, for people; `None` when it's missing or blank.
    pub fn notes(&self) -> Option<&str> {
        let text = self.0.get("notes")?.as_str()?.trim_end();
        (!text.is_empty()).then_some(text)
    }

    /// What the drafter settled itself, where its notes could be read two ways or the code says
    /// otherwise: for people to look over, nothing waits for it (v0.9.5 T02).
    pub fn assumed(&self) -> Vec<&str> {
        let given = self.0.get("assumed").and_then(Value::as_array);
        let lines = given.into_iter().flatten().filter_map(Value::as_str);
        lines.map(str::trim).filter(|l| !l.is_empty()).collect()
    }

    /// The shared context, trimmed at the end; `None` when it's missing or blank.
    pub fn context(&self) -> Option<&str> {
        let text = self.0.get("context")?.as_str()?.trim_end();
        (!text.is_empty()).then_some(text)
    }

    /// What the draft was asked for, over whatever the file already says.
    pub fn set_notes(&mut self, notes: &str) {
        self.0
            .insert("notes".to_string(), Value::String(notes.to_string()));
    }

    /// The file as plain JSON, for `file.json` in the plan's folder.
    pub fn to_json(&self) -> Value {
        Value::Object(self.0.clone())
    }

    /// A value from `defaults`, for `show` to leave out what every order has.
    pub fn default(&self, key: &str) -> Option<&Value> {
        self.0.get("defaults")?.get(key)
    }

    /// One order with the shared parts in it: the defaults it leaves out, and the shared context
    /// before its own. An order's own value wins, even `false` or an empty list.
    pub fn fold(&self, order: Value) -> Value {
        let Value::Object(mut fields) = order else {
            return order;
        };
        names::renew(&mut fields, names::ORDER);
        if let Some(Value::Object(defaults)) = self.0.get("defaults") {
            for (key, value) in defaults {
                if !fields.contains_key(key) {
                    fields.insert(key.clone(), value.clone());
                }
            }
        }
        let own: Option<String> = match fields.get("context") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => {
                let text = text.trim_end();
                (!text.is_empty()).then(|| text.to_string())
            }
            // A wrong type is a problem of its own: leave it for `plan` to report.
            Some(_) => return Value::Object(fields),
        };
        let context = match (self.context(), own.as_deref()) {
            (Some(shared), Some(own)) => Some(format!("{shared}\n\n{own}")),
            (Some(shared), None) => Some(shared.to_string()),
            (None, Some(own)) => Some(own.to_string()),
            (None, None) => None,
        };
        match context {
            Some(text) => {
                fields.insert("context".to_string(), Value::String(text));
            }
            None => {
                fields.remove("context");
            }
        }
        Value::Object(fields)
    }

    /// The plan as it runs: no `context`, `defaults`, `notes` or `assumed`, each order folded, and one with `each` made
    /// into its orders (src/each.rs).
    pub fn resolved(&self) -> Value {
        self.unfolded(&mut Vec::new())
    }

    /// `needs` of an order that comes later, with every id that stands for an `each` of this file meaning all it became.
    pub fn all_of(&self, needs: &[String]) -> Vec<String> {
        let orders = self.0.get("orders").and_then(Value::as_array).cloned();
        let (_, made) = crate::each::unfold_with_ids(orders.unwrap_or_default(), &mut Vec::new());
        let ids = |need: &String| match made.get(need).and_then(Value::as_array) {
            Some(ids) => ids
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
            None => vec![need.clone()],
        };
        needs.iter().flat_map(ids).collect()
    }

    /// [`PlanFile::resolved`], and what's wrong with its `each`.
    fn unfolded(&self, problems: &mut Vec<String>) -> Value {
        let mut out = self.0.clone();
        out.remove("context");
        out.remove("defaults");
        out.remove("notes");
        out.remove("assumed");
        if let Some(Value::Array(orders)) = out.get("orders").cloned() {
            let folded = orders.into_iter().map(|order| self.fold(order)).collect();
            let orders = crate::each::unfold(folded, problems);
            out.insert("orders".to_string(), Value::Array(orders));
        }
        Value::Object(out)
    }

    /// The plan, or every problem with it at once.
    pub fn plan(&self) -> Result<Plan, Vec<String>> {
        let mut problems = Vec::new();
        match self.0.get("defaults") {
            None | Some(Value::Object(_)) => {}
            Some(_) => problems.push("defaults: must be an object".to_string()),
        }
        match self.0.get("context") {
            None | Some(Value::String(_)) => {}
            Some(_) => problems.push("context: must be a string".to_string()),
        }
        match self.0.get("notes") {
            None | Some(Value::String(_)) => {}
            Some(_) => problems.push("notes: must be a string".to_string()),
        }
        match self.0.get("assumed") {
            None => {}
            Some(Value::Array(lines)) if lines.iter().all(Value::is_string) => {}
            Some(_) => problems.push("assumed: must be a list of strings".to_string()),
        }
        if let Some(Value::Object(defaults)) = self.0.get("defaults") {
            for key in defaults.keys() {
                if !DEFAULTS.contains(&key.as_str()) {
                    problems.push(format!(
                        "defaults.{key}: not something an order can take from the plan"
                    ));
                }
            }
        }
        let mut rest = self.unfolded(&mut problems);
        problems.extend(crate::plans::unknown_fields(&rest));
        // Each order is typed by itself, so an error names it; the rest of the plan is typed
        // without them.
        let mut orders = Vec::new();
        let mut order_problems = Vec::new();
        match rest.as_object_mut().and_then(|map| map.remove("orders")) {
            Some(Value::Array(list)) => {
                for (i, order) in list.into_iter().enumerate() {
                    let name = order
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("orders[{i}]"));
                    match serde_json::from_value::<PlanOrder>(order) {
                        Ok(typed) => orders.push(typed),
                        Err(err) => order_problems.push(format!("{name}: {err}")),
                    }
                }
            }
            // Not a list: leave it in, so typing the rest says so.
            Some(other) => {
                if let Some(map) = rest.as_object_mut() {
                    map.insert("orders".to_string(), other);
                }
            }
            None => {}
        }
        problems.extend(order_problems);
        match serde_json::from_value::<Plan>(rest) {
            Ok(mut plan) => {
                plan.orders = orders;
                if problems.is_empty() {
                    Ok(plan)
                } else {
                    Err(problems)
                }
            }
            Err(err) => {
                problems.push(err.to_string());
                Err(problems)
            }
        }
    }

    /// The plan file as TOML, for people to read and edit: keys in a fixed order, texts with a
    /// newline as multi-line strings.
    pub fn to_toml(&self) -> String {
        let mut pairs: Vec<(&str, Value)> = Vec::new();
        for key in ROOT_KEYS {
            if let Some(value) = self.0.get(key) {
                pairs.push((key, value.clone()));
            }
        }
        for (key, value) in &self.0 {
            if !ROOT_KEYS.contains(&key.as_str()) && key != "orders" {
                pairs.push((key.as_str(), value.clone()));
            }
        }
        let mut table = table_of(pairs);
        if let Some(Value::Array(orders)) = self.0.get("orders") {
            let orders: Vec<toml::Value> = orders
                .iter()
                .map(|order| toml::Value::Table(order_table(order)))
                .collect();
            table.insert("orders".to_string(), toml::Value::Array(orders));
        }
        // The table is ours, so it always prints.
        let text = toml::to_string_pretty(&table).unwrap_or_default();
        let blocks = in_blocks(&text);
        // Only when it reads back as the same plan.
        match toml::from_str::<toml::Table>(&blocks) {
            Ok(same) if same == table => blocks,
            _ => text,
        }
    }
}

/// A TOML table from `pairs`, values before tables: TOML needs them so.
fn table_of(pairs: Vec<(&str, Value)>) -> toml::Table {
    let mut values = toml::Table::new();
    let mut tables = toml::Table::new();
    for (key, value) in pairs {
        let Some(value) = to_toml_value(&value) else {
            continue;
        };
        if is_table_like(&value) {
            tables.insert(key.to_string(), value);
        } else {
            values.insert(key.to_string(), value);
        }
    }
    values.extend(tables);
    values
}

/// Whether TOML writes this as a `[table]` or `[[array]]` section, which must come after values.
fn is_table_like(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(_) => true,
        toml::Value::Array(items) => items
            .iter()
            .any(|item| matches!(item, toml::Value::Table(_))),
        _ => false,
    }
}

/// A JSON value as TOML; `None` for null, which TOML has no word for.
fn to_toml_value(value: &Value) -> Option<toml::Value> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64()?),
        },
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(items) => toml::Value::Array(items.iter().filter_map(to_toml_value).collect()),
        Value::Object(map) => toml::Value::Table(
            map.iter()
                .filter_map(|(key, value)| to_toml_value(value).map(|value| (key.clone(), value)))
                .collect(),
        ),
    })
}

/// One order as a TOML table: its keys in the fixed order, then any others.
fn order_table(order: &Value) -> toml::Table {
    let mut pairs: Vec<(&str, Value)> = Vec::new();
    let Some(map) = order.as_object() else {
        return toml::Table::new();
    };
    for key in ORDER_KEYS {
        if let Some(value) = map.get(key) {
            pairs.push((key, value.clone()));
        }
    }
    for (key, value) in map {
        if !ORDER_KEYS.contains(&key.as_str()) {
            pairs.push((key.as_str(), value.clone()));
        }
    }
    table_of(pairs)
}

/// A long text on one line as a `'''` block. In `'…'` an apostrophe someone adds ends the text, and
/// the file is broken; the plans are there to be edited.
fn in_blocks(text: &str) -> String {
    const LONG: usize = 100;
    let mut out = String::with_capacity(text.len());
    // Inside a block that's there already, a line may look like a key with a text of its own.
    let mut inside: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        if let Some(end) = inside {
            out += line;
            inside = (!line.contains(end)).then_some(end);
            continue;
        }
        inside = ["'''", "\"\"\""].into_iter().find(|quotes| {
            let value = line.split_once(" = ").map_or("", |(_, value)| value);
            value.starts_with(quotes) && !value[3..].contains(quotes)
        });
        let block = (line.len() > LONG && inside.is_none())
            .then(|| toml::from_str::<toml::Table>(line).ok())
            .flatten()
            .and_then(|table| match table.into_iter().next() {
                Some((key, toml::Value::String(text))) => Some((key, text)),
                _ => None,
            })
            // What a literal block can't hold stays as it was.
            .filter(|(_, text)| {
                let control = text.chars().any(|c| c.is_control() && c != '\t');
                !control && !text.contains("'''") && !text.ends_with('\'')
            })
            .filter(|(key, _)| {
                key.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            });
        match block {
            Some((key, text)) => out += &format!("{key} = '''\n{text}'''\n"),
            None => out += line,
        }
    }
    out
}
