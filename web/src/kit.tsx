// The page's parts: a status pill, a progress bar, a button that acts (and asks first), and an LED
// meter.
// The look is theme.css; the names and props are the contract the other parts build on.

import { useEffect, useRef, useState } from "react";
import "./theme.css";
import { word, type Status } from "./words";

const GREEN: Status[] = ["passed", "done", "merged", "applied"];
const QUIET: Status[] = ["passed", "merged", "applied"];
const PULSE: Status[] = ["running", "merging", "verifying"];
const ACCENT: Status[] = ["waiting"];
const BAD: Status[] = ["held", "failed_checks", "gave_up", "error", "stopped"];

function toneOf(status: Status): "green" | "accent" | "bad" | "muted" {
  if (GREEN.includes(status) || PULSE.includes(status)) return "green";
  if (ACCENT.includes(status)) return "accent";
  if (BAD.includes(status)) return "bad";
  return "muted";
}

export function Pill({ status }: { status: Status }) {
  const tone = toneOf(status);
  const pulse = PULSE.includes(status);
  return (
    <span
      className={`pill pill-${tone}${QUIET.includes(status) ? " pill-quiet" : ""}`}
      data-status={status}
    >
      {pulse && <span className="pill-dot" aria-hidden="true" />}
      {word(status)}
    </span>
  );
}

/** How far something is: a sentence, and a bar under it. */
export function Progress({ done, total, text }: { done: number; total: number; text: string }) {
  const share = total > 0 ? Math.min(1, Math.max(0, done / total)) : 0;
  return (
    <div className="progress">
      <p className="progress-text">{text}</p>
      <div
        className="progress-bar"
        role="progressbar"
        aria-label="Pieces done"
        aria-valuemin={0}
        aria-valuemax={total}
        aria-valuenow={done}
      >
        <span className="progress-fill" style={{ width: `${share * 100}%` }} />
      </div>
    </div>
  );
}

export function ActButton({
  label,
  onAct,
  tone,
  confirm,
  disabled,
}: {
  label: string;
  onAct: () => Promise<void>;
  tone?: "primary" | "danger";
  confirm?: string;
  disabled?: boolean;
}) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  async function run() {
    setAsking(false);
    setError(null);
    setBusy(true);
    try {
      await onAct();
    } catch (e) {
      if (alive.current) {
        setError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      if (alive.current) setBusy(false);
    }
  }

  const toneClass = tone === "primary" ? " btn-primary" : tone === "danger" ? " btn-danger" : "";

  if (asking) {
    return (
      <span className="act-confirm">
        <span>{confirm}</span>
        <button type="button" className="btn btn-primary" onClick={() => void run()}>
          Yes
        </button>
        <button type="button" className="btn" onClick={() => setAsking(false)}>
          No
        </button>
      </span>
    );
  }

  return (
    <span className="act">
      <button
        type="button"
        className={`btn${toneClass}`}
        disabled={disabled || busy}
        onClick={() => {
          if (confirm) setAsking(true);
          else void run();
        }}
      >
        {busy ? `${label}…` : label}
      </button>
      {error !== null && (
        <span className="act-error" role="alert">
          {error}
        </span>
      )}
    </span>
  );
}

const SEGMENTS = 12;

export function Meter({
  value,
  max,
  label,
}: {
  value: number | null;
  max: number;
  label: string;
}) {
  let lit = 0;
  if (value !== null && max > 0) {
    lit = Math.round((Math.max(0, value) / max) * SEGMENTS);
    lit = Math.min(SEGMENTS, Math.max(0, lit));
    if (value > 0 && lit === 0) lit = 1;
  }
  return (
    <span
      className="meter"
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={max}
      aria-valuenow={value ?? 0}
    >
      {Array.from({ length: SEGMENTS }, (_, i) => {
        const on = i < lit;
        const accent = i >= SEGMENTS - 2;
        return (
          <span
            key={i}
            className={`led${on ? (accent ? " led-accent" : " led-on") : ""}`}
            aria-hidden="true"
          />
        );
      })}
    </span>
  );
}
