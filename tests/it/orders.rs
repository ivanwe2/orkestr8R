//! A refused check says how to allow it (v0.9 T10): the `ork init --allow` line, for a
//! command that is simply not on the list, and not for a shell metacharacter.

use orkestr8r::config::OrkConfig;
use orkestr8r::env::Env;
use orkestr8r::orders::{Order, validate};
use orkestr8r::plans::{Plan, PlanOrder};
use orkestr8r::process::CommandPolicy;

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
