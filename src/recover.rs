//! Recovery (v0.7 T08): an order whose merge broke something runs once more by itself, told what
//! broke.
//!
//! - **Why it's safe without the chief.** Nothing broken is kept: the merge was undone before this
//!   starts, so the branch is as good as it was. And nothing gets in on trust: the new job passes the
//!   order's own checks, then the merge and the plan's checks, exactly as the first one had to.
//! - **What makes it worth it.** The first job couldn't know what the others were changing. The new
//!   one starts from the branch with their work in it, and is told what broke, what the last attempt
//!   changed and what was merged since. A retry without that would mostly do the same again.
//! - **What it may do that the first one couldn't** (found dogfooding: a rename broke a file that
//!   another order had added meanwhile). It may change the files the others changed, since what broke
//!   may be in them: no more than the plan's orders were allowed together. And it runs the plan's check
//!   that failed itself, so it can't end "passed" with the same thing still broken.
//! - **Why once or twice, and not until it passes.** An order that breaks the merge again with all of
//!   that in front of it is a bad split or a bad check, and another try costs the same as the last.
//!   The chief can see that; the loop can't. So `auto_retries` is 0 to 2, and what's left is held.
//! - **What it's not for.** A check that fails without the change too (`environment`): no model can
//!   fix the machine. And a job that failed its own checks: that has its repairs, and `escalate`.

use crate::text;

/// The most times an order may be run again by itself.
pub const MAX_RECOVER: u32 = 2;

/// Lines of the last attempt's diff the new job sees.
const MAX_DIFF_LINES: usize = 400;
/// Lines of a verifier's test it sees.
const MAX_TEST_LINES: usize = 150;

/// What the new job is told, after the order's own context.
pub struct Recovery<'a> {
    /// What broke: the conflicted files, the check and the end of its output, the verifier's finding.
    pub what: &'a str,
    /// The verifier's test, as a diff, when that's what broke.
    pub test: Option<&'a str>,
    /// The last attempt's change, as a diff.
    pub diff: &'a str,
    /// What was merged since that attempt started: each order's id and its goal's first line.
    pub merged: &'a [(String, String)],
    /// The plan's check that failed, when that's what broke: the new job runs it too.
    pub check: Option<&'a str>,
}

impl Recovery<'_> {
    pub fn context(&self) -> String {
        let mut out = format!(
            "This order was done once already, and passed its checks. Then it was merged with the \
             other orders' work, and this went wrong:\n\n{}\n",
            self.what.trim_end()
        );
        if let Some(test) = self.test.filter(|test| !test.trim().is_empty()) {
            out.push_str(&format!(
                "\nThat test, which isn't in your worktree:\n```diff\n{}\n```\n",
                text::first_lines(test, MAX_TEST_LINES)
            ));
        }
        if !self.merged.is_empty() {
            out.push_str("\nMerged since that attempt started, and in your worktree now:\n");
            for (id, goal) in self.merged {
                out.push_str(&format!("- {id}: {goal}\n"));
            }
            out.push_str(
                "You may change the files they changed too, where your change needs it (they're in \
                 your write scope now). Keep what they do.\n",
            );
        }
        if let Some(check) = self.check {
            out.push_str(&format!("\n`{check}` is one of your checks now.\n"));
        }
        out.push_str(&format!(
            "\nThe change it made was undone, so it isn't in your worktree. Do the order again, so \
             that it works with the code as it is now. Take what was right from this:\n```diff\n{}\n```",
            text::first_lines(self.diff, MAX_DIFF_LINES)
        ));
        out
    }
}
