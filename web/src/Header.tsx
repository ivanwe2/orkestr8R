import { Meter } from "./kit";
import { speed } from "./format";
import type { State } from "./types";
import "./Header.css";

export type Tab = "work" | "models";

const TABS: { id: Tab; label: string }[] = [
  { id: "work", label: "Work" },
  { id: "models", label: "Models" },
];

/** The mark, as in assets/logo/mark.svg. */
function Logo() {
  return (
    <svg className="header-mark" viewBox="0 -9 200 200" aria-hidden="true" focusable="false">
      <g fill="none" stroke="#5DAE3F" strokeWidth="5" strokeLinecap="round">
        <path d="M100 44 L100 12" />
        <path d="M100 44 L76 20" />
        <path d="M100 44 L124 20" />
      </g>
      <g fill="#5DAE3F">
        <circle cx="76" cy="19" r="6" />
        <circle cx="124" cy="19" r="6" />
        <path d="M56 86 L10 62 L50 120 Z" />
        <path d="M144 86 L190 62 L150 120 Z" />
      </g>
      <circle cx="100" cy="10" r="8" fill="#FFB627" />
      <g fill="#0B1208" fillOpacity="0.3">
        <path d="M50 92 L24 76 L48 110 Z" />
        <path d="M150 92 L176 76 L152 110 Z" />
      </g>
      <path
        d="M68 46 Q100 30 132 46 Q146 62 152 84 Q164 116 158 144 Q150 176 100 180 Q50 176 42 144 Q36 116 48 84 Q54 62 68 46 Z"
        fill="#5DAE3F"
      />
      <path
        d="M48 150 Q100 170 152 150 Q150 176 100 180 Q50 176 48 150 Z"
        fill="#0B1208"
        fillOpacity="0.14"
      />
      <path
        d="M54 90 L100 102 L146 90 L144 104 L100 116 L56 104 Z"
        fill="#0B1208"
        fillOpacity="0.5"
      />
      <g fill="#FFB627">
        <path d="M66 108 L92 115 L88 124 L69 119 Z" />
        <path d="M134 108 L108 115 L112 124 L131 119 Z" />
      </g>
      <path d="M96 117 L104 117 L109 132 L91 132 Z" fill="#0B1208" fillOpacity="0.16" />
      <g fill="#0B1208" fillOpacity="0.55">
        <ellipse cx="94" cy="134" rx="3.5" ry="2.5" />
        <ellipse cx="106" cy="134" rx="3.5" ry="2.5" />
      </g>
      <path
        d="M62 152 Q100 164 138 152"
        fill="none"
        stroke="#0B1208"
        strokeOpacity="0.7"
        strokeWidth="5"
        strokeLinecap="round"
      />
      <g fill="#F3EBD2">
        <path d="M68 157 L63 126 Q71 136 82 156 Z" />
        <path d="M132 157 L137 126 Q129 136 118 156 Z" />
      </g>
    </svg>
  );
}

/** What runs right now: how many jobs, and how fast all their models write together. */
function Now({ state }: { state: State }) {
  const count = (status: string) => state.jobs.filter((job) => job.status === status).length;
  const speeds = state.models.flatMap((model) => (model.live_speed === null ? [] : [model.live_speed]));
  const total = speeds.length === 0 ? null : speeds.reduce((sum, one) => sum + one, 0);
  return (
    <div className="header-now">
      <span>
        {state.repo} · {state.branch ?? "no branch"}
      </span>
      <span>
        {count("running") === 0 && count("queued") === 0
          ? "nothing running"
          : `${count("running")} working · ${count("queued")} waiting`}
      </span>
      {total !== null && (
        <span className="header-speed">
          <Meter value={total} max={Math.ceil(total / 100) * 100} label="All models together" />
          {speed(total)}
        </span>
      )}
    </div>
  );
}

/** The wordmark; with a state, what runs and the tabs. */
export function Header({
  state,
  tab,
  onTab,
}: {
  state?: State;
  tab?: Tab;
  onTab?: (tab: Tab) => void;
}) {
  return (
    <header className="header">
      <div className="header-brand">
        <Logo />
        <h1>
          <span className="header-skin">ork</span>estr<span className="header-accent">8</span>R
        </h1>
      </div>
      {onTab && (
        <nav className="header-tabs" role="tablist" aria-label="Views">
          {TABS.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={tab === id}
              onClick={() => onTab(id)}
            >
              {label}
            </button>
          ))}
        </nav>
      )}
      {state && <Now state={state} />}
    </header>
  );
}
