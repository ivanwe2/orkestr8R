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
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, bail};
use windows_sys::Win32::Foundation::{GetLastError, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
    PROG_INVOKE_SETTING, ProgressInvokeOnError, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW, TREE_SEC_INFO_RESET, TreeSetNamedSecurityInfoW,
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
/// Medium, for one file: no write up and no read up.
const SECRET_LABEL: &str = "S:(ML;;NWNR;;;ME)";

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

/// Labels the file `path` so that no low process may read it, nor write it: the API keys that ork keeps.
/// (The usual label only stops writing: a low process reads any other file of yours.)
pub fn label_secret(path: &Path) -> anyhow::Result<()> {
    label(path, SECRET_LABEL, false)
}

/// The tree reset's callback, called for an object it failed on: keeps the error in `args`, so
/// the reset can't skip a file silently.
unsafe extern "system" fn on_error(
    _name: windows_sys::core::PCWSTR,
    status: u32,
    _invoke: *mut PROG_INVOKE_SETTING,
    args: *const core::ffi::c_void,
    _set: windows_sys::core::BOOL,
) {
    if status != 0 {
        // SAFETY: `args` is the AtomicU32 `label` passes, alive for the whole call.
        unsafe { (*(args as *const AtomicU32)).store(status, Ordering::SeqCst) };
    }
}

/// `ERROR_ACCESS_DENIED`.
const ACCESS_DENIED: u32 = 5;

fn label(path: &Path, sddl: &str, reset: bool) -> anyhow::Result<()> {
    match set_label(path, sddl, reset) {
        Ok(()) => Ok(()),
        // Setting a label takes WRITE_OWNER, which a drive's usual permissions don't give (`D:\`
        // gives users Modify, found dogfooding). The owner (you: ork made the folder) may always
        // change the permissions, so it gives itself full control, then labels.
        Err((ACCESS_DENIED, _)) => {
            grant_owner(path)?;
            set_label(path, sddl, reset).map_err(|(_, err)| err)
        }
        Err((_, err)) => Err(err),
    }
}

/// Gives the owner of `path` full control, inherited by everything in it (the well-known OWNER
/// RIGHTS, `S-1-3-4`), with the system's `icacls`.
fn grant_owner(path: &Path) -> anyhow::Result<()> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let icacls = Path::new(&root).join("System32").join("icacls.exe");
    let out = std::process::Command::new(&icacls)
        .arg(path)
        .args(["/grant", "*S-1-3-4:(OI)(CI)F", "/Q"])
        .output()
        .with_context(|| format!("starting {}", icacls.display()))?;
    if !out.status.success() {
        bail!(
            "giving the owner of {} the right to label it: {}",
            path.display(),
            String::from_utf8_lossy(&out.stdout).trim()
        );
    }
    Ok(())
}

/// One try at the label; an error says the Windows error code.
fn set_label(path: &Path, sddl: &str, reset: bool) -> Result<(), (u32, anyhow::Error)> {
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
        let code = unsafe { GetLastError() };
        return Err((
            code,
            anyhow::anyhow!("making the label {sddl}: error {code}"),
        ));
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut sacl: *mut ACL = null_mut();
    // SAFETY: `sd` is the valid descriptor made above; `sacl` points into it.
    let got = unsafe { GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted) };
    let result = if got == 0 {
        let code = unsafe { GetLastError() };
        Err((
            code,
            anyhow::anyhow!("reading the label {sddl}: error {code}"),
        ))
    } else {
        let name = wide(&path.display().to_string());
        let failed = AtomicU32::new(0);
        // SAFETY: a valid NUL-terminated path and the SACL from the live descriptor; the callback
        // only writes `failed`, which outlives the call.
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
                    Some(on_error),
                    ProgressInvokeOnError,
                    &failed as *const AtomicU32 as *const core::ffi::c_void,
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
        let one = failed.load(Ordering::SeqCst);
        if err == 0 && one != 0 {
            Err((
                one,
                anyhow::anyhow!(
                    "labeling {} for the sandbox ({sddl}): a file in it failed with error {one}",
                    path.display()
                ),
            ))
        } else if err == 0 {
            Ok(())
        } else {
            Err((
                err,
                anyhow::anyhow!(
                    "labeling {} for the sandbox ({sddl}): error {err}",
                    path.display()
                ),
            ))
        }
    };
    unsafe { LocalFree(sd as _) };
    result
}
