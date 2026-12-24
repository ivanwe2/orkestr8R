// One plan: how it stands, the moves a person can make on it, and on its orders.
// The graph (the orders as boxes) is another part of the page, passed in under the header.

import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ActButton, Pill, Progress } from "./kit";
import { percent, plural } from "./format";
import {
  FINDING_CASE_SUMMARY,
  SECOND_MODEL_EMPTY,
  SECOND_MODEL_HEADING,
  countPieces,
  findingOutcome,
  progressText,
  reasonText,
  unreadPieces,
} from "./words";
import type { ApplyMode, OrderNode, PlanAction, PlanDetail, PlanFindingView, PlanStatus } from "./types";
import "./PlanPanel.css";

const MODES: { value: ApplyMode; label: string }[] = [
  { value: "merge", label: "merge commit" },
  { value: "squash", label: "one commit" },
  { value: "patch", label: "uncommitted changes" },
];

const LIVE: PlanStatus[] = ["running", "waiting"];
const DISCARDABLE: PlanStatus[] = ["done", "waiting", "error", "stopped"];
const KEEP_REASONS = ["failed_checks", "gave_up", "error"];

function widthLine(detail: PlanDetail): string {
  const w = detail.width;
  if (w === null) return "";
  const pieces = detail.orders.filter((o) => o.job !== null).length;
  const wall = (w.wall_s / 60).toFixed(1);
  const work = (w.job_s / 60).toFixed(1);
  return `${plural(pieces, "piece")} in ${wall} min · ${work} min of work · ${w.average.toFixed(1)} at once · 3 or more for ${percent(w.share_3)}`;
}

export function PlanPanel({
  detail,
  graph,
  selected,
  onAct,
  onOpenJob,
}: {
  detail: PlanDetail;
  graph: ReactNode;
  selected: string | null;
  onAct: (action: PlanAction) => Promise<void>;
  onOpenJob: (id: string) => void;
}) {
  const { plan } = detail;
  const unread = unreadPieces(detail.unreviewed.length);
  const [mode, setMode] = useState<ApplyMode>("merge");
  const live = LIVE.includes(plan.status);
  // Its own checks fail before any merge: no order is held, the plan waits as a whole.
  const waitsForItself =
    plan.status === "waiting" &&
    !detail.orders.some((o) => o.status === "held" || o.status === "waiting");

  const picked = selected !== null ? (detail.orders.find((o) => o.id === selected) ?? null) : null;
  const needsYou = (order: OrderNode) => order.status === "held" || order.status === "waiting";
  const attention = detail.orders.filter(needsYou);
  const belowGraph = picked !== null && !needsYou(picked) ? [picked] : [];
  const counts = countPieces(detail.orders.map((o) => o.status));
  const planReason = plan.status === "error" ? reasonText(plan.reason) : null;
  // A box was tapped: its card may be off the screen, above the graph or below it.
  const root = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (selected === null) return;
    const cards = root.current?.querySelectorAll<HTMLElement>("[data-piece]") ?? [];
    const card = [...cards].find((c) => c.dataset.piece === selected);
    card?.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
  }, [selected]);
  const card = (order: OrderNode) => (
    <OrderCard
      key={order.id}
      order={order}
      live={live}
      onAct={onAct}
      onOpenJob={onOpenJob}
    />
  );

  return (
    <section ref={root} className="plan-panel" aria-label={`plan ${plan.name ?? plan.id}`}>
      <header className="plan-panel-head">
        <div className="plan-panel-title">
          <h3 className="plan-panel-name">{plan.name ?? plan.id}</h3>
          <Pill status={plan.status} />
        </div>
        <Progress done={counts.done} total={counts.total} text={progressText(counts)} />
        {planReason !== null && <p className="plan-panel-reason">{planReason}</p>}
      </header>

      {(plan.status === "done" || plan.status === "stopped" || waitsForItself) && (
        <div className="plan-panel-moves">
          {plan.status === "done" && (
            <div className="plan-panel-apply">
              <p className="plan-panel-apply-note">
                All of it is checked. Apply puts it on the branch you're on.
              </p>
              <label className="plan-panel-field" htmlFor="plan-panel-mode">
                How it lands
              </label>
              <select
                id="plan-panel-mode"
                value={mode}
                onChange={(e) => setMode(e.target.value as ApplyMode)}
              >
                {MODES.map((m) => (
                  <option key={m.value} value={m.value}>
                    {m.label}
                  </option>
                ))}
              </select>
              <ActButton
                label="Apply"
                tone="primary"
                onAct={() => onAct({ do: "apply", mode, force: false })}
              />
            </div>
          )}
          {waitsForItself && (
            <ActButton label="Try again" tone="primary" onAct={() => onAct({ do: "retry" })} />
          )}
          {plan.status === "stopped" && (
            <p className="plan-panel-stopped">
              {`Its process is gone: ork plan run --resume ${plan.id} carries on.`}
            </p>
          )}
        </div>
      )}

      {attention.length > 0 && (
        <section className="plan-panel-orders plan-panel-attention">
          {attention.map(card)}
        </section>
      )}

      <p className="plan-panel-graph-note">Each box is a piece. Tap one to see it.</p>
      <div className="plan-panel-graph">{graph}</div>

      {belowGraph.length > 0 && (
        <section className="plan-panel-orders plan-panel-picked">{belowGraph.map(card)}</section>
      )}

      {(detail.findings.length > 0 || detail.reviewed || unread !== null) && (
        <section className="plan-panel-findings">
          <h2>{SECOND_MODEL_HEADING}</h2>
          {unread !== null && <p className="plan-panel-findings-empty">{unread}</p>}
          {detail.findings.length === 0 && unread === null ? (
            <p className="plan-panel-findings-empty">{SECOND_MODEL_EMPTY}</p>
          ) : (
            <ul className="plan-panel-findings-list">
              {detail.findings.map((finding) => (
                <FindingItem key={finding.number} finding={finding} />
              ))}
            </ul>
          )}
        </section>
      )}

      {(live || DISCARDABLE.includes(plan.status)) && (
        <div className="plan-panel-moves plan-panel-end">
          {live && (
            <ActButton
              label="Cancel"
              tone="danger"
              confirm="Stop the plan and its pieces? Their work stays."
              onAct={() => onAct({ do: "cancel" })}
            />
          )}
          {DISCARDABLE.includes(plan.status) && (
            <ActButton
              label="Discard"
              tone="danger"
              confirm="The plan's branch and its pieces' work will be gone. Discard it?"
              onAct={() => onAct({ do: "discard" })}
            />
          )}
        </div>
      )}

      <details className="plan-panel-details">
        <summary>Details</summary>
        <div className="plan-panel-details-body">
          <p className="plan-panel-branch">{detail.branch}</p>
          {detail.checks.length > 0 && (
            <div className="plan-panel-checks">
              <p>Checked after each piece:</p>
              <ul>
                {detail.checks.map((check) => (
                  <li key={check}>{check}</li>
                ))}
              </ul>
            </div>
          )}
          {detail.width !== null && <p className="plan-panel-width">{widthLine(detail)}</p>}
          <p className="plan-panel-id">{plan.id}</p>
          {plan.reason !== null && <p className="plan-panel-raw-reason">{plan.reason}</p>}
        </div>
      </details>
    </section>
  );
}

function FindingItem({ finding }: { finding: PlanFindingView }) {
  const outcome = findingOutcome(finding.outcome);
  return (
    <li className="plan-panel-finding">
      <p className="plan-panel-finding-text">{finding.what}</p>
      <p className="plan-panel-finding-where">
        {finding.order} · {finding.path}
        {finding.line > 0 ? `:${finding.line}` : ""}
      </p>
      {outcome !== null && <p className="plan-panel-finding-outcome">{outcome}</p>}
      {finding.case !== "" && (
        <details className="plan-panel-finding-case">
          <summary>{FINDING_CASE_SUMMARY}</summary>
          <p className="plan-panel-finding-case-text">{finding.case}</p>
        </details>
      )}
    </li>
  );
}

function OrderCard({
  order,
  live,
  onAct,
  onOpenJob,
}: {
  order: OrderNode;
  live: boolean;
  onAct: (action: PlanAction) => Promise<void>;
  onOpenJob: (id: string) => void;
}) {
  const job = order.job;
  // A detail that's only a code (max_turns) is said as a sentence; anything longer is there in full.
  const said = order.detail !== null && reasonText(order.detail) !== order.detail;
  const why = said ? reasonText(order.detail) : reasonText(order.reason);
  return (
    <article className="plan-panel-order" data-piece={order.id} aria-label={`order ${order.id}`}>
      <div className="plan-panel-order-head">
        <span className="plan-panel-order-id">{order.id}</span>
        <Pill status={order.status} />
        {job !== null && (
          <button type="button" className="btn plan-panel-job" onClick={() => onOpenJob(job)}>
            See its work
          </button>
        )}
      </div>
      <div className="plan-panel-goal">{order.goal}</div>
      {order.needs.length > 0 && (
        <p className="plan-panel-needs">{`Comes after: ${order.needs.join(", ")}`}</p>
      )}
      {order.status === "held" && why !== null && (
        <p className="plan-panel-order-reason">{why}</p>
      )}
      {order.detail !== null && order.status === "waiting" && (
        <p className="plan-panel-question">{order.detail}</p>
      )}
      {order.detail !== null && order.status !== "waiting" && !said && (
        <details className="plan-panel-error-details" open={order.detail.length < 300}>
          <summary>What went wrong, in full</summary>
          <pre className="plan-panel-detail">{order.detail}</pre>
        </details>
      )}
      {live && (
        <div className="plan-panel-order-moves">
          {order.status === "held" && (
            <>
              {order.refused_writes.length > 0 && (
                <RefusedWrites order={order} onAct={onAct} />
              )}
              <RetryForm order={order} onAct={onAct} />
            </>
          )}
          {order.status === "waiting" && (
            <div className="plan-panel-asks">
              <span>It asks you something</span>
              {job !== null && (
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => onOpenJob(job)}
                >
                  Answer it
                </button>
              )}
            </div>
          )}
          {order.status !== "merged" && order.status !== "dropped" && (
            <ActButton
              label="Drop"
              tone="danger"
              confirm="Drop this piece and what needs it?"
              onAct={() => onAct({ do: "drop", order: order.id })}
            />
          )}
        </div>
      )}
    </article>
  );
}

function RefusedWrites({
  order,
  onAct,
}: {
  order: OrderNode;
  onAct: (action: PlanAction) => Promise<void>;
}) {
  const [unchecked, setUnchecked] = useState<Set<string>>(() => new Set());
  const canKeep = order.reason !== null && KEEP_REASONS.includes(order.reason);
  const scope = order.refused_writes.filter((file) => !unchecked.has(file));

  function toggle(file: string, allow: boolean) {
    setUnchecked((before) => {
      const next = new Set(before);
      if (allow) next.delete(file);
      else next.add(file);
      return next;
    });
  }

  return (
    <section className="plan-panel-refused" aria-label="Files outside its scope">
      <h4 className="plan-panel-refused-title">It wanted to change files it wasn't allowed to</h4>
      <ul className="plan-panel-refused-files">
        {order.refused_writes.map((file) => (
          <li key={file}>
            <label className="plan-panel-check plan-panel-refused-file">
              <input
                type="checkbox"
                checked={!unchecked.has(file)}
                onChange={(e) => toggle(file, e.target.checked)}
              />
              <span>{file}</span>
            </label>
          </li>
        ))}
      </ul>
      <ActButton
        label={canKeep ? "Allow these and go on" : "Allow these and try again"}
        tone="primary"
        disabled={scope.length === 0}
        onAct={() => {
          const action: Extract<PlanAction, { do: "retry" }> = {
            do: "retry",
            order: order.id,
            scope,
          };
          if (canKeep) action.keep = true;
          return onAct(action);
        }}
      />
    </section>
  );
}

function RetryForm({
  order,
  onAct,
}: {
  order: OrderNode;
  onAct: (action: PlanAction) => Promise<void>;
}) {
  const [context, setContext] = useState("");
  const [role, setRole] = useState("");
  const [sameJob, setSameJob] = useState(false);
  const [keep, setKeep] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const canKeep = order.reason !== null && KEEP_REASONS.includes(order.reason);
  const canMerge = !canKeep;
  const contextId = `plan-panel-context-${order.id}`;
  const roleId = `plan-panel-role-${order.id}`;

  async function submit(e: FormEvent) {
    e.preventDefault();
    setError(null);
    setBusy(true);
    const action: Extract<PlanAction, { do: "retry" }> = { do: "retry", order: order.id };
    if (canMerge && sameJob) {
      action.same_job = true;
    } else {
      const c = context.trim();
      const r = role.trim();
      if (c !== "") action.context = c;
      if (r !== "") action.role = r;
    }
    if (canKeep && keep) action.keep = true;
    try {
      await onAct(action);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      className="plan-panel-retry"
      aria-label="Try again"
      onSubmit={(e) => {
        void submit(e);
      }}
    >
      <h4 className="plan-panel-retry-title">Try again</h4>
      <label className="plan-panel-field" htmlFor={contextId}>
        What to do differently
      </label>
      <textarea
        id={contextId}
        value={context}
        rows={2}
        disabled={canMerge && sameJob}
        onChange={(e) => setContext(e.target.value)}
      />
      <label className="plan-panel-field" htmlFor={roleId}>
        Role
      </label>
      <input
        id={roleId}
        type="text"
        value={role}
        disabled={canMerge && sameJob}
        onChange={(e) => setRole(e.target.value)}
      />
      {canKeep && (
        <label className="plan-panel-check">
          <input
            type="checkbox"
            checked={keep}
            onChange={(e) => setKeep(e.target.checked)}
          />
          Go on from its last work
        </label>
      )}
      {canMerge && (
        <label className="plan-panel-check">
          <input
            type="checkbox"
            checked={sameJob}
            onChange={(e) => setSameJob(e.target.checked)}
          />
          Merge the same job again
        </label>
      )}
      <button type="submit" className="btn btn-primary" disabled={busy}>
        {busy ? "Retry…" : "Retry"}
      </button>
      {error !== null && (
        <span className="plan-panel-error" role="alert">
          {error}
        </span>
      )}
    </form>
  );
}
