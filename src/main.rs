use std::process::ExitCode;

use orkestr8r::cli::{self, CliIo};
use orkestr8r::env::Env;
use tokio_util::sync::CancellationToken;

/// The stack ork runs on, on every OS. An async fn's future holds the state of each of its await
/// points, and a debug build lays the branches of a big `match` out side by side: Windows gives
/// the main thread only 1 MiB, which a background worker overflowed (Linux gives 8 MiB).
const STACK: usize = 8 * 1024 * 1024;

fn main() -> ExitCode {
    // The sandbox's helper (v0.5) restricts this process and becomes the job's command: before
    // the async runtime starts its threads, so the whole process is the one thread it restricts.
    let mut args = std::env::args();
    if args.nth(1).as_deref() == Some("__sandbox") {
        return orkestr8r::sandbox::helper_main(args.collect());
    }
    // What the last `ork update` moved aside on Windows, once nothing holds it.
    orkestr8r::cli::commands::update::clean_old();
    let ork = std::thread::Builder::new()
        .name("ork".into())
        .stack_size(STACK)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(STACK)
                .build()
                .expect("the async runtime starts")
                .block_on(run())
        })
        .expect("the main thread starts");
    ork.join().unwrap_or(ExitCode::from(1))
}

async fn run() -> ExitCode {
    // Ctrl+C cancels the token; everything long-running watches it and winds down.
    let cancel = CancellationToken::new();
    let on_ctrl_c = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            on_ctrl_c.cancel();
        }
    });
    // On Unix, `kill` (SIGTERM) too: a background worker then ends its job as `cancelled`.
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let on_term = cancel.clone();
        tokio::spawn(async move {
            if let Ok(mut term) = signal(SignalKind::terminate()) {
                term.recv().await;
                on_term.cancel();
            }
        });
    }

    let args = std::env::args().collect();
    let cwd = std::env::current_dir().unwrap_or_else(|_| ".".into());
    let code = cli::run(args, CliIo::stdio(), cwd, Env::from_process(), cancel).await;
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
