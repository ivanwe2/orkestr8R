// What's going on: the line at the top of the page, and how far a plan is. The words are words.ts's.

import { itemsFor } from "./NeedsYou";
import { progressText, standing, type Counts } from "./words";
import type { JobRow, PlanRow, State } from "./types";
import "./Overview.css";

/** One line: does anything need you, and is anything running? */
export function headline(state: State): string {
  const n = itemsFor(state.jobs, state.plans).length;
  if (n === 1) return "1 thing needs you.";
  if (n > 1) return `${n} things need you.`;
  const busy = state.jobs.some((job) => job.status === "running" || job.status === "queued");
  return busy ? "Work is under way. Nothing needs you." : "Nothing is running, and nothing needs you.";
}

/** How a plan's pieces stand, by the page's words. */
export function planCounts(plan: PlanRow, jobs: JobRow[]): Counts {
  const newest = new Map<string, JobRow>();
  for (const job of jobs) {
    if (job.plan !== plan.id) continue;
    if (job.order === null) continue;
    if (job.note?.startsWith("verifier")) continue;
    const seen = newest.get(job.order);
    if (seen === undefined || Date.parse(job.created_at) > Date.parse(seen.created_at)) {
      newest.set(job.order, job);
    }
  }

  const counts: Counts = {
    done: plan.merged,
    total: plan.total,
    working: 0,
    checking: 0,
    waiting: 0,
    stuck: 0,
    asking: 0,
  };

  for (const job of newest.values()) {
    const status = standing(job, true);
    if (status === "running" || status === "queued") counts.working += 1;
    else if (status === "merging") counts.checking += 1;
    else if (status === "held" || status === "failed_checks" || status === "gave_up" || status === "error") {
      counts.stuck += 1;
    } else if (status === "waiting") counts.asking += 1;
  }

  counts.waiting = Math.max(
    0,
    plan.total - counts.done - counts.working - counts.checking - counts.stuck - counts.asking,
  );
  return counts;
}

/** How far a plan is, as a sentence and the bar under it. */
export function planProgress(plan: PlanRow, jobs: JobRow[]): { done: number; total: number; text: string } {
  if (plan.status === "done") {
    return {
      done: plan.merged,
      total: plan.merged,
      text: `All ${plan.merged} pieces are done. Open it to apply them.`,
    };
  }
  const counts = planCounts(plan, jobs);
  const text = progressText(counts);
  return {
    done: counts.done,
    total: counts.total,
    text: plan.status === "stopped" ? `${text} It stopped: open it to see why.` : text,
  };
}

/** The line at the top of the page. The plans under way are in the list right below it. */
export function Overview({ state }: { state: State }) {
  return (
    <section className="overview" aria-label="What's going on">
      <h2 className="overview-headline">{headline(state)}</h2>
    </section>
  );
}
