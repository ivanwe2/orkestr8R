//! Has a test of this project ever passed in a job's folder (v0.9.8, #289)? A job's folder has only what git tracks and
//! what ork borrows from your checkout. When something is missing there, every check fails, whatever the model writes, and
//! `ork init` used to end with "All set" all the same.
//!
//! - **What's known** is in `.ork/ready.json`: which check was tried there, how the job folders were made then
//!   ([`Way`]), and what came of it. A job whose check passes says so too, so a repo that's in use is never asked.
//! - **`ork init` and `ork doctor --try` find out.** So does the first job of a repo where nothing is known: it runs its
//!   checks, or the project's tests, on the code as it is, before it asks a model for anything ([`first_job`]).
//! - **Once.** Jobs that start together, a plan's, wait for the first one's try ([`alone`]) and take what it found: twelve
//!   orders ran a suite of three minutes twelve times at once. A job that was stopped for it can be started again as it is,
//!   and then goes on without another try: the tests may be red for a reason of their own, and that's for whoever gave the
//!   order to say.
//! - **A suite with a few red tests has run** ([`Counted`]): the folder has what it needs, and those few aren't the order's.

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

/// How many tests passed and failed, by what the runner said itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counted {
    pub passed: u64,
    pub failed: u64,
}

impl Counted {
    /// From the end of a suite's output. `None`: it doesn't say, or not in a way that's known here.
    pub fn read(tail: &str) -> Option<Self> {
        let mut all = Self::default();
        for line in tail.lines() {
            // vitest and jest count the files first.
            let first = line.trim_start();
            if first.starts_with("Test Files") || first.starts_with("Test Suites") {
                continue;
            }
            // Go counts packages: `ok  \tpkg\t0.1s`, `FAIL\tpkg\t0.1s`.
            match line.split_once('\t').map(|(word, _)| word.trim()) {
                Some("ok") => all.passed += 1,
                Some("FAIL") => all.failed += 1,
                _ => all.add(line),
            }
        }
        (all.passed + all.failed > 0).then_some(all)
    }

    /// `3 failed, 120 passed` and `12 passing`; `Failed: 1, Passed: 10` and `Tests run: 10, Failures: 1, Errors: 0`;
    /// `10 examples, 2 failures`.
    fn add(&mut self, line: &str) {
        let words: Vec<String> = line
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect();
        let number = |at: usize| words.get(at)?.parse::<u64>().ok();
        // `Passed: 10`: every number follows its word. Else it comes before it.
        let after = line.contains(':')
            && ["passed", "failed", "run"]
                .iter()
                .any(|word| line.to_lowercase().contains(&format!("{word}: ")));
        let (mut passed, mut failed, mut whole) = (None, None, None);
        for (at, word) in words.iter().enumerate() {
            let count = match after {
                true => number(at + 1),
                false => at.checked_sub(1).and_then(number),
            };
            let Some(count) = count else { continue };
            match word.as_str() {
                "passed" | "passing" | "pass" => passed = Some(count),
                "failed" | "failing" | "fail" | "failures" | "failure" | "errors" | "error" => {
                    failed = Some(failed.unwrap_or(0) + count);
                }
                "examples" | "runs" | "run" => whole = Some(count),
                _ => {}
            }
        }
        let passed = passed.or_else(|| Some(whole?.saturating_sub(failed?)));
        // "2 errors" alone is anybody's: a compiler's, a linter's.
        if let Some(passed) = passed {
            self.passed += passed;
            self.failed += failed.unwrap_or(0);
        } else if words.iter().any(|word| word == "failing") {
            self.failed += failed.unwrap_or(0);
        }
    }

    /// Whether the tests can run where this was counted: nearly all of them pass. Where something is missing, as a rule none
    /// does, or a whole part doesn't.
    fn mostly(self) -> bool {
        self.failed > 0 && self.passed >= 19 * self.failed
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
    /// Its exit code (v1.0).
    #[serde(default)]
    pub exit: i32,
    /// It passes once this has run, the project's build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The project was built on the way: that had been allowed by then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub built: bool,
    /// A job was stopped for it: the next one goes on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// It was a check of that job's order, and the project's own tests weren't tried after it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_the_projects: bool,
    /// The plan that job was in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// How many of its tests passed, when it failed and says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<Counted>,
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
            exit: result.exit,
            after: None,
            built: false,
            stopped: false,
            not_the_projects: false,
            plan: None,
            counted: (!passed).then(|| Counted::read(&result.tail)).flatten(),
        }
    }

    /// The few tests that are red, when the others show that tests can run in a job's folder: `5 of 2504`.
    pub fn a_few_red(&self) -> Option<String> {
        let counted = self.counted.filter(|counted| counted.mostly())?;
        let all = counted.passed + counted.failed;
        Some(format!("{} of {all}", counted.failed))
    }

    /// What the check came to, as far as it was kept.
    pub fn result(&self) -> CheckResult {
        CheckResult {
            cmd: self.check.clone(),
            exit: self.exit,
            seconds: self.seconds,
            tail: self.said.clone(),
        }
    }

    pub fn timed_out(&self) -> bool {
        crate::sandbox::trial::timed_out(&self.result())
    }

    /// Whether it shows that a job's checks can pass there.
    pub fn works(&self) -> bool {
        self.passed || self.a_few_red().is_some()
    }
}

/// What a repo's first jobs do about the tests of the project.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Nothing: a job's checks can pass here, or nobody could say more by trying again.
    Go,
    /// Go on although this one failed: the job was started again after it had been stopped for it.
    GoOn(Tried),
    /// End here, for what this one found.
    Stop(Tried),
    Try,
}

/// Whether `tried` is the try of a job beside `job`, one that began with it, and not one that `job` is a second go at. A
/// plan's orders are beside each other whenever they begin; its retry of a stopped order is that second go. `before` reads the
/// repo's jobs, only when it hangs on them.
pub fn beside(
    tried: &Tried,
    job: &crate::jobs::JobState,
    began: DateTime<Utc>,
    before: impl Fn() -> Vec<crate::jobs::JobState>,
) -> bool {
    let same_order = |other: &crate::jobs::JobState| {
        other.id != job.id && other.plan == job.plan && other.plan_order == job.plan_order
    };
    let stopped = |other: &crate::jobs::JobState| {
        let why = other.reason.as_deref().unwrap_or_default();
        why.starts_with(NOBODY_ASKED)
    };
    let again = || {
        before()
            .iter()
            .any(|other| same_order(other) && stopped(other))
    };
    tried.at >= began || (tried.plan.is_some() && tried.plan == job.plan && !again())
}

/// What a job with `checks` does by what's `known`, once the jobs beside it have had their try: `just_now` says whether it
/// was one of theirs. `can_build`: ork may build the project by now, which it told whoever was stopped to allow.
pub fn next(
    known: &Ready,
    checks: &[String],
    just_now: impl Fn(&Tried) -> bool,
    can_build: bool,
) -> Next {
    let (Ready::Yes(tried) | Ready::No(tried)) = known else {
        return Next::Try;
    };
    let its_own = checks.contains(&tried.check);
    let just_now = just_now(tried);
    if tried.passed || (tried.works() && !its_own) {
        return Next::Go;
    }
    if let Some(build) = &tried.after {
        return match just_now {
            true if !checks.contains(build) => Next::Stop(tried.clone()),
            true => Next::Go,
            false => Next::Try,
        };
    }
    // One order's own check that hangs says nothing about the others.
    if tried.stopped && tried.not_the_projects && !its_own {
        return Next::Try;
    }
    if tried.stopped && (its_own || !tried.timed_out()) {
        return match just_now {
            true => Next::Stop(tried.clone()),
            false if can_build && !tried.built => Next::Try,
            false => Next::GoOn(tried.clone()),
        };
    }
    // All the project's tests may take longer than one check may: that says nothing about the order.
    if tried.timed_out() && !its_own {
        return Next::Go;
    }
    Next::Try
}

/// What's known about a repo, the way its jobs' folders are made now.
#[derive(Debug, Clone, PartialEq)]
pub enum Ready {
    /// A check has passed, or all but a few of a suite's tests: the last one that did.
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
    here.sort_by_key(|tried| (tried.passed, tried.works(), tried.at));
    match here.pop() {
        Some(tried) if tried.works() => Ready::Yes(tried),
        Some(tried) => Ready::No(tried),
        None => Ready::Unknown,
    }
}

/// Held while a job tries the repo's tests: the others wait, and then know. `None` where the file can't be made or locked:
/// then each tries for itself.
pub async fn alone(
    root: &Path,
    cancel: &tokio_util::sync::CancellationToken,
) -> Option<std::fs::File> {
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".ork").join("ready.lock"))
        .ok()?;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) if !cancel.is_cancelled() => {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            Err(_) => return None,
        }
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

/// How the reason of a job that was stopped for its tests begins.
const NOBODY_ASKED: &str = "no model was asked: ";

/// A test that needs the project built first, for a job's reason.
pub fn needs_a_build(check: &str, build: &str) -> String {
    format!(
        "{NOBODY_ASKED}`{check}` passes in a job's folder only once `{build}` has run, since what it builds isn't in \
         git. Give the order both checks, in this order: `{build}`, `{check}`"
    )
}

/// What to do when `test` needs `build` first, which nobody has allowed.
pub fn if_built(test: &str, build: &str) -> String {
    format!(
        "If the tests need the project built: ork init --allow \"{build}\". Give the order both checks, in this order: \
         `{build}`, `{test}`."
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
            "{NOBODY_ASKED}`{}` didn't end within {:.0} s in a job's folder, on the code as it is. Give the order a \
             check that runs less, or raise defaults.check_timeout_seconds. If only a first build takes that long, start \
             the order again: it goes on then",
            failed.cmd, failed.seconds
        );
    }
    let said = in_short(&failed.tail);
    // Its own check is the suite that was red before: it would be after, too.
    if let Some(few) = Tried::new(config, failed).a_few_red() {
        let or = match build {
            Some(build) => format!("{} Else give", if_built(&failed.cmd, build)),
            None => "Give".to_string(),
        };
        return format!(
            "{NOBODY_ASKED}`{}` fails in a job's folder on the code as it is, {few} tests, and the order's work can't \
             change that. {or} the order a check that runs less, the tests it's about. If making them pass is the order, \
             start it again: it goes on then",
            failed.cmd
        );
    }
    let sandbox = match config.sandbox.mode {
        crate::config::SandboxMode::Off => "",
        _ => " What the sandbox keeps from it, sandbox.read and sandbox.write can open.",
    };
    let build = build.map(|build| format!(" {}", if_built(&failed.cmd, build)));
    format!(
        "{NOBODY_ASKED}`{}` fails in a job's folder on the code as it is (exit {}: {said}), and no check has \
         passed there yet.{} What it needs first can go into worktree.setup (ork doctor --try tries again).{sandbox} If \
         it's meant to fail, start the order again: it goes on then",
        failed.cmd,
        failed.exit,
        build.unwrap_or_default()
    )
}
