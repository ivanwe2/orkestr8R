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
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use futures::FutureExt;
use tokio_util::sync::CancellationToken;

pub use context::{CliContext, CommandResult};

use crate::env::Env;
use crate::io::{Captured, SharedWriter};

#[derive(Debug, Parser)]
#[command(
    name = "ork",
    version,
    about = "ork hands coding work to a cheaper or local model, and checks it with your project's own commands.",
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
    /// Set ork up: where the models run, what may run in this repo, which agents use it. Asks, in a terminal
    Init(commands::init::InitArgs),
    /// Is everything in place? With --try: do this project's tests pass where a job runs?
    Doctor(commands::doctor::DoctorArgs),
    /// Where each server's API key comes from; keep one (set SERVER) or forget it (remove SERVER)
    Key(commands::key::KeyArgs),
    /// Which model does each role, on which server; --test sends a tiny request
    Models(commands::models::ModelsArgs),
    /// Where something is in the code, or what a file does: an answer that changes nothing
    Ask(commands::ask::AskArgs),
    /// Hand over one piece of work: a model does it in a folder of its own, and your checks decide
    Run(commands::run::RunArgs),
    /// Every job, newest first
    Jobs,
    /// The scoreboard: finished jobs per model (or role) and kind
    Stats(commands::stats::StatsArgs),
    /// Everything that's open, each with its next command. With a job: how far it is, or how it ended
    Status(commands::jobs::StatusArgs),
    /// Follow a job's events live until it ends
    Watch(commands::jobs::JobArg),
    /// Wait until jobs end; the same result as ork run
    Wait(commands::follow::WaitArgs),
    /// What a job or a plan changed
    Diff(commands::jobs::DiffArgs),
    /// The transcript: every message to and from the model
    Logs(commands::jobs::JobArg),
    /// Take a job's work into your branch, then clean up
    Apply(commands::jobs::ApplyArgs),
    /// Drop a job: its folder and its branch
    Discard(commands::jobs::DiscardArgs),
    /// Stop a queued or running job (it ends as error, reason cancelled; its work is kept)
    Cancel(commands::jobs::JobArg),
    /// Stop a job, keep its work, and go on from it with another model
    Move(commands::job_move::MoveArgs),
    /// Give a server back while jobs run: nothing new starts there until --off; --now moves what runs
    Drain(commands::drain::DrainArgs),
    /// Run a finished job's checks again (or corrected ones) and update its report
    Recheck(commands::jobs::RecheckArgs),
    /// Answer the question of a job that asked: it goes on from where it stopped
    Answer(commands::jobs::AnswerArgs),
    /// Have another model try to break a passed job: a test that fails because of the change, or none
    Verify(commands::verify::VerifyArgs),
    /// Have another model read a change and say what's wrong with it
    Review(commands::review::ReviewArgs),
    /// Bring a stale job up to date (merge your branch into it), then run its checks again
    Refresh(commands::jobs::RefreshArgs),
    /// Run a suite of tasks on several roles in throwaway repos, judged by hidden checks: a table
    Eval(commands::eval::EvalArgs),
    /// Where an order with no role would go now (routing.pool), and why; creates nothing
    Route(commands::route::RouteArgs),
    /// The guide for AI agents: when to hand work over, the order, reading the report
    Guide,
    /// The skill that teaches your agent to delegate: install it for Claude Code, OpenCode, …
    Skill(commands::skill::SkillArgs),
    /// Several pieces of work that land together, or one after the other: draft, run, merge, apply
    Plan(commands::plan::PlanArgs),
    /// A live view of the jobs and the models, for people: tokens, speed, cost; diff, apply
    Tui,
    /// The war room: a web page on this repo's jobs and plans, on this machine only
    Serve(commands::serve::ServeArgs),
    /// The MCP server over stdio: agents start it to delegate through tools (not for people)
    Mcp,
    /// Replace ork with the latest release (or --version vX.Y.Z); --check only says
    Update(commands::update::UpdateArgs),
    /// ork's licence, and those of the projects it's made with
    License,
    /// The background worker `ork run --detach` starts (not for people)
    #[command(name = "__work", hide = true)]
    Work(commands::work::WorkArgs),
    #[command(name = "__plan", hide = true)]
    PlanWork(commands::plan::WorkArgs),
}

/// The commands as `ork --help` lists them: the ones to begin with, then the rest by what they're for, as
/// docs/cli.md has them.
pub const GROUPS: &[(&str, &[&str])] = &[
    (
        "Start here",
        &["init", "ask", "run", "status", "diff", "apply"],
    ),
    (
        "A job",
        &[
            "jobs", "watch", "wait", "answer", "logs", "recheck", "refresh", "verify", "review",
            "cancel", "move", "discard",
        ],
    ),
    ("A plan", &["plan"]),
    (
        "Models and servers",
        &["models", "key", "route", "stats", "drain", "eval"],
    ),
    ("To look at", &["tui", "serve"]),
    ("For your agent", &["guide", "skill", "mcp"]),
    ("ork itself", &["doctor", "update", "license"]),
];

/// The clap command tree.
pub fn command() -> clap::Command {
    let command = Cli::command();
    // clap has one heading for all subcommands: the list is ours, its lines are clap's.
    let mut list = String::new();
    for (title, names) in GROUPS {
        list.push_str(&format!("{title}:\n"));
        for name in *names {
            let about = command
                .find_subcommand(name)
                .and_then(|sub| sub.get_about());
            let about = about.map(|about| about.to_string()).unwrap_or_default();
            list.push_str(&format!("  {name:<9}{about}\n"));
        }
        list.push('\n');
    }
    let whole = format!(
        "{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{list}ork COMMAND --help says more about one.\n\n\
         Options:\n{{options}}{{after-help}}"
    );
    command.help_template(whole)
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
    let parsed = command().try_get_matches_from(&args);
    let cli = match parsed.and_then(|matches| Cli::from_arg_matches(&matches)) {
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
    let handler = dispatch(&ctx, command);
    complete(&ctx, handler).await
}

/// A command's handler, boxed.
type Handler<'a> =
    std::pin::Pin<Box<dyn Future<Output = anyhow::Result<CommandResult>> + Send + 'a>>;

/// The command's future, made on the heap by a plain function. A debug build lays the arms of a
/// `match` out side by side, each with its future: done inside `run`, they'd all sit in its state
/// machine for the whole command, and a big one (`ork eval`, `ork mcp`) overflowed a thread's
/// stack. Here the frame is gone before anything is awaited.
#[inline(never)]
fn dispatch(ctx: &CliContext, command: Commands) -> Handler<'_> {
    match command {
        Commands::Init(args) => Box::pin(commands::init::run(ctx, args)),
        Commands::Doctor(args) => Box::pin(commands::doctor::run(ctx, args)),
        Commands::Key(args) => Box::pin(commands::key::run(ctx, args)),
        Commands::Models(args) => Box::pin(commands::models::run(ctx, args)),
        Commands::Ask(args) => Box::pin(commands::ask::run(ctx, args)),
        Commands::Run(args) => Box::pin(commands::run::run(ctx, args)),
        Commands::Jobs => Box::pin(commands::jobs::jobs(ctx)),
        Commands::Stats(args) => Box::pin(commands::stats::run(ctx, args)),
        Commands::Status(args) => Box::pin(commands::jobs::status(ctx, args)),
        Commands::Watch(args) => Box::pin(commands::follow::watch(ctx, args)),
        Commands::Wait(args) => Box::pin(commands::follow::wait(ctx, args)),
        Commands::Diff(args) => Box::pin(commands::jobs::diff(ctx, args)),
        Commands::Logs(args) => Box::pin(commands::jobs::logs(ctx, args)),
        Commands::Apply(args) => Box::pin(commands::jobs::apply(ctx, args)),
        Commands::Discard(args) => Box::pin(commands::jobs::discard(ctx, args)),
        Commands::Cancel(args) => Box::pin(commands::jobs::cancel(ctx, args)),
        Commands::Move(args) => Box::pin(commands::job_move::run(ctx, args)),
        Commands::Drain(args) => Box::pin(commands::drain::run(ctx, args)),
        Commands::Recheck(args) => Box::pin(commands::jobs::recheck(ctx, args)),
        Commands::Answer(args) => Box::pin(commands::jobs::answer(ctx, args)),
        Commands::Verify(args) => Box::pin(commands::verify::run(ctx, args)),
        Commands::Review(args) => Box::pin(commands::review::run(ctx, args)),
        Commands::Refresh(args) => Box::pin(commands::jobs::refresh(ctx, args)),
        Commands::Eval(args) => Box::pin(commands::eval::run(ctx, args)),
        Commands::Route(args) => Box::pin(commands::route::run(ctx, args)),
        Commands::Guide => Box::pin(commands::guide::run(ctx)),
        Commands::Skill(args) => Box::pin(commands::skill::run(ctx, args)),
        Commands::Plan(args) => Box::pin(commands::plan::run(ctx, args)),
        Commands::Tui => Box::pin(commands::tui::run(ctx)),
        Commands::Serve(args) => Box::pin(commands::serve::run(ctx, args)),
        Commands::Mcp => Box::pin(commands::mcp::run(ctx)),
        Commands::Update(args) => Box::pin(commands::update::run(ctx, args)),
        Commands::License => Box::pin(commands::license::run(ctx)),
        Commands::Work(args) => Box::pin(commands::work::run(ctx, args)),
        Commands::PlanWork(args) => Box::pin(commands::plan::work(ctx, args)),
    }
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
