import { useEffect, useId, useRef, useState } from "react";
import type { ReactNode } from "react";
import { ActButton, Pill } from "./kit";
import { duration, money, shortModel, tokens } from "./format";
import type { ApplyMode, JobAction, JobDetail, JobRow, ReviewFinding } from "./types";
import {
  CHECKS_PASS_SENTENCE,
  FINDING_CASE_SUMMARY,
  SECOND_MODEL_HEADING,
  SECOND_MODEL_NO_ANSWER,
  reasonText,
  standing,
} from "./words";
import "./JobPanel.css";

/** One sentence on how the job stands, in plain words. */
export function jobSentence(job: JobRow): string {
  // Its own checks passed, but its piece can't go in: that's what matters.
  const held = /^held: (\w+)/.exec(job.note ?? "")?.[1];
  if (job.status === "passed" && held !== undefined) {
    return `${reasonText(held)} It ran for ${duration(job.seconds)}.`;
  }
  switch (job.status) {
    case "running":
      return `Working for ${duration(job.seconds)}, turn ${job.turns} of ${job.max_turns}.`;
    case "queued":
      return "Waiting for its turn.";
    case "waiting":
      return "It asks you something.";
    case "passed":
    case "applied":
      return job.cost === null
        ? `Done in ${duration(job.seconds)}.`
        : `Done in ${duration(job.seconds)} for ${money(job.cost)}.`;
    case "discarded":
      return "Discarded.";
    case "failed_checks":
    case "gave_up":
    case "error": {
      // A failed check's reason is its command line: the checks further down have it.
      const why =
        job.status === "failed_checks"
          ? reasonText(job.status)
          : (reasonText(job.reason) ?? reasonText(job.status));
      return why === null
        ? `It ran for ${duration(job.seconds)}.`
        : `${why} It ran for ${duration(job.seconds)}.`;
    }
  }
}

/**
 * A <details> whose open state the person controls: it starts at `initial` for
 * each `resetKey`, and stays as they left it when new props come in.
 */
function useDetailsOpen(initial: boolean, resetKey: string) {
  const [open, setOpen] = useState(initial);
  useEffect(() => {
    setOpen(initial);
  }, [resetKey]);
  return [open, setOpen] as const;
}

function FindingItem({ finding }: { finding: ReviewFinding }) {
  return (
    <li className="job-panel-finding">
      <p className="job-panel-finding-text">{finding.what}</p>
      <p className="job-panel-finding-where">
        {finding.path}
        {finding.line > 0 ? `:${finding.line}` : ""}
      </p>
      {finding.case !== "" && (
        <details className="job-panel-finding-case">
          <summary>{FINDING_CASE_SUMMARY}</summary>
          <p className="job-panel-finding-case-text">{finding.case}</p>
        </details>
      )}
    </li>
  );
}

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
  const [trackOpen, setTrackOpen] = useDetailsOpen(
    job.status === "running",
    `${job.id}:${job.status}`,
  );
  const [numbersOpen, setNumbersOpen] = useDetailsOpen(false, job.id);
  const [eventsOpen, setEventsOpen] = useDetailsOpen(false, job.id);

  useEffect(() => {
    setMode("merge");
  }, [job.id]);

  useEffect(() => {
    const el = linesRef.current;
    if (el && stickRef.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [detail.lines, eventsOpen]);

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
  const hasMoves = isWaiting || canCancel || canApply || canDiscard;

  return (
    <article className="job-panel">
      <header className="job-panel-header">
        <div className="job-panel-heading">
          <Pill status={standing(job, false)} />
        </div>
        <h2 className="job-panel-title">{firstLine}</h2>
        <p className="job-panel-sentence">{jobSentence(job)}</p>
        {job.plan !== null && (
          <button
            type="button"
            className="btn job-panel-plan"
            onClick={() => onOpenPlan(job.plan as string)}
          >
            Part of a plan: see it all
          </button>
        )}
        {landsWithPlan && (
          <p className="job-panel-lands">Its work goes in together with the rest of the plan.</p>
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

      {detail.summary !== "" && (
        <section className="job-panel-summary">
          <h2>What it did</h2>
          <p>{detail.summary}</p>
        </section>
      )}

      {detail.checks_pass && <p className="job-panel-checks-pass">{CHECKS_PASS_SENTENCE}</p>}

      {(detail.review.length > 0 || detail.review_no_answer !== null) && (
        <section className="job-panel-findings">
          <h2>{SECOND_MODEL_HEADING}</h2>
          {detail.review_no_answer !== null && (
            <p className="job-panel-findings-empty">{SECOND_MODEL_NO_ANSWER}</p>
          )}
          {detail.review.length > 0 && (
            <ul className="job-panel-findings-list">
              {detail.review.map((finding, i) => (
                <FindingItem key={`${finding.path}:${finding.line}:${i}`} finding={finding} />
              ))}
            </ul>
          )}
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

      {track !== null && track !== undefined && (
        <details
          className="job-panel-track-details"
          open={trackOpen}
          onToggle={(e) => setTrackOpen(e.currentTarget.open)}
        >
          <summary>Turn by turn</summary>
          <div className="job-panel-track">{track}</div>
        </details>
      )}

      <details
        className="job-panel-numbers"
        open={numbersOpen}
        onToggle={(e) => setNumbersOpen(e.currentTarget.open)}
      >
        <summary>Numbers</summary>
        <dl className="job-panel-meta">
          <div>
            <dt>job</dt>
            <dd>{job.id}</dd>
          </div>
          {job.order && (
            <div>
              <dt>piece</dt>
              <dd>{job.order}</dd>
            </div>
          )}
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
      </details>

      {longGoal && (
        <details className="job-panel-goal">
          <summary>The whole goal</summary>
          <p className="job-panel-goal-text">{detail.goal}</p>
        </details>
      )}

      {detail.lines.length > 0 && (
        <details
          className="job-panel-events"
          open={eventsOpen}
          onToggle={(e) => {
            // Opened, it starts at the last line: that's what just happened.
            stickRef.current = true;
            setEventsOpen(e.currentTarget.open);
          }}
        >
          <summary>Events</summary>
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
        </details>
      )}
    </article>
  );
}
