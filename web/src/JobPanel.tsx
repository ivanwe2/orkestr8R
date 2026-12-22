import { useEffect, useId, useRef, useState } from "react";
import type { ReactNode } from "react";
import { ActButton, Pill } from "./kit";
import { duration, money, shortModel, tokens } from "./format";
import type { ApplyMode, JobAction, JobDetail } from "./types";
import "./JobPanel.css";

export function JobPanel({
  detail,
  track,
  diff,
  onAct,
  onOpenPlan,
}: {
  detail: JobDetail;
  track: ReactNode;
  diff: ReactNode;
  onAct: (action: JobAction) => Promise<void>;
  onOpenPlan: (id: string) => void;
}) {
  const { job } = detail;
  const [answer, setAnswer] = useState("");
  const [mode, setMode] = useState<ApplyMode>("merge");
  const linesRef = useRef<HTMLPreElement | null>(null);
  const stickRef = useRef(true);
  const answerId = useId();
  const modeId = useId();

  useEffect(() => {
    setMode("merge");
  }, [job.id]);

  useEffect(() => {
    const el = linesRef.current;
    if (el && stickRef.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [detail.lines]);

  const firstLine = detail.goal.split("\n")[0] || job.goal;
  // The title is cut at three lines: a goal that may not fit is there whole, further down.
  const longGoal = detail.goal.trim() !== firstLine.trim() || firstLine.length > 120;
  const trimmedAnswer = answer.trim();

  const isWaiting = job.status === "waiting";
  const canCancel = job.status === "queued" || job.status === "running" || isWaiting;
  const canApply =
    !job.readonly &&
    !job.plan &&
    (job.status === "passed" || job.status === "failed_checks" || job.status === "gave_up");
  const applyAnyway = job.status === "failed_checks" || job.status === "gave_up";
  const canDiscard =
    !job.plan &&
    (job.status === "passed" ||
      job.status === "failed_checks" ||
      job.status === "gave_up" ||
      job.status === "error" ||
      isWaiting);
  const landsWithPlan =
    job.plan !== null && job.status !== "applied" && job.status !== "discarded";
  const hasMoves = isWaiting || canCancel || canApply || landsWithPlan || canDiscard;

  return (
    <article className="job-panel">
      <header className="job-panel-header">
        <div className="job-panel-heading">
          <span className="job-panel-id">{job.id}</span>
          <Pill status={job.status} />
        </div>
        <h2 className="job-panel-title">{firstLine}</h2>
        <dl className="job-panel-meta">
          <div>
            <dt>role</dt>
            <dd>{job.role ?? "-"}</dd>
          </div>
          <div>
            <dt>model</dt>
            <dd>{shortModel(job.model)}</dd>
          </div>
          <div>
            <dt>server</dt>
            <dd>{job.server ?? "-"}</dd>
          </div>
          <div>
            <dt>place</dt>
            <dd>{job.place ?? "-"}</dd>
          </div>
          <div>
            <dt>duration</dt>
            <dd>{duration(job.seconds)}</dd>
          </div>
          <div>
            <dt>tokens in</dt>
            <dd>{tokens(job.tokens_in)}</dd>
          </div>
          <div>
            <dt>tokens out</dt>
            <dd>{tokens(job.tokens_out)}</dd>
          </div>
          <div>
            <dt>cost</dt>
            <dd>{money(job.cost)}</dd>
          </div>
          <div>
            <dt>branch</dt>
            <dd>{detail.branch}</dd>
          </div>
        </dl>
        {job.reason !== null && <p className="job-panel-reason">{job.reason}</p>}
        {job.plan !== null && (
          <button
            type="button"
            className="btn job-panel-plan"
            onClick={() => onOpenPlan(job.plan as string)}
          >
            {job.order ? `part of ${job.plan}, order ${job.order}` : `part of ${job.plan}`}
          </button>
        )}
      </header>

      {hasMoves && (
        <div className="job-panel-moves">
          {isWaiting && (
            <div className="job-panel-answer">
              {detail.open_questions[0] !== undefined && (
                <p className="job-panel-question">{detail.open_questions[0]}</p>
              )}
              <label className="job-panel-answer-label" htmlFor={answerId}>
                Your answer
              </label>
              <textarea
                id={answerId}
                className="job-panel-answer-input"
                value={answer}
                onChange={(e) => setAnswer(e.target.value)}
              />
              <ActButton
                label="Answer"
                tone="primary"
                disabled={trimmedAnswer === ""}
                onAct={async () => {
                  await onAct({ do: "answer", answer: trimmedAnswer });
                  setAnswer("");
                }}
              />
            </div>
          )}

          {canApply && (
            <div className="job-panel-apply">
              <label className="job-panel-mode" htmlFor={modeId}>
                How it lands
              </label>
              <select
                id={modeId}
                className="job-panel-mode-select"
                value={mode}
                onChange={(e) => setMode(e.target.value as ApplyMode)}
              >
                <option value="merge">merge commit</option>
                <option value="squash">one commit</option>
                <option value="patch">uncommitted changes</option>
              </select>
              {applyAnyway ? (
                <ActButton
                  label="Apply anyway"
                  tone="danger"
                  confirm="Its checks didn't pass. Apply it anyway?"
                  onAct={() => onAct({ do: "apply", mode, force: true })}
                />
              ) : (
                <ActButton
                  label="Apply"
                  tone="primary"
                  onAct={() => onAct({ do: "apply", mode, force: false })}
                />
              )}
            </div>
          )}

          {landsWithPlan && <p className="job-panel-lands">It lands with its plan</p>}

          {canCancel && (
            <ActButton
              label="Cancel"
              tone="danger"
              confirm="Cancel it?"
              onAct={() => onAct({ do: "cancel" })}
            />
          )}

          {canDiscard && (
            <ActButton
              label="Discard"
              tone="danger"
              confirm="Its work will be gone. Discard it?"
              onAct={() => onAct({ do: "discard" })}
            />
          )}
        </div>
      )}

      {track !== null && track !== undefined && <div className="job-panel-track">{track}</div>}

      {detail.summary !== "" && (
        <section className="job-panel-summary">
          <h2>Summary</h2>
          <p>{detail.summary}</p>
        </section>
      )}

      {!isWaiting && detail.open_questions.length > 0 && (
        <section className="job-panel-questions">
          <h2>Open questions</h2>
          <ul>
            {detail.open_questions.map((q, i) => (
              <li key={i}>{q}</li>
            ))}
          </ul>
        </section>
      )}

      {detail.checks.length > 0 && (
        <section className="job-panel-checks">
          <h2>Checks</h2>
          <ul>
            {detail.checks.map((check, i) => {
              const passed = check.exit === 0;
              return (
                <li key={i} className="job-panel-check">
                  <span className="job-panel-check-cmd">{check.cmd}</span>
                  <span
                    className={
                      passed ? "job-panel-check-passed" : "job-panel-check-failed"
                    }
                  >
                    {passed ? "passed" : `exit ${check.exit}`}
                  </span>
                  <span className="job-panel-check-seconds">{duration(check.seconds)}</span>
                  {!passed && check.tail !== "" && (
                    <pre className="job-panel-check-tail">{check.tail}</pre>
                  )}
                  {passed && check.tail !== "" && (
                    <details className="job-panel-check-output">
                      <summary>output</summary>
                      <pre className="job-panel-check-tail">{check.tail}</pre>
                    </details>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      )}

      {detail.files.length > 0 && (
        <section className="job-panel-files">
          <h2>Files</h2>
          <ul>
            {detail.files.map((file) => (
              <li key={file.path} className="job-panel-file">
                <span className="job-panel-file-path">{file.path}</span>
                <span className="job-panel-file-added">+{file.added}</span>
                <span className="job-panel-file-removed">-{file.removed}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {diff !== null && diff !== undefined && <div className="job-panel-diff">{diff}</div>}

      {longGoal && (
        <details className="job-panel-goal">
          <summary>The whole goal</summary>
          <p className="job-panel-goal-text">{detail.goal}</p>
        </details>
      )}

      {detail.lines.length > 0 && (
        <section className="job-panel-events">
          <h2>Events</h2>
          <pre
            ref={linesRef}
            className="job-panel-lines"
            tabIndex={0}
            onScroll={(e) => {
              const el = e.currentTarget;
              stickRef.current =
                el.scrollTop + el.clientHeight >= el.scrollHeight - 24;
            }}
          >
            {detail.lines.join("\n")}
          </pre>
        </section>
      )}
    </article>
  );
}
