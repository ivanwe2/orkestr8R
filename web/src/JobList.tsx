import { Fragment, useState } from "react";
import { Pill } from "./kit";
import { duration, money, plural, shortModel, speed } from "./format";
import { reasonText, standing } from "./words";
import type { JobRow, PlanRow } from "./types";
import "./JobList.css";

const NOW_PLAN = new Set(["running", "waiting", "done", "stopped"]);
const LIVE_PLAN = new Set(["running", "waiting", "stopped"]);
const EARLIER_LIMIT = 8;

/** A job without a plan that belongs in "Now": under way, waiting, or ready to apply. */
function isNowJob(job: JobRow): boolean {
  if (job.status === "queued" || job.status === "running" || job.status === "waiting") return true;
  return job.status === "passed" && !job.readonly;
}

function byNewest(a: { created_at: string }, b: { created_at: string }): number {
  return Date.parse(b.created_at) - Date.parse(a.created_at);
}

/** A note in plain words; null when the pill already says it. */
function noteText(note: string | null): string | null {
  if (note === null) return null;
  const trimmed = note.trim();
  if (trimmed === "" || trimmed === "merged" || trimmed === "asks") return null;
  if (trimmed === "verifier") return "a second model's test";
  const parts = trimmed.split(" · ");
  return parts
    .map((part, i) => {
      if (i === 0 && part.startsWith("held: ")) {
        const reason = part.slice("held: ".length);
        return reasonText(reason) ?? part;
      }
      if (/^recovered \d+x$/.test(part)) return "tried again by itself";
      return part;
    })
    .join(" · ");
}

/** The jobs of a plan in "Now": the newest try of each order, and its verifiers. */
function planJobsForNow(planJobs: JobRow[]): { job: JobRow; tries: number }[] {
  const verifiers = planJobs.filter((j) => j.note?.trim() === "verifier");
  const others = planJobs.filter((j) => j.note?.trim() !== "verifier");
  const byOrder = new Map<string, JobRow[]>();
  const loose: JobRow[] = [];
  for (const job of others) {
    if (job.order === null) {
      loose.push(job);
      continue;
    }
    const list = byOrder.get(job.order) ?? [];
    list.push(job);
    byOrder.set(job.order, list);
  }
  const rows: { job: JobRow; tries: number }[] = [];
  for (const list of byOrder.values()) {
    const newest = [...list].sort(byNewest)[0];
    if (newest !== undefined) rows.push({ job: newest, tries: list.length });
  }
  for (const job of loose) rows.push({ job, tries: 1 });
  for (const job of verifiers) rows.push({ job, tries: 1 });
  rows.sort((a, b) => byNewest(a.job, b.job));
  return rows;
}

type Entry =
  | { kind: "plan"; plan: PlanRow; jobs: JobRow[] }
  | { kind: "job"; job: JobRow };

function entryDate(entry: Entry): string {
  return entry.kind === "plan" ? entry.plan.created_at : entry.job.created_at;
}

export function JobList({
  jobs,
  plans,
  selected,
  onOpenJob,
  onOpenPlan,
}: {
  jobs: JobRow[];
  plans: PlanRow[];
  selected: string | null;
  onOpenJob: (id: string) => void;
  onOpenPlan: (id: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);

  if (jobs.length === 0) {
    return (
      <div className="job-list">
        <p className="job-list-empty">No jobs yet. Your agent starts them; so does ork run.</p>
      </div>
    );
  }

  const planById = new Map(plans.map((p) => [p.id, p]));
  const jobsByPlan = new Map<string, JobRow[]>();
  const looseJobs: JobRow[] = [];
  for (const job of jobs) {
    const plan = job.plan !== null ? planById.get(job.plan) : undefined;
    if (plan !== undefined) {
      const list = jobsByPlan.get(plan.id) ?? [];
      list.push(job);
      jobsByPlan.set(plan.id, list);
    } else {
      looseJobs.push(job);
    }
  }

  const nowEntries: Entry[] = [];
  const nowPlanIds = new Set<string>();
  for (const plan of plans) {
    if (!NOW_PLAN.has(plan.status)) continue;
    const planJobs = jobsByPlan.get(plan.id) ?? [];
    if (planJobs.length === 0) continue;
    nowPlanIds.add(plan.id);
    nowEntries.push({ kind: "plan", plan, jobs: planJobs });
  }
  for (const job of looseJobs) {
    if (isNowJob(job)) nowEntries.push({ kind: "job", job });
  }
  nowEntries.sort((a, b) => byNewest({ created_at: entryDate(a) }, { created_at: entryDate(b) }));

  const earlierEntries: Entry[] = [];
  for (const plan of plans) {
    if (nowPlanIds.has(plan.id) || NOW_PLAN.has(plan.status)) continue;
    earlierEntries.push({ kind: "plan", plan, jobs: [] });
  }
  for (const job of looseJobs) {
    if (!isNowJob(job)) earlierEntries.push({ kind: "job", job });
  }
  earlierEntries.sort((a, b) => byNewest({ created_at: entryDate(a) }, { created_at: entryDate(b) }));

  const shownEarlier = expanded ? earlierEntries : earlierEntries.slice(0, EARLIER_LIMIT);

  function jobRow(job: JobRow, planIsLive: boolean, tries: number, indented: boolean) {
    const meta: string[] = [];
    if (job.model !== null) meta.push(shortModel(job.model));
    meta.push(duration(job.seconds));
    if (job.cost !== null) meta.push(money(job.cost));
    if (job.status === "running") {
      meta.push(`turn ${job.turns}/${job.max_turns}`);
      if (job.speed !== null) meta.push(speed(job.speed));
    }
    if (tries > 1) meta.push(`try ${tries}`);

    const note = noteText(job.note);
    const noteAccent = job.note?.trim().toLowerCase().startsWith("held") ?? false;

    return (
      <li key={job.id}>
        <button
          type="button"
          className={`job-list-row${indented ? " job-list-row-in-plan" : ""}`}
          aria-current={selected === job.id ? "true" : undefined}
          onClick={() => onOpenJob(job.id)}
        >
          <Pill status={standing(job, planIsLive)} />
          <span className="job-list-id">{job.order ?? job.id}</span>
          <span className="job-list-goal">{job.goal}</span>
          <span className="job-list-sub">
            <span className="job-list-meta">{meta.join(" · ")}</span>
            {note !== null && (
              <span className={`job-list-note${noteAccent ? " job-list-note-accent" : ""}`}>{note}</span>
            )}
          </span>
        </button>
      </li>
    );
  }

  return (
    <div className="job-list">
      {nowEntries.length > 0 && (
        <section className="job-list-group" aria-labelledby="job-list-now">
          <h2 id="job-list-now" className="job-list-heading">
            Now
          </h2>
          <ul className="job-list-list">
            {nowEntries.map((entry) => {
              if (entry.kind === "job") return jobRow(entry.job, false, 1, false);
              const plan = entry.plan;
              const live = LIVE_PLAN.has(plan.status);
              return (
                <Fragment key={`plan:${plan.id}`}>
                  <li className="job-list-plan-item">
                    <button type="button" className="job-list-plan" onClick={() => onOpenPlan(plan.id)}>
                      <span className="job-list-plan-name">{plan.name ?? plan.id}</span>
                      <Pill status={plan.status} />
                      <span className="job-list-plan-count">
                        {plan.merged} of {plan.total} done
                      </span>
                    </button>
                  </li>
                  {planJobsForNow(entry.jobs).map(({ job, tries }) => jobRow(job, live, tries, true))}
                </Fragment>
              );
            })}
          </ul>
        </section>
      )}
      {earlierEntries.length > 0 && (
        <section className="job-list-group" aria-labelledby="job-list-earlier">
          <h2 id="job-list-earlier" className="job-list-heading">
            Earlier
          </h2>
          <ul className="job-list-list">
            {shownEarlier.map((entry) => {
              if (entry.kind === "plan") {
                const plan = entry.plan;
                return (
                  <li key={`plan:${plan.id}`}>
                    <button type="button" className="job-list-plan" onClick={() => onOpenPlan(plan.id)}>
                      <span className="job-list-plan-name">{plan.name ?? plan.id}</span>
                      <Pill status={plan.status} />
                      <span className="job-list-plan-count">{plural(plan.total, "piece")}</span>
                    </button>
                  </li>
                );
              }
              const job = entry.job;
              return (
                <li key={job.id}>
                  <button
                    type="button"
                    className="job-list-row"
                    aria-current={selected === job.id ? "true" : undefined}
                    onClick={() => onOpenJob(job.id)}
                  >
                    <Pill status={standing(job, false)} />
                    <span className="job-list-goal">{job.goal}</span>
                  </button>
                </li>
              );
            })}
          </ul>
          {earlierEntries.length > EARLIER_LIMIT && !expanded && (
            <button type="button" className="job-list-show-all" onClick={() => setExpanded(true)}>
              Show all {earlierEntries.length}
            </button>
          )}
        </section>
      )}
    </div>
  );
}
