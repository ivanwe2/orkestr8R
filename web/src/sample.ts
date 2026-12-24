// Sample answers for the tests: a plan with three orders (one merged, one running, one held), a job
// that asks, one ready to apply, and a local and a cloud model.

import type { JobDetail, JobRow, PlanDetail, PlanRow, Scoreboard, State } from "./types";

const row: JobRow = {
  id: "aaaa",
  status: "running",
  goal: "Add a CSV parser",
  role: "muse",
  model: "muse-agents",
  server: "box",
  place: "local",
  created_at: "2026-12-22T10:00:00Z",
  seconds: 95,
  turns: 7,
  max_turns: 40,
  tokens_in: 120_000,
  tokens_out: 4_200,
  cost: null,
  speed: 61.5,
  reason: null,
  readonly: false,
  plan: "p-demo",
  order: "parser",
  note: null,
};

export const running: JobRow = row;

export const asking: JobRow = {
  ...row,
  id: "bbbb",
  status: "waiting",
  goal: "Rename the settings file",
  speed: null,
  plan: null,
  order: null,
};

export const passed: JobRow = {
  ...row,
  id: "cccc",
  status: "passed",
  goal: "Write the docs for ork serve",
  role: "merc-deepseek",
  model: "deepseek/deepseek-v4.1-flash-1214",
  server: "openrouter",
  place: "cloud",
  cost: 0.0123,
  speed: null,
  plan: null,
  order: null,
};

export const held: JobRow = {
  ...row,
  id: "dddd",
  status: "passed",
  goal: "Use the parser in the import command",
  speed: null,
  order: "import",
  note: "held: conflict",
};

export const plan: PlanRow = {
  id: "p-demo",
  name: "csv-import",
  status: "waiting",
  reason: null,
  merged: 1,
  total: 3,
  created_at: "2026-12-22T09:59:00Z",
};

export const state: State = {
  repo: "orkestr8R",
  branch: "main",
  version: "0.8.0",
  now: "2026-12-22T10:01:35Z",
  jobs: [running, held, asking, passed],
  plans: [plan],
  servers: [
    { name: "box", place: "local", running: 2, drained: false },
    { name: "openrouter", place: "cloud", running: 0, drained: false },
  ],
  models: [
    {
      model: "muse-agents",
      server: "box",
      place: "local",
      calls: 42,
      tokens_in: 910_000,
      tokens_out: 31_000,
      speed: 74.2,
      cost: null,
      running: 1,
      live_speed: 61.5,
    },
    {
      model: "deepseek/deepseek-v4.1-flash-1214",
      server: "openrouter",
      place: "cloud",
      calls: 12,
      tokens_in: 240_000,
      tokens_out: 9_000,
      speed: 58.1,
      cost: 0.0123,
      running: 0,
      live_speed: null,
    },
  ],
};

export const jobDetail: JobDetail = {
  job: passed,
  goal: "Write the docs for ork serve\n\nOne section in docs/cli.md.",
  branch: "ork/cccc",
  summary: "Added a section on ork serve to docs/cli.md.",
  open_questions: [],
  files: [{ path: "docs/cli.md", added: 24, removed: 1 }],
  checks: [
    { cmd: "cargo fmt --check", exit: 0, seconds: 0.8, tail: "" },
    { cmd: "cargo test guide::", exit: 101, seconds: 12.4, tail: "test guide::sync ... FAILED" },
  ],
  track: [
    { kind: "turn", turn: 1, tools: 3, failed: 0 },
    { kind: "turn", turn: 2, tools: 1, failed: 1 },
    { kind: "finish" },
    { kind: "check", passed: false },
    { kind: "repair" },
    { kind: "turn", turn: 3, tools: 1, failed: 0 },
    { kind: "check", passed: true },
  ],
  context: [6_000, 14_000, 21_000],
  context_tokens: 131_072,
  lines: ["#1 read_file docs/cli.md", "#2 edit_file docs/cli.md", "check cargo fmt --check passed"],
  review: [],
  review_no_answer: null,
  checks_pass: false,
};

export const askingDetail: JobDetail = {
  ...jobDetail,
  job: asking,
  goal: "Rename the settings file",
  open_questions: ["Should the old name still be read?"],
  files: [],
  checks: [],
};

export const planDetail: PlanDetail = {
  plan,
  branch: "ork/p-demo",
  checks: ["cargo test"],
  orders: [
    {
      id: "types",
      goal: "The record types",
      needs: [],
      status: "merged",
      job: "eeee",
      role: "muse",
      reason: null,
      detail: null,
      recovered: 0,
      refused_writes: [],
    },
    {
      id: "parser",
      goal: "Add a CSV parser",
      needs: ["types"],
      status: "running",
      job: "aaaa",
      role: "muse",
      reason: null,
      detail: null,
      recovered: 0,
      refused_writes: [],
    },
    {
      id: "import",
      goal: "Use the parser in the import command",
      needs: ["types", "parser"],
      status: "held",
      job: "dddd",
      role: "muse",
      reason: "conflict",
      detail: "src/import.rs conflicts with what parser merged",
      recovered: 1,
      refused_writes: [],
    },
  ],
  width: null,
  findings: [],
  unreviewed: [],
  reviewed: false,
};

export const scoreboard: Scoreboard = {
  rows: [
    {
      key: "muse-agents @ box",
      kind: null,
      n: 33,
      first_try: 0.94,
      passed: 0.94,
      applied: 0.21,
      avg_minutes: 4.7,
      cost: null,
      errors: 3,
      few: false,
    },
    {
      key: "muse-agents @ box",
      kind: "test",
      n: 4,
      first_try: 1,
      passed: 1,
      applied: null,
      avg_minutes: 1.2,
      cost: null,
      errors: 0,
      few: true,
    },
  ],
};

export const diff = `diff --git a/docs/cli.md b/docs/cli.md
index 1111111..2222222 100644
--- a/docs/cli.md
+++ b/docs/cli.md
@@ -1,3 +1,4 @@
 # The CLI
-old line
+new line
+another line
`;
