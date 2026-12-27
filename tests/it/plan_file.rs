//! Plan files (v0.9 T03): the shared `context` and `defaults` folded into each order, JSON and
//! TOML, and the problems a plan file can have.

use std::path::Path;

use orkestr8r::plan_file::{DEFAULTS, Format, PlanFile};
use serde_json::{Value, json};

fn parse_json(text: &str) -> PlanFile {
    PlanFile::parse(text, Format::Json).unwrap()
}

fn parse_toml(text: &str) -> PlanFile {
    PlanFile::parse(text, Format::Toml).unwrap()
}

fn order(id: &str) -> Value {
    json!({
        "id": id,
        "goal": "Do it",
        "write_scope": ["src/**"],
        "checks": ["cargo test"],
    })
}

#[test]
fn every_default_is_folded_in() {
    let defaults = json!({
        "role": "grunt",
        "kind": "feature",
        "paths": ["src/a.rs"],
        "checks": ["cargo test"],
        "max_turns": 5,
        "max_repairs": 1,
        "max_minutes": 10,
        "max_total_tokens": 1000,
        "max_cost": 0.5,
        "escalate": true,
        "ask": false,
        "verify": true,
    });
    let file = parse_json(&json!({ "defaults": defaults, "orders": [] }).to_string());
    let folded = file.fold(order("a"));
    for key in DEFAULTS {
        assert_eq!(folded[key], defaults[key], "{key} wasn't folded in");
    }
}

#[test]
fn an_orders_own_value_wins_even_false_or_empty() {
    let file = parse_json(
        &json!({
            "defaults": {
                "role": "grunt",
                "escalate": true,
                "checks": ["cargo test"],
                "paths": ["src/a.rs"],
            },
            "orders": [],
        })
        .to_string(),
    );
    let own = json!({
        "id": "a",
        "goal": "Do it",
        "write_scope": ["src/**"],
        "role": "chief",
        "escalate": false,
        "checks": [],
        "paths": [],
    });
    let folded = file.fold(own);
    assert_eq!(folded["role"], "chief");
    assert_eq!(folded["escalate"], false);
    assert_eq!(folded["checks"], json!([]));
    assert_eq!(folded["paths"], json!([]));
}

#[test]
fn the_shared_context_goes_before_the_orders_own() {
    let file = parse_json(
        &json!({
            "context": "Shared text.\n",
            "orders": [],
        })
        .to_string(),
    );
    let with_own = file.fold(json!({ "id": "a", "context": "Own text." }));
    assert_eq!(with_own["context"], "Shared text.\n\nOwn text.");
    let alone = file.fold(json!({ "id": "a" }));
    assert_eq!(alone["context"], "Shared text.");
    let blank = file.fold(json!({ "id": "a", "context": "  \n" }));
    assert_eq!(blank["context"], "Shared text.");
}

#[test]
fn an_order_with_no_shared_context_keeps_its_own() {
    let file = parse_json(&json!({ "orders": [] }).to_string());
    assert_eq!(file.context(), None);
    let folded = file.fold(json!({ "id": "a", "context": "Own text." }));
    assert_eq!(folded["context"], "Own text.");
    let none = file.fold(json!({ "id": "a" }));
    assert!(none.get("context").is_none());
}

#[test]
fn notes_are_read_and_left_out_of_the_resolved_plan() {
    let file = parse_json(
        &json!({
            "name": "asked",
            "notes": "Goal.\n\nDecided: keep the ids.",
            "orders": [order("a")],
        })
        .to_string(),
    );
    assert_eq!(file.notes(), Some("Goal.\n\nDecided: keep the ids."));
    assert!(file.resolved().get("notes").is_none());
    assert!(file.plan().is_ok());
    let text = file.to_toml();
    assert!(text.contains("notes ="), "{text}");
    assert!(
        text.find("name =").unwrap() < text.find("notes =").unwrap(),
        "{text}"
    );
    let back = parse_toml(&text);
    assert_eq!(back.notes(), file.notes());
    assert_eq!(back, file);
}

#[test]
fn notes_of_the_wrong_type_is_a_problem() {
    let file = parse_json(&json!({ "notes": 42, "orders": [order("a")] }).to_string());
    let problems = file.plan().unwrap_err();
    assert!(
        problems.iter().any(|p| p == "notes: must be a string"),
        "{problems:#?}"
    );
}

#[test]
fn a_blank_context_is_none() {
    let file = parse_json(&json!({ "context": "  \n\t" }).to_string());
    assert_eq!(file.context(), None);
}

#[test]
fn the_shared_context_is_folded_in_once() {
    let file = parse_json(
        &json!({
            "context": "Shared.",
            "orders": [order("a"), order("b")],
        })
        .to_string(),
    );
    let plan = file.plan().unwrap();
    for o in &plan.orders {
        assert_eq!(o.order.context.as_deref(), Some("Shared."));
    }
    let resolved = file.resolved();
    assert!(resolved.get("context").is_none());
    assert!(resolved.get("defaults").is_none());
    assert_eq!(resolved["orders"][0]["context"], "Shared.");
}

#[test]
fn an_unknown_key_in_defaults_is_a_problem() {
    let file = parse_json(
        &json!({
            "defaults": { "role": "grunt", "colour": "red" },
            "orders": [order("a")],
        })
        .to_string(),
    );
    let problems = file.plan().unwrap_err();
    assert!(
        problems
            .iter()
            .any(|p| p == "defaults.colour: not something an order can take from the plan"),
        "{problems:#?}"
    );
}

#[test]
fn an_unknown_key_in_the_plan_and_in_an_order_is_a_problem() {
    let file = parse_json(
        &json!({
            "nmae": "typo",
            "orders": [{
                "id": "a",
                "goal": "Do it",
                "write_scope": ["src/**"],
                "checks": ["cargo test"],
                "depends_on": ["b"],
            }],
        })
        .to_string(),
    );
    let problems = file.plan().unwrap_err();
    assert!(problems.iter().any(|p| p.contains("nmae")), "{problems:#?}");
    assert!(
        problems
            .iter()
            .any(|p| p.contains("a:") && p.contains("depends_on")),
        "{problems:#?}"
    );
}

#[test]
fn a_wrong_type_names_the_order() {
    let file = parse_json(
        &json!({
            "orders": [{
                "id": "build",
                "goal": "Do it",
                "write_scope": ["src/**"],
                "checks": ["cargo test"],
                "max_turns": "many",
            }],
        })
        .to_string(),
    );
    let problems = file.plan().unwrap_err();
    assert!(
        problems.iter().any(|p| p.starts_with("build: ")),
        "{problems:#?}"
    );
}

#[test]
fn an_order_with_no_id_is_named_by_its_place() {
    let file = parse_json(
        &json!({
            "orders": [{
                "goal": "Do it",
                "write_scope": ["src/**"],
                "checks": ["cargo test"],
                "max_turns": "many",
            }],
        })
        .to_string(),
    );
    let problems = file.plan().unwrap_err();
    assert!(
        problems.iter().any(|p| p.starts_with("orders[0]: ")),
        "{problems:#?}"
    );
}

#[test]
fn defaults_and_context_of_the_wrong_type_are_problems() {
    let file = parse_json(&json!({ "defaults": [], "context": 3 }).to_string());
    let problems = file.plan().unwrap_err();
    assert!(
        problems.iter().any(|p| p.starts_with("defaults:")),
        "{problems:#?}"
    );
    assert!(
        problems.iter().any(|p| p.starts_with("context:")),
        "{problems:#?}"
    );
}

#[test]
fn the_same_plan_from_toml_and_json_is_the_same() {
    let json = json!({
        "name": "orders-pagination",
        "checks": ["cargo test -- orders::"],
        "context": "Page numbers start at 1.",
        "defaults": { "kind": "feature", "max_cost": 0.3 },
        "orders": [{
            "id": "query",
            "goal": "Add page and page_size to OrderQuery",
            "write_scope": ["src/orders/query.rs"],
            "checks": ["cargo test -- orders::query"],
        }],
    });
    let toml = r#"
name = "orders-pagination"
checks = ["cargo test -- orders::"]
context = "Page numbers start at 1."

[defaults]
kind = "feature"
max_cost = 0.3

[[orders]]
id = "query"
goal = "Add page and page_size to OrderQuery"
write_scope = ["src/orders/query.rs"]
checks = ["cargo test -- orders::query"]
"#;
    let from_json = parse_json(&json.to_string()).plan().unwrap();
    let from_toml = parse_toml(toml).plan().unwrap();
    assert_eq!(
        serde_json::to_value(&from_json).unwrap(),
        serde_json::to_value(&from_toml).unwrap()
    );
    assert_eq!(from_json.orders[0].order.kind.as_deref(), Some("feature"));
    assert_eq!(from_json.orders[0].order.max_cost, Some(0.3));
}

#[test]
fn broken_toml_names_the_line() {
    let text = "name = \"x\"\n\n[[orders]\nid = \"a\"\n";
    let err = PlanFile::parse(text, Format::Toml).unwrap_err().to_string();
    assert!(err.contains("isn't valid TOML"), "{err}");
    assert!(err.contains("line 3"), "{err}");
}

#[test]
fn broken_json_says_so() {
    let err = PlanFile::parse("{ nope", Format::Json)
        .unwrap_err()
        .to_string();
    assert!(err.contains("isn't valid JSON"), "{err}");
}

#[test]
fn something_that_isnt_an_object_is_an_error() {
    assert!(PlanFile::parse("[1, 2]", Format::Json).is_err());
    assert!(PlanFile::parse("\"just a string\"", Format::Json).is_err());
}

#[test]
fn format_of_reads_the_extension_and_stdin() {
    assert_eq!(Format::of(Path::new("plan.toml"), ""), Format::Toml);
    assert_eq!(Format::of(Path::new("plan.json"), ""), Format::Json);
    assert_eq!(Format::of(Path::new("plan"), ""), Format::Json);
    assert_eq!(
        Format::of(Path::new("-"), "  \n{ \"orders\": [] }"),
        Format::Json
    );
    assert_eq!(Format::of(Path::new("-"), "name = \"x\""), Format::Toml);
    assert_eq!(Format::of(Path::new("-"), ""), Format::Toml);
}

#[test]
fn to_toml_round_trips_awkward_texts() {
    let file = parse_json(
        &json!({
            "name": "tricky",
            "context": "Line one.\nLine two with \"quotes\" and a backslash \\ and '''.",
            "defaults": { "kind": "feature" },
            "orders": [{
                "id": "a",
                "goal": "Say \"hi\" \\ and '''\nand a second line",
                "write_scope": ["src/**"],
                "checks": ["cargo test"],
                "context": "Own\ncontext",
            }],
        })
        .to_string(),
    );
    let text = file.to_toml();
    let back = parse_toml(&text);
    assert_eq!(back, file);
}

#[test]
fn to_toml_shows_a_multi_line_context_as_a_multi_line_string() {
    let file = parse_json(
        &json!({
            "context": "First line.\nSecond line.",
            "orders": [order("a")],
        })
        .to_string(),
    );
    let text = file.to_toml();
    assert!(text.contains("\"\"\"") || text.contains("'''"), "{text}");
    assert!(text.contains("First line.\nSecond line."), "{text}");
}

#[test]
fn to_toml_puts_the_keys_in_a_fixed_order() {
    let file = parse_json(
        &json!({
            "orders": [{
                "checks": ["cargo test"],
                "write_scope": ["src/**"],
                "goal": "Do it",
                "id": "a",
                "needs": [],
                "role": "grunt",
            }],
            "defaults": { "kind": "feature" },
            "context": "Shared.",
            "checks": ["cargo test"],
            "name": "ordered",
        })
        .to_string(),
    );
    let text = file.to_toml();
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle} missing from {text}"))
    };
    assert!(at("name =") < at("checks ="));
    assert!(at("checks =") < at("context ="));
    assert!(at("context =") < at("[defaults]"));
    assert!(at("[defaults]") < at("[[orders]]"));
    let order = &text[at("[[orders]]")..];
    let at = |needle: &str| {
        order
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} missing from {order}"))
    };
    assert!(at("id =") < at("needs ="));
    assert!(at("needs =") < at("role ="));
    assert!(at("role =") < at("goal ="));
    assert!(at("goal =") < at("write_scope ="));
    assert!(at("write_scope =") < at("checks ="));
}

#[test]
fn to_toml_leaves_out_nulls() {
    let file = parse_json(
        &json!({
            "name": null,
            "orders": [{
                "id": "a",
                "goal": "Do it",
                "write_scope": ["src/**"],
                "checks": ["cargo test"],
                "role": null,
            }],
        })
        .to_string(),
    );
    let text = file.to_toml();
    assert!(!text.contains("null"), "{text}");
    assert!(!text.contains("role"), "{text}");
    let back = parse_toml(&text);
    assert_eq!(
        serde_json::to_value(back.plan().unwrap()).unwrap(),
        serde_json::to_value(file.plan().unwrap()).unwrap()
    );
}

/// A long text goes in a block, where an apostrophe someone types later doesn't end it.
#[test]
fn a_long_text_is_written_as_a_block() {
    let long = "It doesn't end here, and \"quotes\" are fine. ".repeat(4);
    let tricky = format!("{long}'''");
    // A line that looks like a long text of its own, inside a text of several lines.
    let inner = format!(
        "Write this:\nx = \"{long_word}\"\ny = '{long_word}'\n",
        long_word = "a".repeat(120)
    );
    let given = json!({ "context": long, "notes": inner, "orders": [{
        "id": "a", "goal": long, "context": tricky, "write_scope": ["src/**"], "checks": ["cargo test"],
    }] });
    let text = parse_json(&given.to_string()).to_toml();
    assert!(text.contains("goal = '''\nIt doesn't end here"), "{text}");
    // What a block can't hold is written as before, and all of it reads back as it was.
    assert_eq!(parse_toml(&text).to_json(), given);
}
