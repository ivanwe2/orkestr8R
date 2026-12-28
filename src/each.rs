//! One order for many files (v1.0): `each` lists them, and the plan gets one order for each.
//!
//! Work that's wide is the same few sentences for every file: tests for twelve modules, one change in thirty places. In
//! v1.0's first measurement a frontier model wrote the twelve orders out by hand, after reading all twelve modules, and that cost more
//! than everything the cheap models did. So the plan says it once:
//!
//! - **`{each.file}`** is the file as it's listed, **`{each.name}`** its name without the extension (or the `name` given with
//!   it), **`{each.dir}`** its folder. They're filled in everywhere in the order. Plain `{name}` isn't touched: goals have
//!   code in them.
//! - **Unfolded when the file is read,** before anything else looks at it: what runs, what's shown and what can be retried
//!   are ordinary orders, `tests-calendar`, `tests-tags`, each with its own job and merge.
//! - **`needs = ["tests"]`** in another order means all of them.

use serde_json::{Map, Value};

/// The longest id an order may have (plans::valid_id).
const LONGEST: usize = 32;

/// One entry of `each`.
struct Item {
    file: String,
    name: String,
    context: Option<String>,
}

impl Item {
    fn read(value: &Value) -> Result<Item, String> {
        const FORM: &str = r#"a file, or { file = "…", name = "…", context = "…" }"#;
        let text = |value: &Value| value.as_str().map(str::trim).map(str::to_string);
        let (file, name, context) = match value {
            Value::String(_) => (text(value), None, None),
            Value::Object(fields) => {
                let known = ["file", "name", "context"];
                if let Some(other) = fields.keys().find(|key| !known.contains(&key.as_str())) {
                    return Err(format!("each: `{other}`: an entry is {FORM}"));
                }
                let get = |key: &str| fields.get(key).and_then(text);
                (get("file"), get("name"), get("context"))
            }
            _ => (None, None, None),
        };
        let given = |text: &String| !text.is_empty();
        let file = file
            .filter(given)
            .ok_or(format!("each: an entry is {FORM}"))?;
        let file = file.replace('\\', "/");
        let own = file
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        // `.env` has no extension, it's all name.
        let stem = match own.rfind('.') {
            Some(dot) if dot > 0 => &own[..dot],
            _ => own,
        };
        Ok(Item {
            name: name.filter(given).unwrap_or_else(|| stem.to_string()),
            context: context.filter(given),
            file,
        })
    }

    fn dir(&self) -> &str {
        // A folder may be listed with a slash at its end.
        let file = self.file.trim_end_matches('/');
        file.rsplit_once('/').map_or(".", |(dir, _)| dir)
    }

    /// `text` with what's meant by `{each.…}` in it.
    fn fill(&self, text: &str) -> String {
        text.replace("{each.file}", &self.file)
            .replace("{each.name}", &self.name)
            .replace("{each.dir}", self.dir())
    }

    fn fill_all(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.fill(text),
            Value::Array(list) => list.iter_mut().for_each(|value| self.fill_all(value)),
            Value::Object(fields) => fields.values_mut().for_each(|value| self.fill_all(value)),
            _ => {}
        }
    }
}

/// `visualGalleryLayout` as part of an id: `visual-gallery-layout`.
fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut before = ' ';
    for c in name.chars() {
        if c.is_ascii_uppercase() && (before.is_ascii_lowercase() || before.is_ascii_digit()) {
            out.push('-');
        }
        match c.is_ascii_alphanumeric() {
            true => out.push(c.to_ascii_lowercase()),
            false if !out.ends_with('-') => out.push('-'),
            false => {}
        }
        before = c;
    }
    out.trim_matches('-').to_string()
}

/// An id for `name`'s order that none of `taken` has.
fn id_for(order: &str, name: &str, taken: &[String]) -> String {
    let whole = format!("{order}-{}", slug(name));
    let cut = |most: usize| {
        let short: String = whole.chars().take(most).collect();
        short.trim_end_matches('-').to_string()
    };
    let first = cut(LONGEST);
    let mut id = first;
    let mut number = 2;
    while taken.contains(&id) {
        let end = format!("-{number}");
        id = cut(LONGEST - end.len()) + &end;
        number += 1;
    }
    id
}

/// `orders` with each `each` unfolded, and `needs` that name one of those meaning all of its orders. An order whose `each` is
/// no good stays as it is, without it, and `problems` says what's wrong.
pub fn unfold(orders: Vec<Value>, problems: &mut Vec<String>) -> Vec<Value> {
    unfold_with_ids(orders, problems).0
}

/// The same, and the ids that each `each` became, by its order's own.
pub fn unfold_with_ids(
    orders: Vec<Value>,
    problems: &mut Vec<String>,
) -> (Vec<Value>, Map<String, Value>) {
    let id_of = |order: &Value| order["id"].as_str().unwrap_or_default().to_string();
    let mut taken: Vec<String> = orders.iter().map(id_of).collect();
    let mut made: Map<String, Value> = Map::new();
    let mut out = Vec::new();
    for mut order in orders {
        let id = id_of(&order);
        let Some(each) = order.as_object_mut().and_then(|order| order.remove("each")) else {
            out.push(order);
            continue;
        };
        let mut wrong = |what: String| problems.push(format!("{id}: {what}"));
        let items: Vec<Item> = match each.as_array().filter(|items| !items.is_empty()) {
            Some(items) => match items.iter().map(Item::read).collect() {
                Ok(items) => items,
                Err(what) => {
                    wrong(what);
                    out.push(order);
                    continue;
                }
            },
            None => {
                wrong("each: a list of files, one order for each".into());
                out.push(order);
                continue;
            }
        };
        let goal = order["goal"].as_str().unwrap_or_default();
        if !goal.contains("{each.") {
            wrong(
                "each: every order would have the same goal: say {each.file} or {each.name} in it (and in write_scope and checks)"
                    .into(),
            );
        }
        let mut ids = Vec::new();
        for item in &items {
            let mut one = order.clone();
            item.fill_all(&mut one);
            let own = id_for(&id, &item.name, &taken);
            if let Some(fields) = one.as_object_mut() {
                if let Some(more) = &item.context {
                    let more = item.fill(more);
                    let context = match fields.get("context").and_then(Value::as_str) {
                        Some(shared) => format!("{shared}\n\n{more}"),
                        None => more,
                    };
                    fields.insert("context".into(), context.into());
                }
                fields.insert("id".into(), own.clone().into());
            }
            taken.push(own.clone());
            ids.push(Value::String(own));
            out.push(one);
        }
        made.insert(id, Value::Array(ids));
    }
    for order in &mut out {
        if let Some(Value::Array(needs)) = order.get_mut("needs") {
            let all = std::mem::take(needs).into_iter().flat_map(|need| {
                let ids = need
                    .as_str()
                    .and_then(|id| made.get(id)?.as_array().cloned());
                ids.unwrap_or_else(|| vec![need])
            });
            *needs = all.collect();
        }
    }
    (out, made)
}
