import { percent, plural, tokens } from "./format";
import type { Mark } from "./types";
import "./Track.css";

const SPARK_WIDTH = 100;
const SPARK_HEIGHT = 36;
const SPARK_PAD = 2;

function labelOf(mark: Mark): string {
  if (mark.kind === "turn") {
    return `turn ${mark.turn}: ${plural(mark.tools, "tool")}, ${mark.failed} failed`;
  }
  if (mark.kind === "finish") return "finished";
  if (mark.kind === "check") return mark.passed ? "check passed" : "check failed";
  return "repair";
}

function Glyph({ mark }: { mark: Mark }) {
  if (mark.kind === "turn") {
    const height = mark.tools >= 5 ? "high" : mark.tools >= 2 ? "medium" : "low";
    const classes = [
      "track-turn",
      `track-turn-${height}`,
      mark.tools === 0 ? "track-turn-hollow" : "",
      mark.failed > 0 ? "track-turn-failed" : "",
    ]
      .filter(Boolean)
      .join(" ");
    return <span className={classes} aria-hidden="true" />;
  }

  if (mark.kind === "finish") {
    return (
      <svg
        className="track-icon track-finish"
        viewBox="0 0 16 16"
        aria-hidden="true"
        focusable="false"
      >
        <path d="M4 14V2m0 1h8l-2 3 2 3H4" />
      </svg>
    );
  }

  if (mark.kind === "check") {
    return (
      <svg
        className={`track-icon track-check ${mark.passed ? "track-check-passed" : "track-check-failed"}`}
        viewBox="0 0 16 16"
        aria-hidden="true"
        focusable="false"
      >
        <rect x="2" y="2" width="12" height="12" rx="1" fill="currentColor" />
        <path
          className="track-check-symbol"
          d={mark.passed ? "m5 8 2 2 4-4" : "m5.5 5.5 5 5m0-5-5 5"}
        />
      </svg>
    );
  }

  return (
    <svg
      className="track-icon track-repair"
      viewBox="0 0 24 24"
      aria-hidden="true"
      focusable="false"
    >
      <path d="M22.7 19l-9.1-9.1c.9-2.3.4-5-1.5-6.9-2-2-5-2.4-7.4-1.3L9 6 6 9 1.6 4.7C.4 7.1.9 10.1 2.9 12.1c1.9 1.9 4.6 2.4 6.9 1.5l9.1 9.1c.4.4 1 .4 1.4 0l2.3-2.3c.5-.4.5-1.1.1-1.4z" />
    </svg>
  );
}

function Context({ values, limit }: { values: number[]; limit: number | null }) {
  const last = values[values.length - 1] ?? 0;
  const hasLimit = limit !== null && limit > 0;
  const scale = hasLimit ? limit : Math.max(...values, 1);
  const full = hasLimit && last / limit >= 0.75;
  const accent = full ? " track-context-accent" : "";
  const usableWidth = SPARK_WIDTH - SPARK_PAD * 2;
  const usableHeight = SPARK_HEIGHT - SPARK_PAD * 2;
  const points = values.map((value, index) => {
    const x =
      values.length === 1
        ? SPARK_WIDTH / 2
        : SPARK_PAD + (index / (values.length - 1)) * usableWidth;
    const share = Math.max(0, Math.min(value, scale)) / scale;
    const y = SPARK_HEIGHT - SPARK_PAD - share * usableHeight;
    return `${x},${y}`;
  });
  const note = hasLimit
    ? `${tokens(last)} of ${tokens(limit)} tokens (${percent(last / limit)})`
    : `${tokens(last)} tokens`;

  return (
    <div className="track-context">
      <p className="track-context-heading">How full its memory is</p>
      <svg
        className={`track-spark${accent}`}
        viewBox={`0 0 ${SPARK_WIDTH} ${SPARK_HEIGHT}`}
        preserveAspectRatio="none"
        height={SPARK_HEIGHT}
        role="img"
        aria-label="Prompt size by request"
      >
        <polyline points={points.join(" ")} />
        {values.length === 1 && (
          <circle cx={SPARK_WIDTH / 2} cy={points[0]?.split(",")[1]} r="2" />
        )}
      </svg>
      <span className={`track-context-text${accent}`}>{note}</span>
    </div>
  );
}

export function Track({
  marks,
  context,
  contextTokens,
}: {
  marks: Mark[];
  context: number[];
  contextTokens: number | null;
}) {
  if (marks.length === 0 && context.length === 0) {
    return <p className="track-empty">Nothing yet.</p>;
  }

  return (
    <div className="track">
      {marks.length > 0 && (
        <p className="track-legend">
          Each bar is one turn: the taller, the more it did; red when something in it failed. The
          flag: it said it was finished. The boxes: the checks.
        </p>
      )}
      {marks.length > 0 && (
        <ol className="track-marks" aria-label="Turns">
          {marks.map((mark, index) => {
            const label = labelOf(mark);
            return (
              <li
                className="track-mark"
                key={`${mark.kind}-${index}`}
                aria-label={label}
                title={label}
              >
                <span className="track-sr-only">{label}</span>
                <Glyph mark={mark} />
              </li>
            );
          })}
        </ol>
      )}
      {context.length > 0 && <Context values={context} limit={contextTokens} />}
    </div>
  );
}
