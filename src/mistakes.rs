//! Do the tests notice a mistake (v1.0)? A test that passes says little by itself: `expect(result).toBeDefined()` passes on
//! any code. So an order can say what its tests are for (`covers`), and once its checks pass, ork puts small mistakes into
//! that code, one at a time, and runs the tests: each should make one fail.
//!
//! - **Why ork does it.** In v1.0's measurement three frontier sessions out of three wrote a tool for this themselves, before
//!   they'd trust tests that another model wrote, and then read every test all the same. Here it costs no tokens, and the
//!   model that wrote the tests hears what they miss while it still has the code in its head.
//! - **Never in the job's folder.** The mistakes go into a throwaway worktree of the job's own commit (runs.rs), so nothing
//!   that happens on the way, a crash included, can leave one in the work.
//! - **ork writes there, and it isn't in the sandbox,** in a folder where a model's code has just run. So each path is judged by
//!   where it really leads (`PathGuard`), and a file is written as a new one: a link in its place is replaced, not followed.
//! - **Small and by the text alone:** `<` for `<=`, `&&` for `||`, `true` for `false`, a number that's one off, a word that's
//!   another. No parser, so it works in any language, and now and then one makes no difference: what's not noticed is for
//!   somebody to judge, never a reason to fail the job.
//! - **The same ones every time** for the same text: a second look asks about the same mistakes.

use std::io::Write;
use std::ops::Range;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::checks::{CheckFailure, CheckRunner};
use crate::events::{EventSink, OrkEvent};
use crate::tools::PathGuard;

/// At most so many in one order, and in one file of it.
const MOST: usize = 24;
const MOST_IN_A_FILE: usize = 12;
/// No new one once they'd take longer than that: it's the end of a job that somebody waits for. The run before them, without a
/// mistake, isn't in it: in a new folder that may be a whole build.
const LONGEST: Duration = Duration::from_secs(240);

/// One small mistake: at `at` in the text of `path`, `was` becomes `now`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mistake {
    pub path: String,
    pub line: usize,
    at: usize,
    was: String,
    now: String,
    /// The line it's in, as it is without it.
    code: String,
    /// A changed text, not a changed step.
    word: bool,
}

impl Mistake {
    /// `text` with it in; `None` when that place says something else by now.
    pub fn put_in(&self, text: &str) -> Option<String> {
        let rest = text.get(self.at..)?.strip_prefix(self.was.as_str())?;
        Some(format!("{}{}{rest}", &text[..self.at], self.now))
    }
}

impl std::fmt::Display for Mistake {
    /// ``src/tags.ts:12: `<=` instead of `<` in `if (a < b) {` ``
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Mistake {
            path,
            line,
            was,
            now,
            code,
            ..
        } = self;
        let code = crate::text::ellipsize(code, 140);
        match now.trim().is_empty() {
            true => write!(f, "{path}:{line}: without `{}` in `{code}`", was.trim()),
            false => write!(
                f,
                "{path}:{line}: `{}` instead of `{}` in `{code}`",
                now.trim(),
                was.trim()
            ),
        }
    }
}

/// What came of them, for the report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Covers {
    /// How many mistakes were put into the code that the tests are for.
    pub tried: usize,
    /// How many of them made a test fail.
    pub noticed: usize,
    /// The others: where, and what was wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unnoticed: Vec<String>,
}

impl Covers {
    /// Those of several orders together.
    pub fn add(&mut self, more: Covers) {
        self.tried += more.tried;
        self.noticed += more.noticed;
        self.unnoticed.extend(more.unnoticed);
    }

    /// `11 of 12 small mistakes noticed`
    pub fn in_short(&self) -> String {
        format!("{} of {} small mistakes noticed", self.noticed, self.tried)
    }
}

/// How a language writes comments, and what else its lines have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// `//` and `/* */`
    Slashes,
    /// The same, where `'a` may be a lifetime.
    Rust,
    /// `#`, and texts in `"""`
    Hashes,
}

impl Family {
    /// `None`: not a language whose lines could have one of these mistakes.
    fn of(path: &str) -> Option<Family> {
        let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Some(Family::Rust),
            "py" | "rb" | "ex" | "exs" => Some(Family::Hashes),
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" | "go" | "java" | "kt"
            | "kts" | "scala" | "groovy" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "swift"
            | "dart" | "php" | "vue" | "svelte" => Some(Family::Slashes),
            _ => None,
        }
    }
}

/// The code of a text: comments and what's between quotes are blank, everything else is where it was.
struct Code {
    bytes: Vec<u8>,
    /// What's between quotes and could be another word.
    words: Vec<Range<usize>>,
}

/// Lines that say what there is, not what happens: a mistake there is a typo that nothing would run with.
const NOT_STEPS: [&str; 13] = [
    "import ",
    "from ",
    "use ",
    "pub use ",
    "#include",
    "#[",
    "package ",
    "} from ",
    "export * ",
    "type ",
    "export type ",
    "interface ",
    "| ",
];
/// Lines whose words are for people: few tests ask for the exact text of a message.
const MESSAGES: [&str; 11] = [
    "Error(", "error(", "console.", "panic", "throw ", "raise ", "log.", "logger", "bail!",
    "expect(", "print",
];

impl Code {
    fn read(text: &str, family: Family) -> Code {
        let src = text.as_bytes();
        let mut bytes = src.to_vec();
        let mut words = Vec::new();
        let to_line_end = |from: usize| {
            let end = src[from..].iter().position(|b| *b == b'\n');
            end.map_or(src.len(), |end| from + end)
        };
        let past = |from: usize, end: &str| {
            let found = text.get(from..).and_then(|rest| rest.find(end));
            found.map_or(src.len(), |found| from + found + end.len())
        };
        let hashes = family == Family::Hashes;
        let mut i = 0;
        while i < src.len() {
            let rest = &src[i..];
            let blank_to = match rest[0] {
                b'/' if !hashes && rest.starts_with(b"//") => to_line_end(i),
                b'/' if !hashes && rest.starts_with(b"/*") => past(i + 2, "*/"),
                b'#' if hashes => to_line_end(i),
                b'"' if hashes && rest.starts_with(b"\"\"\"") => past(i + 3, "\"\"\""),
                b'\'' if hashes && rest.starts_with(b"'''") => past(i + 3, "'''"),
                b'`' if !hashes => past(i + 1, "`"),
                b'\'' if family == Family::Rust && !is_char(rest) => i + 1,
                quote @ (b'"' | b'\'') => {
                    let end = closing(src, i + 1, quote).unwrap_or_else(|| to_line_end(i));
                    if src.get(end) == Some(&quote) {
                        words.push(i + 1..end);
                        end + 1
                    } else {
                        end
                    }
                }
                _ => {
                    i += 1;
                    continue;
                }
            };
            for byte in &mut bytes[i..blank_to] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
            i = blank_to.max(i + 1);
        }

        // Rust keeps a file's tests in it.
        if family == Family::Rust
            && let Some(tests) = text.find("#[cfg(test)]")
        {
            bytes[tests..]
                .iter_mut()
                .filter(|b| **b != b'\n')
                .for_each(|b| *b = b' ');
            words.retain(|word| word.start < tests);
        }
        let mut from = 0;
        for line in text.split_inclusive('\n') {
            let here = from..from + line.len();
            from = here.end;
            let says = line.trim_start();
            // A decorator; `@name = …` is Ruby's.
            let decorates = says.starts_with('@') && !says.contains(" = ");
            let step = !decorates && !NOT_STEPS.iter().any(|start| says.starts_with(start));
            if !step {
                bytes[here.clone()]
                    .iter_mut()
                    .filter(|b| **b != b'\n')
                    .for_each(|b| *b = b' ');
            }
            if !step || MESSAGES.iter().any(|word| line.contains(word)) {
                words.retain(|word| !here.contains(&word.start));
            }
        }
        Code { bytes, words }
    }
}

/// Where the text that a quote began ends, on the same line.
fn closing(src: &[u8], from: usize, quote: u8) -> Option<usize> {
    let mut i = from;
    while i < src.len() && src[i] != b'\n' {
        match src[i] {
            b'\\' => i += 2,
            b if b == quote => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// `'x'` or `'\n'`, not a lifetime.
fn is_char(rest: &[u8]) -> bool {
    match rest.get(1) {
        Some(b'\\') => true,
        // A letter may take up to four bytes.
        Some(_) => (2..=5).any(|at| rest.get(at) == Some(&b'\'')),
        None => false,
    }
}

/// What becomes what. The longer ones first: `<=` isn't a `<`.
const STEPS: [(&str, &str); 14] = [
    ("===", "!=="),
    ("!==", "==="),
    ("==", "!="),
    ("!=", "=="),
    ("&&", "||"),
    ("||", "&&"),
    (" <= ", " < "),
    (" >= ", " > "),
    (" < ", " <= "),
    (" > ", " >= "),
    (" + ", " - "),
    (" - ", " + "),
    (" and ", " or "),
    (" or ", " and "),
];
const NAMES: [(&str, &str); 4] = [
    ("true", "false"),
    ("false", "true"),
    ("True", "False"),
    ("False", "True"),
];

/// Every place in `text` where a small mistake could be.
pub fn find(path: &str, text: &str) -> Vec<Mistake> {
    let Some(family) = Family::of(path) else {
        return Vec::new();
    };
    let code = Code::read(text, family);
    let bytes = &code.bytes;
    let mut found: Vec<(usize, usize, String, bool)> = Vec::new();
    let in_name =
        |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b >= 0x80);
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let before = i.checked_sub(1).and_then(|at| bytes.get(at));
        let words_too = family == Family::Hashes;
        let step = STEPS.iter().find(|(was, _)| {
            rest.starts_with(was.as_bytes()) && (words_too || !was.contains(char::is_alphabetic))
        });
        if let Some((was, now)) = step {
            found.push((i, was.len(), now.to_string(), false));
            i += was.len();
            continue;
        }
        if !in_name(before) && before != Some(&b'.') {
            let name = NAMES
                .iter()
                .find(|(was, _)| rest.starts_with(was.as_bytes()) && !in_name(rest.get(was.len())));
            if let Some((was, now)) = name {
                found.push((i, was.len(), now.to_string(), false));
                i += was.len();
                continue;
            }
        }
        if rest[0].is_ascii_digit()
            && !in_name(before)
            && !matches!(before, Some(b'.' | b'$' | b'#'))
        {
            let length = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            let after = rest.get(length);
            let number = std::str::from_utf8(&rest[..length]).ok();
            let number = number.and_then(|number| number.parse::<u32>().ok());
            if let Some(number) = number.filter(|_| !in_name(after) && after != Some(&b'.')) {
                found.push((i, length, (u64::from(number) + 1).to_string(), false));
            }
            // All of `0x1F` and `1.5` is passed over.
            i += rest
                .iter()
                .take_while(|b| in_name(Some(*b)) || **b == b'.')
                .count()
                .max(1);
            continue;
        }
        // `!done`, not `!=` (above) and not `println!(`.
        let not = rest[0] == b'!' && !in_name(before);
        if not
            && rest
                .get(1)
                .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'('))
        {
            found.push((i, 1, String::new(), false));
        }
        i += 1;
    }
    for word in &code.words {
        let says = &text[word.clone()];
        // One letter may be a character, which can't become two.
        let plain =
            (2..=40).contains(&says.chars().count()) && !says.contains(['$', '{', '\\', '%']);
        if plain && says.chars().any(char::is_alphabetic) {
            found.push((word.start, says.len(), format!("x{says}"), true));
        }
    }
    found.sort_by_key(|(at, ..)| *at);
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    found
        .into_iter()
        .map(|(at, length, now, word)| {
            let line = starts.partition_point(|start| *start <= at);
            Mistake {
                path: path.to_string(),
                line,
                at,
                was: text[at..at + length].to_string(),
                now,
                code: text[starts[line - 1]..]
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                word,
            }
        })
        .collect()
}

/// `most` of them, spread over the text: one to a line while there are lines, steps before words. The same every time.
fn some(mut all: Vec<Mistake>, most: usize) -> Vec<Mistake> {
    // Mixed up, but always the same way (FNV-1a).
    let mixed = |mistake: &Mistake| {
        let seed = format!("{}:{}:{}", mistake.line, mistake.at, mistake.was);
        seed.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    all.sort_by_key(mixed);
    let mut lines = std::collections::HashSet::new();
    let mut ranked: Vec<(bool, bool, Mistake)> = Vec::new();
    // Steps claim their lines first.
    all.sort_by_key(|mistake| mistake.word);
    for mistake in all {
        let second = !lines.insert(mistake.line);
        ranked.push((second, mistake.word, mistake));
    }
    ranked.sort_by_key(|(second, word, _)| (*second, *word));
    let mut out: Vec<Mistake> = ranked
        .into_iter()
        .take(most)
        .map(|(.., mistake)| mistake)
        .collect();
    out.sort_by_key(|mistake| mistake.at);
    out
}

/// The mistakes to try in `files` (path, text), at most [`MOST`] in all.
pub fn choose(files: &[(String, String)]) -> Vec<Mistake> {
    let each = (MOST / files.len().max(1)).clamp(1, MOST_IN_A_FILE);
    let chosen = files
        .iter()
        .flat_map(|(path, text)| some(find(path, text), each));
    chosen.take(MOST).collect()
}

/// The checks that say whether a mistake is noticed: the tests, and what builds the code for them. A linter's word isn't a
/// test's.
pub fn tests_among(checks: &[String]) -> Vec<String> {
    use crate::sandbox::trial::{is_build, is_test};
    if !checks.iter().any(|check| is_test(check)) {
        return Vec::new();
    }
    let kept = checks
        .iter()
        .filter(|check| is_test(check) || is_build(check));
    kept.cloned().collect()
}

/// What came of `mistakes`: how many a test noticed, and those that none did. One that didn't build, or for which there was no
/// time, is in neither.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub noticed: usize,
    pub unnoticed: Vec<Mistake>,
}

impl Tally {
    pub fn covers(&self) -> Covers {
        Covers {
            tried: self.noticed + self.unnoticed.len(),
            noticed: self.noticed,
            unnoticed: self.unnoticed.iter().map(Mistake::to_string).collect(),
        }
    }
}

struct Quiet;

impl EventSink for Quiet {
    fn emit(&self, _event: &OrkEvent) {}
}

/// Puts each of `mistakes` into its file in `guard`'s folder, a worktree of nobody else's, runs `tests` there, and takes it out
/// again. `files` are the texts they were found in; `runner` makes what runs the tests, with a timeout for each run.
pub async fn try_out(
    guard: &PathGuard,
    files: &[(String, String)],
    mistakes: &[Mistake],
    tests: &[String],
    runner: impl Fn(Option<Duration>) -> CheckRunner,
    cancel: &CancellationToken,
) -> anyhow::Result<Tally> {
    let dir = guard.root();
    let began = Instant::now();
    // As it is, they pass; or nothing that follows would mean anything.
    let control = runner(None).run(tests, dir, &Quiet, cancel).await?;
    if let Some(failure) = control.failure {
        let said = crate::ready::in_short(&failure.output);
        anyhow::bail!("`{}` fails in a folder of its own: {said}", failure.cmd);
    }
    // A mistake can make a loop endless.
    let runner = runner(Some(began.elapsed() * 4 + Duration::from_secs(10)));
    let mut tally = Tally::default();
    let began = Instant::now();
    for (n, mistake) in mistakes.iter().enumerate() {
        if !time_for_another(began.elapsed(), n) {
            break;
        }
        let text = files.iter().find(|(path, _)| *path == mistake.path);
        let Some((text, wrong)) = text.and_then(|(_, text)| Some((text, mistake.put_in(text)?)))
        else {
            continue;
        };
        write(guard, &mistake.path, &wrong, 2 * n + 1)?;
        let run = runner.run(tests, dir, &Quiet, cancel).await;
        write(guard, &mistake.path, text, 2 * n + 2)?;
        match run?.failure {
            None => tally.unnoticed.push(mistake.clone()),
            Some(failure) if didnt_build(&failure) => {}
            Some(_) => tally.noticed += 1,
        }
    }
    Ok(tally)
}

/// Whether there's time for one more, after `tried` of them took `spent` together.
pub fn time_for_another(spent: Duration, tried: usize) -> bool {
    let each = spent / u32::try_from(tried.max(1)).unwrap_or(u32::MAX);
    spent + each <= LONGEST
}

/// Writes `text` as a new file at `path`, dated later than every version before it: Python's cache goes by a file's second and
/// size, cargo by its date.
fn write(guard: &PathGuard, path: &str, text: &str, version: usize) -> anyhow::Result<()> {
    let file = guard.resolve(path, false).map_err(anyhow::Error::msg)?;
    let date = SystemTime::now() + Duration::from_secs(2 * version as u64);
    let new = || -> std::io::Result<()> {
        // A program stays one: tests that start it would all fail, and look as if they noticed.
        let mode = std::fs::metadata(&file).map(|file| file.permissions());
        match std::fs::remove_file(&file) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        // Fails when something is there again: a link isn't followed.
        let mut new = std::fs::File::create_new(&file)?;
        new.write_all(text.as_bytes())?;
        if let Ok(mode) = mode {
            new.set_permissions(mode)?;
        }
        new.set_modified(date)
    };
    new().with_context(|| format!("writing {}", file.display()))
}

/// The code couldn't be built with the mistake in it: that's no test's merit.
fn didnt_build(failure: &CheckFailure) -> bool {
    const SAID: [&str; 5] = [
        "could not compile",
        "[build failed]",
        "COMPILATION ERROR",
        "SyntaxError",
        "Transform failed",
    ];
    let whole = crate::checks::is_whole(&failure.output);
    SAID.iter().any(|said| failure.output.contains(said))
        || !crate::blame::compile_errors(&failure.output, whole).is_empty()
}

/// What the model is told when some weren't noticed.
pub fn message(tally: &Tally) -> String {
    let Covers {
        tried,
        noticed,
        unnoticed,
    } = tally.covers();
    let list: Vec<String> = unnoticed.iter().map(|one| format!("- {one}")).collect();
    format!(
        "The checks pass. Then ork put {tried} small mistakes into the code that these tests are for, one at a time, and ran the \
         tests each time: {noticed} made a test fail. With each of these the tests still pass:\n{}\n\
         Add or sharpen tests until each of them would make one fail: ask for the exact value the code gives, at the edge the \
         mistake moves. Don't change the code for it, and don't expect a value that's wrong. When one makes no difference that \
         a test could see, leave it, and say so in your summary. Then call finish again.",
        list.join("\n")
    )
}
