import { Fragment, useState } from "react";
import { Pill } from "./kit";
import { duration, money, plural, shortModel, speed } from "./format";
import type { JobRow, PlanRow } from "./types";
import "./JobList.css";

const LIVE = new Set(["queued", "running", "waiting"]);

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

  let visible = jobs;
  if (jobs.length > 40 && !expanded) {
    const livePlanIds = new Set(
      plans.filter((p) => p.status === "running" || p.status === "waiting").map((p) => p.id),
    );
    const newest = new Set(jobs.slice(0, 40).map((j) => j.id));
    visible = jobs.filter(
      (j) =>
        LIVE.has(j.status) ||
        (j.plan !== null && livePlanIds.has(j.plan)) ||
        newest.has(j.id),
    );
  }

  const planById = new Map(plans.map((p) => [p.id, p]));
  const shownPlans = new Set<string>();

  return (
    <div className="job-list">
      <ul className="job-list-list">
        {visible.map((job) => {
          const plan = job.plan !== null ? planById.get(job.plan) : undefined;
          const showPlan = plan !== undefined && !shownPlans.has(plan.id);
          if (showPlan) shownPlans.add(plan.id);
          const indented = plan !== undefined;

          const meta: string[] = [];
          if (job.model !== null) meta.push(shortModel(job.model));
          meta.push(duration(job.seconds));
          if (job.cost !== null) meta.push(money(job.cost));
          if (job.status === "running") {
            meta.push(`turn ${job.turns}/${job.max_turns}`);
            if (job.speed !== null) meta.push(speed(job.speed));
          }

          const noteLower = job.note?.trim().toLowerCase() ?? "";
          const noteAccent = noteLower.startsWith("held") || noteLower === "asks";

          return (
            <Fragment key={job.id}>
              {showPlan && (
                <li className="job-list-plan-item">
                  <button
                    type="button"
                    className="job-list-plan"
                    onClick={() => onOpenPlan(plan.id)}
                  >
                    <span className="job-list-plan-name">{plan.name ?? plan.id}</span>
                    <Pill status={plan.status} />
                    <span className="job-list-plan-count">
                      {plan.merged} of {plan.total} merged
                    </span>
                  </button>
                </li>
              )}
              <li>
                <button
                  type="button"
                  className={`job-list-row${indented ? " job-list-row-in-plan" : ""}`}
                  aria-current={selected === job.id ? "true" : undefined}
                  onClick={() => onOpenJob(job.id)}
                >
                  <Pill status={job.status} />
                  <span className="job-list-id">{job.order ?? job.id}</span>
                  <span className="job-list-goal">{job.goal}</span>
                  <span className="job-list-sub">
                    <span className="job-list-meta">{meta.join(" · ")}</span>
                    {job.note !== null && !(job.status === "applied" && job.note === "merged") && (
                      <span className={`job-list-note${noteAccent ? " job-list-note-accent" : ""}`}>
                        {job.note}
                      </span>
                    )}
                  </span>
                </button>
              </li>
            </Fragment>
          );
        })}
      </ul>
      {jobs.length > 40 && !expanded && (
        <button type="button" className="job-list-show-all" onClick={() => setExpanded(true)}>
          Show all {plural(jobs.length, "job")}
        </button>
      )}
    </div>
  );
}
