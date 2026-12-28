//! One order for many files (v1.0): `each` in a plan.

use orkestr8r::cli::exit;
use orkestr8r::plan_file::{Format, PlanFile};
use orkestr8r::plans::Plan;
use serde_json::json;

use crate::support::cli::run_cli;
use crate::support::workspace::{Workspace, json_lines};

const PLAN: &str = r#"
checks = ["git grep -q x"]
context = "The style of tests/a.test.ts."

[defaults]
kind = "test"
checks = ["vitest run tests/{each.name}.test.ts"]

[[orders]]
id = "tests"
each = [
  "src/lib/calendarUtils.ts",
  { file = "src/map/index.ts", name = "map", context = "{each.file} has a bug on line 3: leave it." },
]
goal = "Write tests/{each.name}.test.ts for {each.file} (in {each.dir}); `${name}` in it is code, and so is {name}."
paths = ["{each.file}"]
write_scope = ["tests/{each.name}.test.ts"]

[[orders]]
id = "docs"
needs = ["tests"]
goal = "Say in the README how to run them"
write_scope = ["README.md"]
"#;

fn plan(text: &str) -> Result<Plan, Vec<String>> {
    PlanFile::parse(text, Format::Toml).unwrap().plan()
}

#[test]
fn one_order_becomes_one_for_each_file() {
    let plan = plan(PLAN).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["tests-calendar-utils", "tests-map", "docs"]);
    let first = &plan.orders[0].order;
    assert_eq!(
        first.goal,
        "Write tests/calendarUtils.test.ts for src/lib/calendarUtils.ts (in src/lib); `${name}` in it is code, and so is {name}."
    );
    assert_eq!(first.paths, ["src/lib/calendarUtils.ts"]);
    assert_eq!(first.write_scope, ["tests/calendarUtils.test.ts"]);
    // From the defaults, and filled in all the same.
    assert_eq!(first.checks, ["vitest run tests/calendarUtils.test.ts"]);
    assert_eq!(first.kind.as_deref(), Some("test"));
    assert_eq!(
        first.context.as_deref(),
        Some("The style of tests/a.test.ts.")
    );
    let second = &plan.orders[1].order;
    assert_eq!(second.write_scope, ["tests/map.test.ts"]);
    assert_eq!(
        second.context.as_deref(),
        Some("The style of tests/a.test.ts.\n\nsrc/map/index.ts has a bug on line 3: leave it.")
    );
    // What needs the one needs them all.
    assert_eq!(plan.orders[2].needs, ["tests-calendar-utils", "tests-map"]);
}

#[test]
fn the_ids_are_short_and_nobody_has_the_same() {
    let long = "a-name-that-goes-on-and-on-for-more-than-that";
    let text = format!(
        r#"
[[orders]]
id = "t"
each = ["a/{long}.ts", "b/{long}.ts", "a/x.ts", "b/x.ts", "c/ÄÖ.ts", ".env"]
goal = "{{each.file}}"

[[orders]]
id = "t-x-2"
goal = "mine"
"#
    );

    let plan = plan(&text).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "t-a-name-that-goes-on-and-on-for",
            "t-a-name-that-goes-on-and-on-f-2",
            "t-x",
            "t-x-3",
            "t-2",
            "t-env",
            "t-x-2"
        ]
    );
    assert!(ids.iter().all(|id| id.len() <= 32), "{ids:?}");
}

#[test]
fn what_is_wrong_with_an_each_is_said() {
    for (order, what) in [
        (
            r#"each = ["a.ts"]
goal = "Write tests for {file}""#,
            "tests: each: every order would have the same goal: say {each.file} or {each.name}",
        ),
        (
            r#"each = []
goal = "{each.file}""#,
            "tests: each: a list of files",
        ),
        (
            r#"each = "src/*.ts"
goal = "{each.file}""#,
            "tests: each: a list of files",
        ),
        (
            r#"each = [{ path = "a.ts" }]
goal = "{each.file}""#,
            "tests: each: `path`: an entry is a file, or { file =",
        ),
        (
            r#"each = [" "]
goal = "{each.file}""#,
            "tests: each: an entry is a file",
        ),
    ] {
        let problems = plan(&format!("[[orders]]\nid = \"tests\"\n{order}\n")).unwrap_err();
        assert!(
            problems.iter().any(|problem| problem.starts_with(what)),
            "{what}: {problems:?}"
        );
    }
}

/// Everything after the file sees ordinary orders.
#[tokio::test]
async fn a_plan_with_each_is_checked_order_by_order() {
    let ws = Workspace::new("http://127.0.0.1:9", &["git grep"]);
    ws.write("src/a.txt", "a\n");
    ws.commit("initial");
    let order = json!({
        "id": "sum",
        "each": ["src/a.txt", "src/gone.txt"],
        "goal": "Add Sum to {each.file}",
        "paths": ["{each.file}"],
        "write_scope": ["{each.file}"],
        "checks": ["git grep -q Sum -- {each.file}"],
    });
    ws.write("plan.json", &json!({ "orders": [order] }).to_string());

    let out = run_cli(
        &["plan", "check", "plan.json", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    let error = result.to_string();
    assert!(
        error.contains("sum-gone: paths: src/gone.txt not found"),
        "{error}"
    );
    assert!(!error.contains("sum-a:"), "{error}");
}
