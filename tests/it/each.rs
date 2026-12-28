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

#[test]
fn folders_with_and_without_a_slash_at_the_end() {
    let text = r#"
[[orders]]
id = "t"
each = ["src/lib/", "src/lib", "src/lib/file.ts", "file.ts", "src/"]
goal = "{each.file} in {each.dir} as {each.name}"
"#;

    let plan = plan(text).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["t-lib", "t-lib-2", "t-file", "t-file-2", "t-src"]);
    let goals: Vec<&str> = plan.orders.iter().map(|o| o.order.goal.as_str()).collect();
    assert_eq!(
        goals,
        [
            "src/lib/ in src as lib",
            "src/lib in src as lib",
            "src/lib/file.ts in src/lib as file",
            "file.ts in . as file",
            "src/ in . as src",
        ]
    );
}

#[test]
fn names_with_dots_spaces_and_capitals() {
    let text = r#"
[[orders]]
id = "t"
each = [
  "src/my.file.name.ts",
  "src/My File.ts",
  "src/file2Name.ts",
  "src/ABCDef.ts",
  "src/v2Beta.ts",
  ".hidden.ts",
  ".ts",
  "src/a--b__c.ts",
]
goal = "{each.name}|{each.file}|{each.dir}"
"#;

    let plan = plan(text).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "t-my-file-name",
            "t-my-file",
            "t-file2-name",
            "t-abcdef",
            "t-v2-beta",
            "t-hidden",
            "t-ts",
            "t-a-b-c",
        ]
    );
    let goals: Vec<&str> = plan.orders.iter().map(|o| o.order.goal.as_str()).collect();
    assert_eq!(
        goals,
        [
            "my.file.name|src/my.file.name.ts|src",
            "My File|src/My File.ts|src",
            "file2Name|src/file2Name.ts|src",
            "ABCDef|src/ABCDef.ts|src",
            "v2Beta|src/v2Beta.ts|src",
            ".hidden|.hidden.ts|.",
            ".ts|.ts|.",
            "a--b__c|src/a--b__c.ts|src",
        ]
    );
}

#[test]
fn an_entry_name_with_spaces_around_it() {
    let text = r#"
[[orders]]
id = "t"
each = [
  "  src/plain.ts  ",
  { file = "  src/spaced.ts  ", name = "  Spaced Name  ", context = "  about {each.file}  " },
  { file = "src/blank-name.ts", name = "   " },
]
goal = "{each.file} {each.name} {each.dir}"
"#;

    let plan = plan(text).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["t-plain", "t-spaced-name", "t-blank-name"]);
    let goals: Vec<&str> = plan.orders.iter().map(|o| o.order.goal.as_str()).collect();
    assert_eq!(
        goals,
        [
            "src/plain.ts plain src",
            "src/spaced.ts Spaced Name src",
            "src/blank-name.ts blank-name src",
        ]
    );
    assert_eq!(
        plan.orders[1].order.context.as_deref(),
        Some("about src/spaced.ts")
    );
    assert_eq!(plan.orders[0].order.context, None);
    assert_eq!(plan.orders[2].order.context, None);
}

/// The routes of Next.js and SvelteKit: `[id]` in a scope is the folder of that name, not "an i or a d".
#[test]
fn a_file_with_brackets_in_its_name_is_in_its_own_scope() {
    use orkestr8r::tools::guard::scope_set;
    let text = r#"
[[orders]]
id = "pages"
each = ["app/[id]/page.tsx", "app/blog/[user-id]/page.tsx", "app/[[...slug]]/page.tsx"]
goal = "Mend {each.file}"
write_scope = ["{each.file}", "{each.dir}/parts/**"]
checks = ["git grep -q x"]
"#;
    let plan = plan(text).unwrap();
    assert_eq!(plan.orders.len(), 3);
    for (order, dir) in
        plan.orders
            .iter()
            .zip(["app/[id]", "app/blog/[user-id]", "app/[[...slug]]"])
    {
        let scope = &order.order.write_scope;
        let set = scope_set(scope).unwrap_or_else(|err| panic!("{scope:?}: {err:#}"));
        assert!(set.is_match(format!("{dir}/page.tsx")), "{scope:?}");
        assert!(set.is_match(format!("{dir}/parts/a/b.tsx")), "{scope:?}");
        assert!(!set.is_match("app/other/page.tsx"), "{scope:?}");
    }
    // And it's still a choice of letters.
    let letters = scope_set(&["src/[ab].rs".to_string()]).unwrap();
    assert!(letters.is_match("src/a.rs") && !letters.is_match("src/c.rs"));
}

#[test]
fn needs_naming_an_order_that_isnt_there_are_left_as_they_are() {
    let text = r#"
[[orders]]
id = "tests"
each = ["src/a.ts"]
goal = "{each.file}"

[[orders]]
id = "docs"
needs = ["tests", "gone", "tests-a", "also-gone"]
goal = "Say how to run them"

[[orders]]
id = "fix"
each = ["src/b.ts"]
needs = ["gone"]
goal = "{each.file}"
"#;

    let plan = plan(text).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["tests-a", "docs", "fix-b"]);
    // The one that is there unfolds; the rest stay, in place and in order.
    assert_eq!(
        plan.orders[1].needs,
        ["tests-a", "gone", "tests-a", "also-gone"]
    );
    // An `each` order's own needs go to each of its orders, unfolded as well.
    assert_eq!(plan.orders[2].needs, ["gone"]);
}

#[test]
fn two_orders_that_each_have_each() {
    let text = r#"
[[orders]]
id = "tests"
each = ["src/a.ts", "src/b.ts"]
goal = "Test {each.file}"

[[orders]]
id = "docs"
each = ["src/a.md", "src/b.md"]
needs = ["tests"]
goal = "Document {each.file}"

[[orders]]
id = "all"
needs = ["tests", "docs"]
goal = "Say both are done"
"#;

    let plan = plan(text).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["tests-a", "tests-b", "docs-a", "docs-b", "all"]);
    let goals: Vec<&str> = plan.orders.iter().map(|o| o.order.goal.as_str()).collect();
    assert_eq!(
        goals,
        [
            "Test src/a.ts",
            "Test src/b.ts",
            "Document src/a.md",
            "Document src/b.md",
            "Say both are done",
        ]
    );
    // Each `docs` order needs all the `tests` orders, not just one.
    assert_eq!(plan.orders[2].needs, ["tests-a", "tests-b"]);
    assert_eq!(plan.orders[3].needs, ["tests-a", "tests-b"]);
    // And `all` needs both unfoldings, in the order it named them.
    assert_eq!(
        plan.orders[4].needs,
        ["tests-a", "tests-b", "docs-a", "docs-b"]
    );
}

#[test]
fn ids_at_the_32_char_edge() {
    let text = format!(
        r#"
[[orders]]
id = "t"
each = ["a/{}.ts", "b/{}.ts", "c/{}-b.ts"]
goal = "{{each.file}}"
"#,
        "a".repeat(30),
        "a".repeat(31),
        "a".repeat(29),
    );

    let plan = plan(&text).unwrap();

    let ids: Vec<&str> = plan.orders.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            format!("t-{}", "a".repeat(30)),
            format!("t-{}-2", "a".repeat(28)),
            format!("t-{}", "a".repeat(29)),
        ]
    );
    assert_eq!(ids[0].len(), 32);
    assert_eq!(ids[1].len(), 32);
    assert_eq!(ids[2].len(), 31);
}
