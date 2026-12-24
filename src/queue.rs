//! A per-server queue, shared by every repo on the machine: a server runs at most
//! `max_concurrent` jobs at once (llama.cpp's `--parallel N`); the rest wait their turn, first come
//! first served. No daemon: it's made of files in the state dir, and of the OS's file locks.
//!
//! ```text
//! <state dir>/queue/v1/<server key>/slot-0 … slot-<max-1>   a job holds one locked while it runs
//! <state dir>/queue/v1/<server key>/wait/<ns>-<repo>-<job>  a job waiting, its ticket locked
//! <state dir>/queue/v1/<server key>/claims/<repo>-<job>     a job routed here, not in line yet
//! ```
//!
//! - **The locks make it safe.** A slot is taken by locking its file and freed by closing it, and
//!   the OS frees the lock when the process dies, however it dies: no stale slot to time out, and
//!   clock jumps don't matter. (std opens files non-inheritable, so a `cargo test` the job runs
//!   never holds one.)
//! - **The tickets make it fair.** A waiting job holds a lock on its ticket, named by the time it
//!   arrived. Only the first live ticket in name order tries for a slot, so jobs are served in the
//!   order they came, with no shared counter to keep in step.
//! - **The claims close a gap for routing.** Routing picks a free server, but the job takes its
//!   slot only after its worktree (and `worktree.setup`) is ready. A claim marks the server as
//!   taken meanwhile: `ork run` writes it, the job's worker locks it until it has its slot, then
//!   removes it. A claim nobody holds counts for `claim_grace` (the worker's start-up), then it's
//!   stale.
//! - A job holds its slot for its whole run, not per request: llama-server keeps each
//!   conversation's prompt (its KV cache) in a slot, and more conversations than slots means
//!   re-reading the whole prompt every turn.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::config::ServerConfig;
use crate::env::Env;
use crate::stats::Place;

/// A ticket younger than this that nobody holds is being made, not dead.
const TICKET_GRACE: Duration = Duration::from_secs(5);
/// A claim nobody holds counts this long: the time a worker takes to start and lock it.
const CLAIM_GRACE: Duration = Duration::from_secs(30);

/// How many jobs a server runs at once: its `max_concurrent`, else 1 for a local server (one GPU)
/// and no limit for a cloud one.
pub fn limit(server: &ServerConfig) -> Option<u32> {
    server
        .max_concurrent
        .or_else(|| match Place::of_url(&server.url) {
            Some(Place::Local) => Some(1),
            _ => None,
        })
}

/// Where ork keeps state for the whole machine: `ORK_STATE_DIR`, else `%LOCALAPPDATA%\orkestr8r`
/// on Windows, else `$XDG_STATE_HOME/orkestr8r` or `~/.local/state/orkestr8r`.
pub fn state_dir(env: &Env) -> Option<PathBuf> {
    let set = |name: &str| env.get(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = set("ORK_STATE_DIR") {
        return Some(dir);
    }
    let base = if cfg!(windows) {
        set("LOCALAPPDATA")?
    } else if let Some(xdg) = set("XDG_STATE_HOME") {
        xdg
    } else {
        set("HOME")?.join(".local").join("state")
    };
    Some(base.join("orkestr8r"))
}

/// A server's directory name: its URL lowercased, without a trailing `/`, everything outside
/// `[a-z0-9.-]` as `_`; cut at 80 characters, with a hash of the whole URL when cut.
pub fn server_key(url: &str) -> String {
    let url = url.trim().trim_end_matches('/').to_ascii_lowercase();
    let key: String = url
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if key.len() <= 80 {
        key
    } else {
        format!("{}-{:016x}", &key[..63], fnv1a(url.as_bytes()))
    }
}

/// A short, stable name for a repo, for ticket names: 8 hex digits of a hash of its root.
pub fn repo_key(root: &Path) -> String {
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    format!("{:08x}", fnv1a(root.to_string_lossy().as_bytes()) as u32)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// One server's queue.
pub struct Queue {
    dir: PathBuf,
    /// How often a waiting job looks again (tests make it short).
    pub interval: Duration,
    /// How long a claim nobody holds still counts (tests make it short).
    pub claim_grace: Duration,
}

/// Whether a server could start a job now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Free {
    /// A slot is free and nobody is ahead.
    pub free: bool,
    /// Slots held: jobs running.
    pub running: u32,
    /// Jobs waiting for a slot, and jobs routed here that aren't in line yet.
    pub waiting: u32,
}

/// A worker's hold on the claim routing wrote for its job; dropped, it removes the claim.
pub struct Claim {
    file: Option<File>,
    path: PathBuf,
}

impl Drop for Claim {
    fn drop(&mut self) {
        // Closed first: Windows won't remove a file that's still open.
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A slot, held until dropped.
pub struct Slot {
    _file: File,
}

/// What `acquire` gave.
pub struct Granted {
    pub slot: Slot,
    /// How long it waited, when it had to.
    pub waited: Option<Duration>,
}

impl Queue {
    pub fn new(state_dir: &Path, server_url: &str) -> Self {
        Self {
            dir: state_dir
                .join("queue")
                .join("v1")
                .join(server_key(server_url)),
            interval: Duration::from_millis(500),
            claim_grace: CLAIM_GRACE,
        }
    }

    /// Whether one of `max` slots is free now with nobody ahead: each slot is locked and let go
    /// at once. An honest "free now" that can be stale a moment later, which is why routing
    /// writes a claim.
    pub fn is_free(&self, max: u32) -> Free {
        let mut running = 0;
        for i in 0..max {
            let path = self.dir.join(format!("slot-{i}"));
            let free = OpenOptions::new()
                .write(true)
                .open(&path)
                .map(|file| file.try_lock().is_ok())
                .unwrap_or(true); // never made: never held
            if !free {
                running += 1;
            }
        }
        // "~" sorts after every ticket name (they start with digits): count them all.
        let waiting = self.live_ahead(&self.dir.join("wait"), "~") + self.live_claims();
        Free {
            free: running < max && waiting == 0,
            running,
            waiting,
        }
    }

    /// Marks the server as taken by a job routed to it (`claim_name`), until its worker holds the
    /// claim, or for `claim_grace`.
    pub fn claim(&self, name: &str) -> anyhow::Result<()> {
        let dir = self.dir.join("claims");
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join(name);
        std::fs::write(&path, b"").with_context(|| format!("writing {}", path.display()))
    }

    /// The worker's hold on its claim, if routing wrote one: locked until dropped, then removed.
    pub fn hold_claim(&self, name: &str) -> Option<Claim> {
        let path = self.dir.join("claims").join(name);
        let file = OpenOptions::new().write(true).open(&path).ok()?;
        // Another ork that looks at the claims has its lock for an instant.
        if !crate::jobs::lock_briefly(&file) {
            return None;
        }
        Some(Claim {
            file: Some(file),
            path,
        })
    }

    /// The claims that still count: held, or younger than `claim_grace`. Stale ones are removed.
    fn live_claims(&self) -> u32 {
        let dir = self.dir.join("claims");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return 0;
        };
        let mut live = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file) = OpenOptions::new().write(true).open(&path) else {
                continue; // gone already
            };
            if file.try_lock().is_err() {
                live += 1; // a worker holds it
                continue;
            }
            let age = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .unwrap_or_default();
            if age < self.claim_grace {
                live += 1; // its worker is starting
            } else {
                drop(file);
                let _ = std::fs::remove_file(&path);
            }
        }
        live
    }

    /// Waits for one of `max` slots, in turn behind the jobs that came first. `ticket` names this
    /// job's place in line (see [`ticket_name`]); `on_wait(ahead)` is called whenever the number of
    /// jobs ahead changes while it waits. A cancel gives up its place, and so does a server that's drained
    /// meanwhile ([`Drained`]): the job goes elsewhere.
    pub async fn acquire(
        &self,
        max: u32,
        ticket: &str,
        cancel: &CancellationToken,
        mut on_wait: impl FnMut(u32),
    ) -> anyhow::Result<Granted> {
        let wait_dir = self.dir.join("wait");
        std::fs::create_dir_all(&wait_dir)
            .with_context(|| format!("creating {}", wait_dir.display()))?;
        let ticket_path = wait_dir.join(ticket);
        let ticket_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&ticket_path)
            .with_context(|| format!("creating {}", ticket_path.display()))?;
        ticket_file.lock().context("locking the ticket")?;
        let started = Instant::now();
        let mut last_ahead = None;
        let mut waited = false;

        let gave_up = |file: File| {
            drop(file);
            let _ = std::fs::remove_file(&ticket_path);
        };
        loop {
            if cancel.is_cancelled() {
                gave_up(ticket_file);
                bail!("cancelled");
            }
            if self.dir.join(crate::drain::MARKER).exists() {
                gave_up(ticket_file);
                return Err(Drained.into());
            }
            let ahead = self.live_ahead(&wait_dir, ticket);
            if ahead == 0
                && let Some(slot) = self.try_slot(max)?
            {
                gave_up(ticket_file);
                return Ok(Granted {
                    slot,
                    waited: waited.then(|| started.elapsed()),
                });
            }
            if last_ahead != Some(ahead) {
                on_wait(ahead);
                last_ahead = Some(ahead);
            }
            waited = true;
            tokio::select! {
                _ = cancel.cancelled() => {}
                _ = tokio::time::sleep(self.interval) => {}
            }
        }
    }

    /// The first free slot of `max`, locked; `None` when all are taken.
    fn try_slot(&self, max: u32) -> anyhow::Result<Option<Slot>> {
        for i in 0..max {
            let path = self.dir.join(format!("slot-{i}"));
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .with_context(|| format!("opening {}", path.display()))?;
            if file.try_lock().is_ok() {
                return Ok(Some(Slot { _file: file }));
            }
        }
        Ok(None)
    }

    /// How many waiting jobs came before `mine` and are still alive. A ticket nobody holds (its
    /// job died) is removed once it's older than a few seconds.
    fn live_ahead(&self, wait_dir: &Path, mine: &str) -> u32 {
        let Ok(entries) = std::fs::read_dir(wait_dir) else {
            return 0;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.as_str() < mine)
            .collect();
        names.sort();
        let mut live = 0;
        for name in names {
            let path = wait_dir.join(&name);
            let Ok(file) = OpenOptions::new().write(true).open(&path) else {
                continue; // gone already
            };
            if file.try_lock().is_err() {
                live += 1; // someone holds it: waiting
                continue;
            }
            let age = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .unwrap_or_default();
            if age < TICKET_GRACE {
                live += 1; // just made: its job is about to lock it
            } else {
                drop(file);
                let _ = std::fs::remove_file(&path);
            }
        }
        live
    }
}

/// The server was drained while a job waited for it (src/drain.rs): an error of its own, so the worker
/// can tell it from any other and try another role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drained;

impl std::fmt::Display for Drained {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server was drained")
    }
}

impl std::error::Error for Drained {}

/// A claim's name: the repo and the job.
pub fn claim_name(repo: &Path, job: &str) -> String {
    format!("{}-{job}", repo_key(repo))
}

/// A ticket's name: the time it was made (ns, zero-padded so names sort by time), the repo and
/// the job.
pub fn ticket_name(repo: &Path, job: &str) -> String {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{ns:020}-{}-{job}", repo_key(repo))
}
