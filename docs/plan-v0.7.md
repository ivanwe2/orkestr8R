# Plan: v0.7

Drafted 2026-12-21, after v0.6.0, from Ivan's answers and from what ork's own jobs show. The theme is
**one goal in, one checked branch out.**

**v0.7 is meaningful when this works** (Ivan: "that's exactly what I was envisioning"):

> You type one sentence for a real feature and walk away. You come back to one tested branch of five
> or more orders, with three or more agents running at least half the time.

v0.6 can already run many orders and merge them safely. What it can't do is get there from one
sentence. From ork's 114 jobs so far (92 of them wrote code in this repo) and its last plan, p-243j:

| What we measured | What it means for v0.7 |
|---|---|
| One job ran alone 69% of the time; three or more ran together 7% | The bottleneck is the chief writing orders. **A model drafts the plan** (T01, T02). |
| In p-243j a job's model worked 13 to 47 s, its commands 157 to 206 s. Most of that was one cold build | More GPU slots alone won't speed up a compiled repo. **Jobs start from a warm build cache** (T05). |
| The box runs one job at a time | **Several local agents**, with a tool to measure what the server can take (T06). |
| All three merged orders of p-243j's first run were held, by an environment bug, until the chief came back | **A plan tells an environment problem from a bad change, can recover once by itself, and calls you** (T07 to T09). |
| A job's context peaked at 29k tokens (median), 51k (p90) | Not scouts for grunts: there's little context to save. |

A test before planning (2026-12-21): Muse Glimmer 1.5, on the local box, read this repo and drafted a
plan for #185 in 14 turns and 3 minutes. It passed `ork plan check`, and the functions, constants and
line numbers checked against the code were right. One test in it expected the wrong thing. So drafts
work, and the chief still reviews them.

## How to work from this file (agents: read this first)

The same rules as docs/plan-v0.6.md:

1. Read `AGENTS.md`, then this whole file once. The contracts below are shared by every task.
2. Take the **first task in Progress that isn't ticked and whose dependencies are ticked.** One task
   = one branch (named in the task) = one PR into `main`.
3. Build exactly what the task says. If something belongs to a later task or version, leave it. If
   the spec is wrong or unclear, fix this file in the same PR and say so in the PR description.
4. A task is done when its acceptance commands pass, on Linux and Windows CI. Tick it in Progress in
   the same PR. Who merges follows the merge policy in `AGENTS.md`.
5. Tasks marked **explain** are the heart of the harness. Ivan wants to learn them, so explain each
   piece as it goes in: what it does, why it's there, and the Rust idiom used. Briefly.
6. **Who:** *any* is mechanical and fully specified, fine for a local model or a mercenary;
   *frontier* needs judgment.
7. **Orders to models** follow the dogfood lessons in docs/plan-v0.6.md, plus one from its dogfood:
   put `cargo fmt --check` in the checks. From T01 on, start a task's orders from a draft.

## Progress

- [x] T01 `ork plan draft`: a model writes the plan · explain
- [x] T02 Drafts over MCP: `ork_plan_draft`, and `ork_plan` from a file
- [x] T03 How wide a plan is, and how wide it ran
- [x] T04 `ork ask` and the first message use the model's context (#185)
- [x] T05 The warm build cache · explain
- [x] T06 `ork doctor --parallel N`: what the local server can take
- [x] T07 An environment problem isn't the order's fault; merge the same job again
- [x] T08 `recover`: a plan fixes a broken merge by itself, once · explain
- [x] T09 Notifications: a plan that waits or ends calls you
- [x] T10 Dashboard, guide, skill, README, decisions
- [ ] T11 Dogfood and release v0.7.0

```mermaid
flowchart LR
  T01 --> T02
  T07 --> T08
  T03
  T04
  T05
  T06
  T09
  T02 & T03 & T04 & T05 & T06 & T08 & T09 --> T10 --> T11
```

T03, T04, T05, T06, T07 and T09 depend on nothing. T04 goes first through ork: Muse's draft for it
exists, and it's a small, real run of the whole path.

## What v0.7 is

- **You give a goal, a model drafts the plan.** `ork plan draft "GOAL"` runs a read-only job that
  reads the repo and answers with a plan file. ork validates it, and sends what's wrong back to the
  model until it passes. It never runs by itself: the chief reads it, edits it and starts it.
- **Jobs start warm.** One build of your HEAD is kept per repo, and every job starts on it.
- **The local server takes several jobs**, as many as it was measured to handle.
- **A plan needs you less.** It checks whether a broken plan check is the change's fault. With
  `recover`, it runs an order that broke the merge once more, with what went wrong. When it needs you,
  or is done, the chief says so; `notify` is an optional extra for when no chief is there.

**Done when:**
1. The test at the top passes on a real feature of this repo or another of Ivan's (T11).
2. A drafted plan runs with only the chief's edits, and the edits are counted.
3. A job's first build in this repo takes at most 60 s from a warm cache (88 s cold
   and alone, 130 to 163 s cold with two jobs building).
4. An order that breaks the merge recovers by itself in a real plan.

A fifth, a notification on Ivan's phone, was dropped on 2026-12-22: Claude Code drives the plans and
does the notifying. T09 stays as an option, off by default.

## Versions

| Version | What |
|---|---|
| v0.6 | released 2026-12-21: plans and the merge queue, the waiting pause, verifiers |
| **v0.7** | one goal in, one checked branch out: drafted plans, warm builds, local width, recovery, notifications |
| v0.8 | the war room: `ork serve` (#31), the plan as a graph. More worth watching once several agents really run at once |
| later | sub-orders written by a grunt, other agent CLIs as workers over ACP, the sandbox on macOS (#143), a network allow-list |

## Not in v0.7

- **Scouts for a grunt**, and **grunts that start writing agents** (#186): nothing measured needs them
  yet. Look again if jobs' contexts grow.
- **A draft that runs without a review.** The one draft so far had one wrong test in it. T11 counts
  the edits; if they go to none, a `--run` is worth discussing.
- **Recovery by default.** Ivan chose "stop it, ask the chief" for v0.6, and that stays the default.
- **Changing the local server.** That's Ivan's (below).

## The local server (Ivan's part)

Muse runs with one slot (`--parallel 1`), so ork runs one local job at a time. Ivan will look into
several slots, and may move off llama.cpp for it. **Remind him when T06 lands**: it's the tool to
measure with. For any server, ork needs:

| Need | Why |
|---|---|
| `GET /v1/models` answers within 2 s and lists the model's id | routing decides from it whether the server is up |
| `POST /v1/chat/completions`, not streamed, with `tools` and `tool_choice: "auto"`, answering with `tool_calls` | the loop is tool calls. On vLLM that's a start option (`--enable-auto-tool-choice` with the model's `--tool-call-parser`) |
| `usage.prompt_tokens` and `usage.completion_tokens` | context trimming and token budgets read them |
| `chat_template_kwargs` accepted | only when a role sets `thinking` |
| `reasoning_content` or `reasoning`, if it splits thinking out | either works |

- **Context per slot:** 128K is plenty (p90 of past jobs: 51k). A role's `context_tokens` must fit
  in one slot.
- **Then** `servers.box.max_concurrent` in the user config is the number of slots.
- localdub shares the box through llama-swap, which loads and unloads models on demand. A server
  without that keeps its GPU memory while it's up.

## Decisions made for v0.7 (also in docs/decisions.md)

- **The theme comes from measuring.** The first proposal had scouts in it; the numbers above took them
  out and put the warm build cache in.
- **A draft is a read-only job**, with the same loop, tools, limits, routing and transcript as any
  other. Only what `finish` accepts is different: a plan that validates.
- **The draft is a file** (`.ork/drafts/<job>.json`). The chief edits it with its own tools and starts
  it by path, instead of writing the whole plan out again.
- **The warm cache is built from your code only**, never from a job's: a job could leave something in
  it for the next one to build (the rule v0.5 set for `sandbox.cache`).
- **Every source is newer than the warm cache.** Build tools trust an output newer than its source,
  so a job could test another commit's code (#83). ork dates the worktree's files before the job's
  first command.
- **The warm cache is shared under each job, not copied to it** (settled building T05, by measuring): a
  copy writes more to the disk than the build it saves.
- **Recovery is for what a merge breaks** (`conflict`, `plan_checks`, `verifier`). An order that fails
  its own checks has `escalate`.
- **A notification carries no work:** the plan's name and id, counts and order ids. Never a goal, a
  path, code or output: it goes through a server that may not be yours.

## Contracts

### `ork plan draft`

`ork plan draft "GOAL" [--context TEXT] [--path FILE]… [--role NAME] [--max-cost USD] [--out FILE]`

- Runs in the foreground, like `ork run`. Exit 0 with a valid plan; 4 when the model gave up or no
  draft validated (the last one is kept, with its problems).
- `result.data`: `{ "job", "file", "plan", "notes", "problems" }`. `notes` are
  `ork plan check`'s: scopes that may overlap, and how wide the plan is (T03).
- For people: each order's id, needs, scope and goal's first line, the notes, then the next command.

### Config

```json
{
  "worktree": { "warm": ["cargo test --no-run --all-features"] },
  "notify": { "url": "https://ntfy.sh/YOUR-TOPIC", "key_env": "NTFY_TOKEN", "on": ["waiting", "done", "error"] }
}
```

- `worktree.warm`: commands that fill the build cache, from `allow_commands`. A repo's file may set it.
- `notify`: only from the user file, as a server's `url` and `key_env` are: a repo can't choose where
  your messages go. `key_env` is optional. `on` defaults to all three.

### The plan file

- `"recover": N` (0 to 2, default 0): how many times each order may be run again after breaking the
  merge. `ork plan run --recover N` sets it for one run.

### The plan's state and result

- Each order: `recovered` (how many times).
- The plan, once it ends: `width`: `{ "wall_s", "job_s", "average", "share_3" }`. `average` is
  `job_s / wall_s`; `share_3` is the share of the wall time with three or more jobs running.

### Events

| Event | Fields |
|---|---|
| `draft` | `job`, `ok`, `problems` (when it was sent back) |
| `warm` | `key`, `status` (`waiting`, `building`, `built`, `reused`), `seconds` |
| `order` | as in v0.6; `reason: "recover"` when it's started again by itself |
| `notify` | `on`, `ok` (never the URL) |

## Tasks

### T01 · `ork plan draft`: a model writes the plan · explain

**Branch** `feat/plan-draft` · **Depends on** nothing · **Who** frontier

**Files:** `src/cli/commands/plan.rs`, a new `src/draft.rs`, `src/grunt/prompts.rs`, `src/orders.rs`,
`src/runs.rs`, `src/plans.rs`, tests in `tests/it/draft.rs`, docs/cli.md.

**Details**
1. **The job:** an order with `mode: readonly`, `kind: investigate` and a new `draft: true` (left out
   of the JSON when false). It gets the read-only tools and the usual limits.
2. **What the prompt adds:**
   - the plan format, and the commands `allow_commands` lets a check start with;
   - what the dogfoods taught about orders: the worker sees only its own order, so name functions,
     files and tests; an order stays under about 8 files; every file that builds a changed struct is
     in the scope; a formatter's check where there is one;
   - how to split: orders that don't share files run side by side, `needs` only for real use of
     another's code, and as few orders as the work really has.
3. **`finish`:** a `FinishHandler` (`src/grunt/mod.rs`, as the checks use) takes the last ```` ```json ````
   block of the summary, parses it as a `Plan` and runs `plans::validate`.
   - Problems go back as the finish's result (`Reject`), all at once, and the model fixes them in the
     same conversation. When the third draft still has some, the job is `gave_up`.
   - The plan is written to `.ork/drafts/<job>.json`, valid or not; `--out` gets it too.
4. **A file that doesn't exist yet:** `plans::validate` refuses a `paths` entry that isn't there. It's
   fine when an order it needs, directly or through others, may write it (its scope matches). The v0.6
   dogfood's plan had to leave such a file out.
5. **Settled in the build:**
   - A draft starts from HEAD, as `ork plan run` does, not from uncommitted work: the model reads what
     the orders will get.
   - A field nothing reads is a problem in a draft. `depends_on` instead of `needs` would otherwise be
     dropped without a word, and the order would run too early. `ork plan check` stays as it was.
   - The report keeps the words around the plan, and `draft: { file, problems }`; the plan is in its
     file.
6. **Explain:**
   - why a draft is the same loop with another `FinishHandler` (a trait: the loop knows only accepted
     or rejected);
   - why problems go back into the conversation instead of a new try;
   - why the draft never runs itself.

**Tests** (the fake model server):
- a valid draft is written, and `ork plan check` passes on the file;
- a draft with an unknown `needs` and a refused check is sent back with both problems, and the fixed
  one is accepted in the same job;
- three bad drafts end `gave_up` (exit 4), the last one kept with its problems;
- a summary with no JSON is sent back;
- the job can't write (no write tools in the request);
- `paths` naming a file only a needed order writes validates; one nobody writes doesn't.

**Acceptance:** `cargo test --all-features --test it -- draft:: plans::`

### T02 · Drafts over MCP: `ork_plan_draft`, and `ork_plan` from a file

**Branch** `feat/draft-mcp` · **Depends on** T01 · **Who** any

**Files:** `src/mcp/tools.rs`, `src/mcp/mod.rs`, tests in `tests/it/mcp.rs`, docs/cli.md.

**Details**
- `ork_plan_draft { goal, context?, paths?, role?, max_cost? }`: a task (MCP Tasks, as `ork_plan`), or
  the job's id at once. Its report has the file, not the plan: the chief reads the file to edit it, and
  would otherwise read the plan twice.
- It's `ork plan draft --detach`, new here: the tool stays an adapter, and a person gets it too.
- `ork_plan { plan }` or `{ file }`, exactly one. `file` is relative to the repo root and must be
  inside it.
- The descriptions say: read the draft against the code, edit the file, then run it.

**Tests:** a draft over MCP returns a file; `ork_plan { file }` runs it; both or neither of `plan` and
`file` is an error; a file outside the repo is refused.

**Acceptance:** `cargo test --all-features --test it -- mcp::`

### T03 · How wide a plan is, and how wide it ran

**Branch** `feat/plan-width` · **Depends on** nothing · **Who** any

**Files:** `src/plans.rs`, `src/scheduler.rs`, `src/cli/commands/plan.rs`, tests in `tests/it/plans.rs`,
docs/cli.md.

**Details**
- `plans::widest(plan) -> usize`: the most orders the scheduler would run at once if every job took
  the same time. Simulate it with `scheduler::ready`: start all that's ready, merge them all, repeat.
- `ork plan check` says it: `about 3 side by side` (not "at most", as first built: when jobs take
  different times, more can overlap; a plan it gave 8 ran 9).
- When a plan ends, `width` (Contracts) from its jobs' start and end times, verifiers and every retry
  included. `ork plan status` adds a line: `5 orders in 14.0 min · 31.2 min of work · 2.2 at once ·
  3 or more for 52%`. A plan that goes on (a retry, `--resume`) is measured again when it next stops.

**Tests:** `widest` for a chain (1), three independent orders (3), and two that overlap plus one free
(2); `width` from hand-written intervals, with a gap and an overlap.

**Acceptance:** `cargo test --all-features --test it -- plans:: scheduler::`

### T04 · `ork ask` and the first message use the model's context (#185)

**Branch** `feat/context-limits` · **Depends on** nothing · **Who** any (through ork, from Muse's draft)

**Files:** `src/cli/commands/ask.rs`, `src/grunt/first_message.rs`, `src/grunt/mod.rs`, a shared helper
in `src/text.rs`, tests in `tests/it/ask.rs` and `tests/it/grunt.rs`, docs/cli.md, `src/cli/guide.md`.

**Details**
- One helper for both: `text::room(context_tokens, floor_chars) -> (chars, lines_per_file)`.
  - `chars = max(floor, context_tokens * floor / 32_768)`: today's 48,000 (`ask`) and 40,000 (the
    first message) at the default 32,768, and in proportion above it;
  - `lines_per_file` grows by the same factor from 400.
- `ask` uses the answering role's `context_tokens`; the first message, the job's role's.
- A role at or below the default gets exactly today's text.
- Built through ork from a cheap cloud model's draft, not Muse's: the box was off (docs/dogfood/v0.7.md).

**Tests:** at 65,536, a 900-line file is cut after line 800 in both; the total stays under the new
limit, with the `truncated` warning; at the default, the existing tests pass unchanged.

**Acceptance:** `cargo test --all-features --test it -- ask:: grunt:: guide::`

### T05 · The warm build cache · explain

**Branch** `feat/warm-cache` · **Depends on** nothing · **Who** frontier

**Files:** a new `src/warm.rs`, `src/sandbox/container.rs`, `src/config.rs`, `src/work.rs`,
`src/scheduler.rs`, `src/process/runner.rs`, tests in `tests/it/warm.rs`, docs/cli.md.

**Settled in the build, by measuring.** The plan was a copy of the cache per job. Lint and tests of
this repo from each start (2026-12-22, docker on Ivan's laptop, one build at a time):

| Start from | Time | Written to the disk |
|---|---|---|
| nothing | 113 s | 2.5 GB |
| a copy, each job at its own path (the plan) | 71 s | 3.4 GB |
| a copy, every job at the same path | 26 s | 3.2 GB |
| **a shared layer, at the same path** | **24 s** | **1.7 GB** |

- **Shared, not copied:** the plan said a copy was no extra wear on the SSD. It is.
- **One path for every job** (`/work/repo`, on Windows): the compiler's incremental cache is only good
  at the path it was made at. On Linux a worktree stays at its own path in its container (paths in
  the output mean the same outside), so there only the dependencies are saved.
- **`CARGO_INCREMENTAL=1` for every command:** ork sets `CI=true`, and cargo turns its incremental cache
  off when it sees that. So each job built the whole crate again after every edit.
- **From your HEAD, not the job's base commit:** in a plan that commit has a model's work in it.
- **Docker mode only.** Natively it would save only the dependencies, and nobody here runs it so: in
  docs/ideas.md.

**Details**
1. **The seed:** when `worktree.warm` is set, `worktree.setup`'s commands and then its own run once, in
   a clean worktree of your HEAD, in a setup container (the network is on). What they leave in the
   build cache is the seed.
   - Its key is a hash of the commands, the image, and the files at the repo's root that decide the
     dependencies (`*.lock`, `*-lock.json`, `Cargo.toml`, `rust-toolchain*`…). The same key is reused.
   - One build per key: a file lock, and other jobs wait for it.
   - A warm command that fails is a warning (`warm_failed`), and the job starts cold. It isn't tried
     again from the same commit for an hour.
2. **The layer:** each container's build cache is an overlayfs volume: the seed read-only underneath, a
   volume of the job's own on top. So is the base run's, and a plan's.
3. **Never stale:** before the first command, every file in the worktree is dated later than anything
   in the seed: the latest of this machine's clock, the container's, and the container's when the seed
   was done.
4. **Cleaning up:** a new key's seed replaces the older ones, once no container is on them. `ork doctor`
   shows the seed and its size.
5. **Explain:**
   - what a build tool trusts (file times), and how that goes wrong with a shared cache (#83);
   - why a layer of its own per job, and not one cache all of them write;
   - why only your code may fill the seed.

**Tests** (`cp`, `grep` and `test` stand in for a compiler):
- the seed is built once for two jobs at once, reused by the next, and built again when a lock file
  changes; the old one is gone then;
- a job finds what the seed has, and what a job writes doesn't reach the seed;
- **the trap:** a worktree made before the seed; the job's files are still newer than all of it (seen
  to fail without the dating);
- a failing warm command starts the job cold, with the warning, and isn't run again for the next;
- a plan's checks and a base run start on it too; a pruned volume is built again;
- not in docker mode: the warning.

**Acceptance:** `cargo test --all-features --test it -- warm:: sandbox::` (with docker, as on Linux CI),
and by hand on this repo: the first build of a job in 60 s or less.

### T06 · `ork doctor --parallel N`: what the local server can take

**Branch** `feat/doctor-parallel` · **Depends on** nothing · **Who** any

**Files:** `src/cli/commands/doctor.rs`, `src/model/mod.rs`, tests in `tests/it/doctor.rs`, docs/cli.md.

**Details**
- `ork doctor --role R --parallel 4` sends 1, then 2, then 4 requests at once. Each has a different
  prompt of about 4,000 tokens and one tool to call.
- It prints a row for each: seconds, tokens per second per request and in total, and how many called
  the tool correctly. Then the largest N whose total still grew by a fifth or more, and the
  `max_concurrent` line for the user config.
- A cloud server is refused: it costs money and has no slots to measure.
- **Context:** `ork doctor --role R` warns when the role's `context_tokens` is more than the server
  says the model has (`meta.n_ctx`, `context_length` or `max_model_len` in `/models`). To check in the
  build: whether llama-server reports one slot's context there, or all of it.
- docs/cli.md gets the table of what ork needs from a server (above).

**Tests** (the fake server, with delays): a server that answers in parallel scales; one that answers in
turn doesn't, and the advice is 1; a wrong tool call is counted; a cloud role is refused; the context
warning, from each of the three fields.

**Acceptance:** `cargo test --all-features --test it -- doctor::`

**Then remind Ivan about the slots.**

### T07 · An environment problem isn't the order's fault; merge the same job again

**Branch** `feat/plan-environment` · **Depends on** nothing · **Who** frontier

**Files:** `src/merge.rs`, `src/scheduler.rs`, `src/plans.rs`, `src/cli/commands/plan.rs`,
`src/cli/commands/jobs.rs`, `src/mcp/tools.rs`, tests in `tests/it/plans.rs` and `merge.rs`,
docs/cli.md.

**Details**
- **Whose fault:** when a plan check fails after a merge and the merge is undone, that check runs once
  more on the branch without it. If it fails there the same way (`checks::alike`), the order is held
  for a new reason, `environment`: "fails on the plan's branch without this change too".
- **Before the first merge:** the plan's checks also run once on the plan's branch as it starts, in the
  merge worktree, while the first orders work. One that fails there makes the plan wait at once
  (`environment`), before a model has worked for nothing; the build it does is one the first merge
  needs anyway. Found building T04: a plan check that can't pass in the sandbox came up only after
  the first order was done.
  - Its jobs go on: their work is good once the check is fixed or replaced. `ork plan retry ID` (or
    `--resume`) carries on, and doesn't stop again for the same failure.
  - Except when every order that can merge first has that check among its own (settled building it): a
    plan that's there to fix a failing check would never start. It goes on with a warning.
  - A plan isn't `done` while a plan check fails on its branch, even if every order is merged or dropped.
- **`ork plan cancel`** stops a plan check that's running (it waited for it before, and a build could
  outlast its 30 s).
- **`ork plan retry ID [ORDER] --plan-check "CMD"…`** replaces the plan's checks for the merges to come.
  Until now a wrong plan check meant discarding the plan and its good work.
- **`ork plan retry ID ORDER --same-job`:** merges the job it already has, with no new job. For a held
  order whose job passed (`conflict`, `plan_checks`, `environment`). Over MCP: `same_job: true` on
  `ork_plan_act`'s retry (and `plan_checks`). In the v0.6 dogfood, #183's bug made three good jobs run again.
- **`ork plan apply` on a conflict** says what to do: merge `ork/p-<id>` by hand, commit, then apply
  again to close the plan.

**Tests:** a check that also fails on the branch holds the order as `environment`; one that passes
there holds it as `plan_checks`; `--same-job` merges with no new job once the check passes; it's
refused for an order whose job failed; the conflict's message names the branch; a plan check that
  fails on the plan's own start is said before any order is merged; `--plan-check` replaces it; a check
  the first order is there to fix doesn't stop the plan; a cancel stops a running plan check.

**Acceptance:** `cargo test --all-features --test it -- plans:: merge::`

### T08 · `recover`: a plan fixes a broken merge by itself, once · explain

**Branch** `feat/plan-recover` · **Depends on** T07 · **Who** frontier

**Files:** a new `src/recover.rs`, `src/plans.rs`, `src/scheduler.rs`, `src/cli/commands/plan.rs`, tests
in `tests/it/plans.rs`, docs/cli.md.

**Details**
- An order about to be held for `conflict`, `plan_checks` or `verifier`, with recoveries left, starts
  again from the branch's tip instead. The new job's context has:
  - what went wrong: the conflicted files, the check and the end of its output, or the verifier's test;
  - what it did before: its diff, cut at 400 lines;
  - what was merged since it started: each order's id and goal's first line.
- Never for `environment`: a model can't fix the machine. Nor for a job that failed by itself.
- `recovered` counts it. Out of recoveries, the order is held as in v0.6, with both jobs named
  (`ork plan status`).
- It's in the state (`pending`, `recovered`, and `recovery`: what the next job is told) in one write,
  before the new job starts: a plan that stops there and is resumed starts that job, once.
- The order's `max_cost` holds per job, so N recoveries can cost up to N more. `ork plan check` says
  the most a plan can cost when its orders have a `max_cost`.
- **Explain:** why this is safe to do without the chief (the merge was undone, and the new job passes
  the same checks), and why once or twice and not until it passes.

**Tests:** two orders that pass alone and break together: with `recover: 1` the plan ends `done`, and
the second job's first message has the failure and the old diff; without it, held as before; a second
failure is held; `environment` starts nothing; a resumed plan doesn't recover twice for one failure.

**Acceptance:** `cargo test --all-features --test it -- plans::`

### T09 · Notifications: a plan that waits or ends calls you

**Branch** `feat/notify` · **Depends on** nothing · **Who** frontier (it sends data out)

**Files:** a new `src/notify.rs`, `src/config.rs`, `src/scheduler.rs`, `src/work.rs`,
`src/cli/commands/doctor.rs`, tests in `tests/it/notify.rs`, docs/cli.md, SECURITY.md.

**Details**
- One `POST` to `notify.url` (ntfy's format: the text as the body, a `Title` header, and a bearer token
  when `key_env` is set), 5 s at most. A failure is a warning, never the plan's or the job's.
- **When:** a plan ends `waiting`, `done` or `error`; a background job that isn't a plan's ends or
  asks. Nothing for a foreground run: you're there.
- **What:** `plan-tests waits for you` as the title; `p-243j · held: store · 3 of 4 merged · 14 min`
  as the text. Nothing else (Decisions).
- `https`, or a private or local address. No redirects: the token would go with them.
- `ork doctor --notify` sends a test message, and only then does doctor send one.

**Tests** (a fake server): each case sends once, with exactly the text above; no goal, path or output
in it; a repo's `notify` is ignored with a warning; a refused connection is a warning; a redirect isn't
followed; the URL and the token are in no event or log.

**Acceptance:** `cargo test --all-features --test it -- notify::`

### T10 · Dashboard, guide, skill, README, decisions

**Branch** `docs/v0.7` · **Depends on** T02–T09 · **Who** any

- The dashboard: a draft's job reads `DRAFT`, a recovered order says so, and an ended plan shows its
  width.
- The guide's "Plans" starts from a draft: draft, read it against the code, edit the file, run it. What
  to look for: a test that expects the wrong thing, a helper written twice, a check that proves
  nothing. Then `recover`, `--same-job`, `warm` and `notify`.
- The skill and the rules block: one line on drafting. README: a v0.7 section. decisions.md, ideas.md.

**Acceptance:** `cargo test --all-features --test it -- guide:: skill:: tui::`

### T11 · Dogfood and release v0.7.0

**Branch** `release/v0.7.0` · **Depends on** T10 · **Who** Ivan + frontier

1. **The test at the top.** Ivan writes one sentence for a real feature, to Claude Code, and leaves.
   The chief drafts, reviews, runs and reviews the branch. Pass: five or more orders merged, `share_3`
   at 50% or more, the branch's full suite green. Log the sentence, the chief's edits to the draft, and
   everything the chief had to do.
2. **Width:** `ork doctor --parallel 4` on Ivan's server, and the same plan's `width` with one slot and
   with several.
3. **Warm and cold:** the first build of a job in this repo, both ways.
4. **Recovery:** two orders that break together, with `recover: 1`.
5. **Log it** in `docs/dogfood/v0.7.md`; the version goes to 0.7.0; decisions.md; the tag `v0.7.0`
   (Ivan's go); `ork update` on the laptop.

If 1 doesn't pass, the release waits, or its note says plainly what's missing.

**How 1 went** (2026-12-23, docs/dogfood/v0.7.md): 14 orders merged and the full suite green, from one
sentence; `share_3` was 22%, because one slow model put the pieces together at the end. It was 94% until then.

## Risks

- **Drafts that look right and aren't.** Validation catches structure, not sense. The chief's review
  is the gate, and T11 counts what it catches.
- **Plans narrower than hoped.** Some features are a chain. `ork plan check` shows the width before it
  runs, and the test needs a feature that splits.
- **The laptop's memory.** Docker's VM has 7.6 GB, and `max_concurrent_commands` keeps builds to two
  at once. Four agents then queue for builds, which is why the warm cache matters as much as the slots.
- **Disk:** 2.3 GB a job in this repo, plus the seed. Applying or discarding a job removes its cache.
- **A stale cache** would let a check pass on old code: the worst bug in this list. T05's trap test
  and the touch are for it.
- **Several slots with a draft model:** whether speculative decoding still helps then is unknown.
  T06 measures it.
- **Recovery hides a pattern:** an order that always needs one is a bad split. `recovered` is in the
  state and the status, so it shows.

## What to measure

- The chief's edits per draft, and what kind.
- `average` and `share_3` per plan, against the 7% of time with three or more that ork's jobs show
  so far.
- A job's first build, warm and cold.
- Recoveries that passed, out of all.
- What still made the chief or Ivan step in while a plan ran.
