import type { JobRow, PlanRow } from "./types";
import "./NeedsYou.css";

type Item =
  | { kind: "job"; id: string; label: string }
  | { kind: "plan"; id: string; label: string };

/** Everything that waits for you, the most urgent first. */
export function itemsFor(jobs: JobRow[], plans: PlanRow[]): Item[] {
  const items: Item[] = [];

  for (const job of jobs) {
    if (job.status === "waiting") {
      items.push({ kind: "job", id: job.id, label: `A question about: ${job.goal}` });
    }
  }

  for (const plan of plans) {
    const name = plan.name ?? plan.id;
    if (plan.status === "waiting") {
      const its = jobs.filter((job) => job.plan === plan.id);
      const stuck = its.filter((job) => job.note?.startsWith("held")).map((job) => job.order ?? job.id);
      if (stuck.length > 0) {
        items.push({ kind: "plan", id: plan.id, label: `Stuck in ${name}: ${stuck.join(", ")}` });
      } else if (!its.some((job) => job.status === "waiting")) {
        items.push({ kind: "plan", id: plan.id, label: `${name} needs you: open it to see why` });
      } // else: only a question holds it up, and that's in the list already
    } else if (plan.status === "stopped") {
      items.push({ kind: "plan", id: plan.id, label: `${name} stopped: open it to see why` });
    } else if (plan.status === "done") {
      items.push({ kind: "plan", id: plan.id, label: `${name} is ready to apply` });
    }
  }

  for (const job of jobs) {
    if (job.status === "passed" && !job.readonly && job.plan === null) {
      items.push({ kind: "job", id: job.id, label: `Ready to apply: ${job.goal}` });
    }
  }

  return items;
}

export function NeedsYou({
  jobs,
  plans,
  onOpenJob,
  onOpenPlan,
}: {
  jobs: JobRow[];
  plans: PlanRow[];
  onOpenJob: (id: string) => void;
  onOpenPlan: (id: string) => void;
}) {
  const items = itemsFor(jobs, plans);
  if (items.length === 0) return null;

  const shown = items.slice(0, 6);
  const extra = items.length - shown.length;

  return (
    <section className="needs-you" aria-labelledby="needs-you-heading">
      <h2 id="needs-you-heading" className="needs-you-heading">
        Needs you
      </h2>
      <ul className="needs-you-list">
        {shown.map((item) => (
          <li key={`${item.kind}:${item.id}:${item.label}`}>
            <button
              type="button"
              className="needs-you-item"
              onClick={() => (item.kind === "job" ? onOpenJob(item.id) : onOpenPlan(item.id))}
            >
              <span className="needs-you-label">{item.label}</span>
            </button>
          </li>
        ))}
      </ul>
      {extra > 0 && <p className="needs-you-more">and {extra} more</p>}
    </section>
  );
}
