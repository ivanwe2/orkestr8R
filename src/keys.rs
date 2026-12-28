//! API keys that ork keeps itself (v0.9.5 T04), for whoever doesn't want to know what an environment
//! variable is. One file, `keys.json` in the user's config folder, from a server's address to its key.
//!
//! - **By address, not by name.** A key is only sent where it was given for: rename a server and it keeps
//!   its key, point it elsewhere and it has none.
//! - **Only the user reads it.** Mode 0600 on Unix. On Windows a label that stops low programs from reading
//!   up: a job's commands run low there (`sandbox::windows`), and could read any other file of yours. The
//!   label belongs to the file, not to its name, so every write labels the new file, before the key is in it.
//! - **A variable that's set wins** (`config::api_key` decides): nothing changes for who has one.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use crate::env::Env;

/// The file: beside the user's `ork.json`. `None` when there's no such folder (no HOME, no APPDATA).
pub fn path(env: &Env) -> Option<PathBuf> {
    Some(crate::config::user_path(env)?.with_file_name("keys.json"))
}

/// The address a key belongs to: scheme and host in lower case, the scheme's own port left out, no
/// `/` at the end. The scheme stays: a key given for `https` never goes out over `http`.
pub fn address(url: &str) -> String {
    let url = url.trim();
    let parsed = reqwest::Url::parse(url).map(String::from);
    let full = parsed.unwrap_or_else(|_| url.to_string());
    full.trim_end_matches('/').to_string()
}

/// The key kept for the server at `url`.
pub fn get(env: &Env, url: &str) -> anyhow::Result<Option<String>> {
    match path(env) {
        Some(path) => Ok(load(&path)?.remove(&address(url))),
        None => Ok(None),
    }
}

/// Keeps `key` for the server at `url`, instead of the one before.
pub fn set(env: &Env, url: &str, key: &str) -> anyhow::Result<()> {
    if key.is_empty() {
        bail!("no key given");
    }
    // It becomes a header: anything else is a slip of the clipboard.
    if !key.chars().all(|c| c.is_ascii_graphic()) {
        bail!("that isn't an API key: it has a space or another character that keys don't have");
    }
    let path = path(env).context("there's no config folder (HOME or APPDATA isn't set)")?;
    let mut keys = load(&path)?;
    keys.insert(address(url), key.to_string());
    save(&path, &keys)
}

/// Forgets the key for the server at `url`; whether there was one.
pub fn remove(env: &Env, url: &str) -> anyhow::Result<bool> {
    let Some(path) = path(env) else {
        return Ok(false);
    };
    let mut keys = load(&path)?;
    let had = keys.remove(&address(url)).is_some();
    if had {
        save(&path, &keys)?;
    }
    Ok(had)
}

/// A file that's there but can't be read is an error, never "no keys": the next `set` would write over it.
fn load(path: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
    };
    // Without serde's own words: they can quote what's in the file.
    serde_json::from_str(&text).map_err(|err| {
        anyhow::anyhow!(
            "{} isn't a list of keys any more (line {}): mend it, or delete it and give the keys again",
            path.display(),
            err.line()
        )
    })
}

fn save(path: &Path, keys: &BTreeMap<String, String>) -> anyhow::Result<()> {
    let dir = path.parent().context("the keys file has no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let new = path.with_extension("json.new");
    // One that a crash left behind may have other rights: never written into.
    match std::fs::remove_file(&new) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            return Err(err).with_context(|| format!("removing {}", new.display()));
        }
        _ => {}
    }
    let written = write_private(&new, &serde_json::to_vec_pretty(keys)?)
        .and_then(|()| Ok(crate::jobs::replace(&new, path)?));
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

/// A new file that only the user can read, from its first byte.
fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    #[cfg(windows)]
    crate::sandbox::windows::label_secret(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
