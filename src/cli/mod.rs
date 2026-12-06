//! The `ork` command line. [`run`] is the whole CLI, callable in-process: `main` only forwards to
//! it, so tests run commands with their own writers, directory and environment.

pub mod commands;
pub mod context;
pub mod exit;

use std::any::Any;
use std::future::Future;
use std::io::IsTerminal;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};
use futures::FutureExt;
use tokio_util::sync::CancellationToken;

pub use context::{CliContext, CommandResult};

use crate::env::Env;
use crate::io::{Captured, SharedWriter};

#[derive(Debug, Parser)]
#[command(
    name = "ork",
    version,
    about = "orkestr8R: run coding orders on a local model, in git worktrees, checked with real commands.",
    after_help = "Run `ork` alone in a terminal for the dashboard (the same as `ork tui`).",
    disable_help_subcommand = true
)]
pub struct Cli {
    /// Print events as JSON Lines on stdout; the last line is always `result`.
    #[arg(long, global = true)]
    pub json: bool,

    /// None: the dashboard in a terminal, the help anywhere else.
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Write ork.json (the repo's, or the user's with --user); add .ork/ to .git/info/exclude
    Init(commands::init::InitArgs),
    /// Is everything in place? Config, git, server, tool calling, allow-listed commands
    Doctor(commands::doctor::DoctorArgs),
    /// Which model does each role, on which server; --test sends a tiny request
    Models(commands::models::ModelsArgs),
    /// A one-shot, read-only answer about files from the local model
    Ask(commands::ask::AskArgs),
    /// Run one order: worktree, grunt loop, checks, report (flags override the file)
    Run(commands::run::RunArgs),
    /// Every job, newest first
    Jobs,
    /// The scoreboard: finished jobs per model (or role) and kind
    Stats(commands::stats::StatsArgs),
    /// One job: status, the last event while running, the report when done
    Status(commands::jobs::JobArg),
    /// Follow a job's events live until it ends
    Watch(commands::jobs::JobArg),
    /// Block until the job(s) end; the same result as ork run
    Wait(commands::follow::WaitArgs),
    /// The job's changes
    Diff(commands::jobs::DiffArgs),
    /// The transcript: every message to and from the model
    Logs(commands::jobs::JobArg),
    /// Merge the job's branch into the current branch, then clean up
    Apply(commands::jobs::ApplyArgs),
    /// Drop the worktree and the branch
    Discard(commands::jobs::DiscardArgs),
    /// Stop a queued or running job (it ends as error, reason cancelled; its work is kept)
    Cancel(commands::jobs::JobArg),
    /// Run a finished job's checks again (or corrected ones) and update its report
    Recheck(commands::jobs::RecheckArgs),
    /// Bring a stale job up to date (merge your branch into it), then run its checks again
    Refresh(commands::jobs::RefreshArgs),
    /// Run a suite of tasks on several roles in throwaway repos, judged by hidden checks: a table
    Eval(commands::eval::EvalArgs),
    /// The guide for AI agents: when to delegate, the order, reading the report
    Guide,
    /// The skill that teaches your agent to delegate: install it for Claude Code, OpenCode, …
    Skill(commands::skill::SkillArgs),
    /// A live view of the jobs and the models, for people: tokens, speed, cost; diff, apply
    Tui,
    /// The MCP server over stdio: agents start it to delegate through tools (not for people)
    Mcp,
    /// The background worker `ork run --detach` starts (not for people)
    #[command(name = "__work", hide = true)]
    Work(commands::work::WorkArgs),
}

/// The clap command tree (T15's sync test enumerates its subcommands).
pub fn command() -> clap::Command {
    Cli::command()
}

/// Where the CLI writes: stdout for results, stderr for people.
#[derive(Clone)]
pub struct CliIo {
    pub stdout: SharedWriter,
    pub stderr: SharedWriter,
    /// A person at a real terminal (stdin and stdout both): the TUI and the pickers need one.
    pub terminal: bool,
    /// Where `ork run -` reads its order.
    pub stdin: Input,
}

/// What stdin is: the process's, a text (tests), or nothing.
#[derive(Clone)]
pub enum Input {
    Process,
    Text(std::sync::Arc<str>),
    Nothing,
}

impl Input {
    /// All of it.
    pub fn read_all(&self) -> anyhow::Result<String> {
        match self {
            Input::Process => Ok(std::io::read_to_string(std::io::stdin())?),
            Input::Text(text) => Ok(text.to_string()),
            Input::Nothing => anyhow::bail!("there's no stdin to read"),
        }
    }
}

impl CliIo {
    /// The process's real stdout and stderr.
    pub fn stdio() -> Self {
        Self {
            stdout: SharedWriter::stdout(),
            stderr: SharedWriter::stderr(),
            terminal: std::io::stdout().is_terminal() && std::io::stdin().is_terminal(),
            stdin: Input::Process,
        }
    }

    /// The same, reading `text` on stdin.
    pub fn with_stdin(mut self, text: &str) -> Self {
        self.stdin = Input::Text(text.into());
        self
    }

    /// Writers into memory, plus handles to read stdout and stderr back (for tests).
    pub fn capture() -> (Self, Captured, Captured) {
        let (stdout, out) = SharedWriter::capture();
        let (stderr, err) = SharedWriter::capture();
        (
            Self {
                stdout,
                stderr,
                terminal: false,
                stdin: Input::Nothing,
            },
            out,
            err,
        )
    }
}

/// Runs `ork` with `args` (the first one is the program name) and returns the exit code.
pub async fn run(
    args: Vec<String>,
    io: CliIo,
    cwd: PathBuf,
    env: Env,
    cancel: CancellationToken,
) -> i32 {
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(err) => return parse_error(&io, err, args.iter().any(|a| a == "--json")),
    };
    let Some(command) = cli.command else {
        // `ork` alone: a person gets the dashboard; a script or an agent, the help (as an error,
        // as before: it named no command).
        if io.terminal && !cli.json {
            let ctx = CliContext::new(io, cwd, env, cancel, false);
            return complete(&ctx, commands::tui::run(&ctx)).await;
        }
        let help = command().render_help().to_string();
        return if cli.json {
            let result = CommandResult::error(help.trim());
            io.stdout.write_line(&result.into_event().to_line());
            exit::ERROR
        } else {
            io.stderr.write_str(&help);
            exit::ERROR
        };
    };
    let ctx = CliContext::new(io, cwd, env, cancel, cli.json);
    match command {
        Commands::Init(args) => complete(&ctx, commands::init::run(&ctx, args)).await,
        Commands::Doctor(args) => complete(&ctx, commands::doctor::run(&ctx, args)).await,
        Commands::Models(args) => complete(&ctx, commands::models::run(&ctx, args)).await,
        Commands::Ask(args) => complete(&ctx, commands::ask::run(&ctx, args)).await,
        Commands::Run(args) => complete(&ctx, commands::run::run(&ctx, args)).await,
        Commands::Jobs => complete(&ctx, commands::jobs::jobs(&ctx)).await,
        Commands::Stats(args) => complete(&ctx, commands::stats::run(&ctx, args)).await,
        Commands::Status(args) => complete(&ctx, commands::jobs::status(&ctx, args)).await,
        Commands::Watch(args) => complete(&ctx, commands::follow::watch(&ctx, args)).await,
        Commands::Wait(args) => complete(&ctx, commands::follow::wait(&ctx, args)).await,
        Commands::Diff(args) => complete(&ctx, commands::jobs::diff(&ctx, args)).await,
        Commands::Logs(args) => complete(&ctx, commands::jobs::logs(&ctx, args)).await,
        Commands::Apply(args) => complete(&ctx, commands::jobs::apply(&ctx, args)).await,
        Commands::Discard(args) => complete(&ctx, commands::jobs::discard(&ctx, args)).await,
        Commands::Cancel(args) => complete(&ctx, commands::jobs::cancel(&ctx, args)).await,
        Commands::Recheck(args) => complete(&ctx, commands::jobs::recheck(&ctx, args)).await,
        Commands::Refresh(args) => complete(&ctx, commands::jobs::refresh(&ctx, args)).await,
        Commands::Eval(args) => complete(&ctx, eval_boxed(&ctx, args)).await,
        Commands::Guide => complete(&ctx, commands::guide::run(&ctx)).await,
        Commands::Skill(args) => complete(&ctx, commands::skill::run(&ctx, args)).await,
        Commands::Tui => complete(&ctx, commands::tui::run(&ctx)).await,
        Commands::Mcp => complete(&ctx, commands::mcp::run(&ctx)).await,
        Commands::Work(args) => complete(&ctx, commands::work::run(&ctx, args)).await,
    }
}

/// `ork eval`'s future, made on the heap in a frame of its own. It holds a whole run, a wait and
/// the checks; built inline, a debug build reserves room for it in this `match`'s frame, so every
/// command (a background worker too) needs the stack for it.
#[inline(never)]
fn eval_boxed(
    ctx: &CliContext,
    args: commands::eval::EvalArgs,
) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<CommandResult>> + Send + '_>> {
    Box::pin(commands::eval::run(ctx, args))
}

/// Runs one command handler and ends the command: exactly one `result` event, last, whatever the
/// handler did. Returns the exit code.
///
/// - `Ok(result)` → that result.
/// - `Err(e)` → status `error`, exit 1, the error's context chain as the message (and the full
///   debug form on stderr with `ORK_DEBUG=1`).
/// - a panic → status `error`, exit 1, `internal error: …`.
pub async fn complete<F>(ctx: &CliContext, handler: F) -> i32
where
    F: Future<Output = anyhow::Result<CommandResult>>,
{
    let result = settle(ctx, handler).await;
    let code = result.exit_code;
    ctx.emit(result.into_event());
    code
}

/// Runs one command handler and turns whatever it did into its result, the way [`complete`] does,
/// without emitting it: `ork mcp` returns it as the tool's result instead.
pub async fn settle<F>(ctx: &CliContext, handler: F) -> CommandResult
where
    F: Future<Output = anyhow::Result<CommandResult>>,
{
    // `catch_unwind` turns a panic inside the future into an `Err` instead of unwinding past us.
    // `AssertUnwindSafe` is our promise that nothing is left half-updated that we read afterwards.
    match AssertUnwindSafe(handler).catch_unwind().await {
        Ok(Ok(result)) => result,
        Ok(Err(err)) => {
            if ctx.env.get("ORK_DEBUG") == Some("1") {
                ctx.note(&format!("{err:?}"));
            }
            CommandResult::error(format!("{err:#}"))
        }
        Err(panic) => CommandResult::error(format!("internal error: {}", panic_message(&*panic))),
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        message.to_string()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "panic".to_string()
    }
}

/// clap reports `--help` and `--version` as "errors" too. Those print to stdout and exit 0. Real
/// parse errors exit 1 (clap's own default is 2; our contract says 1): with `--json` as one
/// `result` line on stdout, otherwise clap's message on stderr.
fn parse_error(io: &CliIo, err: clap::Error, json: bool) -> i32 {
    let text = err.render().to_string();
    match err.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            io.stdout.write_str(&text);
            exit::OK
        }
        _ if json => {
            let result = CommandResult::error(text.trim());
            io.stdout.write_line(&result.into_event().to_line());
            exit::ERROR
        }
        _ => {
            io.stderr.write_str(&text);
            exit::ERROR
        }
    }
}
