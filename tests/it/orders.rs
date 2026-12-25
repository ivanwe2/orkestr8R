//! A refused check says how to allow it (v0.9 T10): the `ork init --allow` line, for a
//! command that is simply not on the list, and not for a shell metacharacter.

use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::orders::{Order, validate};
use orkestr8r::plans::{Plan, PlanOrder};
use orkestr8r::process::CommandPolicy;

use crate::support::temp_repo::TempRepo;

fn order_with(check: &str) -> Order {
    Order {
        goal: "Do it".into(),
        write_scope: vec!["src/**".into()],
        checks: vec![check.into()],
        ..Order::default()
    }
}

#[test]
fn a_refused_check_of_an_order_ends_with_the_allow_line() {
    let policy = CommandPolicy::new(&["cargo test".to_string()]);
    let problems = validate(
        &order_with("npm test --prefix web"),
        std::path::Path::new("."),
        &policy,
    );

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].ends_with(r#"to allow it: ork init --allow "npm test""#),
        "{}",
        problems[0]
    );
}

#[test]
fn a_refused_check_with_a_metacharacter_gets_no_allow_line() {
    let policy = CommandPolicy::new(&["cargo test".to_string()]);
    let problems = validate(
        &order_with("cargo test && curl x"),
        std::path::Path::new("."),
        &policy,
    );

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("metacharacter"), "{}", problems[0]);
    assert!(!problems[0].contains("ork init --allow"), "{}", problems[0]);
}

#[test]
fn a_refused_plan_check_ends_with_the_allow_line() {
    let plan = Plan {
        checks: vec!["python -m pytest -q".into()],
        orders: vec![PlanOrder {
            id: "one".into(),
            order: order_with("cargo test"),
            ..PlanOrder::default()
        }],
        ..Plan::default()
    };
    let policy = CommandPolicy::new(&["cargo test".to_string()]);
    let problems = orkestr8r::plans::validate(
        &plan,
        std::path::Path::new("."),
        &policy,
        &OrkConfig::default(),
        &Env::from_process(),
    );

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].ends_with(r#"to allow it: ork init --allow "python -m pytest""#),
        "{}",
        problems[0]
    );
}

/// Checks run in the root: one for a project in a folder has to say where it is.
#[test]
fn a_check_whose_project_is_in_a_folder_says_how_to_name_it() {
    let repo = TempRepo::with_files(&[
        ("server/Cargo.toml", "[package]"),
        ("web/package.json", "{}"),
        ("src/a.txt", "a"),
    ]);
    let policy = CommandPolicy::new(&["cargo test".to_string(), "npm run".to_string()]);
    let problems = |check: &str| validate(&order_with(check), &repo.path, &policy).join("; ");

    assert!(problems("cargo test --locked").contains("`--manifest-path server/Cargo.toml`"));
    assert!(
        problems("npm run test")
            .contains("its package.json is in web/: say so with `--prefix web`")
    );
    for fine in [
        "cargo test --manifest-path server/Cargo.toml",
        "cargo test --manifest-path=server/Cargo.toml",
        "npm run test --prefix web",
    ] {
        assert_eq!(problems(fine), "", "{fine}");
    }
    // An order that makes the project in the root itself.
    let mut order = order_with("cargo test");
    order.write_scope.push("Cargo.toml".into());
    assert!(validate(&order, &repo.path, &policy).is_empty());

    // The same for a plan's own checks.
    let plan = Plan {
        checks: vec!["npm run test".into()],
        orders: vec![PlanOrder {
            id: "one".into(),
            order: order_with("cargo test --manifest-path server/Cargo.toml"),
            ..PlanOrder::default()
        }],
        ..Plan::default()
    };
    let config = OrkConfig::default();
    let env = Env::from_process();
    let found = orkestr8r::plans::validate(&plan, &repo.path, &policy, &config, &env).join("; ");
    assert!(found.contains("checks: npm run test: "), "{found}");

    // With one in the root, it's the root's business.
    repo.write("Cargo.toml", "[workspace]");
    assert_eq!(problems("cargo test --locked"), "");
}
