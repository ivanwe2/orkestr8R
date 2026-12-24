// The contract between `ork serve` (src/web/) and the page: what the API answers and what it takes.
// The Rust side serializes structs with these names and fields (src/web/view.rs); neither side
// changes without the other. docs/plan-v0.8.md has the routes. Times are RFC 3339, in UTC.

export type JobStatus =
  | "queued"
  | "running"
  | "waiting" // its model asked a question
  | "passed"
  | "failed_checks"
  | "gave_up"
  | "error"
  | "applied"
  | "discarded";

/** `stopped`: it says running, but its process is gone. */
export type PlanStatus = "running" | "waiting" | "done" | "error" | "applied" | "discarded" | "stopped";

export type OrderStatus =
  | "pending"
  | "ready"
  | "running"
  | "merging"
  | "verifying"
  | "merged"
  | "held"
  | "waiting"
  | "dropped";

export type Place = "local" | "cloud";

/** GET /api/state: everything the page shows at a glance. Asked every second. */
export interface State {
  repo: string;
  /** The branch the checkout is on: where an apply lands. */
  branch: string | null;
  version: string;
  now: string;
  /** A plan's jobs together, the newest first otherwise, as `ork tui` lists them. */
  jobs: JobRow[];
  /** Newest first. */
  plans: PlanRow[];
  models: ModelRow[];
  servers: ServerRow[];
}

export interface ServerRow {
  name: string;
  place: Place | null;
  /** This repo's jobs that run there. */
  running: number;
  /** Given back (`ork drain`): nothing new starts there. */
  drained: boolean;
}

/** POST /api/servers/{name}/drain: `now` moves what runs there to other models. */
export interface ServerAction {
  on: boolean;
  now: boolean;
}

export interface JobRow {
  id: string;
  status: JobStatus;
  /** The first line of its goal. */
  goal: string;
  role: string | null;
  model: string | null;
  server: string | null;
  place: Place | null;
  created_at: string;
  /** How long it has run, or ran. */
  seconds: number;
  turns: number;
  max_turns: number;
  tokens_in: number;
  tokens_out: number;
  cost: number | null;
  /** The speed of its last request; null when it isn't running. */
  speed: number | null;
  reason: string | null;
  /** An investigation or a draft: nothing to diff or apply. */
  readonly: boolean;
  plan: string | null;
  order: string | null;
  /** How its order stands: "merged", "held: conflict", "asks", "verifier"… */
  note: string | null;
}

/** GET /api/jobs/{id} */
export interface JobDetail {
  job: JobRow;
  goal: string;
  branch: string;
  summary: string;
  /** For a waiting job, the first one is what it asks you. */
  open_questions: string[];
  files: FileChange[];
  checks: Check[];
  track: Mark[];
  /** The prompt size of each request, in tokens. */
  context: number[];
  /** What the role's context holds, when the config says. */
  context_tokens: number | null;
  /** Its last events as text, the newest last; at most 200. */
  lines: string[];
  review: ReviewFinding[];
  review_no_answer: string | null;
  checks_pass: boolean;
}

export interface ReviewFinding {
  path: string;
  line: number;
  what: string;
  case: string;
}

export interface FileChange {
  path: string;
  added: number;
  removed: number;
}

export interface Check {
  cmd: string;
  exit: number;
  seconds: number;
  /** The end of its output. */
  tail: string;
}

export type Mark =
  | { kind: "turn"; turn: number; tools: number; failed: number }
  | { kind: "finish" }
  | { kind: "check"; passed: boolean }
  | { kind: "repair" };

/** GET /api/jobs/{id}/diff */
export interface Diff {
  /** A unified diff, cut at 400,000 characters. */
  diff: string;
  truncated: boolean;
}

export interface PlanRow {
  id: string;
  name: string | null;
  status: PlanStatus;
  reason: string | null;
  merged: number;
  total: number;
  created_at: string;
}

/** GET /api/plans/{id} */
export interface PlanDetail {
  plan: PlanRow;
  branch: string;
  checks: string[];
  /** In the plan's order. */
  orders: OrderNode[];
  /** Once it ended. */
  width: PlanWidth | null;
  findings: PlanFindingView[];
  unreviewed: string[];
  reviewed: boolean;
}

export interface PlanFindingView {
  number: number;
  order: string;
  path: string;
  line: number;
  what: string;
  case: string;
  outcome: string | null;
}

export interface OrderNode {
  id: string;
  goal: string;
  needs: string[];
  status: OrderStatus;
  /** Its latest job. */
  job: string | null;
  role: string | null;
  reason: string | null;
  /** Why it's held, or what it asks. */
  detail: string | null;
  recovered: number;
  /** Files its latest job tried to change outside its scope: what the order may have needed. */
  refused_writes: string[];
}

export interface PlanWidth {
  wall_s: number;
  job_s: number;
  average: number;
  /** The share of the time (0 to 1) with three or more running. */
  share_3: number;
}

/** One model on one server, over every job of this repo, running ones included. */
export interface ModelRow {
  model: string;
  server: string;
  place: Place | null;
  calls: number;
  tokens_in: number;
  tokens_out: number;
  /** Output tokens a second, over all its requests. */
  speed: number | null;
  cost: number | null;
  /** The jobs it runs right now, and their last speeds added up. */
  running: number;
  live_speed: number | null;
}

/** GET /api/scoreboard: how often each model passes. */
export interface Scoreboard {
  rows: ScoreRow[];
}

export interface ScoreRow {
  /** "model @ server" */
  key: string;
  /** null: every kind together. */
  kind: string | null;
  n: number;
  /** Shares, 0 to 1. */
  first_try: number | null;
  passed: number | null;
  applied: number | null;
  avg_minutes: number | null;
  cost: number | null;
  errors: number;
  /** Fewer than ten jobs: too few to trust. */
  few: boolean;
}

export type ApplyMode = "merge" | "squash" | "patch";

/** POST /api/jobs/{id}/{do}, with the other fields as the body. */
export type JobAction =
  | { do: "answer"; answer: string }
  | { do: "apply"; mode: ApplyMode; force: boolean }
  | { do: "discard" }
  | { do: "cancel" };

/** POST /api/plans/{id}/{do}, with the other fields as the body. */
export type PlanAction =
  /** Without an order: the plan itself, when it waits because its own checks fail. */
  | {
      do: "retry";
      order?: string;
      context?: string;
      role?: string;
      same_job?: boolean;
      /** More files (globs) its next job may change. */
      scope?: string[];
      /** Start from the last job's work instead of the plan's branch. */
      keep?: boolean;
    }
  | { do: "drop"; order: string }
  | { do: "apply"; mode: ApplyMode; force: boolean }
  | { do: "discard" }
  | { do: "cancel" };

/** Any answer that isn't a 2xx. */
export interface ApiError {
  error: string;
}
