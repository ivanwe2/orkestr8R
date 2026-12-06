/// Parses "a=1; b=2" into pairs: segments split on ';', each trimmed; empty segments skipped; key
/// and value split at the first '=' and trimmed; a segment without '=' is skipped.
pub fn parse_pairs(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for segment in input.split(';') {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let (key, value) = match segment.split_once('=') {
            Some(pair) => pair,
            None => continue,
        };
        out.push((key.trim().to_string(), value.trim().to_string()));
    }
    out
}