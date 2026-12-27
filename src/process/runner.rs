//! Running one command: no shell, a scrubbed environment, a timeout, the whole process tree
//! killed when it's over.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use process_wrap::tokio::*;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

use super::find;
use crate::env::Env;

/// Variables a build or test needs, copied from the environment `ork` runs in. Everything else
/// (API keys, tokens, cloud credentials) is left out.
const PASS_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "TEMP",
    "TMP",
    // Windows: who and where you are, and where programs are. NuGet stops without the second `ProgramFiles`, so no .NET
    // project could be restored, and Python asks for the name (tomlkit's tests).
    "USERNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
    "OS",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    // toolchains: where they are, and which version (named one by one: CARGO_* and NUGET_* can carry tokens)
    "CARGO_HOME",
    // a shared build cache: jobs reuse one target dir instead of each building from scratch
    "CARGO_TARGET_DIR",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "GOPATH",
    "GOCACHE",
    "GOMODCACHE",
    "NUGET_PACKAGES",
    "JAVA_HOME",
    "MAVEN_HOME",
    "M2_HOME",
    "GRADLE_HOME",
    "GRADLE_USER_HOME",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "SDKMAN_DIR",
    "GEM_HOME",
    "GEM_PATH",
    "BUNDLE_PATH",
    "BUNDLE_APP_CONFIG",
    "RBENV_ROOT",
    "RBENV_VERSION",
    "PYENV_ROOT",
    "PYENV_VERSION",
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "POETRY_VIRTUALENVS_PATH",
    "NVM_DIR",
    "PNPM_HOME",
    "COREPACK_HOME",
    "VOLTA_HOME",
    "BUN_INSTALL",
    "DENO_DIR",
    "COMPOSER_HOME",
    "ASDF_DIR",
    "ASDF_DATA_DIR",
    "MISE_DATA_DIR",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];
const PASS_PREFIXES: &[&str] = &["DOTNET_"];
/// Set for every command: no prompts, no telemetry. Not `NO_COLOR`: a project's tests may be about its colours. The codes
/// are taken out of the output ([`crate::text::without_codes`]).
pub(crate) const SET: &[(&str, &str)] = &[
    ("CI", "true"),
    // `CI` turns cargo's incremental cache off, and a job builds again after every edit (v0.7 T05).
    ("CARGO_INCREMENTAL", "1"),
    ("TERM", "dumb"),
    ("CARGO_TERM_COLOR", "never"),
    ("DOTNET_CLI_TELEMETRY_OPTOUT", "1"),
    ("DOTNET_NOLOGO", "1"),
];

/// Output kept per command: the first and the last half of this.
const MAX_CAPTURE: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ProcessSpec {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessResult {
    /// -1 when there is none (timed out, killed by a signal).
    pub exit_code: i32,
    /// stdout and stderr together, in the order they arrived.
    pub output: String,
    pub timed_out: bool,
    pub seconds: f64,
}

/// Machine-wide command slots: at most `max` of the jobs' commands run at once, over every repo,
/// through the same OS file locks as the per-server queue.
#[derive(Debug, Clone)]
pub struct CommandSlots {
    pub state_dir: PathBuf,
    pub max: u32,
}

#[derive(Debug, Clone)]
pub struct ProcessRunner {
    env: Env,
    slots: Option<CommandSlots>,
    /// A job's sandbox (v0.5): every command goes through its helper.
    sandbox: Option<std::sync::Arc<crate::sandbox::Sandbox>>,
    /// The worktree whose code its commands run, not your checkout's (src/packages.rs).
    code_of: Option<PathBuf>,
    /// Shared by its clones: held for reading while a sandboxed command, or anything it started, may still run.
    running: Arc<tokio::sync::RwLock<()>>,
    /// Something of one couldn't be ended.
    stuck: Arc<std::sync::atomic::AtomicBool>,
}

/// How long a supervisor may take to end what a command started. It takes milliseconds, unless something forks faster than that.
const TO_END: Duration = Duration::from_secs(10);

/// Something that a sandboxed command started is still running, and may change files under ork's hands: the job ends here.
#[derive(Debug)]
pub struct StillRunning;

impl std::fmt::Display for StillRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("something that the command started couldn't be ended")
    }
}

impl std::error::Error for StillRunning {}

impl ProcessRunner {
    /// `env` is where `ork` runs: the program is looked up on its PATH, and the allowed variables
    /// are copied from it.
    pub fn new(env: Env) -> Self {
        Self {
            env,
            slots: None,
            sandbox: None,
            code_of: None,
            running: Arc::default(),
            stuck: Arc::default(),
        }
    }

    /// Waits until nothing of a sandboxed command runs any more: before ork itself works in its folder. An error when something
    /// can't be ended.
    pub async fn settled(&self) -> anyhow::Result<()> {
        let _none = self.running.write().await;
        match self.stuck.load(std::sync::atomic::Ordering::SeqCst) {
            true => Err(StillRunning.into()),
            false => Ok(()),
        }
    }

    /// Run every command through `sandbox`'s helper.
    pub fn with_sandbox(mut self, sandbox: crate::sandbox::Sandbox) -> Self {
        self.sandbox = Some(std::sync::Arc::new(sandbox));
        self
    }

    /// The commands run the code in `worktree`, whatever the installed packages say about where the code is.
    pub fn with_code_of(mut self, worktree: &std::path::Path) -> Self {
        self.code_of = Some(worktree.to_path_buf());
        self
    }

    pub fn sandbox(&self) -> Option<&crate::sandbox::Sandbox> {
        self.sandbox.as_deref()
    }

    /// Wait for one of the machine's command slots before each run.
    pub fn with_slots(mut self, slots: CommandSlots) -> Self {
        self.slots = Some(slots);
        self
    }

    pub fn env(&self) -> &Env {
        &self.env
    }

    /// The environment a command gets, but for what's a job's own ([`crate::packages::vars`]). ork's git runs with
    /// this one: it can start programs of yours (a filter in Python), and those mustn't run a job's code.
    pub fn child_env(&self) -> Vec<(String, String)> {
        let same = |a: &str, b: &str| {
            if cfg!(windows) {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        };
        let mut vars: Vec<(String, String)> = self
            .env
            .iter()
            .filter(|(name, _)| {
                PASS_NAMES.iter().any(|pass| same(pass, name))
                    || PASS_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
            })
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        vars.extend(
            SET.iter()
                .map(|(name, value)| (name.to_string(), value.to_string())),
        );
        vars
    }

    /// Runs the command to the end, or until the timeout (killed; `timed_out`), or until `cancel`
    /// (killed; an error). Not finding the program is an error too.
    pub async fn run(
        &self,
        spec: ProcessSpec,
        cancel: &CancellationToken,
    ) -> anyhow::Result<ProcessResult> {
        if !self
            .sandbox()
            .is_some_and(|sandbox| sandbox.is_supervised())
        {
            return self.run_here(spec, cancel).await;
        }
        // In a task of its own: a caller that doesn't wait any longer (the job's time is up) drops this future, and the command
        // has to be ended in order all the same. [`ProcessRunner::settled`] waits for that.
        let running = self.running.clone().read_owned().await;
        let stop = cancel.child_token();
        let _when_dropped = stop.clone().drop_guard();
        let this = self.clone();
        let ran = tokio::spawn(async move {
            let ran = this.run_here(spec, &stop).await;
            if ran.as_ref().is_err_and(|err| err.is::<StillRunning>()) {
                this.stuck.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            drop(running);
            ran
        });
        let ran = ran.await.context("running the command")?;
        if ran.as_ref().is_err_and(|err| err.is::<StillRunning>()) {
            cancel.cancel();
        }
        ran
    }

    async fn run_here(
        &self,
        spec: ProcessSpec,
        cancel: &CancellationToken,
    ) -> anyhow::Result<ProcessResult> {
        // A machine-wide slot first: the wait isn't part of the command's seconds or its timeout.
        // `_slot` (not `_`) holds the place until this run returns.
        let _slot = match &self.slots {
            Some(slots) => {
                let queue = crate::queue::Queue::new(&slots.state_dir, "ork:commands");
                Some(
                    queue
                        .acquire(
                            slots.max,
                            &crate::queue::ticket_name(&spec.cwd, "command"),
                            cancel,
                            |_ahead| {},
                        )
                        .await?
                        .slot,
                )
            }
            None => None,
        };
        let started = Instant::now();
        let name = spec.argv.first().context("no command to run")?;
        // A job's: its Python environment's programs come first, as when it's active.
        let env = match &self.code_of {
            Some(worktree) => crate::packages::with_programs(&self.env, worktree),
            None => self.env.clone(),
        };
        // Docker mode: an `exec` into the job's container, the program found in there, not here.
        // Its shell sweeps up after it inside; if ork kills it, the guard does (killing
        // `docker exec` alone wouldn't).
        let container = self.sandbox.as_ref().and_then(|s| s.container.clone());
        let mut guard = None;
        let (exe, args) = match &container {
            Some(container) => {
                let exec = crate::sandbox::container::ExecGuard::new(container.clone());
                let args = container.exec_args(&spec.cwd, &spec.argv)?;
                guard = Some(exec);
                (container.engine.clone(), args)
            }
            None => {
                let program = find(name, &env, &spec.cwd)
                    .with_context(|| format!("{name}: not found on PATH"))?;
                // Through the sandbox's helper when the job has one: it restricts itself, then
                // becomes the program.
                match &self.sandbox {
                    Some(sandbox) => sandbox.wrap(&program, &spec.argv[1..]),
                    None => (program, spec.argv[1..].to_vec()),
                }
            }
        };
        let mut command = tokio::process::Command::new(&exe);
        command.args(&args).current_dir(&spec.cwd).env_clear();
        match &container {
            // The engine's CLI gets your environment (its context, its socket); the command inside
            // gets only what exec_args sets.
            Some(container) => {
                command.envs(container.engine_env().iter());
            }
            None => {
                let path = env.get("PATH").map(|path| ("PATH", path));
                let code_of = self.code_of.as_deref();
                let vars = code_of.map(|worktree| crate::packages::vars(worktree, &self.env));
                command
                    .envs(self.child_env())
                    .envs(path)
                    .envs(vars.unwrap_or_default())
                    .envs(self.sandbox.iter().flat_map(|s| s.env()));
            }
        }
        // A supervisor's stdin is how it's told to end everything: it closes, also when ork itself is gone.
        let supervised = self
            .sandbox()
            .is_some_and(|sandbox| sandbox.is_supervised());
        command
            .stdin(match supervised {
                true => Stdio::piped(),
                false => Stdio::null(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // Its own process group (Unix) or Job Object (Windows), so a kill reaches the whole tree:
        // `cargo test` starts the test binaries, a test may start a server. KillOnDrop: if this
        // future is dropped (the loop's deadline or Ctrl+C won a `select!`), the tree dies too.
        let mut wrapped = CommandWrap::from(command);
        // A sandboxed command gets its own session (setsid): no controlling terminal, so it can't
        // open `/dev/tty` and push keystrokes into the shell ork runs in (TIOCSTI). A session is
        // a process group too, so the kill still reaches the whole tree.
        #[cfg(unix)]
        if self.sandbox.is_some() {
            wrapped.wrap(ProcessSession);
        } else {
            wrapped.wrap(ProcessGroup::leader());
        }
        #[cfg(windows)]
        wrapped.wrap(JobObject);
        // Not a supervisor: killed, it couldn't end what's left.
        if !supervised {
            wrapped.wrap(KillOnDrop);
        }
        let mut child = wrapped
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))?;

        // Taken out: waiting for a child closes its stdin first, and for a supervisor that means "stop".
        let held = child.stdin().take();
        // Read both pipes while it runs (a full pipe would block it), into one buffer, in the
        // order the output arrives.
        let capture = Arc::new(Mutex::new(Capture::default()));
        let mut readers = Vec::new();
        if let Some(stdout) = child.stdout().take() {
            readers.push(tokio::spawn(read_into(stdout, capture.clone())));
        }
        if let Some(stderr) = child.stderr().take() {
            readers.push(tokio::spawn(read_into(stderr, capture.clone())));
        }

        enum End {
            Exited(i32),
            TimedOut,
            Cancelled,
        }
        let end = tokio::select! {
            status = child.wait() => End::Exited(status?.code().unwrap_or(-1)),
            _ = tokio::time::sleep(spec.timeout) => End::TimedOut,
            _ = cancel.cancelled() => End::Cancelled,
        };
        if supervised {
            // Over: it says so itself, once nothing is left. Else it's told now, and gets the time for it.
            if !matches!(end, End::Exited(_)) {
                drop(held);
                if tokio::time::timeout(TO_END, child.wait()).await.is_err() {
                    let _ = Box::into_pin(child.kill()).await;
                    return Err(StillRunning.into());
                }
            } else if matches!(end, End::Exited(-1)) {
                // Killed: nobody has ended what's left. Before Linux 6.12 a command can do that.
                return Err(StillRunning.into());
            }
        } else if !matches!(end, End::Exited(_)) {
            let _ = Box::into_pin(child.kill()).await;
        } else if let Some(guard) = guard.take() {
            guard.disarm();
        }
        // The pipes close when the tree is gone. Don't hang on a straggler that escaped it.
        for reader in readers {
            let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
        }

        let (exit_code, timed_out) = match end {
            End::Exited(code) => (code, false),
            End::TimedOut => (-1, true),
            End::Cancelled => bail!("cancelled"),
        };
        let output = capture
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .text();
        Ok(ProcessResult {
            exit_code,
            output,
            timed_out,
            seconds: started.elapsed().as_secs_f64(),
        })
    }
}

async fn read_into(mut pipe: impl AsyncRead + Unpin, capture: Arc<Mutex<Capture>>) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = pipe.read(&mut buf).await {
        if n == 0 {
            break;
        }
        capture
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(&buf[..n]);
    }
}

/// The first and last `MAX_CAPTURE / 2` bytes of the output, and how much was dropped between.
#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    dropped: usize,
}

impl Capture {
    fn push(&mut self, bytes: &[u8]) {
        let half = MAX_CAPTURE / 2;
        let into_head = bytes.len().min(half - self.head.len());
        self.head.extend_from_slice(&bytes[..into_head]);
        self.tail.extend(&bytes[into_head..]);
        if self.tail.len() > half {
            let excess = self.tail.len() - half;
            self.tail.drain(..excess);
            self.dropped += excess;
        }
    }

    fn text(&self) -> String {
        let mut bytes = self.head.clone();
        if self.dropped > 0 {
            bytes.extend_from_slice(format!("\n…[{} bytes cut]…\n", self.dropped).as_bytes());
        }
        bytes.extend(self.tail.iter());
        crate::text::without_codes(&String::from_utf8_lossy(&bytes))
    }
}
