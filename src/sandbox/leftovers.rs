//! Nothing outlives a command in the native sandbox (v1.0 T10).
//!
//! What a command leaves running stays as confined as it was. ork isn't confined, and works in the same folder: it reads a
//! file for the model, writes one, commits. A process that's still there could put a link where the file was, at just that
//! moment, and ork would read a key of yours for the model, or write into your `.bashrc`. (Found by a model that knew nothing of
//! ork, in the safety review.) So when a command is over, so is all that it started.
//!
//! Killing its process group isn't enough: `setsid` leaves it. So `ork __sandbox` doesn't become the program any more. It stays
//! beside it, unconfined, as its supervisor:
//!
//! - **Linux:** it's a *subreaper*. When a process ends, those it started get a new parent, usually the system's first process; below
//!   a subreaper it's that one. So whatever is left becomes the supervisor's own child, however it was started, and is
//!   killed until there's none.
//! - **macOS** has nothing like it. There every command's profile has a mark, a service by a name that only this profile allows. The
//!   system says of any process whether its profile allows something, so the ones with this mark are this command's ([`marks`]).
//! - **ork holds the other end of its stdin** (`--held`). When that closes, everything is ended: the time was up, the job was cancelled,
//!   or ork itself was killed.
//! - **Windows** needs none of it: a job object is over when all in it is ([`crate::process::runner`]).

use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Runs `command`, which confines itself, to its end and ends what it leaves. Its exit code; 128 and the signal's number for one
/// that was killed, as shells do.
pub fn supervise(mut command: Command, held: bool, mark: &str) -> ExitCode {
    command.stdin(Stdio::null());
    // A group of its own: `kill 0` in a script means its group, and that shouldn't be this process too.
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    match watch(command, held, mark) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            eprintln!("ork __sandbox: {err:#}");
            ExitCode::from(125)
        }
    }
}

/// Once ork has closed its end of stdin: `stop` is set, and `end` runs.
fn when_let_go(held: bool, stop: &Arc<AtomicBool>, end: impl Fn() + Send + 'static) {
    if !held {
        return;
    }
    let stop = stop.clone();
    std::thread::spawn(move || {
        // Nothing is ever written there: it ends when ork closes it, or is gone.
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        stop.store(true, Ordering::SeqCst);
        end();
    });
}

#[cfg(target_os = "linux")]
fn watch(mut command: Command, held: bool, _mark: &str) -> anyhow::Result<i32> {
    use anyhow::Context;
    use rustix::io::Errno;
    use rustix::process::{WaitOptions, getpid, set_child_subreaper, wait};

    set_child_subreaper(Some(getpid())).context("becoming the parent of what's left running")?;
    let child = command.spawn().context("starting the command")?;
    let child = i32::try_from(child.id()).context("the command's process id")?;
    let stop = Arc::new(AtomicBool::new(false));
    when_let_go(held, &stop, || end_children(true));
    let (mut code, mut looked) = (None, false);
    // Every child, the ones that only became ours too: a process that has ended stays until its parent asks for it.
    loop {
        match wait(WaitOptions::empty()) {
            Ok(Some((pid, status))) if pid.as_raw_pid() == child => {
                let signal = status.terminating_signal().map(|signal| 128 + signal);
                code = Some(status.exit_status().or(signal).unwrap_or(1));
            }
            Ok(_) | Err(Errno::INTR) => {}
            // No child is left.
            Err(_) => return Ok(code.unwrap_or(1)),
        }
        // The children of one that has ended are ours by now. Each that's killed brings its own, until there's none.
        if code.is_some() || stop.load(Ordering::SeqCst) {
            end_children(looked);
            looked = true;
        }
    }
}

/// Kills this process's children and theirs, each with its group: the kernel lets no process of a group be born while that's
/// killed, so one that forks and ends all the time ends too. With `chase` it also goes after one that leaves its group each time as well: by the time a
/// list of all processes is read, that one is another. But the system says which number it gave out last.
#[cfg(target_os = "linux")]
fn end_children(chase: bool) {
    use rustix::process::{Pid, Signal, getpgrp, getpid, kill_process, kill_process_group};
    let mut ours = vec![getpid().as_raw_pid()];
    let own_group = getpgrp();
    let mut look_at = |pid: i32| {
        // `<pid> (<name>) <state> <parent> <group> …`: the name may have anything in it.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        let after = stat.rsplit(')').next().unwrap_or_default();
        let parent = after.split_whitespace().nth(1);
        if parent
            .and_then(|parent| parent.parse().ok())
            .is_some_and(|parent| ours.contains(&parent))
            && let Some(child) = Pid::from_raw(pid)
        {
            // Only what a command started can be in a group that something of it made.
            let group = after.split_whitespace().nth(2);
            let group = group.and_then(|group| Pid::from_raw(group.parse().ok()?));
            if let Some(group) = group.filter(|&group| group != own_group) {
                let _ = kill_process_group(group, Signal::KILL);
            }
            let _ = kill_process(child, Signal::KILL);
            ours.push(pid);
        }
    };
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    for pid in all.filter_map(|entry| entry.file_name().to_str()?.parse().ok()) {
        look_at(pid);
    }
    for _ in 0..if chase { 500 } else { 0 } {
        // `0.20 0.18 0.12 1/80 11206`: the last one.
        let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
        let Some(newest) = load
            .split_whitespace()
            .last()
            .and_then(|pid| pid.parse::<i32>().ok())
        else {
            return;
        };
        (newest - 1..=newest + 1).for_each(&mut look_at);
    }
}

#[cfg(target_os = "macos")]
fn watch(mut command: Command, held: bool, mark: &str) -> anyhow::Result<i32> {
    use anyhow::Context;
    use std::os::unix::process::ExitStatusExt;

    let mut child = command.spawn().context("starting the command")?;
    let stop = Arc::new(AtomicBool::new(false));
    let of_this = mark.to_string();
    let first = i32::try_from(child.id()).ok();
    when_let_go(held, &stop, move || {
        // It has its mark only once the sandbox is on.
        if let Some(pid) = first.and_then(rustix::process::Pid::from_raw) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
        super::marks::end(&of_this);
    });
    let status = child.wait().context("waiting for the command")?;
    // Until none is left: one may be starting another while it's killed. ork doesn't wait for ever.
    while super::marks::end(mark) > 0 {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let signal = status.signal().map(|signal| 128 + signal);
    Ok(status.code().or(signal).unwrap_or(1))
}
