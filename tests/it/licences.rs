//! `ork license` prints the licences of what's in the program. A new package that isn't there fails here.

use std::path::PathBuf;

use orkestr8r::cli::commands::license::OTHERS;
use orkestr8r::cli::exit;
use orkestr8r::env::Env;

use crate::support::cli::run_cli;

fn repo_file(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap()
}

#[test]
fn every_package_is_named() {
    let words = |c: char| c.is_whitespace() || c == ',';
    let named: std::collections::HashSet<&str> = OTHERS.split(words).collect();
    let lock = repo_file("Cargo.lock");
    let names = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \""));
    let names: Vec<&str> = names.map(|name| name.trim_end_matches('"')).collect();
    assert!(names.len() > 200, "{names:?}");

    let missing: Vec<&&str> = names
        .iter()
        .filter(|name| **name != "orkestr8r" && !named.contains(**name))
        .collect();
    assert!(missing.is_empty(), "run scripts/licences.mjs: {missing:?}");
    // The war room's page.
    let web: serde_json::Value = serde_json::from_str(&repo_file("web/package.json")).unwrap();
    for name in web["dependencies"].as_object().unwrap().keys() {
        assert!(OTHERS.contains(&format!("{name} (npm)")), "{name}");
    }
}

#[tokio::test]
async fn ork_license_prints_them() {
    let out = run_cli(&["license"], &std::env::temp_dir(), Env::default()).await;

    assert_eq!(out.code, exit::OK);
    assert!(
        out.stdout.starts_with("MIT License"),
        "{}",
        &out.stdout[..80]
    );
    assert!(out.stdout.contains("react (npm)"));
}
