//! Windows only: keeping this process's stdin, stdout and stderr out of the background worker.
//!
//! Rust's std starts every child with `bInheritHandles = TRUE` (turning that off,
//! `inherit_handles`, is unstable: rust#146407), so a child inherits *every* inheritable handle of
//! its parent, not just the ones it's given. `ork run --detach`'s stdout is usually a pipe an
//! agent's shell tool reads until it closes; the worker would hold its end open for the whole job,
//! and the tool would wait for the job (14 s for a 13 s job, measured on Windows 11). Clearing the
//! inherit flag on our own three std handles before the spawn stops that. We still write to them;
//! only children don't get them.
//!
//! This is the one place ork uses `unsafe` (decided 2026-11-28, docs/decisions.md): two Win32
//! calls with no Rust wrapper, on handles the process owns for its whole life.
#![allow(unsafe_code)]

use windows_sys::Win32::Foundation::{
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};

/// Makes this process's std handles non-inheritable. Errors are ignored: at worst a shell tool
/// waits for the job, as before.
pub fn keep_std_handles() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle only reads this process's handle table. It returns null when there
        // is no such handle and INVALID_HANDLE_VALUE on failure; both are skipped below.
        let handle = unsafe { GetStdHandle(which) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: `handle` is one of this process's own std handles, open for the life of the
        // process; SetHandleInformation changes only its inherit flag (mask and flags are
        // HANDLE_FLAG_INHERIT and 0). It doesn't close or replace the handle.
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}
