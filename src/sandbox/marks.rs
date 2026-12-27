//! Which processes on a Mac run in a command's sandbox ([`super::leftovers`]).
//!
//! macOS has no way to find what a process started once it has left the group. But the kernel keeps each process's profile, and
//! `sandbox_check` says whether that allows something. Every command's profile allows one service by a name made for it
//! ([`allowing`]), which doesn't exist, and refuses the same name with [`NOT`] after it, as it does everything it doesn't list.
//! A process of which both are true has this profile: one without a sandbox is allowed both, another app's profile refuses the first or
//! allows the second. Nothing in a sandbox can change its profile.
//!
//! The function isn't in Apple's documentation, but in the system since 10.5, and browsers use it. It's looked up when it's needed. If
//! it's ever gone, a command's process group is killed as before, and `ork doctor` says what isn't enforced.
//!
//! This is the third place where ork uses `unsafe` (docs/decisions.md): one call with no Rust wrapper, on numbers and texts of its own.
#![allow(unsafe_code)]

use std::ffi::{CString, c_char, c_int, c_void};

/// The other name is this one with an ending.
const NOT: &str = ".not";
/// A service by its name in the whole system, and don't write into the system's log that it was asked.
const GLOBAL_NAME: c_int = 2 | 0x4000_0000;

type Check = unsafe extern "C" fn(c_int, *const c_char, c_int, ...) -> c_int;

fn sandbox_check() -> Option<Check> {
    // SAFETY: a text that ends in a NUL, looked up among what's loaded.
    let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check".as_ptr()) };
    // SAFETY: that's the function's form, as the headers of WebKit and Chromium declare it.
    (!found.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, Check>(found) })
}

/// Whether this system can say it.
pub fn there() -> bool {
    sandbox_check().is_some()
}

/// The profile's line for `mark`.
pub fn allowing(mark: &str) -> String {
    format!("(allow mach-lookup (global-name \"{mark}\"))\n")
}

/// Kills every process whose profile has `mark`, and says how many there were.
pub fn end(mark: &str) -> usize {
    let (Some(check), Ok(name), Ok(not)) = (
        sandbox_check(),
        CString::new(mark),
        CString::new(format!("{mark}{NOT}")),
    ) else {
        return 0;
    };
    let allows = |pid: c_int, name: &CString| {
        // SAFETY: both texts live through the call, and it only reads them.
        unsafe { check(pid, c"mach-lookup".as_ptr(), GLOBAL_NAME, name.as_ptr()) == 0 }
    };
    let ours = everyone()
        .into_iter()
        .filter(|&pid| pid > 1 && allows(pid, &name) && !allows(pid, &not));
    ours.map(|pid| {
        // SAFETY: a signal to a process of the same user; one that's gone meanwhile is an error, no harm.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    })
    .count()
}

/// The numbers of all processes.
fn everyone() -> Vec<c_int> {
    // SAFETY: with no buffer it says how many there are.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    // More may start until it's asked again.
    let mut pids: Vec<c_int> = vec![0; usize::try_from(count).unwrap_or(0) + 256];
    let size = std::mem::size_of_val(pids.as_slice());
    let size = c_int::try_from(size).unwrap_or(c_int::MAX);
    // SAFETY: the buffer is as long as it's told.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(usize::try_from(count).unwrap_or(0));
    pids
}
