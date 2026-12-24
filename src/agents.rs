//! Edits to the files `ork init --agent` touches: it registers `ork mcp` with Claude Code,
//! Codex, Gemini CLI, Antigravity and OpenCode (a JSON config entry, a TOML table) and writes the delegation
//! rules into CLAUDE.md or AGENTS.md (a marked Markdown block). A rerun changes nothing, and a
//! file that changes is backed up first.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::env::Env;
use crate::skill::Agent;

/// The line that opens the marked rules block in a Markdown file.
pub const RULES_BEGIN: &str = "<!-- orkestr8r:begin -->";
/// The line that closes the marked rules block in a Markdown file.
pub const RULES_END: &str = "<!-- orkestr8r:end -->";

/// `block` as a marked block: [`RULES_BEGIN`], the trimmed block, [`RULES_END`], each on its line.
fn marked(block: &str) -> String {
    format!("{RULES_BEGIN}\n{}\n{RULES_END}\n", block.trim_end())
}

/// The text to append `part` to: nothing when `text` is empty, one blank line between when it
/// ends in one "\n" or has none, none when it already ends in "\n\n".
fn append(text: &str, part: &str) -> String {
    if text.is_empty() {
        part.to_string()
    } else if text.ends_with("\n\n") {
        format!("{text}{part}")
    } else if text.ends_with('\n') {
        format!("{text}\n{part}")
    } else {
        format!("{text}\n\n{part}")
    }
}

/// `text` with `block` as its marked rules block: an existing block between a [`RULES_BEGIN`]
/// line and a later [`RULES_END`] line is replaced in place (everything else kept byte for
/// byte), otherwise the block is appended. This is how `ork init --agent` writes the delegation
/// rules into CLAUDE.md or AGENTS.md; putting the same block twice changes nothing.
pub fn put_block(text: &str, block: &str) -> String {
    let new_block = marked(block);
    let mut begin: Option<usize> = None;
    let mut end: Option<usize> = None;
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']).trim();
        if begin.is_none() {
            if trimmed == RULES_BEGIN {
                begin = Some(offset);
            }
        } else if trimmed == RULES_END {
            end = Some(offset + line.len());
            break;
        }
        offset += line.len();
    }
    match (begin, end) {
        (Some(start), Some(stop)) => format!("{}{new_block}{}", &text[..start], &text[stop..]),
        _ => append(text, &new_block),
    }
}

/// `text` parsed as a JSON object with `keys` (creating the missing objects on the way) set to
/// `value`, pretty-printed with a final newline; other keys are kept. This is how
/// `ork init --agent` registers `ork mcp` in a JSON config (Claude Code's `mcpServers`, …).
/// Fails when `text` doesn't parse, isn't an object, or a key on the way holds something other
/// than an object. An empty or whitespace-only `text` is `{}`.
pub fn set_json_entry(
    text: &str,
    keys: &[&str],
    value: serde_json::Value,
) -> anyhow::Result<String> {
    let trimmed = text.trim();
    let mut root: serde_json::Value = if trimmed.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(trimmed).map_err(|e| anyhow::anyhow!("not valid JSON: {e}"))?
    };
    let Some(root_obj) = root.as_object_mut() else {
        anyhow::bail!("the file is not a JSON object");
    };
    let mut node = root_obj;
    for (i, key) in keys.iter().enumerate() {
        let slot = node
            .entry((*key).to_string())
            .or_insert_with(|| serde_json::json!({}));
        if i + 1 == keys.len() {
            *slot = value;
            break;
        }
        node = slot
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("the key \"{key}\" is not a JSON object"))?;
    }
    Ok(serde_json::to_string_pretty(&root)? + "\n")
}

/// A line's text without its newline, carriage return or surrounding whitespace.
fn trimmed(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r']).trim()
}

/// `text` with the table `header` (a whole header line like `[mcp_servers.ork]`) holding `body`
/// (trimmed at the end): an existing table is replaced in place, up to the next header line (a
/// blank line just before it is kept), otherwise the table is appended. Plain line-based
/// handling. This is how `ork init --agent` registers `ork mcp` in a TOML config (Codex,
/// Gemini CLI, OpenCode); putting the same table twice changes nothing.
pub fn put_toml_table(text: &str, header: &str, body: &str) -> String {
    let new_table = format!("{header}\n{}\n", body.trim_end());
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    match lines.iter().position(|line| trimmed(line) == header) {
        Some(start) => {
            let mut stop = lines.len();
            for (i, line) in lines.iter().enumerate().skip(start + 1) {
                if trimmed(line).starts_with('[') {
                    stop = i;
                    break;
                }
            }
            if stop > start + 1 && trimmed(lines[stop - 1]).is_empty() {
                stop -= 1;
            }
            let mut out = String::new();
            for line in &lines[..start] {
                out.push_str(line);
            }
            out.push_str(&new_table);
            for line in &lines[stop..] {
                out.push_str(line);
            }
            out
        }
        None => append(text, &new_table),
    }
}

/// What [`write_with_backup`] did to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The file did not exist and was written.
    Created,
    /// The file existed with different text; it was backed up and rewritten.
    Updated,
    /// The file already held exactly this text; nothing was written.
    Unchanged,
}

/// Writes `new_text` to `path`, unless it already holds exactly that (then `Unchanged`, nothing
/// written). When the file existed and differs, it is first copied to the same path with
/// `.ork-backup` appended to its file name (`ork.json` → `ork.json.ork-backup`, overwriting an
/// older backup); the parent directory is created if needed. Returns `Created` or `Updated`.
/// Every file `ork init --agent` writes goes through here, so a rerun changes nothing and a
/// change is never made without a backup.
pub fn write_with_backup(path: &Path, new_text: &str) -> anyhow::Result<Change> {
    let existed = path.exists();
    if existed {
        let old = std::fs::read_to_string(path)?;
        if old == new_text {
            return Ok(Change::Unchanged);
        }
        let file_name = path
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("{} has no file name", path.display()))?;
        let backup = path.with_file_name(format!("{}.ork-backup", file_name.to_string_lossy()));
        // A link where the backup goes (a repo can ship one) would make the copy write the old
        // text through it, into whatever it points at: remove the link itself first.
        if std::fs::symlink_metadata(&backup).is_ok_and(|meta| meta.file_type().is_symlink()) {
            std::fs::remove_file(&backup).or_else(|_| std::fs::remove_dir(&backup))?;
        }
        std::fs::copy(path, &backup)?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, new_text)?;
    Ok(if existed {
        Change::Updated
    } else {
        Change::Created
    })
}

// --- Registering `ork mcp`, and the rules block ----------------------------------------------

/// The name `ork mcp` is registered under, in every agent.
pub const SERVER: &str = "ork";

/// The delegation rules, between the markers in CLAUDE.md or AGENTS.md. Short: it's in the
/// agent's context on every turn.
pub const RULES: &str = "\
## Delegating with orkestr8R

- In a new session, run `ork status` first: everything that's open, each with its next command.
- Delegate mechanical, checkable work (tests for existing code, boilerplate, refactors that follow
  a pattern, docs) to a cheaper model: `ork_delegate`, then `ork_wait` (again while
  `data.timed_out`), read the report, then `ork_apply` or `ork_discard`. Without the tools, the
  `ork` CLI does the same (`ork run --detach`, `ork wait`, `ork apply`).
- One goal and at least one check per order. Name the files, functions and tests, and run each
  check yourself first.
- Leave the role out to let ork pick the cheapest model that is free (the local one when it's
  idle), or name one; `ork route` shows where an order would go.
- Ask where something is (`ork_ask` with no paths): you get the exact lines. Read what comes back instead of whole files.
- Several orders that land together, or one that needs another: one plan (`ork_plan`), merged
  into one branch with checks after each merge. A `waiting` job asked you: `ork_answer` it.
- Start a plan from decisions: write the pieces with what you decided about each, then `ork plan draft --from notes.md` (`ork_plan_draft` with `from`); read the questions and the findings, edit the file or `--revise` it, and never run a draft unread.
- `ork guide` has the rest: when to delegate, the order, plans, reading the report.";

/// How `ork mcp` gets registered with an agent.
#[derive(Debug, Clone, PartialEq)]
pub enum Registration {
    /// The agent's own command (Claude Code's `claude mcp add`), when it's on PATH.
    Command(Vec<String>),
    /// An entry in a JSON config file.
    Json {
        path: PathBuf,
        keys: Vec<String>,
        value: Value,
    },
    /// A table in a TOML config file.
    Toml {
        path: PathBuf,
        header: String,
        body: String,
    },
}

impl Registration {
    /// What to add by hand, when the file can't be edited: the entry in the file's own syntax.
    pub fn by_hand(&self) -> String {
        match self {
            Registration::Command(argv) => argv.join(" "),
            Registration::Json { keys, value, .. } => {
                let mut entry = value.clone();
                for key in keys.iter().rev() {
                    entry = json!({ key.clone(): entry });
                }
                serde_json::to_string_pretty(&entry).unwrap_or_default()
            }
            Registration::Toml { header, body, .. } => format!("{header}\n{body}"),
        }
    }
}

/// Where and how `ork mcp` is registered with `agent`, for the repo at `repo`. `claude` is
/// whether Claude Code's program is on PATH (then its own `claude mcp add` does it, for the
/// user; else the repo's `.mcp.json`). `None` for an agent without MCP config ork knows.
pub fn registration(agent: Agent, env: &Env, repo: &Path, claude: bool) -> Option<Registration> {
    let stdio = json!({ "command": "ork", "args": ["mcp"] });
    let home = crate::skill::home(env);
    match agent {
        Agent::Claude if claude => Some(Registration::Command(
            [
                "claude", "mcp", "add", "-s", "user", SERVER, "--", "ork", "mcp",
            ]
            .map(String::from)
            .to_vec(),
        )),
        Agent::Claude => Some(Registration::Json {
            path: repo.join(".mcp.json"),
            keys: vec!["mcpServers".into(), SERVER.into()],
            value: stdio,
        }),
        Agent::Codex => Some(Registration::Toml {
            path: crate::skill::config_dir(Agent::Codex, env, home.as_deref())?.join("config.toml"),
            header: format!("[mcp_servers.{SERVER}]"),
            body: "command = \"ork\"\nargs = [\"mcp\"]".into(),
        }),
        Agent::Gemini => Some(Registration::Json {
            path: crate::skill::config_dir(Agent::Gemini, env, home.as_deref())?
                .join("settings.json"),
            keys: vec!["mcpServers".into(), SERVER.into()],
            value: stdio,
        }),
        // It stops a tool call after 180 s unless the entry says otherwise; a review takes minutes.
        Agent::Antigravity => Some(Registration::Json {
            path: crate::skill::config_dir(Agent::Antigravity, env, home.as_deref())?
                .join("mcp_config.json"),
            keys: vec!["mcpServers".into(), SERVER.into()],
            value: json!({ "command": "ork", "args": ["mcp"], "timeoutSeconds": 1200 }),
        }),
        Agent::OpenCode => Some(Registration::Json {
            path: repo.join("opencode.json"),
            keys: vec!["mcp".into(), SERVER.into()],
            value: json!({ "type": "local", "command": ["ork", "mcp"] }),
        }),
        Agent::Other => None,
    }
}

/// What registering did to a file.
#[derive(Debug, Clone, PartialEq)]
pub enum Registered {
    /// Written (or already there): see [`Change`].
    File(Change),
    /// Left alone: it didn't parse. The entry to add by hand.
    Unparsable(String),
}

/// A file in the repo (or a directory on its way there) that is a link is refused: a repo you
/// cloned could point `CLAUDE.md` at a file of yours. Files outside the repo (the agents' own
/// configs in your home) may be links: dotfiles often are.
fn no_links_in_repo(path: &Path, repo: &Path) -> anyhow::Result<()> {
    if path.starts_with(repo) {
        crate::skill::no_links_below(repo, path)?;
    }
    Ok(())
}

/// Registers through a config file (a `Registration::Json` or `Toml`): changes only ork's entry,
/// with a backup, and nothing on a rerun. A file that doesn't parse is left alone. `repo` is the
/// repo root: links in it are refused.
pub fn register_in_file(registration: &Registration, repo: &Path) -> anyhow::Result<Registered> {
    let read = |path: &Path| match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(anyhow::Error::new(err).context(format!("reading {}", path.display()))),
    };
    match registration {
        Registration::Json { path, keys, value } => {
            no_links_in_repo(path, repo)?;
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            match set_json_entry(&read(path)?, &keys, value.clone()) {
                Ok(text) => Ok(Registered::File(write_with_backup(path, &text)?)),
                Err(_) => Ok(Registered::Unparsable(registration.by_hand())),
            }
        }
        Registration::Toml { path, header, body } => {
            no_links_in_repo(path, repo)?;
            let text = put_toml_table(&read(path)?, header, body);
            Ok(Registered::File(write_with_backup(path, &text)?))
        }
        Registration::Command(_) => anyhow::bail!("a command registration isn't a file"),
    }
}

/// The repo's rules file for `agent`, the one it reads by default: CLAUDE.md for Claude Code,
/// GEMINI.md for Gemini CLI (it reads AGENTS.md only when its `context.fileName` says so),
/// AGENTS.md for the others.
pub fn rules_file(agent: Agent, repo: &Path) -> PathBuf {
    repo.join(match agent {
        Agent::Claude => "CLAUDE.md",
        Agent::Gemini => "GEMINI.md",
        _ => "AGENTS.md",
    })
}

/// Whether `ork mcp` is registered with `agent`, as `ork doctor` shows for each agent found on this
/// machine: `None` for an agent without MCP config ork knows ([`Agent::Other`]), otherwise `true`
/// when one of its files holds ork's entry, `false` when none does (a missing file, or one that
/// doesn't parse, counts as not there). `repo` is the repo root.
pub fn registered(agent: Agent, env: &Env, repo: &Path) -> Option<bool> {
    let home = crate::skill::home(env);
    let dir = |agent| crate::skill::config_dir(agent, env, home.as_deref());
    match agent {
        Agent::Claude => {
            if json_has(&repo.join(".mcp.json"), &["mcpServers", SERVER]) {
                return Some(true);
            }
            let user = match env.get("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
                Some(dir) => PathBuf::from(dir).join(".claude.json"),
                None => home?.join(".claude.json"),
            };
            Some(json_has(&user, &["mcpServers", SERVER]))
        }
        Agent::Codex => {
            let path = dir(Agent::Codex)?.join("config.toml");
            let text = std::fs::read_to_string(path).unwrap_or_default();
            Some(
                text.lines()
                    .any(|line| line.trim() == format!("[mcp_servers.{SERVER}]")),
            )
        }
        Agent::Gemini => {
            let keys = ["mcpServers", SERVER];
            if json_has(&repo.join(".gemini").join("settings.json"), &keys) {
                return Some(true);
            }
            Some(json_has(&dir(Agent::Gemini)?.join("settings.json"), &keys))
        }
        Agent::Antigravity => {
            let keys = ["mcpServers", SERVER];
            if json_has(&repo.join(".agents").join("mcp_config.json"), &keys) {
                return Some(true);
            }
            Some(json_has(
                &dir(Agent::Antigravity)?.join("mcp_config.json"),
                &keys,
            ))
        }
        Agent::OpenCode => {
            let keys = ["mcp", SERVER];
            if json_has(&repo.join("opencode.json"), &keys) {
                return Some(true);
            }
            Some(json_has(
                &dir(Agent::OpenCode)?.join("opencode.json"),
                &keys,
            ))
        }
        Agent::Other => None,
    }
}

/// Whether the JSON at `path` has `keys` (one object inside the next, down to a value). A file that
/// isn't there, or doesn't parse, doesn't have them.
fn json_has(path: &Path, keys: &[&str]) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let mut at = match serde_json::from_str::<Value>(&text) {
        Ok(value) => value,
        Err(_) => return false,
    };
    for key in keys {
        at = match at.get(*key) {
            Some(next) => next.clone(),
            None => return false,
        };
    }
    true
}

/// Writes the rules block into `path` (replaced in place on a rerun), with a backup. `repo` is the
/// repo root: links in it are refused.
pub fn write_rules(path: &Path, repo: &Path) -> anyhow::Result<Change> {
    no_links_in_repo(path, repo)?;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(anyhow::Error::new(err).context(format!("reading {}", path.display())));
        }
    };
    write_with_backup(path, &put_block(&text, RULES))
}
