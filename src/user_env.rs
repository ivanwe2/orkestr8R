//! Is a variable set for the Windows user, even when this process doesn't see it? An agent
//! started before the key was set keeps the old environment; only a new terminal sees the key.
//! The value itself is never printed or returned to callers of [`user_has_var`].

/// The value of `name` in the output of `reg query HKCU\Environment /v NAME`, whose lines look
/// like `    OPENROUTER_API_KEY    REG_SZ    sk-or-v1-abc`. The type can be `REG_SZ` or
/// `REG_EXPAND_SZ`; columns are separated by runs of spaces; the name compares
/// case-insensitively; the value is the rest of the line after the type, trimmed. `None` when
/// no such line, or the value is empty.
pub fn parse_reg_query(output: &str, name: &str) -> Option<String> {
    for line in output.lines() {
        let line = line.trim_start();
        let Some((found, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if !found.eq_ignore_ascii_case(name) {
            continue;
        }
        let rest = rest.trim_start();
        let Some((kind, value)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        if kind != "REG_SZ" && kind != "REG_EXPAND_SZ" {
            continue;
        }
        let value = value.trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

/// Is `name` set in the Windows user's environment (`HKCU\Environment`)? Always false on other
/// systems. Never prints or returns the value.
#[cfg(windows)]
pub fn user_has_var(name: &str) -> bool {
    let Ok(output) = std::process::Command::new("reg")
        .args(["query", r"HKCU\Environment", "/v", name])
        .output()
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_reg_query(&stdout, name).is_some()
}

/// Is `name` set in the Windows user's environment? Always false on other systems.
#[cfg(not(windows))]
pub fn user_has_var(_name: &str) -> bool {
    false
}
