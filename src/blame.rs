//! Which files a check's compile errors are in, read from its output (v0.9.8, #282). When an order may write none of
//! them, no repair can make the check pass.
//!
//! - **Only errors of a compiler or a type checker:** they say where the code is wrong. A failing test says where the
//!   test is, and the mistake is somewhere else, so a panic or a traceback gives nothing.
//! - **When it isn't sure, it says nothing.** A job that's stopped for a wrong reason is worse than one that tries once
//!   too often: an output that was cut may have lost the one error the job can do something about.

/// The files that the compile errors in `output` are in, each once, in the order they come, with `/`. Empty when there
/// are none, or when some may be missing: `whole` says whether the output is all of it, and rustc says how many there were.
pub fn compile_errors(output: &str, whole: bool) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut errors = 0;
    // rustc says what's wrong first, and where on a line after it.
    let mut waiting = false;
    for line in output.lines() {
        let path = match place(line) {
            Some(path) => path,
            None if starts_block(line) => {
                waiting = line.starts_with("error");
                continue;
            }
            None => match arrow(line).filter(|_| waiting) {
                Some(path) => path,
                None => continue,
            },
        };
        waiting = false;
        errors += 1;
        let path = path.replace('\\', "/");
        if !files.contains(&path) {
            files.push(path);
        }
    }
    let all_there = match counted(output) {
        Some(count) => errors >= count,
        // go stops after ten.
        None => whole && !output.contains("too many errors"),
    };
    if all_there { files } else { Vec::new() }
}

/// The first line of one of rustc's messages: `error[E0063]: …`, `warning: …`.
fn starts_block(line: &str) -> bool {
    ["error", "warning"].iter().any(|word| {
        let rest = line.strip_prefix(word);
        rest.is_some_and(|rest| rest.starts_with([':', '[']))
    })
}

/// `  --> src/a.rs:12:5`
fn arrow(line: &str) -> Option<&str> {
    before_position(line.trim_start().strip_prefix("--> ")?.trim())
}

/// The path in a line that says both where and what:
/// - `src/a.ts(12,5): error TS2741: …` and `src/a.ts:12:5 - error TS2741: …`;
/// - `src/a.c:12:5: error: …`, `A.java:12: error: …`, `a.py:12: error: …`;
/// - `[ERROR] /abs/A.java:[12,3] …`;
/// - `./a.go:12:3: …`, not indented: a test's own message is, and has no column.
fn place(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix("[ERROR] ") {
        let (path, position) = rest.split_once(":[")?;
        return is_position(position.split_once(']')?.0, ',').then_some(path);
    }
    // From the right: a folder may be called `app/(shop)`.
    if let Some((before, _)) = line.split_once("): error TS") {
        let (path, position) = before.rsplit_once('(')?;
        return is_position(position, ',').then_some(path);
    }
    for says in [" - error TS", ": fatal error: ", ": error: "] {
        if let Some((before, _)) = line.split_once(says) {
            return before_position(before);
        }
    }
    let end = line.find(".go:")? + ".go".len();
    let mut rest = line[end + 1..].split(':');
    let numbers = [rest.next()?, rest.next()?];
    let at_the_start = !line.starts_with([' ', '\t']) && !line[..end].contains(' ');
    (at_the_start && numbers.into_iter().all(is_number)).then_some(&line[..end])
}

/// `src/a.rs` of `src/a.rs:12:5` or `src/a.rs:12`.
fn before_position(text: &str) -> Option<&str> {
    let (rest, last) = text.rsplit_once(':')?;
    if !is_number(last) {
        return None;
    }
    match rest.rsplit_once(':') {
        Some((path, line)) if is_number(line) => Some(path),
        _ => Some(rest),
    }
}

/// `12,5` with `between` a comma.
fn is_position(text: &str, between: char) -> bool {
    text.split_once(between)
        .is_some_and(|(line, column)| is_number(line) && is_number(column))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

/// How many errors rustc says there were: `due to 3 previous errors`, the most that any of its lines says.
fn counted(output: &str) -> Option<usize> {
    let counts = output.lines().filter_map(|line| {
        let (_, rest) = line.split_once("due to ")?;
        let (count, _) = rest.split_once(" previous error")?;
        count.parse().ok()
    });
    counts.max()
}
