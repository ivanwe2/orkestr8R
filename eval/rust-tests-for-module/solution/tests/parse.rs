use parsekv::parse_pairs;

/// Builds the expected pairs from `&[(&str, &str)]`.
fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn two_pairs() {
    assert_eq!(parse_pairs("a=1; b=2"), pairs(&[("a", "1"), ("b", "2")]));
}

#[test]
fn spaces_around_keys_and_values_are_trimmed() {
    assert_eq!(parse_pairs("  a = 1 ;b=  2"), pairs(&[("a", "1"), ("b", "2")]));
}

#[test]
fn an_empty_segment_is_skipped() {
    assert_eq!(
        parse_pairs("a=1;;  ;b=2"),
        pairs(&[("a", "1"), ("b", "2")])
    );
}

#[test]
fn a_value_with_an_equals_sign_is_kept_whole() {
    assert_eq!(
        parse_pairs("url=http://x/y?a=1&b=2"),
        pairs(&[("url", "http://x/y?a=1&b=2")])
    );
}

#[test]
fn a_segment_without_an_equals_sign_is_skipped() {
    assert_eq!(parse_pairs("a=1; oops; b=2"), pairs(&[("a", "1"), ("b", "2")]));
}