//! A tiny program for the process tests (T07). Built only with `--features testtool`.
//!
//! - `sleep SECONDS`: wait, then exit 0
//! - `print LINES`: print `line 1` .. `line N`
//! - `exit CODE`: exit with CODE
//! - `env NAME`: print the variable's value (nothing when unset)
//! - `lock FILE SECONDS`: hold a lock on FILE that long (the queue tests kill it while it holds)
//! - `write PATH`, `read PATH`: write `x` to PATH, or read it; exit 1 when that fails
//! - `connect HOST:PORT`: open a TCP connection (2 s at most); exit 1 when that fails
//! - `connect-unix PATH`: connect to a Unix socket (Unix); `socketpair X`, `dgram-pair X`: make a
//!   connected stream (or datagram) pair
//! - `pipe-child X`: start itself with piped output (`print 1`) and read it; exit 1 when that fails
//! - `session-is SID`: exit 0 when this process's session id is SID (Linux, from /proc)
//! - `not COMMAND …`: run one of the above and turn its exit around (the sandbox tests' checks
//!   prove a denial by passing)
//! - `fail FILE`: print the file and exit 1
//! - `compile FILE`: like a compiler, for a file that mustn't have `<=` in it
//! - `linger FILE`: leave a process behind, in a group of its own, that writes `x` to FILE a second later (`late FILE`)
//! - `--version`: print `ork 99.0.0` (the update tests' fake release)

use std::process::ExitCode;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--version"] {
        println!("ork 99.0.0");
        return ExitCode::SUCCESS;
    }
    if let Some((first, rest)) = args.split_first()
        && first == "not"
    {
        return match probe(rest) {
            Some(true) => ExitCode::from(1),
            Some(false) => ExitCode::SUCCESS,
            None => ExitCode::from(2),
        };
    }
    if let Some(ok) = probe(&args) {
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        };
    }
    if let [command, file, seconds] = args.as_slice()
        && command == "lock"
    {
        let file = std::fs::File::create(file).expect("creating the file");
        file.lock().expect("locking it");
        println!("locked");
        std::thread::sleep(Duration::from_secs_f64(seconds.parse().unwrap_or(0.0)));
        return ExitCode::SUCCESS;
    }
    let [command, value] = args.as_slice() else {
        eprintln!("usage: ork-testtool sleep SECONDS | print LINES | exit CODE | env NAME");
        return ExitCode::from(2);
    };

    if command == "compile" {
        let text = std::fs::read_to_string(value).unwrap_or_default();
        if text.contains("<=") {
            println!("{value}:2:9: error: no operator <=");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    if command == "fail" {
        match std::fs::read_to_string(value) {
            Ok(text) => print!("{text}"),
            Err(err) => eprintln!("fail {value}: {err}"),
        }
        return ExitCode::from(1);
    }

    match command.as_str() {
        "sleep" => {
            std::thread::sleep(Duration::from_secs_f64(value.parse().unwrap_or(0.0)));
            ExitCode::SUCCESS
        }
        "print" => {
            for i in 1..=value.parse::<u32>().unwrap_or(0) {
                println!("line {i}");
            }
            ExitCode::SUCCESS
        }
        "exit" => ExitCode::from(value.parse::<u8>().unwrap_or(1)),
        "linger" => {
            let exe = std::env::current_exe().expect("this program");
            let mut child = std::process::Command::new(exe);
            child.args(["late", value]);
            let nothing = std::process::Stdio::null;
            child.stdin(nothing()).stdout(nothing()).stderr(nothing());
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut child, 0);
            // Nobody waits for it: that's what it's for.
            #[allow(clippy::zombie_processes)]
            child.spawn().expect("starting it");
            ExitCode::SUCCESS
        }
        "late" => {
            std::thread::sleep(Duration::from_secs(1));
            std::fs::write(value, "x").expect("writing the file");
            ExitCode::SUCCESS
        }
        "env" => {
            print!("{}", std::env::var(value).unwrap_or_default());
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("unknown command: {command}");
            ExitCode::from(2)
        }
    }
}

/// `write`, `read` and `connect`: `Some(true)` when it worked, `None` for another command.
fn probe(args: &[String]) -> Option<bool> {
    let [command, value] = args else {
        return None;
    };
    let result = match command.as_str() {
        "write" => std::fs::write(value, "x").map(|_| ()),
        "read" => std::fs::read(value).map(|_| ()),
        // A check that fails once: the first run makes the file.
        "second-time" => match std::fs::exists(value) {
            Ok(true) => Ok(()),
            _ => std::fs::write(value, "x").and(Err(std::io::Error::other("the first time"))),
        },
        #[cfg(unix)]
        "connect-unix" => std::os::unix::net::UnixStream::connect(value).map(|_| ()),
        #[cfg(unix)]
        "socketpair" => std::os::unix::net::UnixStream::pair().map(|_| ()),
        #[cfg(unix)]
        "dgram-pair" => std::os::unix::net::UnixDatagram::pair().map(|_| ()),
        "pipe-child" => std::env::current_exe().and_then(|exe| {
            let out = std::process::Command::new(exe)
                .args(["print", "1"])
                .stdout(std::process::Stdio::piped())
                .output()?;
            if String::from_utf8_lossy(&out.stdout).contains("line 1") {
                Ok(())
            } else {
                Err(std::io::Error::other("the child's output didn't arrive"))
            }
        }),
        "session-is" => match session_id() {
            Some(sid) if sid == *value => Ok(()),
            Some(sid) => Err(std::io::Error::other(format!("session {sid}"))),
            None => Err(std::io::Error::other("no /proc/self/stat")),
        },
        "connect" => value
            .parse::<std::net::SocketAddr>()
            .map_err(std::io::Error::other)
            .and_then(|addr| {
                std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map(|_| ())
            }),
        _ => return None,
    };
    if let Err(err) = &result {
        eprintln!("{command} {value}: {err}");
    }
    Some(result.is_ok())
}

/// This process's session id: the 6th field of `/proc/self/stat` (after the command in parentheses).
pub fn session_id() -> Option<String> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let after = &stat[stat.rfind(')')? + 1..];
    after.split_whitespace().nth(3).map(str::to_string)
}
