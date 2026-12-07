# Plan: v0.3

Drafted 2026-11-29, after v0.2.1, from Ivan's answers. The theme is **agents call ork directly,
and ork measures itself**. The chief's agent talks to orkestr8R over MCP instead of a shell, a
failed order can climb to a stronger model by a rule, and an eval runs the same real tasks on every
model, so the scoreboard ranks them on equal work. Like docs/plan-v0.2.md, it's written so that an
agent can pick up one task at a time and finish it without asking.

## How to work from this file (agents: read this first)

The same rules as docs/plan-v0.2.md:

1. Read `AGENTS.md`, then this whole file once. The contracts below are shared by every task.
2. Take the **first task in Progress that isn't ticked and whose dependencies are ticked.** One task
   = one branch (named in the task) = one PR into `main`.
3. Build exactly what the task says. If something belongs to a later task or version, leave it. If
   the spec is wrong or unclear, fix this file in the same PR and say so in the PR description.
4. A task is done when its acceptance commands pass, on Linux and Windows CI. Tick it in Progress in
   the same PR. Who merges follows the merge policy in `AGENTS.md`.
5. Tasks marked **explain** are the heart of the harness. Ivan wants to learn them, so explain each
   piece as it goes in: what it does, why it's there, and the Rust idiom used. Briefly.
6. **Who:** *any* is mechanical and fully specified, fine for a local model or a mercenary through
   `ork run --role A --role B` (compare them, apply the best); *frontier* needs judgment.
7. **Orders to models** follow docs/dogfood/v0.3.md's lessons: name the functions, the lines to
   read and the tests; run each check yourself first; keep an order under ~8 files; give paid roles
   a `max_cost`.

## Progress

- [x] T01 `ork mcp`: the MCP server and its six tools · explain
- [x] T02 MCP Tasks for `ork_delegate` (Claude Code) · explain
- [x] T03 `ork init` sets up agents: MCP registration and delegation rules
- [x] T04 The escalation ladder · explain
- [x] T05 `ork eval`: the runner · explain
- [x] T06 The eval suite: the first tasks
- [x] T07 `ork refresh JOB` (#75)
- [x] T08 The reread nudge (#99) · explain
- [x] T09 `ork doctor` on Windows: a key set for the user only (#87)
- [x] T10 Guide, skill, README, decisions
- [x] T11 Dogfood and release v0.3.0

```mermaid
flowchart LR
  T01 --> T02
  T01 --> T03
  T04
  T05 --> T06
  T07
  T08
  T09
  T02 & T03 & T04 & T06 & T07 & T08 & T09 --> T10 --> T11
```

T04, T05, T07, T08 and T09 don't depend on MCP and can go alongside T01.

## What v0.3 is

- **The chief's agent calls tools, not a shell.** `ork mcp` is an MCP server over stdio. Its six
  tools are thin adapters over the commands that already exist. A delegated order is a real
  background job (v0.2), so it outlives the MCP process. In Claude Code it's also an MCP *task*
  that the agent can leave running and come back to.
- **Setup inside the tool.** `ork init` registers the MCP server with the agents you use, and
  writes the delegation rules into the repo's `CLAUDE.md` / `AGENTS.md`, as `ork skill install`
  already does for the skill.
- **Escalation by a rule.** An order may climb one rung (grunt → mercenary) when it fails its
  checks or gives up, up to a ceiling, by a fixed rule you can read in the config and see in the
  events. Never on a check that fails on the base too: that's the order's fault (#85).
- **The eval.** `ork eval --role A --role B` runs a fixed suite of real tasks on each role, in
  throwaway repos, and judges each with checks the model never saw. The same work for every model,
  so the numbers compare.
- **The leftovers from the dogfood:** `ork refresh JOB` for stale jobs (#75), a nudge for the
  reread loop (#99), a Windows hint in `ork doctor` (#87).

**v0.3 is done when:**
1. Every task is ticked and CI is green on Linux and Windows.
2. The v0.3.0 GitHub release has `ork` binaries for Linux and Windows.
3. A **fresh** Claude Code session, with only `ork init`'s setup (MCP, rules, skill), delegates
   two orders through MCP (as tasks), keeps working, comes back to them, and applies them. This is
   v0.2's open "done when".
4. Codex CLI or Gemini CLI, registered by `ork init`, delegates and waits through plain tools.
5. `ork eval` runs the suite on at least the grunt and two mercenaries, and `docs/dogfood/v0.3.md`
   has the table.
6. An escalated order is seen climbing a rung, with its cost capped.

## Versions

| Version | What |
|---|---|
| v0.1 | released 2026-11-28: one blocking run at a time |
| v0.2 | released 2026-11-29 (v0.2.0, v0.2.1): background jobs, a model per order, the queue, the scoreboard, comparisons, `max_cost`, `ork recheck` |
| **v0.3** | `ork mcp` and MCP Tasks, `ork init` for agents, the escalation ladder, the eval, `ork refresh`, the reread nudge, the Windows doctor hint |
| later | the web UI (`ork serve`, #31), bubblewrap (#20), routing suggestions from the scoreboard, plans, verifiers and the merge queue (docs/swarm.md) |

## Not in v0.3

- An HTTP transport for MCP (stdio only); MCP resources and prompts (tools only).
- Automatic routing (the chief still picks the role; the ladder only climbs after a failure).
- The web UI, sandboxing, plans, verifiers, the merge queue.
- Agents other than the four (`claude`, `codex`, `gemini`, `opencode`) in `ork init`.
- An eval suite that grows itself from your jobs (later, maybe: a passed, applied job as a task).

## Decisions made for v0.3 (also in docs/decisions.md)

- **Claude Code first** (Ivan). The MCP server is built and dogfooded with Claude Code, the only
  client with MCP Tasks. The tools stay plain enough that Codex, Gemini CLI and OpenCode work
  without Tasks (`ork_delegate` returns the job id, `ork_wait` polls with a short timeout), and one
  of them is smoke-tested before the release.
- **The tools are thin adapters.** Each calls the same function as its CLI command and returns that
  command's `result` JSON. No logic of their own: one behaviour, two front doors.
- **Six tools,** because every tool description costs the chief context on every turn:
  `ork_delegate`, `ork_wait`, `ork_result`, `ork_apply`, `ork_discard`, `ork_ask`. Everything else
  (stats, recheck, refresh, cancel) stays on the CLI; the guide says how to reach it.
- **A task watches a job; it isn't the job.** MCP tasks live in the MCP process's memory and die with
  it. The job is a v0.2 background job, so a restarted MCP server (or the CLI) still finds it.
- **Escalation is opt-in per order** (`escalate: true` / `--escalate`), climbs at most
  `defaults.max_escalations` rungs (default 1), along `roles.<name>.escalate_to`. The next rung
  starts **fresh from the same base**, with the failed attempt's reason and open questions in its
  context, not on top of its work. Every climb is an event, and both jobs point at each other.
- **The eval runs in throwaway repos,** never in yours: each task is a small fixture project plus an
  order plus *hidden* checks (oracle files copied in after the job), so a model can't pass by
  editing the test it was shown.
- **Editing an agent's config is careful.** `ork init` reads the file, changes only the `ork`
  entry, writes a backup (`.ork-backup`) first, and says what it changed. A file it can't parse is
  left alone, with the exact lines to add.

## Contracts (shared by every task)

### MCP tools (T01)

| Tool | Arguments | Same as | Returns |
|---|---|---|---|
| `ork_delegate` | the order (`goal`, `context`, `paths`, `write_scope`, `checks`, `mode`, `kind`, `role` or `roles[]`, `base`, `max_cost`, `escalate`) | `ork run - --detach` (several roles: a comparison) | `run`'s `queued` result: the job id (or `data.jobs` and `data.group`); with Tasks, a task |
| `ork_wait` | `jobs[]`, `timeout_s` (default 45, at most 50), `any` | `ork wait … --timeout` | `wait`'s result; `data.timed_out` while still going |
| `ork_result` | `job`, `include_diff` (default false), `max_diff_lines` (default 300) | `ork status` + `ork diff` | the report, and the diff when asked |
| `ork_apply` | `job`, `mode` (`merge`, `squash` or `patch`), `force` | `ork apply` | `apply`'s result |
| `ork_discard` | `jobs[]` | `ork discard` | `discard`'s result |
| `ork_ask` | `question`, `paths[]`, `role` | `ork ask` | the answer |

- The server runs in the directory it was started in (the agent's project). Every tool works on that
  repo; a tool call there outside a git repo is an error result.
- A command error is a tool result with `isError: true` and the message. It's never a protocol
  error, so the agent reads it.
- The result content: the command's `result` JSON as text, and the same as `structuredContent`.
- The tool descriptions are short, one or two lines each, and point to `ork guide` for the rest.
- Logs go to stderr; stdout is the protocol.

### MCP Tasks (T02)

- The server advertises the `io.modelcontextprotocol/tasks` extension. When the client asks for a
  task on `ork_delegate`, the job is submitted as usual and the answer is a task. The task's status
  follows the job's: `working` while it's queued or running; `completed` with `wait`'s result once
  it ends (whatever its status, even `failed_checks`, since the agent reads the report);
  `cancelled` after `tasks/cancel`, which runs `ork cancel`.
- TTL: none (`with_ttl_ms(None)`); rmcp's default of 5 minutes would fail every real job.
- A comparison (`roles[]`) is one task that completes when every sibling has ended.
- An escalated job's task follows the climb and completes with the last rung's result.

### Config, order and state (T04)

- `roles.<name>.escalate_to: "<role>"`, the next rung. `defaults.max_escalations: 1`.
- Order: `escalate: bool` (`--escalate`); default false.
- State: `escalated_from: "<id>"` on the new job, and `escalated_to: "<id>"` on the old one.
- Event `escalated { from, to, role, reason }`, written to both jobs' events.
- `ork wait` on a job that escalated returns the last rung's result, with `data.escalated: [ids]`.
  So the chief waits on the id it got.

### The eval (T05, T06)

```
eval/
  <task>/
    task.json        { "name", "kind", "requires": ["cargo"], "order": { … }, "verify": ["cargo test --test hidden"] }
    repo/            the fixture project (copied to a temp dir and made a git repo per run)
    hidden/          files copied into the job's worktree after it ends, before `verify` runs
```

- `ork eval [--suite DIR] --role A [--role B…] [--task NAME…] [--json]`. The suite defaults to the
  repo's `eval/`.
- For each task: a temp copy of `repo/`, made a git repo with one commit. The order runs on every
  role as a comparison group. Then `hidden/` goes into each finished job's worktree, and `verify`
  runs there.
- A task whose `requires` aren't on PATH is skipped, and the skip is shown.
- The result per (task, role): the job's status, `verified` (the hidden checks passed), turns,
  minutes, tokens and cost. The table puts roles in columns.
- Results go to `eval/results/<date>-<time>.json` (git-ignored), plus the run's `result` JSON.
- Eval jobs live in the temp repos, so they don't touch your `ork stats` (no `remember_repo`). The
  eval's own table is their scoreboard.

### Commands (T03, T07, T09)

```
ork mcp                                  the MCP server over stdio (agents start it; not for people)
ork init … [--agent NAME]…               also: register `ork mcp` with each agent, write the delegation rules
ork eval [--suite DIR] --role A [--role B…] [--task NAME]…
ork refresh JOB [--onto REF]             bring a job's branch up to date, then run its checks again
```

## T01 · `ork mcp`: the MCP server and its six tools · explain

**Branch** `feat/mcp` · **Depends on** - · **Who** frontier

**Files:** `Cargo.toml` (`rmcp` with `server`, `macros`, `transport-io`; `schemars`),
`src/mcp/{mod,tools}.rs`, `src/cli/mod.rs` (`Mcp`), docs/cli.md (the MCP section becomes real).

**Details**
- Check rmcp's current version and API first, against the research in docs/ideas.md (rmcp 3.12.0
  was current on 2026-11-28). Write down what changed.
- `ork mcp` starts the server: `Server::new(ctx).serve(stdio()).await?.waiting().await`.
- Each tool builds the same arguments as its CLI command and calls the same function (run, wait,
  status + diff, apply, discard, ask), with a `CliContext` whose events go nowhere and whose cwd is
  the server's.
  - Several roles for `ork_delegate` go through the comparison path (#80).
  - `--detach` is always on: a tool call never waits for a job.
- `ork_wait` caps `timeout_s` at 50, since Codex's default tool timeout is 60 s.
- **Explain:**
  - what MCP is (JSON-RPC over stdio, `initialize`, `tools/list`, `tools/call`);
  - why the tools are adapters;
  - the `#[tool_router]` / `#[tool]` macros and `Parameters<T>` with `JsonSchema`.

**Tests** (`tests/it/mcp.rs`, driving the server in process through rmcp's client over a duplex
pipe, or `ork mcp` as a child with `ORK_EXE`):
- `tools/list` has exactly the six tools, each with a schema;
- `ork_delegate` against the fake model server returns a job id, and `ork_wait` then gives the
  passed result;
- `ork_result` with `include_diff` has the diff;
- `ork_apply` merges the job;
- a bad order is an `isError` result naming the problem;
- `ork_wait` with `timeout_s: 1` on a slow job gives `timed_out`.

**Acceptance:** `cargo test --all-features --test it -- mcp:: guide::`

## T02 · MCP Tasks for `ork_delegate` (Claude Code) · explain

**Branch** `feat/mcp-tasks` · **Depends on** T01 · **Who** frontier

**Files:** `src/mcp/{mod,tasks}.rs`, tests.

**Details**
- Advertise the tasks extension. On a task-augmented `tools/call` of `ork_delegate`, submit the job,
  register a task (rmcp's `task_manager`, TTL none), and answer with it.
- A watcher polls the job state (every 1 s, the job files) and moves the task to `completed` with
  the job's `wait` result, or to `failed` with the error.
- `tasks/cancel` runs `ork cancel` on the job (on every sibling for a comparison).
- An escalated job: the watcher follows `escalated_to` (when T04 is in; until then, nothing to
  follow).
- **Explain:** what an MCP task is, why the job and not the task holds the work, and how Claude Code
  backgrounds a call (after 2 minutes) and polls it.

**Tests:**
- a task-augmented call returns a task that completes with the passed result;
- `tasks/cancel` cancels the job (`error`, reason `cancelled`);
- a client without tasks gets the plain job id, as in T01.

**Acceptance:** `cargo test --all-features --test it -- mcp::`

## T03 · `ork init` sets up agents: MCP registration and delegation rules

**Branch** `feat/init-agents` · **Depends on** T01 · **Who** frontier (the file edits), then any

**Files:** `src/cli/commands/init.rs`, `src/agents.rs` (new: where each agent keeps its MCP config
and its rules file), `src/skill.rs` (reuse the agent list), tests, docs.

**Details**
- `ork init … --agent claude --agent codex …` (the picker wasn't built: agents run `ork init`
  without a terminal; see docs/decisions.md).
- Registration, per agent:

  | Agent | How |
  |---|---|
  | Claude Code | `claude mcp add -s user ork -- ork mcp` when `claude` is on PATH; else the repo's `.mcp.json` `{"mcpServers": {"ork": {"command": "ork", "args": ["mcp"]}}}` |
  | Codex CLI | `~/.codex/config.toml`, `[mcp_servers.ork]` `command = "ork"`, `args = ["mcp"]` |
  | Gemini CLI | `~/.gemini/settings.json`, `mcpServers.ork` |
  | OpenCode | `opencode.json`, `mcp.ork` (`type: "local"`, `command: ["ork", "mcp"]`) |

  Each one: read, change only `ork`, write a backup first (`<file>.ork-backup`), and say what changed.
  Running it again changes nothing. A file it can't parse is left alone, and ork prints the lines to
  add.
- **Delegation rules:** a marked block in the repo's `CLAUDE.md` (Claude Code) or `AGENTS.md` (the
  others): `<!-- orkestr8r:begin -->` … `<!-- orkestr8r:end -->`, replaced in place on a rerun.
  - What it says: delegate mechanical, checkable work; use the `ork_*` tools; one goal and one
    check per order; `ork guide` for the rest.
  - About 10 lines: it's in the chief's context every turn.
- The skill, as `ork skill install` does today.
- `ork doctor` shows, for each agent, whether it's registered.

**Tests:**
- each agent's file is created, then updated in place, then left unchanged on a rerun, with a backup;
- an unparsable file is left alone, with the lines to add;
- the rules block is replaced, not repeated;
- `claude` missing from PATH falls back to `.mcp.json`.

**Acceptance:** `cargo test --all-features --test it -- init:: skill:: doctor::`

## T04 · The escalation ladder · explain

**Branch** `feat/escalation` · **Depends on** - · **Who** frontier

**Files:** `src/config.rs`, `src/orders.rs`, `src/jobs.rs`, `src/work.rs`, `src/cli/commands/{run,follow}.rs`,
`src/events.rs`, tests, docs.

**Details**
- When a job with `escalate: true` ends, the worker decides whether it climbs. It climbs when:
  - it ended `failed_checks` or `gave_up`;
  - (built differently: the plan also said **not** when every failing check is in `failing_before`,
    as the order's fault (#85). But most feature orders start with a check that fails on the base,
    so that rule would almost never let one climb; it was dropped, see docs/decisions.md);
  - **not** on `error`, which is infrastructure;
  - its role has `escalate_to`;
  - fewer than `defaults.max_escalations` climbs have happened so far.
- Then it creates a new job:
  - the same order and base, with role = `escalate_to`;
  - the context gets one paragraph: `A previous attempt (role R, job X) ended <status>: <reason>.
    Its open questions: …`;
  - `escalated_from` and `escalated_to` are set on the two jobs, and `escalated` goes to both
    jobs' events.
- The new job starts as a background job.
- The cost cap is the new role's `max_cost`.
- `ork wait` and `ork status` on the old id follow `escalated_to` to the last rung (`data.escalated`).
- The dashboard shows the climb.
- **Explain:** why a fixed rule and not a guess, why a fresh start and not stacked work, and why
  never on an error (and why a base failure doesn't hold it back, after all).

**Tests** (fake servers for two roles):
- a `gave_up` grunt job with `escalate` climbs to the mercenary, which passes; `ork wait` on the
  grunt's id returns the mercenary's result;
- no climb without `escalate`, on `error`, or past `max_escalations`; a check failing on the base
  doesn't hold it back;
- the context carries the reason.

**Acceptance:** `cargo test --all-features --test it -- escalation:: run:: background:: tui::`

## T05 · `ork eval`: the runner · explain

**Branch** `feat/eval` · **Depends on** - · **Who** frontier

**Files:** `src/eval.rs` (new), `src/cli/commands/eval.rs`, `src/cli/mod.rs`, `.gitignore`
(`eval/results/`), tests, docs.

**Details**
- The suite format and the flow are in the contracts above.
- Per task, the temp repo is made with `git init`, one commit and the fixture's files. Then the
  order runs as a comparison over the roles.
- The runner waits for every job, copies `hidden/` into each finished worktree, and runs `verify`
  there with the job's runner (#91's limit applies). Temp repos are removed at the end unless
  `--keep`.
- Ctrl+C cancels every job and still writes what it has.
- The table: one row per task, one column per role, each cell `✓ 3.1m $0.01`, `✗ verify` or
  `gave_up`. A total row gives the verified count and the summed cost.
- **Explain:** what makes an eval fair (the same base, hidden checks, the same budget), and what it
  can't tell (one run per cell: noise; the suite is small).

**Tests** (a two-task suite in `tests/it/fixtures/eval/`, fake servers): a passing and a failing
role; hidden checks that the visible ones don't catch; `requires` skipping; the results file.

**Acceptance:** `cargo test --all-features --test it -- eval::`

## T06 · The eval suite: the first tasks

**Branch** `feat/eval-suite` · **Depends on** T05 · **Who** any (each task is a small, exact job;
send them to the mercenaries)

**Details**
- Eight tasks, each a fixture of a few files, real enough to need reading:
  - Rust (cargo): a bug fix with a hidden regression test; tests for an untested module; a refactor
    that must keep the hidden tests green.
  - Python (`python -m pytest`): a feature behind a hidden test; a fix.
  - TypeScript or JavaScript (`node --test`): a feature; a rename across three files.
  - A docs task, with a hidden `git grep` check.
- Each `task.json` has a realistic `kind`, a `max_cost` for paid roles and `max_turns` 40.

**Acceptance:** `ork eval --suite eval --role grunt --task <each>` passes on a known-good role, and
CI runs the suite's fixtures' own checks (they must pass with the hidden files and the reference
solution, `solution/`, applied).

## T07 · `ork refresh JOB` (#75)

**Branch** `feat/refresh` · **Depends on** - · **Who** frontier

**Details**
- In the job's worktree, merge `--onto REF` (default: the branch the checkout is on) into the
  job's branch.
  - **No conflict:** commit the merge, then run the checks as `ork recheck` does, and update the
    report.
  - **A conflict:** abort the merge and leave the job as it was. The result names the conflicted
    files, and `ork run --base JOB` is the way to have a model resolve them.
- Refused for a live, applied, discarded or read-only job.
- `ork apply`'s conflict message points to `ork refresh`.

**Tests:** a stale job whose branch merges cleanly is refreshed and its checks re-run; a conflict
leaves everything untouched and names the files.

**Acceptance:** `cargo test --all-features --test it -- jobs:: refresh::`

## T08 · The reread nudge (#99) · explain

**Branch** `feat/reread-nudge` · **Depends on** - · **Who** frontier

**Details**
- `ContextKeeper` records which `read_file` calls (path and range) it stubbed.
- A later `read_file` of a stubbed path is a reread. After the second reread in a job, one user
  message is sent, once per job: `You have read these files already; their old output was trimmed
  to fit the context. Write your change now, and read only the lines you need.` A `reread_nudge`
  warning goes with it.
- The guide tells chiefs to give cloud roles a larger `context_tokens`.
- **Explain:** how the stubbing works (v0.2 T04), and why the model loops after it.

**Tests** (grunt tests with a small context): two rereads of a stubbed file give one nudge; rereads
of a file never stubbed give none.

**Acceptance:** `cargo test --all-features --test it -- grunt::`

## T09 · `ork doctor` on Windows: a key set for the user only (#87)

**Branch** `fix/doctor-user-env` · **Depends on** - · **Who** any

**Details**
- When a server's `key_env` isn't set, on Windows only, `reg query HKCU\Environment /v NAME` runs as
  a process, with no `unsafe`.
- If the key is found there, the hint says: `set for your user, but not in this terminal: open a
  new one (or restart your agent)`. The value is never printed.
- `ork models` says `(set for your user; restart the terminal)`.

**Tests:** the parsing of `reg query`'s output (a sample string); on Windows CI, a variable set with
`setx` in the test is found. If that's too slow, `#[ignore]` it and test the parsing only.

**Acceptance:** `cargo test --all-features --test it -- doctor::`

## T10 · Guide, skill, README, decisions

**Branch** `docs/v0.3` · **Depends on** T02, T03, T04, T06, T07, T08, T09 · **Who** frontier

- **The guide:** the MCP tools first (when an agent has them), the CLI for the rest. Also escalation
  (`escalate`, the ladder in the config), `ork refresh`, `ork eval`, and context size per role.
- **The skill:** mention the `ork_*` tools.
- **README:** a v0.3 section, the quickstart with `ork init --agent claude`.
- **decisions.md:** what the build settled. **ideas.md:** mark the shipped items.

**Acceptance:** `cargo test --all-features --test it -- guide:: skill::`

## T11 · Dogfood and release v0.3.0

**Branch** `release/v0.3.0` · **Depends on** T10 · **Who** Ivan + frontier

1. Install; `ork --version`; `ork init --agent claude` in a scratch repo and in this one.
2. **A fresh Claude Code session**, given only that setup, delegates two orders through MCP as
   tasks, keeps working, comes back, and applies them. Log what it did without being told.
3. Codex CLI or Gemini CLI: delegate and wait through plain tools.
4. `ork eval` on the grunt and two mercenaries; the table goes in docs/dogfood/v0.3.md.
5. An escalated order climbs a rung (grunt → mercenary), with `max_cost` holding.
6. `ork refresh` on a job made stale on purpose.
7. Release: the version goes to 0.3.0, decisions.md, and the tag `v0.3.0` (Ivan's go).

## Risks

| Risk | What to do |
|---|---|
| rmcp's API or the Tasks extension changed since the research | T01 checks first and writes down the difference; the extension is versioned, pin it |
| Claude Code moves a call to the background after 2 minutes, and idles out stdio after 30 | the tools never wait long (`ork_wait` ≤ 50 s); jobs are background jobs; tasks only watch |
| `ork mcp` on Windows opens a console window, or inherits handles | spawned by the agent, not by ork; test on Windows CI with a child process |
| Editing four agents' config files breaks one | read, change only `ork`, back up, leave unparsable files alone; a test per agent |
| Escalation spends money unseen | opt-in per order, one rung by default, `max_cost` per role, an event per climb, shown on the dashboard |
| The eval is noise with one run per cell | say so in the table; `--runs N` later; the suite grows slowly with real tasks |
| Eval fixtures need toolchains (Python, Node) that a machine lacks | `requires`, skipped and shown |
| The local model is off when the dogfood needs it | the eval and the escalation steps can run on two mercenaries; the grunt when the box is up (ask Ivan) |

## What to measure

- **Chief tokens with and without ork** on the same task (M5 in docs/iteration-1.md): `ork stats`'s
  saved estimate, against a session that did it by hand.
- The eval table: verified per role and kind, cost per verified task.
- How often a climb happens, and whether the next rung then passes.
- MCP: how long a delegate takes to return; whether a fresh Claude Code session uses the tools
  unprompted.
- Rereads after the nudge (#99): does the loop stop?
