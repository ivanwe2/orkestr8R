# Plan: v0.6

Drafted 2026-12-10, after v0.5.0, from Ivan's answers. The theme is **plans and the merge queue**
(docs/swarm.md; Ivan: "a must"). Today the chief sends orders one by one and lands each job by
itself: two jobs can each pass and still break together (the v0.4 dogfood's lost brace), and
nothing runs an order "after that one lands". From v0.6 the chief can send **one plan**:
- orders with ids and `needs`, run in parallel where they can, each from the latest merged work;
- passed orders merge one at a time into the plan's own branch, with the plan's checks after each
  merge, so what passes together is what lands;
- at the end, one branch to review and apply.

Also:
- the same merge queue for loose jobs (`ork apply A B C`);
- a grunt can stop and ask the chief a question (the waiting pause);
- a verifier (another model) tries to break a passed change;
- three fixes from the v0.5 dogfood (#161, #163, #164).

Like docs/plan-v0.5.md, it's written so that an agent can pick up one task at a time and finish it
without asking.

## How to work from this file (agents: read this first)

The same rules as docs/plan-v0.5.md:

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
   *frontier* needs judgment. Ivan: use the local model while the box is up, the cloud twin when
   it's down, both when there's a lot to do.
7. **Orders to models** follow the dogfood lessons:
   - name the functions, the lines to read and the tests;
   - put every file that builds a changed struct in `write_scope`, tests included;
   - run each check yourself first;
   - keep an order under ~8 files;
   - give paid roles a `max_cost`;
   - specify a test's assertions only after checking how the helpers behave (the v0.5 dogfood:
     counting a message across requests that each carry the whole history).

## Progress

- [x] T01 The plan file: the format, `ork plan check`
- [x] T02 The merge queue: one merge at a time, the checks after each · explain
- [x] T03 `ork plan run`: the plan's branch, the scheduler, resume after a crash · explain
- [x] T04 Held orders and the chief: `status`, `wait`, `retry`, `drop`, `add` · explain
- [x] T05 `ork plan apply`, `ork plan discard`, `ork plan list`
- [x] T06 MCP: `ork_plan`, and plan ids in `ork_wait`, `ork_result`, `ork_apply`, `ork_discard`
- [x] T07 `ork apply A B C`: the merge queue for loose jobs
- [x] T08 The waiting pause: the grunt asks, `ork answer` resumes · explain
- [x] T09 Verifiers: `ork verify JOB`, and `verify` in a plan · explain
- [x] T10 No climb when the failing checks fail on the base commit too (#161)
- [x] T11 `edit_file` shows the closest lines when `old` isn't found (#163)
- [x] T12 Apply a stack whose last job passed (#164)
- [x] T13 The dashboard shows plans
- [x] T14 Guide, skill, README, decisions
- [x] T15 Dogfood and release v0.6.0

```mermaid
flowchart LR
  T01 --> T02 --> T03 --> T04
  T04 --> T05
  T03 --> T06
  T02 --> T07
  T04 --> T08
  T04 --> T09
  T04 --> T13
  T10
  T11
  T12
  T05 & T06 & T07 & T08 & T09 & T10 & T11 & T12 & T13 --> T14 --> T15
```

T10, T11 and T12 depend on nothing and can go first, to the local model.

## What v0.6 is

- **A plan is data** (`ork plan run plan.json`, or `ork_plan` over MCP): JSON, like an order. Orders
  with ids, `needs` and every field an order has, plus checks for the whole plan. It's checked before
  anything runs: unknown or circular `needs`, orders that don't validate, checks that aren't
  allowed, roles that don't exist.
- **The scheduler.** An order starts when everything it needs has merged, from the plan branch as it
  is then.
  - As many at once as the servers' slots allow (the v0.2 queue).
  - Never two whose `write_scope`s may overlap.
  - A failed order climbs if it says `escalate`, as today.
- **The merge queue.** The plan has its own branch, `ork/p-<id>`. A passed order is merged into it,
  then the plan's checks run on the result. One merge at a time.
  - A conflict, or plan checks that break, undoes that merge and **holds** the order for the chief.
    So do a failed order that didn't climb, and a verifier that found a bug.
  - Orders that don't depend on a held one carry on.
- **The chief decides** (Ivan: "stop it, ask the chief"):
  - `ork plan status` and `ork plan wait` say what's held and why;
  - `retry` runs it again from the plan's branch as it is now, with more context or another role;
  - `drop` drops it and the orders that need it;
  - `add` sends a new order into the plan (a fix).
  - A plan with something held, or a question waiting, is `waiting`: exit code 3.
- **Resume.** The plan runs in its own background process. If it dies, `ork plan run --resume ID`
  picks up from the plan's state file. So do a move on it (`retry`, `drop`, `add`) and `ork answer`;
  `ork plan status` and `wait` only say that it died.
- **At the end** one branch, `ork/p-<id>`, lands like a job (`ork plan apply`: a merge, one commit,
  or uncommitted changes).
- **`ork apply A B C`** lands several finished jobs through the same merge queue: one at a time, each
  job's checks after its merge; it stops at the first that breaks, and what came before lands.
- **The waiting pause.** A grunt that can't go on without an answer calls `ask`. Its job stops as
  `waiting` (exit 3), the chief answers with `ork answer JOB "…"`, and the job goes on from where it
  stopped (its transcript), in its worktree.
- **Verifiers.** `ork verify JOB`, or `verify` in a plan: after a change passes, another model gets
  the goal, the diff and the checks, and must either write a test that fails or say why there's none.
  A failing test is a finding: the order is held, with the test.
- **From the v0.5 dogfood:**
  - no climb when every failing check also fails on the base commit (#161);
  - `edit_file` shows the closest lines when `old` isn't found (#163);
  - `ork apply` takes a passed stack in one go (#164).

**v0.6 is done when:**
1. Every task is ticked and CI is green on Linux and Windows.
2. The v0.6.0 GitHub release has `ork` binaries for Linux and Windows.
3. The chief (Claude Code, through `ork_plan`) runs a real plan of at least four orders on this repo:
   - two of them in parallel, and one that `needs` another;
   - every passed order is merged with the plan's checks after each merge;
   - the chief applies the plan's one branch.
4. A plan whose order breaks the plan's checks after its merge holds that order and goes on with the
   others; the chief retries it and the plan finishes.
5. A plan survives its process being killed: `ork plan run --resume` finishes it.
6. A grunt asks a question in the dogfood, and `ork answer` resumes it to a pass.
7. A verifier runs on a real order and its verdict is in the report.

## Versions

| Version | What |
|---|---|
| v0.1 | released 2026-11-28: one blocking run at a time |
| v0.2 | released 2026-11-29 (v0.2.0, v0.2.1): background jobs, a model per order, the queue, the scoreboard, comparisons, `max_cost`, `ork recheck` |
| v0.3 | released 2026-12-07: `ork mcp` and MCP Tasks, `ork init` for agents, the escalation ladder, the eval, `ork refresh` |
| v0.4 | released 2026-12-08: ork picks the model (the pool, benchmarks and prices, climbing by strength), the token totals |
| v0.5 | released 2026-12-10: the sandbox (native on Linux and Windows, Docker mode), `ork ask` routed, `ork update` |
| **v0.6** | plans and the merge queue, the queue for loose jobs, the waiting pause, verifiers |
| v0.7 | the war room: `ork serve` (#31), the plan as a graph, notifications |
| later | the sandbox on macOS (#143), a network allow-list, fixer orders, ACP grunts |

## Not in v0.6

- **Fixer orders**: ork starting a fix by itself when a merge breaks. Ivan chose "stop it, ask the
  chief"; the chief sends the fix with `ork plan add`.
- **YAML plans**: JSON only, like orders (Ivan).
- **The plan as a graph in a browser**: v0.7's war room. The dashboard (T13) shows plans as lists.
- **Grunts talking to each other**: hub and spoke (chief ↔ ork ↔ grunts), as docs/swarm.md says.
- **A plan across repos**: one plan, one repo.
- **The sandbox on by default**: it stays off (see Decisions).

## Decisions made for v0.6 (also in docs/decisions.md)

- **Plans are JSON**, an order's fields plus `id` and `needs` (Ivan: "JSON only").
- **A broken merge holds the order for the chief** (Ivan: "stop it, ask the chief"). The same for a
  failed order that didn't climb, and for a verifier's finding.
- **One squash commit per order on the plan's branch**, its message `<order id>: <goal>`. Undoing a
  merge is resetting the branch to the commit before; the history reads as the plan's orders.
- **The plan's checks run after each merge**, in a worktree of the plan's branch, in the sandbox
  when the repo has one. Each order's own checks still run in its job; the plan's checks are what
  must hold for everything together. Keep them as narrow as an order's: they run after every merge.
- **Write scopes that may overlap never run side by side.** Two globs may overlap when the literal
  part of one (up to its first `*`, `?`, `[` or `{`) is a path prefix of the other's. That's a
  conservative test: a false "may overlap" costs waiting, a missed one a conflict.
- **A plan's state is a file**, written after every step (`.ork/plans/<id>/state.json`), so a
  restarted plan process (`--resume`) carries on from it. The jobs keep their own files.
- **Plan ids start with `p-`** (`p-k7f2`), so the MCP tools that take a job id take a plan id too and
  know which it is.
- **The waiting pause resumes the conversation**, from the transcript, rather than starting a new
  job: the model keeps what it read. The answer is the `ask` call's tool result (*settled in the
  build:* the chat protocol wants a result for every call before the next request, so it can't be
  a user message; a call of the same reply that never ran gets a line saying so).
- **A verifier's finding is a failing test.** Its job's checks are the order's, with the test it
  wrote: if they fail, it found something. If they pass, the change held up. It's another model when
  the pool has one.
- **The sandbox stays off by default** (v0.5 left this to v0.6). The dogfood showed each mode needs a
  setting per repo:
  - native Linux's `network: false` stops a test suite's local servers;
  - Docker needs the toolchain's caches;
  - native Windows confines writes only.
  `ork init --sandbox` and the docs say how.

## Ground rules (additions)

- **The plan process is a job worker's sibling.** `ork __plan ID` (hidden) is started like
  `ork __work`, detached, and its `lock`, `heartbeat` and `cancel` files work the same way.
- **Git on the plan's branch happens in one place**: its merge worktree
  (`.ork/plans/<id>/merge`), by the plan process only. Jobs branch from the plan's branch at its
  tip when they start.

## Layout

| Path | What |
|---|---|
| `src/plans.rs` | the plan file, its validation, the plan store (`.ork/plans/`), the state machine |
| `src/merge.rs` | the merge queue: merge one job into a branch in a worktree, run checks, undo on failure |
| `src/scheduler.rs` | what's ready, what may run beside what, starting jobs, reacting to their ends |
| `src/cli/commands/plan.rs` | `ork plan …` |
| `src/cli/commands/answer.rs`, `verify.rs` | `ork answer`, `ork verify` |
| `tests/it/plans.rs`, `merge.rs`, `answer.rs`, `verify.rs` | their tests |

## Contracts

### The plan file

```json
{
  "name": "orders-pagination",
  "checks": ["cargo test --all-features --test it -- orders::"],
  "base": "head",
  "verify": { "role": "merc-qwen" },
  "orders": [
    {
      "id": "query",
      "goal": "Add page and page_size to OrderQuery and the repository",
      "write_scope": ["src/orders/query.rs", "tests/it/orders.rs"],
      "checks": ["cargo test --all-features --test it -- orders::query"],
      "kind": "feature"
    },
    {
      "id": "api",
      "needs": ["query"],
      "goal": "Expose page and page_size on GET /orders, with validation",
      "write_scope": ["src/orders/api.rs"],
      "checks": ["cargo test --all-features --test it -- orders::api"],
      "escalate": true
    }
  ]
}
```

- `name`: free text, shown by `ork plan status`. Optional.
- `checks`: run on the plan's branch after each merge. Optional (then only each order's own).
- `base`: `head` (default) or `worktree` (a snapshot of your uncommitted work, as an order's
  `base`). Not a job id.
- `verify`: `true`, or `{ "role": NAME }`: a verifier after every order passes. An order's own
  `verify` (the same values, or `false`) wins.
- `orders`: at least one. Each is an order (docs/cli.md) plus:
  - `id`: `[a-z0-9-]{1,32}`, unique in the plan;
  - `needs`: ids of orders that must be **merged** first.

  `base` isn't allowed in a plan's order: the scheduler sets it. `mode: readonly` isn't either: a
  plan changes code; send investigations with `ork_ask` or `ork run --readonly`.
- **Problems found by `ork plan check`** (all at once, as `ork run` does for an order):
  - every order's own problems (`orders::validate`), prefixed with its id;
  - a duplicate or malformed id;
  - a `needs` naming no order;
  - a cycle (named: `query → api → query`);
  - a plan check the allow-list refuses, or one that isn't on PATH (natively);
  - a role that doesn't exist.

  Write scopes that may overlap are not a problem, only a note: those orders won't run side by side.

### The plan's state (`.ork/plans/<id>/`)

| File | What |
|---|---|
| `plan.json` | the plan as given, plus orders added with `ork plan add` |
| `state.json` | the plan's status and each order's (below), the branch's tip, the base commit |
| `events.jsonl` | the plan's events (below) |
| `lock`, `heartbeat`, `cancel`, `worker.log` | as a job's |
| `merge/` | the merge worktree, on `ork/p-<id>` |

**Plan status:**

| Status | Meaning | Exit code |
|---|---|---|
| `running` | orders are running or merging | 0 |
| `waiting` | an order is held or asks a question; nothing else can run | 3 |
| `done` | every order merged (or dropped) | 0 |
| `error` | the plan itself failed (its branch, its process) | 1 |
| `applied`, `discarded` | as a job | 0 |

**Order status, in the plan:**
- `pending`: something it needs isn't merged yet;
- `ready`: waiting for a slot, or for an order whose scope may overlap;
- `running`: its job, by id;
- `merging`: merged, its plan checks running;
- `merged`: done, with the commit;
- `held`: with `reason`;
- `waiting`: its grunt asked;
- `dropped`.

**`reason` for `held`:**
- `failed_checks`, `gave_up`, `error`: the job's own end, after any climb;
- `conflict`: with the files;
- `plan_checks`: the check that broke and its tail;
- `verifier`: the failing test and the verifier's job.

### Events (in the plan's `events.jsonl`, and on stdout with `--json`)

| Event | Fields |
|---|---|
| `plan` | `plan`, `name`, `orders` (ids), `branch`, `base` |
| `order` | `plan`, `order`, `status`, `job` (when there is one), `reason` (held) |
| `merge` | `plan`, `order`, `job`, `commit`, `checks` ([{cmd, exit, seconds, tail}]), `ok` |
| `verify` | `job`, `verifier` (the verifier's job), `verdict` (`held_up`, `found`), `test` (when found) |
| `asked` | `job`, `question` |
| `result` | as every command's; `data.plan` is the state |

The jobs' own events stay in their logs; `ork plan status` and the dashboard read both.

### Commands

```
ork plan check PLAN.json                    validate a plan; print its orders, needs and what may not run side by side
ork plan run PLAN.json [--detach] [--resume ID]
                                           run a plan: its branch, its orders as their needs merge, the merge queue
ork plan status ID · ork plan list          one plan: each order's status, job, what's held and why; every plan
ork plan wait ID [--timeout S]              until it's done or waiting (exit 3: something needs you)
ork plan retry ID ORDER [--role R] [--context "…"]
                                           run a held order again from the plan's branch as it is now
ork plan drop ID ORDER                      drop an order and those that need it
ork plan add ID ORDER.json                  add an order (a fix), with its id and needs
ork plan cancel ID                          stop the plan and its running jobs; their work stays
ork plan apply ID [--squash | --patch]      land the plan's branch like a job's
ork plan discard ID                         drop the plan, its branch and its jobs
ork apply JOB JOB… [--check CMD]…           land jobs one at a time, each job's checks (and --check) after its merge
ork answer JOB "ANSWER"                     answer a waiting job's question; it goes on
ork verify JOB [--role R]                   a verifier on a finished job: a failing test, or why there's none
```

### MCP

- `ork_plan`: the plan (as `plan`, the JSON) → its id. With MCP Tasks, a task until the plan is
  done or waiting, like `ork_delegate`.
- `ork_wait`, `ork_result`, `ork_apply`, `ork_discard` take a plan id (`p-…`) as well as a job id.
- `ork_plan_act`: `{ plan, action: "retry" | "drop" | "add", order, … }`, the chief's moves on a held
  order.
- `ork_answer`: `{ job, answer }`.
- `ork_verify`: `{ job, role? }`.

As always, thin adapters over the commands' core.

### The grunt's `ask` tool (T08)

`ask { "question": "…" }`: for when it can't go on without an answer that isn't in the repo or the
order. The loop ends with `LoopEnd::Waiting`, and the job's status is `waiting` (a new `JobStatus`,
exit 3).

## Tasks

### T01 · The plan file: the format, `ork plan check`

**Branch** `feat/plan-check` · **Depends on** none · **Who** any

**Files:** a new `src/plans.rs` (`Plan`, `PlanOrder` (an `Order` flattened, plus `id` and `needs`),
`validate`, `scopes_may_overlap`, `order_graph`), `src/cli/commands/plan.rs` (`check` only),
`src/cli/mod.rs`, `tests/it/plans.rs`, docs/cli.md (the plan file, `ork plan check`).

**Details**
- Read with serde (`#[serde(flatten)]` for the order's fields; unknown keys are ignored, as in an
  order file).
- `validate(plan, root, policy, config) -> Vec<String>`: every problem in the contract, all at once.
  Cycles by depth-first search, reporting one cycle's path.
- `scopes_may_overlap(a, b)`: true when any glob of `a` and any of `b`, cut at the first wildcard,
  have a literal part that is a path prefix of the other (compared per `/` component).
- `ork plan check`: the problems (exit 1), or the orders in order of their needs, each with what it
  needs and the orders it may overlap (exit 0); `--json` gives the same as `data`.

**Tests:**
- a good plan passes and lists its orders by needs;
- a missing `needs`, a cycle, a duplicate id, a bad order, a refused plan check and an unknown role
  are each reported, all in one run;
- `scopes_may_overlap`:
  - `src/**` vs `src/a.rs`: yes;
  - `src/a/**` vs `src/b/**`: no;
  - `docs/api.md` vs `docs/api.md`: yes;
  - `src/a*.rs` vs `src/b.rs`: yes, conservatively.

**Acceptance:** `cargo test --all-features --test it -- plans::`

### T02 · The merge queue: one merge at a time, the checks after each · explain

**Branch** `feat/merge-queue` · **Depends on** T01 · **Who** frontier

**Files:** a new `src/merge.rs`, `src/git.rs` (what it needs), `tests/it/merge.rs`.

**Details**
- `MergeQueue::open(git, repo, branch, start, worktree)`: a worktree on `branch` (the branch made
  from `start` when missing; the worktree made when missing, reused when there).
- `merge(from, message, checks, runner, events, cancel) -> Merged { commit, checks } | Conflict { files }
  | ChecksFailed { checks, failure }`:
  1. `git merge --squash ork/<job>` in the merge worktree;
  2. on a conflict, `git reset --hard` to the tip before (and the conflicted files in the result);
  3. else one commit (`message`), then the `checks` with the job's runner (the sandbox, when the repo
     has one; a check failing is `ChecksFailed`, and the branch goes back to the tip before);
  4. the branch's tip only moves on `Merged`.
- One merge at a time: the caller holds the queue (`&mut`); a lock file beside the worktree
  (`merge.lock`) keeps a second process out. A job whose changes are on the branch already merges
  as nothing (`Merged` at the same tip): a restarted plan can merge again safely.
- **Explain:**
  - why squash (one commit per order, and an undo that is a reset);
  - why the checks run on the merged result (two passing jobs can break together);
  - why a worktree of its own (your checkout and the jobs' stay untouched).

**Tests** (temp repos, real git, `ork-testtool` checks):
- two jobs that change different files merge, one commit each;
- two that change the same lines: the second is a `Conflict` naming the file, and the branch is
  where it was;
- a check that fails after the second merge: `ChecksFailed`, and the branch is back to the first's
  commit;
- the merge worktree is reused by a second queue on the same branch.

**Acceptance:** `cargo test --all-features --test it -- merge::`

### T03 · `ork plan run`: the plan's branch, the scheduler, resume after a crash · explain

**Branch** `feat/plan-run` · **Depends on** T02 · **Who** frontier

**Files:** `src/plans.rs` (the store: ids `p-xxxx` made with `create_dir` like jobs', `state.json`,
events), a new `src/scheduler.rs`, `src/cli/commands/plan.rs` (`run`, and `ork __plan ID`),
`src/jobs.rs` (`JobState.plan`, `.plan_order`), tests, docs/cli.md.

**Details**
1. **`ork plan run PLAN.json`:**
   - validate, as `ork plan check`;
   - make the plan (store, `plan.json`, `state.json`);
   - its branch `ork/p-<id>` from the base;
   - then run it in the foreground (it waits, like `ork run`) or with `--detach` start `ork __plan
     ID` and return.
2. **The loop** (in `ork __plan` or the foreground run), until nothing can move:
   - **ready orders:** every need `merged`, and no running order whose scope may overlap. Start
     each as a detached job (the v0.2 worker) from the plan branch's tip, with the order's fields,
     `JobState.plan` and `.plan_order` set. The servers' queue decides when it really runs.
   - **ended jobs:**
     - passed → into the merge queue (T02) with the plan's checks, then `merged` or `held`;
     - `failed_checks`, `gave_up` or `error` → the climb as today (`escalate`); after it, `held`.
   - after each step, write `state.json` and an event; heartbeat every 10 s; check `cancel`.
   - it ends `done` when every order is `merged` or `dropped`, `waiting` when the rest are `held`,
     `waiting` or need one.
3. **`--resume ID`:** load `state.json`, check each `running` order's job (still running: wait for
   it; ended: handle it as above), then go on. Any `ork plan` command that finds a `running` plan
   with a stale heartbeat says `ork plan run --resume ID`.
4. **Explain:**
   - the state machine (why state lives in a file: a crash loses nothing);
   - why jobs start from the plan branch's tip (they see what's merged);
   - why scope overlap waits rather than conflicts.

**Tests** (the fake model server; jobs finish at once):
- three orders, one needing another, all pass: two run side by side, the third after its need's
  merge, three commits on `ork/p-<id>`, `done`;
- two orders whose scopes may overlap never run at the same time (the events' order);
- an order failing its checks ends `held` (`failed_checks`) and the one that needs it stays
  `pending`; the plan is `waiting` (exit 3);
- killing `ork __plan` mid-plan, then `--resume`, finishes it.

**Acceptance:** `cargo test --all-features --test it -- plans::`

### T04 · Held orders and the chief: `status`, `wait`, `retry`, `drop`, `add` · explain

**Branch** `feat/plan-chief` · **Depends on** T03 · **Who** frontier

**Files:** `src/cli/commands/plan.rs`, `src/plans.rs`, `src/scheduler.rs`, tests, docs/cli.md.

**Details**
- **`ork plan status ID`:** the plan's status, each order's (with its job, minutes, cost), and for
  each held order its reason and the next moves. `--json` gives the state.
- **`ork plan wait ID [--timeout S]`:** until `done` (0) or `waiting` (3); `timed_out` as `ork
  wait`.
- **`ork plan retry ID ORDER [--role R] [--context "…"] [--needs ORDER]`:** a held order is run
  again, a new job from the plan branch's tip. `--context` is added to the order's, `--role`
  replaces it, `--needs` adds a need (an order you added).
- **How a move reaches the plan** (*settled in the build*): the command checks it at once, against
  the plan as it will be once earlier moves are applied, then leaves it as a request file in
  `.ork/plans/<id>/requests/`. The plan's process applies requests at each look, so it stays the
  only writer of `state.json` (a command writing it would be overwritten by the running loop). A
  plan that waits has no process: the move marks it `running` under its lock and starts one.
- **`ork plan drop ID ORDER`:** the order and every order that needs it (named) are `dropped`.
- **`ork plan add ID ORDER.json`:** a new order (an id, `needs` naming known orders), validated
  like the plan's. Typically a fix that `needs` nothing and a held order's retry that needs it.
- **`ork plan cancel ID`:** the running jobs are cancelled, and the plan is `error` (`cancelled`).
- **Explain:**
  - how the chief and the plan process talk: files and a wake-up, no daemon (the v0.2 decision);
  - why held orders don't stop the rest.

**Tests:**
- a held order, `retry` with `--context`: it passes and merges, and the plan is `done`;
- `drop` drops its dependents too;
- `add` an order that the held one's retry then needs;
- `wait` returns 3 on a held order.

**Acceptance:** `cargo test --all-features --test it -- plans::`

### T05 · `ork plan apply`, `ork plan discard`, `ork plan list`

**Branch** `feat/plan-apply` · **Depends on** T04 · **Who** any

**Files:** `src/cli/commands/plan.rs`, `src/cli/commands/jobs.rs` (the apply core, shared), tests,
docs/cli.md.

**Details:**
- `apply`: the plan's branch lands as a job's would. That's a merge, `--squash` or `--patch`, onto
  your branch; from a `worktree` base it lands as uncommitted changes. It's only for a `done` plan,
  or a `waiting` one with `--force`. Then the plan and its jobs are `applied`, and its worktrees and
  branches removed.
- `discard`: cancel it if it's live, then remove its worktrees, branches and jobs (`discarded`).
- `list`: every plan, newest first: id, name, status, orders merged out of all, cost.

**Tests:**
- a `done` plan applies: its commits on your branch, its worktrees gone;
- `discard` removes the branch and the jobs' worktrees;
- `apply` of a `waiting` plan needs `--force`.

**Acceptance:** `cargo test --all-features --test it -- plans::`

### T06 · MCP: `ork_plan`, and plan ids in `ork_wait`, `ork_result`, `ork_apply`, `ork_discard`

**Branch** `feat/plan-mcp` · **Depends on** T03 · **Who** frontier

**Files:** `src/mcp/tools.rs`, `src/mcp/mod.rs`, tests, docs/cli.md.

**Details:**
- `ork_plan { plan }`: a task (MCP Tasks, as `ork_delegate`) or the id at once.
- The four tools take a `p-…` id and call the plan commands' core.
- `ork_plan_act`, `ork_answer` and `ork_verify` come with their tasks (T04's moves here, T08, T09):
  add them in those PRs.
- *Built:* `ork plan run -` and `ork plan add ID -` read stdin (as `ork run -`), so the tools pass
  the JSON with no temp file; plan files are read from where the command runs.

**Tests:** over the MCP test harness:
- a two-order plan through `ork_plan`;
- `ork_wait` and `ork_result` on its id;
- `ork_apply` lands it.

**Acceptance:** `cargo test --all-features --test it -- mcp::`

### T07 · `ork apply A B C`: the merge queue for loose jobs

**Branch** `feat/apply-queue` · **Depends on** T02 · **Who** frontier

**Files:** `src/cli/commands/jobs.rs`, `src/merge.rs`, tests, docs/cli.md.

**Details:**
- With more than one job, `ork apply` runs them through a merge queue:
  1. a temporary branch from your branch's tip;
  2. each job merged in the order given, each job's own checks (and every `--check`) after its
     merge;
  3. it stops at the first that conflicts or breaks;
  4. what passed before it lands on your branch as one `ork apply` would (a merge of the temporary
     branch);
  5. the rest are reported, with why.
- One job: as today.
- `--squash` and `--patch` apply to the whole.

**Tests:**
- three jobs, all fine: three commits land;
- the second breaks the third's checks: the first two land, the third is named with the failing
  check;
- a conflict stops it the same way.

**Acceptance:** `cargo test --all-features --test it -- apply::`

### T08 · The waiting pause: the grunt asks, `ork answer` resumes · explain

**Branch** `feat/ask-chief` · **Depends on** T04 · **Who** frontier

**Files:** `src/tools/` (an `ask` tool), `src/grunt/mod.rs` (`LoopEnd::Waiting`, resuming from
messages), `src/grunt/transcript.rs` (reading it back), `src/orders.rs` (`JobStatus::Waiting`),
`src/runs.rs`, `src/work.rs`, a new `src/cli/commands/answer.rs`, `src/scheduler.rs`, `src/mcp/`
(`ork_answer`), tests, docs/cli.md, the guide.

**Details:**
- The `ask` tool's description: for an answer the repo and the order don't have; not for
  permission.
- When it's called, the loop ends `Waiting`:
  - the job's status is `waiting`, with an `asked` event;
  - the report's `open_questions` has the question;
  - the exit code is 3.
- Its worktree, transcript and budgets stay.
- **`ork answer JOB "…"`:** the answer goes in the job's `answer` file, the job is `queued`
  again (its heartbeat fresh) and its worker starts (`ork __work JOB`, as for any queued job; the
  file is what makes it a resume). The loop rebuilds its messages from the transcript, adds the
  answer as the `ask` call's result, and goes on: the same turn count, tokens and cost so far.
  - The context keeper trims as usual.
  - `ork wait` treats `waiting` as an end (exit 3).
- **In a plan,** the order is `waiting` and the plan too when nothing else can run. `ork answer`
  wakes it.
- **An order may say `"ask": false`** (unattended): then there's no `ask` tool.
- **Explain:**
  - why resuming the conversation, not a new job (the model keeps what it read);
  - how a transcript becomes messages again.

**Tests:**
- a script that calls `ask`: the job is `waiting` (exit 3);
- `ork answer` resumes it, and the next request's messages end with the answer; it passes;
- `"ask": false` leaves the tool out;
- in a plan, a waiting order makes the plan `waiting`, and the answer finishes it.

**Acceptance:** `cargo test --all-features --test it -- answer:: grunt::`

### T09 · Verifiers: `ork verify JOB`, and `verify` in a plan · explain

**Branch** `feat/verify` · **Depends on** T04 · **Who** frontier

**Files:** a new `src/cli/commands/verify.rs`, `src/scheduler.rs`, `src/routing.rs` (a role whose
model differs), `src/mcp/` (`ork_verify`), tests, docs/cli.md, the guide.

**Details:**
1. **The verifier's job:**
   - its base is the verified job (`base: JOB`), and its `write_scope` is the order's;
   - its checks are the order's;
   - its goal says: "Another model made this change for the order below. Find a bug in it: write
     a test that fails because of the change, or say why you find none. Don't change the code under
     test." It gets the order's goal and context, and the diff.
2. **The verdict:**
   - its checks pass: `held_up`;
   - they fail: `found`, with the failing check's tail and the test's file.
   - A `verify` event, and the verified job's report gets `verification { verdict, job }`.
3. **The role:**
   - `--role`, or the plan's or order's `verify.role`;
   - else, from the routing pool, the cheapest free role whose model isn't the verified job's;
   - none: the verified job's role.
4. **In a plan:** after an order passes and before its merge.
   - `found` holds it (`verifier`), and the chief sees the test;
   - `held_up` goes on to the merge.
   - The verifier's test isn't merged; the chief can `add` it as an order.
5. **`ork verify JOB`:** exit 0 for `held_up`, 4 for `found`, 1 for no verdict (`none`: the
   verifier gave up or failed).
   *Settled in the build:* the verifier has no repairs (a repair turn would "fix" its own failing
   test), no climb and no `ask`; a `held_up` verifier's job is discarded, a `found` one kept for its
   test; in a plan the order is `verifying` meanwhile; `ork_verify` is a task with MCP Tasks.
6. **Explain:**
   - why a failing test is the verdict (it can be run, where an opinion can't);
   - why another model.

**Tests:**
- a verifier script that writes a failing test gives `found`, and the plan holds the order;
- one that writes a passing test gives `held_up`, and the order merges;
- the role is another model when the pool has one.

**Acceptance:** `cargo test --all-features --test it -- verify:: plans::`

### T10 · No climb when the failing checks fail on the base commit too (#161)

**Branch** `fix/no-climb-failing-before` · **Depends on** none · **Who** any

**Files:** `src/escalation.rs`, `tests/it/escalation.rs`, docs/cli.md.

**Details** (*changed 2026-12-11, Ivan: "narrow it"*): "fails on the base too" alone can't be the
rule. A feature order's new test fails on the base by design, so most feature orders would never
climb; the v0.3 decision in src/escalation.rs says exactly that.

The rule, built so:
- the job ends `failed_checks`;
- its failing check fails on the base commit **the same way** (`checks::alike`: the exit code and
  the last 10 non-empty lines, each word with a digit set aside, so times and random temp names
  don't count);
- **and** the job changed files: its change made no difference to it.

Then the report says `failing_alike`, and there's no climb, but an `escalation_skipped` warning.
A job that changed nothing still climbs (a weak model that didn't try is what the ladder is for).
The base run now keeps how the check failed (`Option<CheckResult>`), not just whether.

**Tests:**
- a grunt that changes a file beside the point gets no climb, the warning and `failing_alike`;
- the climb tests as before (a grunt that changed nothing climbs);
- `decide` with `failing_alike`, and `alike` on the dogfood's rustup failure twice (alike), two
  different failing tests (not), and two exit codes (not).

**Acceptance:** `cargo test --all-features --test it -- escalation::`

### T11 · `edit_file` shows the closest lines when `old` isn't found (#163)

**Branch** `fix/edit-closest-lines` · **Depends on** none · **Who** any

**Files:** `src/tools/` (`edit_file`), its tests.

**Details:** when `old` isn't in the file, the error adds up to 3 places most like it. A place is a
run of lines the size of `old`, scored by the longest common substring with whitespace collapsed.
Each is shown with its line numbers and exact text (as `read_file` shows lines), after: "`old`
wasn't found; the closest lines are:". None when the file is empty.

**Tests:**
- a wrapped, column-aligned line edited with different spacing gets the right line in the error;
- an `old` found once still edits as before.

**Acceptance:** `cargo test --all-features --test it -- tools::`

### T12 · Apply a stack whose last job passed (#164)

**Branch** `fix/apply-passed-stack` · **Depends on** none · **Who** any

**Files:** `src/cli/commands/jobs.rs` (`apply`), `tests/it/stacked.rs`, docs/cli.md.

**Details:** `ork apply CHILD` where CHILD passed and its parents (`base_job`, up the chain) aren't
applied: today it says "apply PARENT first", and a failed parent needs `--force`. Now:
- it applies the chain, the first parent first, after a line naming them ("8qqx carries yvjk's work:
  applying yvjk, then 8qqx");
- a failed parent no longer needs `--force` when the child passed, since the child's checks ran on
  all of it;
- a failed child still needs `--force`.

**Tests:**
- a failed parent and a passed child: one `ork apply CHILD` lands both, in order;
- a failed child still needs `--force`.

**Acceptance:** `cargo test --all-features --test it -- stacked::` (*fixed: the stacked tests live there; there is no `apply` module*)

### T13 · The dashboard shows plans

**Branch** `feat/tui-plans` · **Depends on** T04 · **Who** frontier

**Files:** `src/tui/`, `src/stats.rs` (if the numbers need it).

**Details:**
- **A plan row above its jobs:** its id, name and status pill, and orders merged out of all.
- **Its jobs indented under it,** each with its order's id.
- **A held order's row** says why.
- **Keys:** `/plan ID` focuses one and shows its orders and events in the pager (*settled in the
  build:* rather than Enter on a plan row, since plan rows aren't selectable: the selection stays on
  jobs, as every key acts on a job); `/plan` alone shows every job again.
- The graph is v0.7's.

**Tests:** the TUI's render tests (`TestBackend`): a plan with a merged, a running and a held order
renders those three, the held one with its reason.

**Acceptance:** `cargo test --all-features --test it -- tui::`

### T14 · Guide, skill, README, decisions

**Branch** `docs/v0.6` · **Depends on** T05–T13 · **Who** frontier

- **The guide:**
  - when to send a plan rather than orders: two or more orders that land together, or one that
    needs another;
  - how to write one: narrow plan checks; needs for order, not for scopes;
  - what to do with a held order;
  - answering a question;
  - when to ask for a verifier.
- **The skill and the rules block:** one line on plans.
- **README:** a v0.6 section.
- **decisions.md:** what the build settled. **ideas.md:** mark the shipped items.

**Acceptance:** `cargo test --all-features --test it -- guide:: skill:: agents::`

### T15 · Dogfood and release v0.6.0

**Branch** `release/v0.6.0` · **Depends on** T14 · **Who** Ivan + frontier

1. **A real plan on this repo, from Claude Code through `ork_plan`:** four or more orders, two in
   parallel, one needing another, with the plan's checks after each merge. The chief applies the
   one branch.
2. **A plan where one order breaks the plan's checks after its merge:** it's held, the rest go on,
   and the chief retries it (with context) to `done`.
3. **Kill the plan's process mid-plan;** `ork plan run --resume` finishes it.
4. **A grunt asks;** the chief answers; it passes.
5. **A verifier on a real order:** its verdict in the report.
6. **`ork apply A B C`** on three loose jobs.
7. **Log it** in `docs/dogfood/v0.6.md`: the version goes to 0.6.0; decisions.md; the tag `v0.6.0`
   (Ivan's go); `ork update` on the laptop.

## Risks

- **Plan checks are slow** (they run after every merge): the guide says to keep them narrow, like an
  order's. A slow one shows in the `merge` events' seconds.
- **Concurrent git in one repo** (jobs' worktrees made while the plan merges): `git worktree add`
  and the merge take git's own locks. ork retries once on a lock error, as v0.2 does.
- **A resumed plan whose job ended while nobody watched:** handled from the job's state as if just
  seen. Every step is idempotent: merging an order checks whether its commit is already on the
  branch.
- **Resuming a conversation** (T08) after a long pause: the server may have dropped its cache, so it
  costs a full prompt once. The transcript's messages must round-trip exactly; a test checks it.
- **A verifier's false alarm** (a wrong test): its verdict holds the order, and the chief reads the
  test. The verifier is told not to change the code under test, and its scope is the order's.
- **The overlap test is conservative**: two orders it keeps apart may not have needed it. The note in
  `ork plan check` says so.

## What to measure

- A plan's wall time against its orders run one by one, and how much ran side by side.
- How often the plan's checks catch a merge that each order's own checks passed.
- Held orders by reason, and what the chief did with each.
- Verifiers: findings that were real, false alarms.
- Questions asked by grunts, and whether the answer led to a pass.
