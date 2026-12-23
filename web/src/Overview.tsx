// What's going on, at the top of the page: one line on whether anything needs you, and a card for
// each plan under way. The words are words.ts's; the look is Overview.css.

import { Pill, Progress } from "./kit";
import { itemsFor } from "./NeedsYou";
import { progressText, standing, type Counts } from "./words";
import type { JobRow, PlanRow, PlanStatus, State } from "./types";
import "./Overview.css";

const SHOWN: PlanStatus[] = ["running", "waiting", "done", "stopped"];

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

function planProgress(plan: PlanRow, jobs: JobRow[]): { done: number; total: number; text: string } {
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

export function Overview({ state, onOpenPlan }: { state: State; onOpenPlan: (id: string) => void }) {
  const plans = state.plans
    .filter((plan) => SHOWN.includes(plan.status))
    .slice()
    .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at))
    .slice(0, 3);

  const solo = state.jobs.filter((job) => job.plan === null && job.status === "running").length;

  return (
    <section className="overview" aria-label="What's going on">
      <h2 className="overview-headline">{headline(state)}</h2>
      {plans.length > 0 && (
        <ul className="overview-plans">
          {plans.map((plan) => {
            const { done, total, text } = planProgress(plan, state.jobs);
            return (
              <li key={plan.id}>
                <button type="button" className="overview-plan" onClick={() => onOpenPlan(plan.id)}>
                  <span className="overview-plan-head">
                    <span className="overview-plan-name">{plan.name ?? plan.id}</span>
                    <Pill status={plan.status} />
                  </span>
                  <Progress done={done} total={total} text={text} />
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {solo > 0 && (
        <p className="overview-solo">
          {solo === 1
            ? "1 job on its own is being worked on."
            : `${solo} jobs on their own are being worked on.`}
        </p>
      )}
    </section>
  );
}
