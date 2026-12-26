//! Text helpers shared by `ork ask`, the grunt's tools and its first message.

/// Lines of `text` numbered from `first`, as `{n:>5} │ line`, at most `max_lines` of them.
/// Returns the numbered text and whether lines were left out.
///
/// Numbered lines let the model cite `file:line`, and let it aim `read_file` ranges and
/// `edit_file` matches precisely.
pub fn numbered(text: &str, first: usize, max_lines: usize) -> (String, bool) {
    let mut out = String::new();
    let mut lines = text.lines();
    for (i, line) in lines.by_ref().take(max_lines).enumerate() {
        out.push_str(&format!("{:>5} │ {line}\n", first + i));
    }
    (out, lines.next().is_some())
}

/// `text` made safe for a terminal: control characters (ESC, a lone CR, DEL, the C1 range with
/// its CSI, …) are escaped, so text from the model can't drive the terminal (move the cursor,
/// rewrite a line, change colours). So are the characters that turn the reading direction around, which can show a
/// command as another one. Newlines, tabs and `\r\n` stay, so CRLF text reads normally.
/// JSON output needs no such step: serde_json escapes control characters itself.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let turns = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        let keep = !turns && !c.is_control()
            || c == '\n'
            || c == '\t'
            || (c == '\r' && chars.peek() == Some(&'\n'));
        if keep {
            out.push(c);
        } else {
            out.extend(c.escape_default());
        }
    }
    out
}

/// `text` without the codes that a program sends a terminal: colours, moving the cursor, the window's title. A command's output
/// is read by a model and by people, and the program can't be asked to leave them out: `NO_COLOR` changes what a project's own
/// tests of its colours see (hono's, v0.9.8).
pub fn without_codes(text: &str) -> String {
    if !text.contains('\u{1b}') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // `ESC [ 1 ; 31 m`: up to a letter (or another of `@` to `~`). A line's end means it was cut.
            Some('[') => {
                while let Some(&c) = chars.peek() {
                    if c == '\n' {
                        break;
                    }
                    chars.next();
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // `ESC ] 8 ; ; URL BEL`: up to a bell, or `ESC \`.
            Some(']') => {
                while let Some(&c) = chars.peek() {
                    if c == '\n' {
                        break;
                    }
                    chars.next();
                    if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            // `ESC ( B`: which letters it uses.
            Some('(' | ')') => {
                chars.next();
            }
            Some('\n') => out.push('\n'),
            _ => {}
        }
    }
    out
}

/// The model's context window at which orkestr8R's caps were set: at or below it, the caps are
/// what `ork` has always cut at, so a small window behaves exactly as today.
const BASE_WINDOW: u32 = 32_768;
/// Lines per file at `BASE_WINDOW`; above it the limit grows in proportion to the window.
const BASE_LINES: usize = 400;

/// The size caps for a model with `context_tokens` of context: `(total chars allowed, lines per
/// file)`. At or below `BASE_WINDOW` these are the caps ork has always cut at, whatever
/// `floor_chars` is; above it both grow in proportion to the window, never below `floor_chars`
/// and `BASE_LINES`.
pub fn room(context_tokens: u32, floor_chars: usize) -> (usize, usize) {
    let window = u64::from(BASE_WINDOW);
    let chars = u64::from(context_tokens)
        .saturating_mul(u64::try_from(floor_chars).unwrap_or(u64::MAX))
        / window;
    let chars = usize::try_from(chars)
        .unwrap_or(usize::MAX)
        .max(floor_chars);
    let lines = u64::from(context_tokens)
        .saturating_mul(u64::try_from(BASE_LINES).unwrap_or(u64::MAX))
        / window;
    let lines = usize::try_from(lines).unwrap_or(usize::MAX).max(BASE_LINES);
    (chars, lines)
}

/// `text` cut to at most `max` chars (on a char boundary), and whether it was cut.
pub fn cut(text: &str, max: usize) -> (&str, bool) {
    match text.char_indices().nth(max) {
        Some((at, _)) => (&text[..at], true),
        None => (text, false),
    }
}

/// `text` with its runs of whitespace cut to one space, so line endings and indentation don't matter.
pub fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` shortened to at most `max` chars: unchanged when it fits, otherwise its first
/// `max - 1` chars followed by `…`. Counts chars, not bytes.
pub fn ellipsize(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let head: String = text.chars().take(max - 1).collect();
        format!("{head}…")
    } else {
        text.to_string()
    }
}

/// The first `n` lines of `text`, and how many more there are when it has more.
pub fn first_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    if lines.len() <= n {
        return lines.join("\n");
    }
    format!(
        "{}\n… ({} more lines: read the files)",
        lines[..n].join("\n"),
        lines.len() - n
    )
}

/// Levenshtein distance, for telling a typo from an unrelated name.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j + 1] + 1)
                .min(cur[j] + 1)
                .min(prev[j] + usize::from(ca != cb));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}
