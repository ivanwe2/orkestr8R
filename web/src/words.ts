// What the page calls things. The commands and the API keep their own words (merged, held, gave_up);
// the page translates them, here and nowhere else, so that a piece reads the same everywhere.

import type { JobRow, JobStatus, OrderStatus, PlanStatus } from "./types";

export type Status = JobStatus | PlanStatus | OrderStatus;

const WORDS: Record<Status, string> = {
  // not started
  queued: "waiting",
  pending: "waiting",
  ready: "waiting",
  // under way
  running: "working",
  merging: "checking",
  verifying: "checking",
  // finished
  passed: "done",
  merged: "done",
  done: "ready",
  applied: "applied",
  // yours to look at
  waiting: "needs you",
  held: "stuck",
  failed_checks: "stuck",
  gave_up: "stuck",
  error: "stuck",
  stopped: "stopped",
  // gone
  dropped: "dropped",
  discarded: "discarded",
};

/** One plain word for a state, whoever's it is: a job's, a piece's or a plan's. */
export function word(status: Status): string {
  return WORDS[status];
}

/**
 * How a job in the list stands: as its piece does, when it's part of a plan. Its job may have passed
 * while the piece is stuck (it clashed), or is still being checked with the rest.
 */
export function standing(job: JobRow, planIsLive: boolean): Status {
  if (job.note?.startsWith("held")) return "held";
  if (job.plan === null && job.status === "passed" && !job.readonly) return "done"; // yours to apply
  if (job.note?.startsWith("merged") && job.status === "passed") return "merged";
  if (job.plan !== null && planIsLive && job.status === "passed" && job.note === null) return "merging";
  return job.status;
}

const REASONS: Record<string, string> = {
  // why a piece is held
  conflict: "It changed the same lines as another piece.",
  plan_checks: "Together with the other pieces, a check fails.",
  verifier: "A second model wrote a test for it, and the test fails.",
  environment: "A check fails even without its change, so something else is wrong.",
  failed_checks: "Its checks fail.",
  gave_up: "It stopped before it was finished.",
  error: "It couldn't run.",
  // why a job stopped
  max_turns: "It used up its turns before it was finished.",
  max_minutes: "It ran out of time before it was finished.",
  max_total_tokens: "It used up its tokens before it was finished.",
  max_tokens: "It used up its tokens before it was finished.", // until v0.9.10
  max_cost: "It reached its cost limit before it was finished.",
  repeating: "It kept repeating the same step.",
  no_tool_calls: "It only wrote text and did nothing.",
  malformed_tool_calls: "It kept calling its tools the wrong way.",
  cancelled: "It was cancelled.",
};

/** Why something stopped, as a sentence; a reason without one of its own is shown as it is. */
export function reasonText(reason: string | null): string | null {
  if (reason === null || reason === "") return null;
  return REASONS[reason] ?? reason;
}

/** The heading of the section that shows what a second model found. */
export const SECOND_MODEL_HEADING = "What a second model found";

/** Shown when a second model read the work and found nothing. */
export const SECOND_MODEL_EMPTY = "A second model read it and found nothing.";

/** The tap that opens a finding's case. */
export const FINDING_CASE_SUMMARY = "The case";

/** Shown when a second model gave no answer at all. */
export const SECOND_MODEL_NO_ANSWER = "A second model gave no answer.";

/** Shown when a job ran out before it was finished, but its checks pass. */
export const CHECKS_PASS_SENTENCE = "It ran out before it was finished, but its checks pass.";

/** What became of a finding, in plain words; null when there is no outcome yet. */
export function findingOutcome(outcome: string | null): string | null {
  switch (outcome) {
    case "fixed":
      return "Fixed, with a test";
    case "proving":
      return "A test for it is being tried.";
    case "fixing":
      return "A test shows it. Being fixed.";
    case "not_fixed":
      return "A test shows it, but the fix didn't work.";
    case "unproved":
      return "Couldn't be proved";
    default:
      return null;
  }
}

/** How the pieces of a plan stand, by the page's words. */
export interface Counts {
  done: number;
  total: number;
  working: number;
  checking: number;
  waiting: number;
  stuck: number;
  asking: number;
}

/** "7 of 9 pieces done. 1 working, 1 waiting." In the pills' words; what's 0 is left out. */
export function progressText(counts: Counts): string {
  const { done, total, working, checking, waiting, stuck, asking } = counts;
  if (total > 0 && done === total) return total === 1 ? "The one piece is done." : `All ${total} pieces are done.`;
  const head = `${done} of ${total} ${total === 1 ? "piece" : "pieces"} done.`;
  const parts: string[] = [];
  if (working > 0) parts.push(`${working} working`);
  if (checking > 0) parts.push(`${checking} checking`);
  if (asking > 0) parts.push(asking === 1 ? "1 needs you" : `${asking} need you`);
  if (stuck > 0) parts.push(`${stuck} stuck`);
  if (waiting > 0) parts.push(`${waiting} waiting`);
  return parts.length === 0 ? head : `${head} ${parts.join(", ")}.`;
}

/** The counts of these pieces. One that was dropped doesn't count. */
export function countPieces(statuses: OrderStatus[]): Counts {
  const kept = statuses.filter((status) => status !== "dropped");
  const of = (...some: OrderStatus[]) => kept.filter((status) => some.includes(status)).length;
  return {
    done: of("merged"),
    total: kept.length,
    working: of("running"),
    checking: of("merging", "verifying"),
    waiting: of("pending", "ready"),
    stuck: of("held"),
    asking: of("waiting"),
  };
}

/** Pieces nobody has read: how many, in plain words; null when there are none. */
export function unreadPieces(count: number): string | null {
  if (count === 0) {
    return null;
  }
  return count === 1
    ? "One piece wasn't read by a second model."
    : `${count} pieces weren't read by a second model.`;
}
