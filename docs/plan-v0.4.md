# Plan: v0.4

Drafted 2026-12-08, after v0.3.0, from Ivan's answers. The theme is **ork picks the model**. The
chief stops juggling roles: an order with no role (or `role: auto`) goes to the cheapest model in
your pool that is up and free, so a local model first and its cloud twin when the local one is
busy or off. A failed order climbs to a stronger one. Public benchmarks give the starting strength
of each model, and your own applied work overrides them. Like docs/plan-v0.3.md, it's written so
that an agent can pick up one task at a time and finish it without asking.

## How to work from this file (agents: read this first)

The same rules as docs/plan-v0.3.md:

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
7. **Orders to models** follow docs/dogfood/v0.3.md's lessons: name the functions, the lines to
   read and the tests; put every file that builds a changed struct in `write_scope`, tests
   included; run each check yourself first; keep an order under ~8 files; give paid roles a
   `max_cost`.

## Progress

- [x] T01 Benchmarks and prices from OpenRouter, cached; `ork models` shows them · explain
- [x] T02 Is a role up, is it free: the probe and the claim · explain
- [x] T03 Routing: `role: auto`, the pool, `ork route` · explain
- [x] T04 Your record overrides: skip a role that keeps failing a kind
- [x] T05 Climbing by strength · explain
- [x] T06 A 500 about the model's own tool call is the model's failure (#121) · explain
- [x] T07 `ork run --role A --role B --wait` (#109)
- [x] T08 Refuse an order whose check can't start (#130): already built, since #57
- [x] T09 Small fixes: backups out of git (#125), refresh names the conflicts (#128), apply reports what landed (#129)
- [x] T10 Guide, skill, README, decisions
- [x] T11 Dogfood and release v0.4.0
- [x] T12 Tokens through each model, `ork ask`s included (Ivan, during the dogfood)

```mermaid
flowchart LR
  T01 --> T03
  T02 --> T03
  T03 --> T04
  T01 & T03 --> T05
  T06
  T07
  T08
  T09
  T04 & T05 & T06 & T07 & T08 & T09 --> T10 --> T11
  T12 --> T11
```

T06–T09 don't depend on routing and can go alongside T01 and T02.

## What v0.4 is

- **ork picks the model.** An order with no role, or `role: "auto"`, is routed. ork goes through
  the roles in `routing.pool` and takes the cheapest one that is up and free. A local server is
  free, so the local model comes first; when it's busy or off, the cloud twin. The pick and the
  reason are an event, a line for people and part of the report. A named role is used as before,
  and comparisons stay explicit (`--role A --role B`).
- **Strength from public benchmarks, then from your work.** ork fetches the Artificial Analysis
  Intelligence Index and the prices through OpenRouter's API (one call a day, cached) and shows
  them in `ork models`. A role that keeps failing a kind of order in your own jobs is skipped for
  that kind. No synthetic eval tasks: models are compared on real work that gets applied (Ivan).
- **Climbing by strength.** An escalated order climbs to the cheapest role in the pool that is up
  and stronger than the one that failed. A same-strength twin is skipped, so the local Qwen
  doesn't climb to the same Qwen in the cloud. A role's `escalate_to` still wins.
- **Fixes from the v0.3 dogfood:**
  - a llama-server 500 about the model's broken tool call counts as the model's failure (#121);
  - `--wait` for a comparison (#109);
  - an order whose check can't start is refused at once (#130);
  - backups kept out of git (#125);
  - refresh names only the conflicted files (#128);
  - apply says what landed (#129).

**v0.4 is done when:**
1. Every task is ticked and CI is green on Linux and Windows.
2. The v0.4.0 GitHub release has `ork` binaries for Linux and Windows.
3. With a pool of a local model and two cloud ones, orders sent with no role go to the local model
   when it's idle, and to the cloud twin when it's busy or the box is off. Each report says why,
   and the work is applied. All three cases are seen in the dogfood, on real orders.
4. An escalated order climbs past the same-strength twin to a stronger model.
5. OpenCode, registered by `ork init --agent opencode`, delegates and waits through plain tools
   (#124).
6. `ork models` shows each role's strength and price, with the source.

## Versions

| Version | What |
|---|---|
| v0.1 | released 2026-11-28: one blocking run at a time |
| v0.2 | released 2026-11-29 (v0.2.0, v0.2.1): background jobs, a model per order, the queue, the scoreboard, comparisons, `max_cost`, `ork recheck` |
| v0.3 | released 2026-12-07: `ork mcp` and MCP Tasks, `ork init` for agents, the escalation ladder, the eval, `ork refresh` |
| **v0.4** | ork picks the model: the pool, benchmarks and prices, climbing by strength; the v0.3 dogfood's fixes |
| later | the web UI (`ork serve`, #31), bubblewrap (#20), plans, verifiers and the merge queue (docs/swarm.md) |

## Not in v0.4

- A learned router: weights, embeddings of the goal, guessing an order's difficulty. The rule is
  fixed and readable, like the ladder.
- Picking among every model OpenRouter has. Routing picks only from the roles you put in the pool.
- Free comparison runs on the local model, run behind your back to gather data (an idea for later;
  it costs laptop memory and builds).
- Growing the eval suite. `ork eval` stays as built; real applied work ranks the models (Ivan).
- Routing a comparison (`--role auto` twice) or `ork ask` (it keeps its own `--role`).
- The web UI, sandboxing, plans, verifiers, the merge queue; an HTTP transport for MCP.

## Decisions made for v0.4 (also in docs/decisions.md)

- **Busy or off → the cloud** (Ivan). When the local model is busy or doesn't answer, the order
  goes to the next role in price order, the cloud twin, instead of waiting.
- **No role means auto** (Ivan). The guide asks agents to name a role, or `auto`, on purpose. When
  they leave it out, ork routes. With no `routing.pool` in the config, auto means `grunt`, as
  before.
- **Benchmarks are the prior, your applied work is the evidence** (Ivan: no time on synthetic eval
  tasks).
  - **The prior:** Artificial Analysis' Intelligence Index, from OpenRouter's
    `GET /api/v1/benchmarks`. It is the only index that already covers new models, both Qwen4s
    included. Artificial Analysis no longer publishes a coding index. Design Arena rates generated
    UIs. OpenRouter's tau-bench stopped on 2026-11-17.
  - **The evidence:** your record per role and kind (T04).
- **A fixed rule, readable and logged,** like the escalation ladder. Every pick says what it skipped
  and why, and `ork route` shows the pick without running anything.
- **A local server is free.** Cloud roles are compared by what a typical job costs at their
  OpenRouter price: 200k tokens in and 5k out, from the v0.3 dogfood's jobs. A role with no known
  price comes after the priced ones.
- **Only local servers are probed.** A cloud role is up when its key is set; a local one when its
  server answers `GET /models` within 2 seconds.
- **Climbing by strength skips equals.** The next rung is stronger by the index, not the next name
  in a list, so a local model and its cloud twin are one rung.

## Contracts (shared by every task)

### Config (T01, T03, T04)

```json
{
  "roles": {
    "grunt": { "server": "box", "model": "qwen4", "benchmark": "qwen/qwen4-35b-a3b" },
    "twin":  { "server": "openrouter", "model": "qwen/qwen4-35b-a3b", "max_cost": 0.5 },
    "max":   { "server": "openrouter", "model": "qwen/qwen4-max", "max_cost": 0.5 }
  },
  "routing": { "pool": ["grunt", "twin", "max"], "min_jobs": 10, "min_pass_rate": 0.5 }
}
```

(Only the new and relevant keys are shown; the other role fields stay as they are.)

- `roles.<name>.benchmark`: the OpenRouter model id whose scores stand for this role. Optional. A
  role on an OpenRouter server uses its own `model`. A local role needs it to have a strength.
- `routing.pool`: role names, each one in `roles` (config validation). Its order breaks ties only.
  Absent: auto means `grunt`.
- `routing.min_jobs` (10), `routing.min_pass_rate` (0.5): T04's override.

### The OpenRouter cache (T01)

- In the state dir (`queue::state_dir`): `openrouter/v1/models.json` (`GET /api/v1/models`: `id`,
  `canonical_slug`, `pricing.prompt`, `pricing.completion`) and `openrouter/v1/benchmarks.json`
  (`GET /api/v1/benchmarks?source=artificial-analysis&task_type=intelligence`:
  `model_permaslug`, `intelligence_index`, and `meta.as_of`, `meta.citation`).
- Each file is fetched again when it's older than 24 hours, by `ork models`, `ork route` and a
  routed run, or at once with `ork models --refresh`. The key is the `key_env` of the first server
  whose host is `openrouter.ai`, else `OPENROUTER_API_KEY`. The timeout is 5 s. A failed fetch
  keeps the old file and warns `openrouter_stale`; with no file and no key, there are no strengths
  or prices, and routing still works by place (local first) and pool order.
- A role's model maps through `models.json`: its `id`, then its `canonical_slug`, matches the
  benchmark row's `model_permaslug`. If there's no exact match, the newest permaslug that starts
  with `id + "-"` is used.
- **Strength** = `intelligence_index` (0–100), or none. **Price** of a typical job = 200,000 ×
  prompt + 5,000 × completion (USD); a local server's roles cost 0.
- The citation (`Source: Artificial Analysis (artificialanalysis.ai) via OpenRouter
  (openrouter.ai/rankings).`) is shown wherever strengths are (OpenRouter's terms).

### Up and free (T02)

- **Up:**
  - cloud: its `key_env` is set (or the server needs no key);
  - local (`Place::Local`): `GET {url}/models` answers within 2 s and lists the role's `model`.
  - One probe per server per routing.
- **Free:**
  - a server with no limit (`queue::limit` is `None`) is always free;
  - one with a limit is free when one of its slots can be locked now (then released), no live
    ticket waits, and no live claim is held.
- **The claim:** routing to a limited server writes `queue/v1/<server>/claims/<repo>-<job>`. The
  job's worker locks it from its start, through its worktree and `worktree.setup`, until it has its
  slot, then removes it. A claim nobody holds counts for 30 s (the worker's start-up), then it's
  stale and removed. So two orders routed in the same second don't both see the local model free:
  the second goes to the cloud. (Built so in T02: the plan had `ork run` hold the lock, but a
  detached `ork run` exits at once.)

### Routing (T03, T04, T05)

- **Who is routed:** an order with `role` absent or `"auto"`, from `ork run` (`--role auto` too),
  `ork_delegate`, and an escalation of a routed job. Comparisons and `ork ask` are not.
- **The pick:**
  1. Candidates are the pool's roles.
  2. Drop those T04 skips for this order's kind.
  3. Drop those that aren't up.
  4. Among the free ones, sort by price of a typical job (ascending), then strength (descending),
     then pool order. Take the first.
  5. If none is free: the first up role by the same order, where the job queues.
  6. If none is up: an `error` result, not a job, listing each role and why it was dropped.
  7. If T04 dropped every role that's up, ignore T04 for this order and warn
     `routing_record_ignored`.
- **The climb:** when a job with `escalate` climbs:
  1. If its role has `escalate_to`, use it.
  2. Else the cheapest role in the pool that is up and whose strength is greater than the failed
     role's.
  3. A failed role with no strength climbs only by `escalate_to`.
  4. Free doesn't matter here: a climb queues if it has to.
- **Event** `routed { role, reason, skipped: [{ role, why }] }`, right after `start` (built so in
  T03: `start` stays the first event, as docs/cli.md promises).
  - Human line: `  routed to twin: the cheapest free role (~$0.02 a job); grunt busy (1 running, 0 waiting)`.
  - `why` values: `not up (<detail>)`, `busy (<n> running, <m> waiting)`, `pricier`, `weaker`,
    `later in the pool`; T04 adds `record: <passed>/<n> passed on <kind>`.
- **State:** `JobState.routed: Option<String>`, the reason (`None` when the role was named).
  `ork status` shows it (and `data.state.routed`); the report keeps its `role`.

### Commands (T01, T03, T07)

```
ork models [--refresh]                   also: each role's strength and typical-job price, and the source
ork route [--kind KIND] [--json]         the pool now: up, free, price, strength, record; and the pick
ork run … [--role auto]                  routed (also with no --role, when the config has a pool)
ork run … --role A --role B --wait       start the comparison and wait for all of it (#109)
```

- `ork route` creates nothing and writes no claim. Its result:
  `data.pick` (the role or null), `data.reason`, `data.roles[]`
  (`role`, `up`, `free`, `price`, `strength`, `record`, `skipped`).
- `ork_delegate`'s `role`: `a role from the config, or "auto" (the default): ork picks from
  routing.pool`.

## T01 · Benchmarks and prices from OpenRouter, cached; `ork models` shows them · explain

**Branch** `feat/openrouter-cache` · **Depends on** - · **Who** frontier

**Files:** a new `src/openrouter.rs`, `src/config.rs` (`roles.<name>.benchmark`),
`src/cli/commands/models.rs`, tests, docs/cli.md.

**Details**
- The fetch, the cache and the mapping as in the contract. The HTTP client is the model client's
  (`reqwest`); a test sets the base URL (`ORK_OPENROUTER_URL`) to a fake server.
- `Strengths::load(env, config) -> Strengths` gives per role: `strength: Option<f64>`,
  `price: Option<f64>` (a typical job, 0 for local), `model_slug: Option<String>`.
- `ork models` adds two columns, `strength` and `~job`, and the citation and `as_of` under the
  table; `--refresh` fetches now. A local role without `benchmark` shows `-` and the hint
  `set roles.<name>.benchmark to an OpenRouter model id for its strength`.
- **Explain:** what the Intelligence Index is and isn't (a general score; the quantized local model
  isn't what was measured), and why 24 h and a file, not a fetch per run.

**Tests** (a fake OpenRouter): mapping by id, by `canonical_slug`, by prefix; a local role's price
is 0; a stale file is refetched and a failed fetch keeps it with a warning; no key and no file
gives no strengths without failing; `ork models` shows the columns and the citation.

**Acceptance:** `cargo test --all-features --test it -- openrouter:: models::`

## T02 · Is a role up, is it free: the probe and the claim · explain

**Branch** `feat/role-probe` · **Depends on** - · **Who** frontier

**Files:** `src/queue.rs` (`Queue::is_free`, claims), a new `src/routing.rs` (the probe only;
T03 adds the pick), `src/work.rs` (drop the claim at the slot), tests.

**Details**
- `Queue::is_free(max) -> Free { free: bool, running: u32, waiting: u32 }`: try each slot and
  release it, count live tickets and live claims.
- `Queue::claim(name)` writes it; `Queue::hold_claim(name) -> Option<Claim>` is the worker's lock,
  removed when dropped (once `acquire` returns, or on any end); the stale rule (`claim_grace`).
- `probe(config, role) -> Up { up: bool, detail: String }`, one `GET /models` per server, 2 s.
- **Explain:** why a lock you take and drop is an honest "free now" and still a race, and how the
  claim closes the race between routing and the slot.

**Tests:** a held slot makes the server busy; a live ticket or claim does too; a stale claim is
removed; a dead local server is not up within ~2 s; a cloud role is up with its key set and not
without it.

**Acceptance:** `cargo test --all-features --test it -- queue:: routing::`

## T03 · Routing: `role: auto`, the pool, `ork route` · explain

**Branch** `feat/routing` · **Depends on** T01, T02 · **Who** frontier

**Files:** `src/routing.rs`, `src/config.rs` (`routing`), `src/orders.rs` (`"auto"`),
`src/cli/commands/run.rs`, a new `src/cli/commands/route.rs`, `src/cli/mod.rs`, `src/events.rs`,
`src/jobs.rs` (`routed`), `src/mcp/tools.rs` (the `role` description), tests, docs/cli.md.

**Details**
- `route(order, config, env) -> Routed { role, reason, skipped }` as in the contract (steps 1 to
  6; T04 adds step 2 and 7).
- `ork run`: when the order is routed, route before the job is created; write the claim; emit
  `routed`; record `routed` in the state. An order with `role` naming a role works as today.
- With no `routing.pool`, auto is `grunt`, and no `routed` event is written.
- `ork route` as in the contract.
- **Explain:** the rule, step by step, and why price comes before strength (the ladder climbs when
  the cheap one isn't enough).

**Tests** (fake servers: one local, two cloud): idle local → the local role; local busy (a held
slot) → the cheaper cloud role; local down → the same; nothing up → an error listing why; two
orders routed at once → local, then cloud (the claim); `--role grunt` isn't routed; no pool →
grunt; `ork route` matches what a run would pick.

**Acceptance:** `cargo test --all-features --test it -- routing:: run:: mcp::`

## T04 · Your record overrides: skip a role that keeps failing a kind

**Branch** `feat/routing-record` · **Depends on** T03 · **Who** any

**Details**
- For a routed order with a `kind`, the scoreboard row (role, kind) over every known repo
  (`stats`'s `--all` path, `GroupBy::Role`) skips the role when `n >= routing.min_jobs` and
  `passed < routing.min_pass_rate`. `why`: `record: 3/12 passed on test`.
- If that drops every role that's up: ignore it, warn `routing_record_ignored`.
- `ork route` shows each role's record for `--kind`.

**Tests:** twelve failed `test` jobs on a role skip it for `test`, not for `docs`; nine don't; all
roles skipped → ignored with the warning.

**Acceptance:** `cargo test --all-features --test it -- routing::`

## T05 · Climbing by strength · explain

**Branch** `feat/climb-by-strength` · **Depends on** T01, T03 · **Who** frontier

**Files:** `src/escalation.rs` (`decide`), `src/routing.rs`, tests, docs/cli.md.

**Details**
- `escalation::decide` asks `routing::climb_target` when the failed role has no `escalate_to`,
  for any job with `escalate` and a pool (routed or named).
- The rule as in the contract. The `escalated` event's reason adds `stronger: 25 → 43`.
- **Explain:** why a strength step and not a list position; why a climb may queue.

**Tests:** grunt (25) fails → `max` (43), not `twin` (25); `escalate_to` wins; a failed role with no
strength doesn't climb without `escalate_to`; nothing stronger is up → no climb, with a `no_climb`
warning (built so: the report is written before the climb is decided).

**Acceptance:** `cargo test --all-features --test it -- escalation:: routing::`

## T06 · A 500 about the model's own tool call is the model's failure (#121) · explain

**Branch** `fix/tool-call-500` · **Depends on** - · **Who** frontier

**Details**
- In the model client, a 5xx whose body says the server couldn't parse the model's tool call
  (llama-server: `Failed to parse tool call arguments`; match `parse` and `tool call`, any case)
  isn't retried. It returns a typed error, `ModelError::BadToolCall(detail)`.
- The grunt loop treats it as a malformed call:
  - it counts toward `guards.malformed_call()` (giving up with `malformed_tool_calls`, which
    climbs);
  - it sends one repair message: `Your last tool call was cut off or wasn't valid JSON (the server
    said: …). If it was long, make the change in smaller pieces.`
- **Explain:** why `error` must mean infrastructure for the scoreboard and the ladder, and how the
  body tells the two apart.

**Tests** (the fake server answers that 500): one 500 then a good call → the job goes on, with no
retry delay; repeated 500s → `gave_up`, `malformed_tool_calls`; a 500 with another body is still
retried and ends `error`.

**Acceptance:** `cargo test --all-features --test it -- grunt:: model::`

## T07 · `ork run --role A --role B --wait` (#109)

**Branch** `feat/group-wait` · **Depends on** - · **Who** any

**Details**
- `--wait` (with several roles) starts the group, then waits as `ork wait` does on all its jobs;
  the result and the exit code are `wait`'s. `--timeout S` passes through.
- With one role, `--wait` is refused as redundant (a foreground run already waits).

**Tests:** a group of two with `--wait` returns both reports and wait's exit code; `--timeout`
returns `timed_out`.

**Acceptance:** `cargo test --all-features --test it -- run:: background::`

## T08 · Refuse an order whose check can't start (#130)

**Already built, since #57 (v0.2):** `ork run`, and so `ork_delegate`, looks up each check's
program and each `worktree.setup` command on PATH before anything is created
(tests/it/run.rs). #130 is closed. The v0.3 friction behind it was different: `cargo` was on
PATH, but the tests it ran needed python and node, which no PATH lookup can see; a job image with
the common runtimes, or `worktree.setup`, is the way there. The spec below stays as written.

**Branch** `feat/check-preflight` · **Depends on** - · **Who** any

**Details**
- At submit (`ork run`, `ork_delegate`, before anything is created), each check's program and
  each `worktree.setup` command's is looked up on PATH in the job's environment (with PATHEXT on
  Windows). Reuse `eval::missing`.
- A missing one is an order problem (exit 1, nothing created):
  `check "pytest -q": pytest isn't on PATH here`.

**Tests:** a check whose program doesn't exist is refused with that message; one that exists
passes; a setup command too.

**Acceptance:** `cargo test --all-features --test it -- run:: orders::`

## T09 · Small fixes: backups out of git (#125), refresh names the conflicts (#128), apply reports what landed (#129)

**Branch** `fix/v0.3-dogfood` · **Depends on** - · **Who** any

**Details**
- **#125:** when `ork init --agent` writes a backup inside the repo, it adds `*.ork-backup` to
  `.git/info/exclude` (once), as `ork init` does for `.ork/`.
- **#128:** `ork refresh`'s conflict lists `git diff --name-only --diff-filter=U`, taken before the
  abort.
- **#129:** `ork apply` in patch mode: `commit` is `null`, the job's tip is `job_tip`, and a new
  `landed` field is `"uncommitted"` or `"commit"` in every mode. docs/cli.md changes with it.

**Tests:** one per fix, in `init::`, `refresh::` and `jobs::`.

**Acceptance:** `cargo test --all-features --test it -- init:: refresh:: jobs::`

## T10 · Guide, skill, README, decisions

**Branch** `docs/v0.4` · **Depends on** T04, T05, T06, T07, T08, T09 · **Who** frontier

- **The guide:** name a role or `auto` (no role = auto); what the pool is; reading `routed`; `ork
  route`; `escalate` climbs by strength.
- **The skill and the rules block** (`agents::RULES`): one line on `auto`.
- **README:** a v0.4 section; the config example with a pool.
- **decisions.md:** what the build settled. **ideas.md:** mark the shipped items.

**Acceptance:** `cargo test --all-features --test it -- guide:: skill:: agents::`

## T11 · Dogfood and release v0.4.0

**Branch** `release/v0.4.0` · **Depends on** T10, T12 · **Who** Ivan + frontier

1. Install; set the pool (the local Qwen, its cloud twin, Qwen4 Max) and `roles.<local>.benchmark`;
   `ork models` and `ork route`.
2. Real orders for this repo with no role:
   - **box on, local model idle:** goes to the local model;
   - **local busy (another job running):** goes to the twin;
   - **box off (Ivan says when):** goes to the twin.
   Apply what passes, and log each pick and its reason.
3. An escalated order that fails on the local model climbs past the twin to Max.
4. OpenCode, registered by `ork init --agent opencode`, delegates and waits through plain tools
   (#124).
5. Release: the version goes to 0.4.0, decisions.md, and the tag `v0.4.0` (Ivan's go).

## T12 · Tokens through each model, `ork ask`s included

**Branch** `feat/token-totals` · **Depends on** - · **Who** any · From Ivan, during the dogfood:
"some sort of token counter per model/worker not only cost and rating … so i can track how many
tokens go through my local model and others"

- **`stats::TokenTotals`:** per model (or role), the jobs that got a report (any status: their
  tokens were spent), the asks, tokens in and out, cost; a total; and the totals by place (local,
  cloud) from each row's server url (`Place::of_url`, as the dashboard does). `--kind` keeps
  that kind's jobs and no asks (an ask has no kind).
- **`ork ask` is kept:** one line per ask in the repo's `.ork/asks.jsonl` (`.ork/` excluded
  from git first), and the repo goes in `repos.txt` so `--all` finds it. Recording failing is
  a warning (`ask_not_recorded`), never the ask's failure.
- **`ork stats`** prints the totals below the scoreboard (`where`, `jobs`, `asks`, `in`,
  `out`, `total`, `cost`; `all local` and `all cloud` when both appear) and returns them in
  `data.tokens`.

**Tests:** in `stats::` (rows, asks by model and role, places, a role on two servers) and
`ask::` (the ask's line, a line cut short).

**Acceptance:** `cargo test --all-features --test it -- stats:: ask::`

## Risks

| Risk | What to do |
|---|---|
| The index doesn't fit the quantized local model, or coding | a prior only; your record (T04) overrides after `min_jobs`; `ork route` shows both |
| Artificial Analysis or OpenRouter changes fields (the coding index already went) | read one field, `intelligence_index`; a missing field means no strength, and routing still works |
| The fetch fails or hits the limits (30/min, 500/day) | two calls a day, cached; a failure keeps the old file; no key means no strengths |
| A probe slows every run, or a sleeping box hangs it | 2 s timeout; only local servers are probed, once per server |
| Routing spends money the chief didn't choose | only roles in the pool; each cloud role's `max_cost`; the `routed` event, the human line and the report; `ork route` to look first |
| A shared llama-swap swaps another project's model out when an order lands there | leave that role out of the pool; the docs say so |
| Two orders routed at once both pick the local model | the claim (T02) |

## What to measure

- Where routed orders go (local or cloud) and why; cost per applied job, routed against named.
- How often a climb happens, from which strength to which, and whether it then passes.
- How often T04 skips a role, and whether the next one does better.
- Whether a fresh agent sends orders without a role, or names one.
