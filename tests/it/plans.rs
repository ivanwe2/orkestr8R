//! Plans (v0.6): `ork plan check` and the plan file's validation.

use orkestr8r::plans::scopes_may_overlap;

use crate::support::cli::run_cli;
use crate::support::workspace::Workspace;

fn plan_json(orders: serde_json::Value) -> String {
    serde_json::to_string_pretty(&serde_json::json!({ "orders": orders })).unwrap()
}

#[tokio::test]
async fn a_good_plan_lists_its_orders_by_their_needs() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let plan = plan_json(serde_json::json!([
        {
            "id": "api",
            "needs": ["query"],
            "goal": "Expose the query",
            "write_scope": ["src/api/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "query",
            "goal": "Add the query",
            "write_scope": ["src/query/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "docs",
            "goal": "Write the docs",
            "write_scope": ["src/**"],
            "checks": ["git grep -q x"],
        },
    ]));
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan).unwrap();

    let out = run_cli(
        &["plan", "check", "--json", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let result = out
        .stdout
        .lines()
        .last()
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .expect("a result line");
    let ids: Vec<&str> = result["data"]["orders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["query", "api", "docs"]);
    let docs = result["data"]["orders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "docs")
        .unwrap();
    let mut overlaps: Vec<&str> = docs["may_overlap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    overlaps.sort();
    assert_eq!(overlaps, ["api", "query"]);
}

#[tokio::test]
async fn a_bad_plan_says_every_problem_at_once() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let plan = plan_json(serde_json::json!([
        {
            "id": "a",
            "needs": ["b", "missing"],
            "goal": "First",
            "write_scope": ["src/a/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "b",
            "needs": ["a"],
            "goal": "Second",
            "write_scope": ["src/b/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "a",
            "goal": "Twice",
            "write_scope": ["src/a/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "empty",
            "goal": "",
            "write_scope": ["src/empty/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "rm",
            "goal": "Refused check",
            "write_scope": ["src/rm/**"],
            "checks": ["rm -rf x"],
        },
        {
            "id": "roled",
            "goal": "Unknown role",
            "write_scope": ["src/roled/**"],
            "checks": ["git grep -q x"],
            "role": "nobody",
        },
    ]));
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan).unwrap();

    let out = run_cli(
        &["plan", "check", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 1);
    let result = out
        .stdout
        .lines()
        .last()
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok());
    let text = format!(
        "{}{}",
        out.stderr,
        result.map(|r| r.to_string()).unwrap_or_default()
    );
    for word in [
        "missing",
        "cycle",
        "used twice",
        "goal",
        "rm -rf x",
        "nobody",
    ] {
        assert!(text.contains(word), "no {word:?} in:\n{text}");
    }
}

#[test]
fn scopes_may_overlap_by_their_literal_parts() {
    let globs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    assert!(scopes_may_overlap(
        &globs(&["src/**"]),
        &globs(&["src/a.rs"])
    ));
    assert!(!scopes_may_overlap(
        &globs(&["src/a/**"]),
        &globs(&["src/b/**"])
    ));
    assert!(scopes_may_overlap(
        &globs(&["docs/api.md"]),
        &globs(&["docs/api.md"])
    ));
    assert!(scopes_may_overlap(
        &globs(&["src/a*.rs"]),
        &globs(&["src/b.rs"])
    ));
    // Two files in the same folder don't.
    assert!(!scopes_may_overlap(
        &globs(&["docs/api.md"]),
        &globs(&["docs/other.md"])
    ));
    // A wildcard inside the first component may match any folder.
    assert!(scopes_may_overlap(
        &globs(&["src*"]),
        &globs(&["srcfoo/x.rs"])
    ));
    // A file and a folder's glob, by components, not characters.
    assert!(!scopes_may_overlap(
        &globs(&["src/a.rs"]),
        &globs(&["src/ab/**"])
    ));
}
