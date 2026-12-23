//! `src/web/phone.rs`.

use orkestr8r::web::phone::{address, qr};

const GOOD: &str = r#"{
  "BackendState": "Running",
  "Self": { "DNSName": "laptop.tail1234.ts.net.", "HostName": "laptop" }
}"#;

#[test]
fn address_is_the_self_dns_name_without_its_trailing_dot() {
    assert_eq!(address(GOOD).unwrap(), "https://laptop.tail1234.ts.net");
}

#[test]
fn address_ignores_what_tailscale_warns_about() {
    let warned = format!("Warning: client version differs\n{GOOD}\n# Health check: DNS\n");
    assert_eq!(address(&warned).unwrap(), "https://laptop.tail1234.ts.net");
}

#[test]
fn address_says_when_tailscale_is_stopped() {
    let stopped = r#"{"BackendState": "Stopped", "Self": {"DNSName": "laptop.tail1234.ts.net."}}"#;
    let err = address(stopped).unwrap_err();
    assert_eq!(err, "Tailscale isn't running: BackendState is Stopped");
}

#[test]
fn address_says_when_there_is_no_dns_name() {
    for status in [
        r#"{"BackendState": "Running", "Self": {}}"#,
        r#"{"BackendState": "Running", "Self": {"DNSName": ""}}"#,
        r#"{"BackendState": "Running"}"#,
    ] {
        let err = address(status).unwrap_err();
        assert_eq!(
            err,
            "Tailscale gives this machine no name: turn on MagicDNS"
        );
    }
}

#[test]
fn address_says_when_the_output_is_not_json() {
    let err = address("tailscale: command not found").unwrap_err();
    assert!(!err.is_empty());
    assert!(!err.contains('\n'), "{err}");
}

#[test]
fn qr_is_a_square_of_blocks_with_a_quiet_zone() {
    let link = format!(
        "https://laptop.tail1234.ts.net/#token={}",
        "0123456789abcdef".repeat(4)
    );
    let code = qr(&link).unwrap();
    let lines: Vec<&str> = code.lines().collect();
    assert!(lines.len() > 20, "{} lines", lines.len());
    let width = lines[0].chars().count();
    for line in &lines {
        assert_eq!(line.chars().count(), width, "{line:?}");
        assert!(
            line.chars()
                .all(|c| matches!(c, ' ' | '\u{2580}' | '\u{2584}' | '\u{2588}')),
            "{line:?}"
        );
    }
    assert!(
        lines[0].chars().all(|c| c == '\u{2588}'),
        "the quiet zone: {:?}",
        lines[0]
    );
}
