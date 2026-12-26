//! Splitting a command line into arguments, the way a shell would for simple cases, so commands
//! can run without a shell.

use anyhow::bail;

/// `cargo test -- "a b" 'c d'` → `["cargo", "test", "--", "a b", "c d"]`.
///
/// - Whitespace separates arguments.
/// - `"…"` and `'…'` group, and may touch other text: `--name="a b"` → `--name=a b`.
/// - Inside double quotes, `\"` is a literal `"`; every other backslash is kept as is (Windows
///   paths).
/// - An unclosed quote is an error.
pub fn split(line: &str) -> anyhow::Result<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    // Whether an argument has started: `""` is an (empty) argument, not nothing.
    let mut started = false;
    let mut chars = line.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\\') if chars.peek() == Some(&'"') => {
                            chars.next();
                            current.push('"');
                        }
                        Some('"') => break,
                        Some(c) => current.push(c),
                        None => bail!("unclosed \" in: {line}"),
                    }
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => current.push(c),
                        None => bail!("unclosed ' in: {line}"),
                    }
                }
            }
            c => {
                started = true;
                current.push(c);
            }
        }
    }
    if started {
        args.push(current);
    }
    Ok(args)
}

/// `command` as it will run, for someone who decides whether it may: its arguments, not its text. What separates them is one
/// space, one with a space in it is in quotes, and whatever can't be seen for what it is (a zero-width space, a mark that turns
/// the reading direction around, a dash that isn't `-`) stands there by its number. Letters of any language stay.
pub fn shown(command: &str) -> String {
    let Ok(args) = split(command) else {
        // It never runs: the policy refuses it for the same reason.
        return visible(command);
    };
    let args = args.iter().map(|arg| {
        let bare = !arg.is_empty() && !arg.contains([' ', '"', '\'']);
        match bare {
            true => visible(arg),
            false => format!("'{}'", visible(arg).replace('\'', r#"'"'"'"#)),
        }
    });
    args.collect::<Vec<_>>().join(" ")
}

fn visible(text: &str) -> String {
    // Letters by Unicode's count, and blank all the same.
    const BLANK: [char; 4] = ['\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}'];
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == ' ' || c.is_ascii_graphic() || c.is_alphanumeric() && !BLANK.contains(&c) {
            out.push(c);
        } else {
            out.extend(c.escape_unicode());
        }
    }
    out
}
