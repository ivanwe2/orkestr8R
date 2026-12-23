//! The link for your phone: this machine's Tailscale address, and the link as a code to scan.

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;
use qrcode::types::EcLevel;

/// This machine's address on the Tailscale network, from `tailscale status --json`: `https://NAME`,
/// where NAME is `Self.DNSName` without its trailing dot.
pub fn address(status_json: &str) -> Result<String, String> {
    // Its warnings (a newer version, a DNS problem) come before or after, on stderr: the first value
    // from the first brace on is the answer.
    let start = status_json.find('{').unwrap_or(0);
    let status = serde_json::Deserializer::from_str(&status_json[start..])
        .into_iter::<serde_json::Value>()
        .next()
        .and_then(Result::ok)
        .ok_or("tailscale status didn't answer with JSON")?;
    let state = status
        .get("BackendState")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    if state != "Running" {
        return Err(format!("Tailscale isn't running: BackendState is {state}"));
    }
    let name = status
        .get("Self")
        .and_then(|me| me.get("DNSName"))
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim_end_matches('.');
    if name.is_empty() {
        return Err("Tailscale gives this machine no name: turn on MagicDNS".to_string());
    }
    Ok(format!("https://{name}"))
}

/// `link` as a QR code in text, one line per two rows of modules, the quiet zone kept. Terminals are
/// mostly dark, so the light modules are the drawn blocks.
pub fn qr(link: &str) -> anyhow::Result<String> {
    let code = QrCode::with_error_correction_level(link, EcLevel::L)
        .map_err(|err| anyhow::anyhow!("the link as a QR code: {err}"))?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build())
}
