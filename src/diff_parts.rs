//! A long diff in parts an agent can read (v0.9.5 T02).
//!
//! An agent's shell shows about 30,000 characters of what a command prints, and a plan's diff is two
//! to four times that. The chief of the second outside test wanted to read it once, as the guide says,
//! and needed eleven steps for it; each step reads the whole conversation again. In parts that fit, it
//! asks for all of them side by side, in one step.
//!
//! Files that nobody reads line by line (lock files, generated ones) are left out and named.

/// What fits: Claude Code's shell shows 30,000 characters, and a few go to the line about the part.
pub const PART_BYTES: usize = 28_000;

/// Written by a tool: the change that made them is in the diff already.
const LOCK_FILES: [&str; 11] = [
    "Cargo.lock",
    "Gemfile.lock",
    "Pipfile.lock",
    "bun.lock",
    "composer.lock",
    "go.sum",
    "package-lock.json",
    "packages.lock.json",
    "pnpm-lock.yaml",
    "uv.lock",
    "yarn.lock",
];

/// One part: whole files where they fit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub files: Vec<String>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parts {
    pub parts: Vec<Part>,
    /// The files that aren't in any part.
    pub left_out: Vec<String>,
}

impl Parts {
    /// How many files the parts show; one that goes on in the next part counts once.
    pub fn files(&self) -> usize {
        let mut names: Vec<&String> = self.parts.iter().flat_map(|part| &part.files).collect();
        names.sort();
        names.dedup();
        names.len()
    }
}

/// `diff` (git's own format) in parts of at most `limit` bytes. `generated`: paths to leave out beside
/// the lock files.
pub fn split(diff: &str, limit: usize, generated: &[String]) -> Parts {
    let mut out = Parts::default();
    for file in files(diff) {
        let known = path_of(file);
        let quiet = |path: &String| {
            let name = path.rsplit('/').next().unwrap_or(path);
            LOCK_FILES.contains(&name) || generated.contains(path)
        };
        // Only a file that's named for certain is left out; any other is shown.
        if let Some(path) = known.clone().filter(quiet) {
            out.left_out.push(path);
            continue;
        }
        let first = file.lines().next().unwrap_or_default();
        let path = known.unwrap_or_else(|| first.to_string());
        for piece in pieces(file, limit) {
            // A file that doesn't fit beside the ones before it starts the next part.
            let fits = |part: &&mut Part| part.text.len() + piece.len() <= limit;
            match out.parts.last_mut().filter(fits) {
                Some(part) => {
                    part.text.push_str(&piece);
                    if part.files.last() != Some(&path) {
                        part.files.push(path.clone());
                    }
                }
                None => out.parts.push(Part {
                    files: vec![path.clone()],
                    text: piece,
                }),
            }
        }
    }
    out
}

/// The diff's files, each from its `diff --git` line on. A line of a changed file never starts like
/// that: it has a space, `+` or `-` in front.
fn files(diff: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = diff
        .match_indices("diff --git ")
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || diff.as_bytes()[at - 1] == b'\n')
        .collect();
    starts.push(diff.len());
    starts.windows(2).map(|w| &diff[w[0]..w[1]]).collect()
}

/// The file's path after the change; `None` when the diff doesn't say it for certain. A name may have
/// ` b/` in it, so where the first line's two paths meet is only sure when they're the same; a rename says
/// its new name on a line of its own.
fn path_of(file: &str) -> Option<String> {
    let header = file.lines().take_while(|line| !line.starts_with("@@"));
    if let Some(to) = header
        .clone()
        .find_map(|line| line.strip_prefix("rename to "))
    {
        return Some(to.trim_matches('"').to_string());
    }
    let line = header.clone().next()?.strip_prefix("diff --git ")?;
    // `a/P b/P`, or `"a/P" "b/P"` for a name with unusual characters.
    let half = line.len().checked_sub(1)? / 2;
    let (old, new) = (line.get(..half)?, line.get(half + 1..)?);
    let bare = |path: &str, side: &str| {
        let path = path.trim_matches('"');
        path.strip_prefix(side).map(String::from)
    };
    let (old, new) = (bare(old, "a/")?, bare(new, "b/")?);
    (old == new && line.as_bytes()[half] == b' ').then_some(new)
}

/// One file's diff in pieces of at most `limit`: whole hunks where they fit, else whole lines. Each
/// piece after the first repeats the file's header, so it can be read alone.
fn pieces(file: &str, limit: usize) -> Vec<String> {
    if file.len() <= limit {
        return vec![file.to_string()];
    }
    let body = file.find("\n@@").map_or(file.len(), |at| at + 1);
    let (header, body) = file.split_at(body);
    let more = format!("{header}(the same file, further down)\n");
    let mut out: Vec<String> = Vec::new();
    let mut piece = header.to_string();
    let mut empty = true;
    let mut hunk = String::new();
    let mut hunks: Vec<String> = Vec::new();
    for line in body.split_inclusive('\n') {
        if line.starts_with("@@") && !hunk.is_empty() {
            hunks.push(std::mem::take(&mut hunk));
        }
        hunk.push_str(line);
    }
    hunks.push(hunk);
    for hunk in hunks {
        // A hunk that fits nowhere goes line by line.
        let whole = more.len() + hunk.len() <= limit;
        let units: Vec<&str> = match whole {
            true => vec![&hunk],
            false => hunk.split_inclusive('\n').collect(),
        };
        for unit in units {
            if !empty && piece.len() + unit.len() > limit {
                out.push(std::mem::replace(&mut piece, more.clone()));
            }
            piece.push_str(unit);
            empty = false;
        }
    }
    out.push(piece);
    out
}
