//! Starting a background worker (`ork __work JOB`) so it outlives the command that started it:
//! closing the terminal, or an agent's shell tool ending the command, must not take the job down.
//!
//! - **Unix:** a new session (`setsid`, through process-wrap's `ProcessSession`). The worker has
//!   no controlling terminal, so a closed terminal sends it no SIGHUP, and a kill aimed at the
//!   caller's process group misses it.
//! - **Windows:** `CREATE_NEW_PROCESS_GROUP` (no Ctrl+C from the caller's console),
//!   `CREATE_NO_WINDOW` (a hidden console its git and cargo children share; `DETACHED_PROCESS`
//!   would make each of them pop a window) and `CREATE_BREAKAWAY_FROM_JOB` (out of the caller's
//!   job object, which an IDE or agent may close with everything in it). A job object that
//!   doesn't allow breakaway refuses the spawn: then it starts without, and says so.
//!
//! Its output goes to a file, and nothing waits for it: the child handle is dropped.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::Context;

use crate::env::Env;

/// How the worker started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detached {
    /// Free of the caller.
    Free,
    /// Windows: still inside the caller's job object (it doesn't allow breakaway), so closing that
    /// job would end the worker too.
    InCallersJob,
}

/// Starts `program args…` in `cwd` with exactly `env`, its stdin empty, its stdout and stderr
/// appended to `log`.
pub fn spawn_detached(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &Env,
    log: &Path,
) -> anyhow::Result<Detached> {
    let open_log = || -> anyhow::Result<(Stdio, Stdio)> {
        let out = File::options()
            .create(true)
            .append(true)
            .open(log)
            .with_context(|| format!("opening {}", log.display()))?;
        let err = out.try_clone()?;
        Ok((Stdio::from(out), Stdio::from(err)))
    };
    let command = |stdout: Stdio, stderr: Stdio| {
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(env.iter())
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);
        command
    };

    #[cfg(unix)]
    {
        use process_wrap::tokio::{CommandWrap, ProcessSession};
        let (stdout, stderr) = open_log()?;
        let mut wrapped = CommandWrap::from(command(stdout, stderr));
        wrapped.wrap(ProcessSession);
        let child = wrapped
            .spawn()
            .with_context(|| format!("starting {}", program.display()))?;
        drop(child);
        Ok(Detached::Free)
    }

    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const ACCESS_DENIED: i32 = 5;
        let flags = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;

        // Before anything is spawned: our own stdout (an agent's pipe) must not go to the worker.
        super::no_inherit::keep_std_handles();
        let (stdout, stderr) = open_log()?;
        let mut free = command(stdout, stderr);
        free.creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB);
        match free.spawn() {
            Ok(child) => {
                drop(child);
                Ok(Detached::Free)
            }
            Err(err) if err.raw_os_error() == Some(ACCESS_DENIED) => {
                let (stdout, stderr) = open_log()?;
                let mut held = command(stdout, stderr);
                held.creation_flags(flags);
                let child = held
                    .spawn()
                    .with_context(|| format!("starting {}", program.display()))?;
                drop(child);
                Ok(Detached::InCallersJob)
            }
            Err(err) => Err(err).with_context(|| format!("starting {}", program.display())),
        }
    }
}

/// The `ork` binary a worker runs: `ORK_EXE` when set (tests point it at the built binary), else
/// this program.
pub fn ork_exe(env: &Env) -> anyhow::Result<PathBuf> {
    match env.get("ORK_EXE").filter(|exe| !exe.is_empty()) {
        Some(exe) => Ok(PathBuf::from(exe)),
        None => std::env::current_exe().context("finding the ork binary"),
    }
}
