//! Drained servers: a server marked drained is skipped by routing as if it were down, and a loose
//! order that names a role on it is refused. The marker is an empty file next to the server's queue
//! files, so it holds for every repo on this machine and survives a restart.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use crate::config::{OrkConfig, ServerConfig};
use crate::env::Env;
use crate::queue;

/// The marker's file name, in the folder of the server's queue (src/queue.rs looks for it there too).
pub const MARKER: &str = "drained";

/// The drained marker's path for `server_url`: `<state_dir>/queue/v1/<server_key>/drained`.
fn marker(state_dir: &Path, server_url: &str) -> PathBuf {
    state_dir
        .join("queue")
        .join("v1")
        .join(queue::server_key(server_url))
        .join(MARKER)
}

/// Whether the server at `server_url` is drained.
pub fn is_drained(state_dir: &Path, server_url: &str) -> bool {
    marker(state_dir, server_url).exists()
}

/// Marks the server at `server_url` drained (`on`), or clears it. Removing a missing marker is fine.
pub fn set_drained(state_dir: &Path, server_url: &str, on: bool) -> anyhow::Result<()> {
    let path = marker(state_dir, server_url);
    if on {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&path, b"").with_context(|| format!("writing {}", path.display()))?;
    } else {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("removing {}", path.display()));
            }
        }
    }
    Ok(())
}

/// The names of the config's servers that are drained, sorted by name. Empty when there is no state
/// dir.
pub fn drained_servers(config: &OrkConfig, env: &Env) -> Vec<String> {
    let Some(state_dir) = queue::state_dir(env) else {
        return Vec::new();
    };
    config
        .servers
        .iter()
        .filter(|(_, server)| is_drained(&state_dir, &server.url))
        .map(|(name, _)| name.clone())
        .collect()
}

/// The server a role runs on: its name and config.
pub fn server_of<'a>(config: &'a OrkConfig, role: &str) -> Option<(&'a str, &'a ServerConfig)> {
    let role = config.roles.get(role)?;
    config
        .servers
        .get_key_value(&role.server)
        .map(|(name, server)| (name.as_str(), server))
}

/// Whether the role's server is drained.
pub fn role_drained(config: &OrkConfig, env: &Env, role: &str) -> bool {
    let Some(state_dir) = queue::state_dir(env) else {
        return false;
    };
    server_of(config, role).is_some_and(|(_, server)| is_drained(&state_dir, &server.url))
}

/// Refuses a role whose server is drained, naming the two ways out: `--off`, or another role.
pub fn refuse_if_drained(config: &OrkConfig, env: &Env, role: &str) -> anyhow::Result<()> {
    let Some(state_dir) = queue::state_dir(env) else {
        return Ok(());
    };
    let Some((name, server)) = server_of(config, role) else {
        return Ok(());
    };
    if !is_drained(&state_dir, &server.url) {
        return Ok(());
    }
    bail!(
        "server {name} is drained, so role {role} can't run: use `ork drain {name} --off` to use it again, or name another role"
    )
}
