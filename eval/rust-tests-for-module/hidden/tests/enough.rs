//! The hidden check: tests/parse.rs must really test `parse_pairs`, not just exist.

#[test]
fn the_tests_are_there_and_they_call_parse_pairs() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/parse.rs");
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{} could not be read: {e}", path));
    let tests = text.matches("#[test]").count();
    assert!(
        tests >= 5,
        "tests/parse.rs has {tests} #[test] functions, at least 5 are needed"
    );
    let calls = text.matches("parse_pairs").count();
    assert!(
        calls >= 5,
        "tests/parse.rs calls parse_pairs {calls} times, at least 5 are needed"
    );
}