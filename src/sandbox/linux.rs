//! The native sandbox on Linux: Landlock for files, seccomp for the network.
//!
//! - **Landlock** (in the kernel since 5.13, no privileges needed): this process declares which
//!   folder trees it may read and which it may write, then locks itself in. Every program it
//!   starts inherits the rules, and nothing can widen them again. Each kernel version added
//!   rights (truncate in 6.2, network rules in 6.7, ...); the crate asks for what this kernel
//!   knows and says what it couldn't (`BestEffort`), which ork reports as `missing`.
//! - **seccomp**: a small filter program the kernel runs on every system call this process (and
//!   its children) makes. Ours answers `EACCES` to `socket` for any but internet and netlink ones, and for all
//!   when the network is off, and to `io_uring_setup` (io_uring opens sockets without the
//!   `socket` call). Landlock doesn't cover connecting to a Unix socket on today's kernels, and the
//!   Docker socket, the SSH agent and D-Bus are Unix sockets: Docker's is root on the machine.
//!   `socketpair` stays allowed: it makes a connected pair inside the process, which node and
//!   Python use to talk to their children. With the network off that's every kernel, localhost
//!   included. It also refuses the `TIOCSTI` and `TIOCLINUX` ioctls, which push keystrokes into a
//!   terminal (as bubblewrap and Flatpak do); the commands have no terminal anyway (the runner
//!   starts them in their own session).
//! - Both are system calls the process makes on itself, so no `unsafe` here: the `landlock` and
//!   `seccompiler` crates wrap them, and `no_new_privs` (needed by both) comes with Landlock's.

use std::collections::BTreeMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, LandlockStatus,
    PathBeneath, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetError, RulesetStatus, Scope,
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, TargetArch,
};

use super::{Policy, Probe};

/// The newest Landlock rights ork asks for; an older kernel gets what it has.
const ASKED: ABI = ABI::V6;

/// Restricts this process (and what it starts) to `policy`, and says what was enforced.
pub fn enforce(policy: &Policy) -> anyhow::Result<Probe> {
    let all = AccessFs::from_all(ASKED);
    let read = AccessFs::from_read(ASKED);
    let mut ruleset = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(all)?
        // Signals and abstract Unix sockets stay inside the sandbox (Linux 6.12).
        .scope(Scope::from_all(ASKED))?;
    if !policy.network {
        // TCP connect and bind, where the kernel has network rules (6.7); seccomp covers the rest.
        ruleset = ruleset.handle_access(AccessNet::from_all(ASKED))?;
    }
    let status = ruleset
        .create()?
        .add_rules(rules(&policy.read, read))?
        .add_rules(rules(&policy.list, AccessFs::ReadDir.into()))?
        .add_rules(rules(&policy.write, all))?
        .restrict_self()
        .context("applying Landlock")?;
    deny_sockets(policy.network)?;

    let abi = match status.landlock {
        LandlockStatus::Available { effective_abi, .. } => effective_abi as u32,
        _ => 0,
    };
    let enforced = match status.ruleset {
        RulesetStatus::NotEnforced => return Ok(none()),
        _ => abi,
    };
    let missing = missing(enforced);
    Ok(Probe {
        enforced: if missing.is_empty() {
            "full"
        } else {
            "partial"
        }
        .to_string(),
        abi,
        missing,
        blocked: vec![],
    })
}

/// A rule for each of `paths` that's there. They were resolved when the job began: one that is a link now, or is below one, may
/// be the job's doing (where `sandbox.write` opens the folder above it), and gives no right.
fn rules(
    paths: &[PathBuf],
    access: BitFlags<AccessFs>,
) -> impl Iterator<Item = Result<PathBeneath<OwnedFd>, RulesetError>> {
    let folders = paths.iter().filter_map(|path| open(path));
    folders.map(move |(folder, is_dir)| {
        // What only a folder has (listing it, making files in it) isn't a right on a file.
        let access = match is_dir {
            true => access,
            false => access & AccessFs::from_file(ASKED),
        };
        Ok(PathBeneath::new(folder, access))
    })
}

/// `path`, with no link anywhere on the way, and whether it's a folder. The kernel does it in one step, so nothing can be put
/// in between.
fn open(path: &Path) -> Option<(OwnedFd, bool)> {
    use rustix::fs::{CWD, FileType, Mode, OFlags, ResolveFlags, fstat, openat, openat2};
    use rustix::io::Errno;
    let (only_to_name, no_links) = (OFlags::PATH | OFlags::CLOEXEC, ResolveFlags::NO_SYMLINKS);
    let folder = match openat2(CWD, path, only_to_name, Mode::empty(), no_links) {
        // An old container engine doesn't let a program ask that way: then the kernel says where it ended up.
        Err(Errno::NOSYS | Errno::PERM) => {
            let folder = openat(CWD, path, only_to_name, Mode::empty()).ok()?;
            let opened = format!("/proc/self/fd/{}", folder.as_raw_fd());
            (std::fs::read_link(opened).ok()? == path).then_some(folder)?
        }
        opened => opened.ok()?,
    };
    let is_dir = FileType::from_raw_mode(fstat(&folder).ok()?.st_mode) == FileType::Directory;
    Some((folder, is_dir))
}

fn none() -> Probe {
    Probe {
        enforced: "none".to_string(),
        abi: 0,
        missing: vec!["Landlock (it's off in this kernel)".to_string()],
        blocked: vec![],
    }
}

/// What a kernel with Landlock version `abi` can't enforce of what ork asks for.
pub fn missing(abi: u32) -> Vec<String> {
    let mut out = Vec::new();
    if abi < 2 {
        out.push("moving or linking files between folders (Linux 5.19; refused meanwhile)".into());
    }
    if abi < 3 {
        out.push("truncate (Linux 6.2)".into());
    }
    if abi < 5 {
        out.push("device ioctl (Linux 6.10)".into());
    }
    if abi < 6 {
        out.push("signal and abstract socket scoping (Linux 6.12)".into());
    }
    out
}

/// The seccomp filter: no socket but internet and netlink ones; none at all when the network is off; no io_uring; no
/// keystrokes pushed into a terminal.
fn deny_sockets(network: bool) -> anyhow::Result<()> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => TargetArch::x86_64,
        "aarch64" => TargetArch::aarch64,
        other => bail!("the native sandbox isn't supported on {other}"),
    };
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    // An empty list matches every call.
    let mut sockets = Vec::new();
    if network {
        // All that aren't one of these: the internet, and how a program asks which networks there are. A Unix socket is Docker's
        // or the SSH agent's, an `AF_VSOCK` one leads out of a virtual machine (from WSL to Windows), and nothing that builds or
        // tests a project needs the rest.
        let mut others = Vec::new();
        for family in [libc::AF_INET, libc::AF_INET6, libc::AF_NETLINK] {
            let (int, other) = (SeccompCmpArgLen::Dword, SeccompCmpOp::Ne);
            others.push(SeccompCondition::new(0, int, other, family as u64)?);
        }
        sockets.push(SeccompRule::new(others)?);
    }
    rules.insert(libc::SYS_socket, sockets);
    rules.insert(libc::SYS_io_uring_setup, vec![]);
    // Keystrokes pushed into a terminal would run in your shell once ork is done.
    let request = |code: u64| -> anyhow::Result<SeccompRule> {
        Ok(SeccompRule::new(vec![SeccompCondition::new(
            1,
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::Eq,
            code,
        )?])?)
    };
    // c_ulong, which is u64 on the 64-bit targets the filter is built for.
    #[allow(clippy::unnecessary_cast)]
    let (sti, linux) = (libc::TIOCSTI as u64, libc::TIOCLINUX as u64);
    rules.insert(libc::SYS_ioctl, vec![request(sti)?, request(linux)?]);
    // A datagram socket from `socketpair` can still send to a Unix socket by its path (journald,
    // syslog), and Linux makes a `SOCK_RAW` Unix pair a datagram one: so only stream and seqpacket
    // pairs, which node and Python use, stay. Every other type (the low 4 bits) is refused.
    let mut pair_types = Vec::new();
    for kind in 0..16u64 {
        if kind == libc::SOCK_STREAM as u64 || kind == libc::SOCK_SEQPACKET as u64 {
            continue;
        }
        pair_types.push(SeccompRule::new(vec![SeccompCondition::new(
            1,
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::MaskedEq(0xf),
            kind,
        )?])?);
    }
    rules.insert(libc::SYS_socketpair, pair_types);
    // A kernel for x86_64 may take the calls of its 32-bit variant x32 as well, by numbers of their own. The filter goes by
    // the number and lets one through that it doesn't know.
    #[cfg(target_arch = "x86_64")]
    for (call, in_x32) in [
        (libc::SYS_socket, 41),
        (libc::SYS_socketpair, 53),
        (libc::SYS_io_uring_setup, 425),
        (libc::SYS_ioctl, 514),
    ] {
        const X32: i64 = 0x4000_0000;
        let same = rules.get(&call).cloned().unwrap_or_default();
        rules.insert(X32 | in_x32, same);
    }
    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EACCES as u32),
        arch,
    )?;
    let program: BpfProgram = filter.try_into()?;
    seccompiler::apply_filter(&program).context("applying the network filter")?;
    Ok(())
}
