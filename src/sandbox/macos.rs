//! The native sandbox on macOS (v0.9.7, #143): Seatbelt, through `/usr/bin/sandbox-exec`.
//!
//! - **Seatbelt** is part of the kernel and what every App Store app runs in. A profile, a small program in a
//!   Lisp, says what a process may do; the kernel asks it at every file, socket and service, for the process and
//!   everything it starts. `sandbox-exec` applies one and becomes the program.
//! - **Apple calls the command deprecated** and has no other way to do this for a program that isn't an app. Claude
//!   Code, Codex and Chrome go by it. If it's ever gone, no job starts and the error says why.
//! - **Everything is refused but what's listed**, and among the rules that match, the last one counts. So the order
//!   below matters: what may be read, then what's private, then the job's own folders again.
//! - **Reading is the other way round than on Linux.** Toolchains are in too many places here (Xcode, frameworks,
//!   Homebrew) to list, so all can be read but what's private: home folders, other volumes, temp folders, your
//!   checkout ([`HIDDEN`] and the policy's `hide`). What the policy lets a job read is let back in.
//! - **What no rule stops:** the system says how any program of the same user was started, its variables included
//!   (`kern.procargs2`). Tried on macOS 26 with nine profiles, one of them a short list without it. So a key in a variable can
//!   be read; the one that `ork key set` keeps can't. `ork doctor` says so.
//! - **The services** a process may talk to are a short list. Not on it, on purpose: the keychain's (agents keep their
//!   logins there), the ones that open apps or send them events (they'd run outside), and the clipboard.
//!
//! The list of services goes by the public profiles of Codex (openai/codex, `codex-rs/sandboxing`) and Claude Code
//! (anthropic-experimental/sandbox-runtime).

use std::path::Path;

use super::Policy;

pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Private wherever they are: home folders, other volumes (backups), everyone's temp folders and what lies there
/// (the SSH agent's socket), and the same through the volume the system is put together from.
const HIDDEN: [&str; 6] = [
    "/Users",
    "/Volumes",
    "/private/tmp",
    "/private/var/folders",
    "/Library/Keychains",
    "/System/Volumes/Data",
];

/// What a program needs to start and to look around, whatever it is.
const BASE: &str = r#"(version 1)
(deny default)
; Processes: the program's own children, which inherit all of this.
(allow process-exec process-fork)
(allow signal (target same-sandbox))
(allow process-info* (target same-sandbox))
(allow sysctl-read)
(allow sysctl-write (sysctl-name "kern.grade_cputype")) ; how Java asks what processor this is
(allow iokit-open (iokit-registry-entry-class "RootDomainUserClient"))
(allow iokit-get-properties)
; Python's multiprocessing, and shared memory between a program and its children.
(allow ipc-posix-sem ipc-posix-shm)
; Users and groups by name, the temp folder's name, the log, power.
(allow mach-lookup
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.opendirectoryd.membership")
  (global-name "com.apple.bsd.dirhelper")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.logd")
  (global-name "com.apple.system.notification_center")
  (global-name "com.apple.PowerManagement.control"))
; Terminals it makes itself (a test of a command-line tool), not yours.
(allow pseudo-tty)
(allow file-read* file-write* file-ioctl (literal "/dev/ptmx"))
(allow file-read* file-write* file-ioctl
  (require-all (regex #"^/dev/ttys[0-9]+$") (extension "com.apple.sandbox.pty")))
"#;

/// Everyday devices, after the rules on reading.
const DEVICES: &str = r#"(allow file-write-data file-ioctl
  (literal "/dev/null") (literal "/dev/zero") (literal "/dev/dtracehelper"))
(allow file-ioctl (literal "/dev/random") (literal "/dev/urandom"))
(allow file-read-data file-write-data (subpath "/dev/fd"))
"#;

/// The network, when it's on: to and from addresses. No Unix sockets but the one names are looked up through:
/// Docker's is the whole machine, the SSH agent's your logins.
const NETWORK: &str = r#"(allow network-outbound (remote ip "*:*"))
(allow network-inbound network-bind (local ip "*:*"))
(allow network-outbound (literal "/private/var/run/mDNSResponder"))
(allow system-socket (require-all (socket-domain AF_SYSTEM) (socket-protocol 2)))
(allow mach-lookup
  (global-name "com.apple.SystemConfiguration.configd")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.networkd")
  (global-name "com.apple.ocspd")
  (global-name "com.apple.trustd")
  (global-name "com.apple.trustd.agent"))
"#;

/// The profile for `policy`. Its paths are as the kernel sees them, with links resolved (`/private/tmp`).
pub fn profile(policy: &Policy) -> String {
    let mut out = BASE.to_string();
    let folders = |out: &mut String, rule: &str, paths: &mut dyn Iterator<Item = &Path>| {
        let filters: Vec<String> = paths
            .map(|path| format!("  (subpath {})", quoted(path)))
            .collect();
        // With no filter a rule holds for everything.
        if !filters.is_empty() {
            out.push_str(&format!("({rule}\n{})\n", filters.join("\n")));
        }
    };
    out.push_str("(allow file-read*)\n");
    let hidden = HIDDEN.iter().map(Path::new);
    let mut hidden = hidden.chain(policy.hide.iter().map(|p| p.as_path()));
    folders(&mut out, "deny file-read*", &mut hidden);
    let ours = || {
        let ours = policy.read.iter().chain(&policy.write);
        ours.map(|p| p.as_path())
    };
    folders(&mut out, "allow file-read*", &mut ours());
    for folder in &policy.list {
        let names = "allow file-read-data (require-all (vnode-type DIRECTORY)";
        out.push_str(&format!("({names} (subpath {})))\n", quoted(folder)));
    }
    // Whether something is there, and what it is: programs look at every folder on the way to theirs. Not what's in it.
    out.push_str("(allow file-read-metadata)\n");
    let mut write = policy.write.iter().map(|p| p.as_path());
    folders(&mut out, "allow file-write* file-ioctl", &mut write);
    // A right goes by the path, whatever is there. So the job can't take one of these folders away and put a link to a folder
    // of yours in its place.
    for folder in &policy.write {
        let folder = quoted(folder);
        out.push_str(&format!("(deny file-write-unlink (literal {folder}))\n"));
    }
    out.push_str(DEVICES);
    if policy.network {
        out.push_str(NETWORK);
    }
    out
}

/// A path as a string in a profile. One can't hold a NUL, and a line break or a quote in a folder's name mustn't end it.
fn quoted(path: &Path) -> String {
    let mut out = String::from("\"");
    for c in path.to_string_lossy().chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `policy` with what's there now. Its paths were resolved when the job began. One that leads somewhere else since then has
/// become a link, or is below one, and maybe the job made it: it gives no right. What's hidden stays so, by both names.
pub fn resolved(policy: &Policy) -> Policy {
    let real = |path: &std::path::PathBuf| dunce::canonicalize(path).ok();
    let same = |paths: &[std::path::PathBuf]| -> Vec<std::path::PathBuf> {
        let there = paths
            .iter()
            .filter(|path| real(path).as_ref() == Some(path));
        there.cloned().collect()
    };
    Policy {
        network: policy.network,
        read: same(&policy.read),
        write: same(&policy.write),
        list: same(&policy.list),
        hide: policy
            .hide
            .iter()
            .cloned()
            .chain(policy.hide.iter().filter_map(real))
            .collect(),
    }
}

/// The command that runs `program` in a sandbox with `profile`.
#[cfg(target_os = "macos")]
pub fn command(profile: &str, program: &[String]) -> std::process::Command {
    let mut command = std::process::Command::new(SANDBOX_EXEC);
    command.arg("-p").arg(profile).arg("--").args(program);
    command
}

/// Whether the profile holds here: a program that does nothing is run in it. The error is what the system said.
#[cfg(target_os = "macos")]
pub fn try_out(profile: &str) -> Result<(), String> {
    let nothing = ["/usr/bin/true".to_string()];
    match command(profile, &nothing).output() {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(match said.contains("sandbox_apply") {
                // macOS doesn't put a sandbox into another one.
                true => format!("{said} (is ork itself running in a sandbox?)"),
                false => format!("{said} ({})", out.status),
            })
        }
        Err(err) => Err(format!("{SANDBOX_EXEC}: {err}")),
    }
}
