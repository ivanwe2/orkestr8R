//! The native sandbox on Windows: the low integrity level.
//!
//! Windows labels every process and every file with an integrity level: your programs and files
//! are *medium*. A process can't write to anything labeled higher than itself ("no write up"), so
//! a *low* process can't touch your files, the registry under `HKCU`, or other processes, but can
//! still read them and use the network. ork's helper lowers its own token to low and then starts
//! the command with `std::process::Command`, so the command and everything it starts are low; ork
//! labels the job's own folders low first (the worktree, its temp dir, its build cache), so those
//! stay writable.
//!
//! Why this and not the alternatives (tested 2026-12-09, docs/plan-v0.5.md):
//! - A write-restricted token breaks every child with piped output (named pipes grant write only to
//!   their creator's owner, and the restricted check fails): cargo, npm and test runners.
//! - AppContainer needs every toolchain folder granted read access by hand.
//! - A separate Windows user with firewall rules (Codex's) needs admin rights.
//! - Lowering our own token instead of starting the child with a new one
//!   (`CreateProcessAsUserW`) leaves the command line, `.cmd` files and the handles to Rust's std,
//!   which gets them right.
//!
//! The price: a folder labeled low is writable by any low-integrity process on the machine, so ork
//! labels only the job's folders (and your `sandbox.write`). Labeling a folder reaches the files
//! already in it but not through a junction (tested): a `worktree.link` to your `node_modules`
//! stays yours.
//!
//! This is the second place ork uses `unsafe` (after src/process/no_inherit.rs; docs/decisions.md):
//! Win32 calls with no Rust wrapper, each on objects this process owns.
#![allow(unsafe_code)]

use std::path::Path;
use std::ptr::null_mut;

use anyhow::bail;
use windows_sys::Win32::Foundation::{GetLastError, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
    ProgressInvokeNever, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    TREE_SEC_INFO_RESET, TreeSetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACL, GetSecurityDescriptorSacl, LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The low integrity level.
const LOW: &str = "S-1-16-4096";
/// `SE_GROUP_INTEGRITY`: the label's attribute in a token.
const GROUP_INTEGRITY: u32 = 0x20;
/// A low label that folders and files inside inherit, with "no write up".
const LOW_LABEL: &str = "S:(ML;OICI;NW;;;LW)";
/// The medium label, as files have by default: what a finished job's folders go back to.
const MEDIUM_LABEL: &str = "S:(ML;OICI;NW;;;ME)";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Lowers this process's own token to the low integrity level. Everything it starts afterwards
/// is low too. There's no way back up, which is the point.
pub fn lower_self() -> anyhow::Result<()> {
    let mut sid: PSID = null_mut();
    // SAFETY: a valid NUL-terminated string in, a SID LocalAlloc'd by Windows out (freed below).
    if unsafe { ConvertStringSidToSidW(wide(LOW).as_ptr(), &mut sid) } == 0 {
        bail!("making the low integrity SID: error {}", unsafe {
            GetLastError()
        });
    }
    let mut token: HANDLE = null_mut();
    // SAFETY: this process's own pseudo-handle; the token handle lives as long as the process.
    let opened = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_DEFAULT | TOKEN_QUERY,
            &mut token,
        )
    };
    if opened == 0 {
        let err = unsafe { GetLastError() };
        unsafe { LocalFree(sid as _) };
        bail!("opening this process's token: error {err}");
    }
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: sid,
            Attributes: GROUP_INTEGRITY,
        },
    };
    // SAFETY: `label` points at a SID that stays alive until after the call; the size covers the
    // struct (Windows reads the SID through its pointer).
    let set = unsafe {
        SetTokenInformation(
            token,
            TokenIntegrityLevel,
            &label as *const TOKEN_MANDATORY_LABEL as _,
            std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32,
        )
    };
    let err = unsafe { GetLastError() };
    unsafe { LocalFree(sid as _) };
    if set == 0 {
        bail!("lowering this process to the low integrity level: error {err}");
    }
    Ok(())
}

/// Labels `path` (a folder) low, for it and everything in it, now and later: a low process may
/// write there. Not through junctions inside it (tested).
pub fn label_low(path: &Path) -> anyhow::Result<()> {
    label(path, LOW_LABEL, false)
}

/// Labels `path` (a folder) medium again, for it and everything in it: no low process may write
/// there any more. A reset: a label a low process set on a file it made, explicit or protected
/// from inheritance, is replaced too. (Should the reset ever pass through a junction, it would set
/// medium, the default, there: less writable, never more.)
pub fn label_medium(path: &Path) -> anyhow::Result<()> {
    label(path, MEDIUM_LABEL, true)
}

fn label(path: &Path, sddl: &str, reset: bool) -> anyhow::Result<()> {
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: a valid NUL-terminated SDDL string; Windows LocalAlloc's the descriptor (freed below).
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(sddl).as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    };
    if converted == 0 {
        bail!("making the label {sddl}: error {}", unsafe {
            GetLastError()
        });
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut sacl: *mut ACL = null_mut();
    // SAFETY: `sd` is the valid descriptor made above; `sacl` points into it.
    let got = unsafe { GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted) };
    let result = if got == 0 {
        Err(anyhow::anyhow!(
            "reading the label {sddl}: error {}",
            unsafe { GetLastError() }
        ))
    } else {
        let name = wide(&path.display().to_string());
        // SAFETY: a valid NUL-terminated path and the SACL from the live descriptor; no progress
        // callback.
        let err = unsafe {
            if reset {
                TreeSetNamedSecurityInfoW(
                    name.as_ptr(),
                    SE_FILE_OBJECT,
                    LABEL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    sacl,
                    TREE_SEC_INFO_RESET,
                    None,
                    ProgressInvokeNever,
                    std::ptr::null(),
                )
            } else {
                SetNamedSecurityInfoW(
                    name.as_ptr() as *mut u16,
                    SE_FILE_OBJECT,
                    LABEL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    sacl,
                )
            }
        };
        if err == 0 {
            Ok(())
        } else {
            Err(anyhow::anyhow!(
                "labeling {} for the sandbox ({sddl}): error {err}",
                path.display()
            ))
        }
    };
    unsafe { LocalFree(sd as _) };
    result
}
