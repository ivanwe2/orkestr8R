//! Has a test of this project ever passed in a job's folder (v0.9.8, #289)? A job's folder has only what git tracks and
//! what ork borrows from your checkout. When something is missing there, every check fails, whatever the model writes, and
//! `ork init` used to end with "All set" all the same.
//!
//! - **What's known** is in `.ork/ready.json`: which check was tried there, how the job folders were made then
//!   ([`Way`]), and what came of it. A job whose check passes says so too, so a repo that's in use is never asked.
//! - **`ork init` and `ork doctor --try` find out.** So does the first job of a repo where nothing is known: it runs its
//!   checks, or the project's tests, on the code as it is, before it asks a model for anything ([`first_job`]).
//! - **Once.** A job that was stopped for it can be started again as it is, and then goes on: the tests may be red for a
//!   reason of their own, and that's for whoever gave the order to say.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{OrkConfig, SandboxMode};
use crate::orders::CheckResult;
use crate::sandbox::trial::is_test;

/// How a job's folder is made: what passed one way says nothing about another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Way(String);

impl Way {
    pub fn of(config: &OrkConfig) -> Self {
        let sandbox = &config.sandbox;
        let mut parts = serde_json::json!([config.worktree.link, config.worktree.setup]);
        // Its settings mean nothing while it's off.
        if sandbox.mode != SandboxMode::Off {
            parts = serde_json::json!([
                parts,
                sandbox.network,
                sandbox.read,
                sandbox.write,
                sandbox.image,
                sandbox.cache,
            ]);
        }
        let hash = Sha256::digest(parts.to_string());
        let hash: String = hash
            .iter()
            .take(4)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Self(format!("{}-{hash}", sandbox.mode.as_str()))
    }
}

/// One check, tried in a job's folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tried {
    pub check: String,
    pub way: Way,
    pub at: DateTime<Utc>,
    pub passed: bool,
    pub seconds: f64,
    /// The end of what it said, when it failed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    /// A job was stopped for it: the next one goes on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
}

impl Tried {
    pub fn new(config: &OrkConfig, result: &CheckResult) -> Self {
        let passed = result.exit == 0;
        Self {
            check: result.cmd.clone(),
            way: Way::of(config),
            at: Utc::now(),
            passed,
            seconds: result.seconds,
            said: if passed {
                String::new()
            } else {
                result.tail.clone()
            },
            stopped: false,
        }
    }
}

/// What's known about a repo, the way its jobs' folders are made now.
#[derive(Debug, Clone, PartialEq)]
pub enum Ready {
    /// A check has passed: the last one that did.
    Yes(Tried),
    /// None has, and this one failed.
    No(Tried),
    Unknown,
}

fn file(root: &Path) -> PathBuf {
    root.join(".ork").join("ready.json")
}

fn known(root: &Path) -> Vec<Tried> {
    std::fs::read_to_string(file(root))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// What's known about `root`.
pub fn state(root: &Path, config: &OrkConfig) -> Ready {
    let way = Way::of(config);
    let mut here = known(root);
    here.retain(|tried| tried.way == way);
    here.sort_by_key(|tried| (tried.passed, tried.at));
    match here.pop() {
        Some(tried) if tried.passed => Ready::Yes(tried),
        Some(tried) => Ready::No(tried),
        None => Ready::Unknown,
    }
}

/// Writes down what came of a check, instead of what was known of it that way.
pub fn note(root: &Path, tried: Tried) -> anyhow::Result<()> {
    let mut all = known(root);
    all.retain(|old| (&old.check, &old.way) != (&tried.check, &tried.way));
    all.push(tried);
    // The newest few: a repo has a handful of checks and one or two ways.
    all.sort_by_key(|tried| std::cmp::Reverse(tried.at));
    all.truncate(20);
    std::fs::create_dir_all(root.join(".ork"))?;
    let text = serde_json::to_string_pretty(&all)? + "\n";
    crate::jobs::write_atomic(&file(root), text.as_bytes())
}

/// A job's checks have run: when one passed and none was known to, that's written down.
pub fn note_job(root: &Path, config: &OrkConfig, results: &[CheckResult]) {
    let test = |result: &&CheckResult| result.exit == 0 && is_test(&result.cmd);
    let Some(passed) = results.iter().find(test) else {
        return;
    };
    if !matches!(state(root, config), Ready::Yes(_)) {
        // Only a note: the next job tries again.
        let _ = note(root, Tried::new(config, passed));
    }
}

/// Whether a job of a repo that ork made before it kept this file had a check that passed.
pub fn from_old_jobs(root: &Path, config: &OrkConfig) -> bool {
    let store = crate::jobs::JobStore::new(root);
    let passed = store
        .list()
        .unwrap_or_default()
        .into_iter()
        .find_map(|job| {
            let same = job.sandbox.as_deref().unwrap_or("off") == config.sandbox.mode.as_str();
            let report = store.load_report(&job.id).ok()??;
            let mut checks = report.checks.into_iter();
            checks.find(|check| same && check.exit == 0 && is_test(&check.cmd))
        });
    if let Some(passed) = passed {
        note_job(root, config, &[passed]);
        return true;
    }
    false
}

/// A test that needs the project built first, for a job's reason.
pub fn needs_a_build(check: &str, build: &str) -> String {
    format!(
        "no model was asked: `{check}` passes in a job's folder only once `{build}` has run, since what it builds isn't in \
         git. Give the order both checks, in this order: `{build}`, `{check}`"
    )
}

/// What a failed test said, in a line: the end of it, and before that the line where something was refused, if there's one.
/// In a sandbox that's the reason, and tools go on talking after it.
pub fn in_short(tail: &str) -> String {
    const REFUSED: [&str; 5] = [
        "permission denied",
        "eacces",
        "operation not permitted",
        "eperm",
        "access is denied",
    ];
    let refused = tail.lines().find(|line| {
        let line = line.to_lowercase();
        REFUSED.iter().any(|word| line.contains(word))
    });
    let end = crate::checks::last_lines(tail.trim_end(), 4);
    let said = match refused.map(str::trim) {
        Some(line) if !end.contains(line) => {
            let line: String = line.chars().take(300).collect();
            format!("{line}\n…\n{end}")
        }
        _ => end,
    };
    crate::text::clean(&said).replace('\n', " / ")
}

/// Why a job didn't start, for its reason. `build`: the project's script for that, which nobody has allowed, so ork didn't try
/// whether it helps.
pub fn stopped(failed: &CheckResult, config: &OrkConfig, build: Option<&str>) -> String {
    if crate::sandbox::trial::timed_out(failed) {
        return format!(
            "no model was asked: `{}` didn't end within {:.0} s in a job's folder, on the code as it is. Give the order a \
             check that runs less, or raise defaults.check_timeout_seconds. If only a first build takes that long, start \
             the order again: it goes on then",
            failed.cmd, failed.seconds
        );
    }
    let said = in_short(&failed.tail);
    let sandbox = match config.sandbox.mode {
        crate::config::SandboxMode::Off => "",
        _ => " What the sandbox keeps from it, sandbox.read and sandbox.write can open.",
    };
    let build = build.map(|build| {
        format!(
            " If the tests need the project built: ork init --allow \"{build}\". Give the order both checks, in this order: \
             `{build}`, `{}`.",
            failed.cmd
        )
    });
    format!(
        "no model was asked: `{}` fails in a job's folder on the code as it is (exit {}: {said}), and no check has \
         passed there yet.{} What it needs first can go into worktree.setup (ork doctor --try tries again).{sandbox} If \
         it's meant to fail, start the order again: it goes on then",
        failed.cmd,
        failed.exit,
        build.unwrap_or_default()
    )
}
