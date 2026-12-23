<p align="center">
  <img src="assets/logo/mark.svg" width="120" alt="">
</p>

<h1 align="center">orkestr8R</h1>

<p align="center">
  <b>Frontier plans. Local executes.</b><br>
  A delegation harness: your coding agent (Claude Code, OpenCode, Codex, Gemini CLI) hands
  checkable work to your own models. orkestr8R runs it in a git worktree, checks it with real
  commands and reports back, so you stop copy-pasting plans between them.
</p>

<p align="center">
  <a href="https://github.com/ivanwe2/orkestr8R/actions/workflows/ci.yml"><img src="https://github.com/ivanwe2/orkestr8R/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/ivanwe2/orkestr8R/releases"><img src="https://img.shields.io/github/v/release/ivanwe2/orkestr8R?include_prereleases&label=release" alt="release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/ivanwe2/orkestr8R" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/rust-1.99_·_2024_edition-orange?logo=rust" alt="Rust 1.99, 2024 edition">
  <img src="https://img.shields.io/badge/platform-Linux_|_Windows-informational" alt="Linux and Windows">
  <br>
  <img src="https://img.shields.io/badge/agents-Claude_Code_·_OpenCode_·_Codex_·_Gemini_CLI-5DAE3F" alt="Works with Claude Code, OpenCode, Codex and Gemini CLI">
  <img src="https://img.shields.io/badge/models-any_OpenAI--compatible_server-FFB627" alt="Any OpenAI-compatible server">
</p>

<p align="center">
  <a href="#quickstart">Quickstart</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#the-dashboard">The dashboard</a> ·
  <a href="#the-war-room">The war room</a> ·
  <a href="docs/cli.md">CLI contract</a> ·
  <a href="docs/ideas.md">Ideas and roadmap</a>
</p>

<p align="center">
  <img src="assets/screenshots/dashboard.png" width="100%" alt="The ork dashboard: the jobs, a live speed meter, tokens and cost per model (local and cloud), and a running job's track, events and context">
</p>

> [!NOTE]
> **v0.7.0 is out (December 2026): one goal in, one checked branch out.** `ork plan draft` turns a
> sentence into a plan that your agent reads, edits and starts. Jobs start on a warm build of your
> code, `ork doctor --parallel` measures how many agents your server can take, and a plan can recover
> once from a broken merge. A good part of v0.7 was written by three agents of a local 30B model, side by
> side ([docs/dogfood/v0.7.md](docs/dogfood/v0.7.md)). Downloads for Linux and Windows are on the
> [releases page](https://github.com/ivanwe2/orkestr8R/releases), or run `ork update`. Every idea is in
> [docs/ideas.md](docs/ideas.md).

## The idea

You have a frontier model (Claude Code, OpenCode on a cloud model) and a local one (llama.cpp,
llama-swap, Ollama, vLLM on your own GPUs). Today you're the middleman: you copy the plan, explain
it and hand it over. orkestr8R takes that job:

- the **chief** (your frontier session) writes an *order*: a goal, the files the work may touch,
  and the commands that prove it works;
- a **grunt** (orkestr8R's own agent loop on your local model) does the work in its own git
  worktree;
- orkestr8R runs the checks itself, gives the grunt a couple of tries to fix what fails, and hands the
  chief a short report: what changed, what passed, what's open. Nothing reaches your branch until
  it's applied.

The chief spends its tokens on judgment. Your GPUs do the volume.

## How it works

```mermaid
flowchart LR
  chief([chief<br>Claude Code / OpenCode]) -- "ork run --json" --> wt[a worktree<br>on ork/&lt;id&gt;]
  wt --> grunt[grunt loop<br>read · list · grep<br>write · edit · run]
  grunt <--> model[(your local model<br>any OpenAI-compatible server)]
  grunt -- finish --> checks{checks<br>exit codes}
  checks -- "failed: a repair turn" --> grunt
  checks -- "passed, or out of repairs" --> report([report]) --> chief
  report -. "ork apply" .-> branch[your branch]
```

- The grunt acts only through its tools, inside the worktree: paths are checked, writes must match
  the order's scope, commands must be on the allow-list and run without a shell.
- `finish` doesn't end the job; the checks do. The model saying "done" counts for nothing.
- Guards catch the ways local models get stuck (text instead of tool calls, broken calls, the same
  call again), and old tool output and old long arguments are stubbed when the context fills up.
- Every model request and tool call is an event: tokens, seconds, tokens per second, exit codes.

What a run looks like, for people (an example; agents get the same as JSON Lines with `--json`):

```
ork run k7f2 · grunt qwen3-coder on box · .ork/worktrees/k7f2
  t1  read_file src/time.rs   ok  2ms   5.8k→96 tok  48 t/s
  t2  write_file tests/time.rs   ok  1ms   6.9k→612 tok  45 t/s
  t3  finish  Added 6 tests for parse_duration   7.6k→58 tok  50 t/s
  ✗ cargo test --test time  exit 101  9.4s
  repair 1
  t4  edit_file tests/time.rs   ok  1ms   8.3k→140 tok  47 t/s
  t5  finish  Fixed the expected value for "90s"   8.5k→41 tok  51 t/s
  ✓ cargo test --test time  8.1s
passed · 5 turns · 1 repair · 37.1k in / 947 out
```

### Several models, in the background (v0.2)

- **Background jobs.** `ork run … --detach` returns at once; the job runs in its own process and
  outlives the call. `ork wait JOB` (or `--any`, or `--timeout`) returns the run's result,
  `ork watch JOB` follows it live, and `ork cancel JOB` stops it. No daemon.
- **A model per order.** Roles name a model on any server, your GPU box or a cloud API:
  `--role mercenary` for the hard ones. Each server has a queue (`max_concurrent`, one at a time for
  a local GPU by default), shared by every repo on the machine.
- **A scoreboard.** `ork stats` ranks each model per kind of order: how often it passes first try,
  passes at all, gets applied; time, tokens, cost. It's how you learn which model to trust with what.
  Below it, **the tokens through each model** in all (every job and every `ork ask`), and how many
  went through your local models and how many through the cloud.
- **Your uncommitted work.** A job started from a dirty checkout sees your work in progress (a
  snapshot; your index and files untouched) and lands as uncommitted changes beside yours.
- **Stacked orders** (`--base JOB`) build on a job before it's applied; overlapping jobs are
  flagged when you apply.
- **Worktrees that build.** `worktree.link` links `node_modules` or a venv into the job's worktree,
  and `worktree.setup` runs `npm ci` first. The grunt's tools never read secret files (`.env`,
  keys), and a token budget caps paid models.

### Comparing models, a dollar budget, checks you can trust (v0.2.1)

- **Compare models on real work.** `ork run … --role grunt --role mercenary` runs the same order on
  each, side by side, from one base: apply the best, `ork discard` the rest in one go. On the
  scoreboard, a sibling that lost isn't counted as rejected.
- **A dollar budget** for paid models (`--max-cost`, or `roles.<name>.max_cost`), and a warning for
  config keys ork doesn't know, so a typo can't silently drop it.
- **Checks you can trust with jobs in parallel.** Each worktree builds in its own cargo cache (a
  shared `CARGO_TARGET_DIR` could run another job's build), and a check that fails on the base
  commit too is flagged at its first failure, not after the job.
- **A job's cost** in `ork jobs`, `ork status` and the line `ork run` ends with, and **what
  delegating saved you**: `ork stats` estimates the applied jobs' tokens of work against your own
  orders and reports (in dollars with your `chief` prices); the dashboard shows `≈ 4.2M saved`.
- **`ork recheck JOB [--check CMD]`**: when a job was right but your check wasn't, run the
  corrected one in its worktree; the scoreboard keeps your verdict apart from the model's.
- **A limit on builds at once** (`defaults.max_concurrent_commands`, default 2), so parallel jobs
  can't each start a build and run a laptop out of memory.

### Your agent delegates through MCP; models climb a ladder; an eval ranks them (v0.3)

- **`ork mcp`**: ork as an MCP server with eleven tools (`ork_delegate`, `ork_wait`, `ork_result`,
  `ork_apply`, `ork_discard`, `ork_ask`, and `ork_plan`, `ork_plan_act`, `ork_answer`, `ork_verify` since v0.6, `ork_plan_draft` since v0.7), thin adapters over the same code as the CLI. With MCP
  Tasks (Claude Code), `ork_delegate` returns a task that completes with the result when the job
  ends: the agent keeps working, no polling loop.
- **`ork init --agent claude`** (or `codex`, `gemini`, `opencode`) registers `ork mcp` with your
  agent, writes short delegation rules into CLAUDE.md, GEMINI.md or AGENTS.md, and installs the skill; each
  file backed up first, a rerun changes nothing, never through a link a repo ships. `ork doctor`
  shows which agents have it.
- **The escalation ladder**: an order with `--escalate` that fails starts again, fresh from the same
  base, on the role's `escalate_to` (the grunt's mercenary, say); `ork wait` follows the climb.
- **`ork eval`**: a suite of tasks (`eval/`, eight to start) on several roles, each in a throwaway
  repo, judged by hidden checks the models never see: a table, a column per role.
- **`ork refresh JOB`** brings a stale job up to date and runs its checks again; a nudge when the
  grunt rereads files trimmed from its context; `ork doctor` says when a key is set for the Windows
  user only.

### ork picks the model (v0.4)

- **Routing**: an order with no role (or `auto`) goes to the cheapest role in your `routing.pool`
  that is up and free. Your local model costs nothing, so it takes the order when it's idle; when
  it's busy or the box is off, the cheapest cloud role does. The `routed` event says why, and
  `ork route` shows where an order would go now.
- **Strength and price from public data**: `ork models` shows each role's Artificial Analysis
  Intelligence Index and what a typical job costs, from OpenRouter, cached for a day. A local role
  borrows its cloud twin's scores with `benchmark`.
- **Your record overrides**: a role that keeps failing a kind of order (10+ jobs, under half
  passed) is skipped for it.
- **Climbing by strength**: an escalated order climbs to a stronger model from the pool, past a
  cloud twin as strong as the local one.
- **`ork run --role A --role B --wait`**, a 500 about the model's own broken tool call counting as
  the model's failure, `ork apply` saying what landed, and `ork refresh` naming only the
  conflicted files.
- **Tokens through each model**: `ork stats` adds up every job's tokens and every `ork ask`'s,
  per model, with how many went through your local models and how many through the cloud.

```json
{
  "roles": {
    "grunt": { "server": "box", "model": "qwen4", "benchmark": "qwen/qwen4-35b-a3b" },
    "twin": { "server": "openrouter", "model": "qwen/qwen4-35b-a3b", "max_cost": 0.5 },
    "max": { "server": "openrouter", "model": "qwen/qwen4-max", "max_cost": 0.5 }
  },
  "routing": { "pool": ["grunt", "twin", "max"] }
}
```

### Sandboxed jobs (v0.5)

Off by default: `ork init --sandbox native` (or `--sandbox docker --image rust:1.99.1`) turns it on
for a repo, and `ork doctor` says what this machine enforces. The grunt's commands and the checks
run in it:

| | Writes | Reads | Network off |
|---|---|---|---|
| `native` on Linux (Landlock + seccomp) | the worktree, its temp dir and build cache | system and toolchain folders, the repo's `.git`; not your home | yes, localhost included |
| `native` on Windows (the low integrity level) | the worktree, its temp dir and build cache | open | no (`network: false` is refused) |
| `native` on macOS | not yet (#143) | | |
| `docker`, any OS (a container per job) | the worktree and its build cache | only what's mounted; `.git` read-only | yes |

- Git in a job's worktree goes by git's own record of it and runs no hooks: the job can't point
  ork's git elsewhere.
- **`ork update`** replaces ork with the latest release, checked against GitHub's digest; on
  Windows it works while an agent's `ork mcp` holds the old binary.
- **`ork ask` is routed** like an order: with the box off, it goes to the cheapest cloud role.

```json
{ "sandbox": { "mode": "docker", "image": "rust:1.99.1", "network": false, "cache": ["/usr/local/cargo/registry"] } }
```

### Plans and the merge queue (v0.6)

Your agent sends one plan instead of orders one by one: orders with ids and `needs`, and checks
for the whole plan. ork runs each order as a job once what it needs has merged, side by side where
their write scopes don't overlap, then merges each passed job into the plan's own branch one at a
time, with the plan's checks after each merge. Two changes that pass alone and break together are
caught before they land; at the end you apply one branch.

- **It stops and asks you** instead of guessing: a failed order, a conflict or broken plan checks
  hold that order (the rest go on) until you retry it with more context, drop it, or add a fix
  (`ork plan status`, `retry`, `drop`, `add`). A plan survives its process dying
  (`--resume`).
- **`ork apply A B C`** lands loose jobs through the same queue, each checked after its merge.
- **A grunt can ask a question** (`waiting`, exit 3); `ork answer JOB "…"` resumes the same
  conversation.
- **Verifiers**: `ork verify JOB`, or `"verify": true` in a plan: another model tries to break a
  passed change with a failing test.
- Over MCP: `ork_plan`, `ork_plan_act`, `ork_answer`, `ork_verify`; the dashboard shows plans.

```json
{ "checks": ["cargo test -- orders::"],
  "orders": [
    { "id": "query", "goal": "Add page and page_size to OrderQuery", "write_scope": ["src/orders/query.rs"], "checks": ["cargo test -- orders::query"] },
    { "id": "api", "needs": ["query"], "goal": "Expose them on GET /orders", "write_scope": ["src/orders/api.rs"], "checks": ["cargo test -- orders::api"] }
  ] }
```

### One goal in, one checked branch out (v0.7)

- **A draft from one sentence.** `ork plan draft "GOAL"` (`ork_plan_draft`) has a model read the
  code and write the plan to `.ork/drafts/<job>.json`. Read it against the code, edit the file,
  then `ork plan check` and `ork plan run` it. Never run a draft unread.
- **Warm starts.** `worktree.warm` (docker only) builds the repo's HEAD once, so every job starts
  on that build cache instead of building cold.
- **Several at once.** `ork doctor --role R --parallel N` measures what a local server can take
  and advises a `max_concurrent`; `ork plan check` says how wide a plan is, and `ork plan status`
  reports how wide it ran.
- **Recovery.** `"recover": N` (0 to 2) retries an order that breaks the merge by itself, once or
  twice, and tells it what broke. When the problem was the environment and not the change,
  `ork plan retry --same-job` merges the job it already has.
- **Notifications, if you want them** (off by default). Your agent already tells you when a plan waits or
  ends. For plans that outlive its session, `notify` in your user config sends a message to an
  ntfy-style address; `ork doctor --notify` sends a test one.

## Quickstart

You need git, an OpenAI-compatible server for your local model (llama-server, llama-swap, Ollama,
vLLM, LM Studio), and either Rust or a release binary.

1. **Install.** Download `ork` from the [releases](https://github.com/ivanwe2/orkestr8R/releases)
   and put it on your PATH, or build it from a clone: `cargo install --path . --locked`.
2. **Point it at your model**, in the repo you want to work on:
   ```
   ork init --url http://localhost:8080/v1 --model <model name>
   ```
   That writes `ork.json` (the server, the grunt's model, and the build and test commands it may
   run, detected from `Cargo.toml`, `go.mod`, `*.csproj`, `package.json` scripts or `pyproject.toml`)
   and keeps `.ork/` out of git. If the server needs an API key, put the server in your own config
   instead: `ork init --user --url … --model … --key-env <VARIABLE>` (the key itself stays in that
   variable). Then every repo works without its own `ork.json`: the commands come from its build
   files.
3. **Check.** `ork doctor`: all ✓ means the server answers, the model calls tools, and the allowed
   commands are on PATH.
4. **Run an order.**
   ```
   ork run --goal "Add tests for parse_duration in src/time.rs" \
     --path src/time.rs --scope "src/time.rs" --scope "tests/**" \
     --check "cargo test --test time"
   ```
5. **Land it.** `ork diff k7f2` to look, then `ork apply k7f2` (or `ork discard k7f2`).
6. **Let your agent delegate.** `ork init --agent claude` (or `codex`, `gemini`, `opencode`)
   registers ork's MCP tools with it and writes the delegation rules into the repo's CLAUDE.md or
   AGENTS.md. Start the agent: it delegates through `ork_delegate` and applies what passes.

**Then run `ork` in the repo.** The first time, it asks which coding agents you use (Claude Code,
OpenCode, Codex, Gemini CLI, or any that reads `.agents/skills`) and installs its skill for them,
so they know when to delegate; they run `ork guide` for the details. Leave it open as the dashboard
and start your agent in another terminal: its jobs show up as they run. Scripts name the agents
instead: `ork skill install claude`.

## Commands

| | |
|---|---|
| `ork init` | write `ork.json`: the server, the model, the allowed commands; `--agent claude` (codex, gemini, opencode) registers `ork mcp` with your agent and writes the delegation rules; `--sandbox` sets the repo's sandbox |
| `ork doctor` | is everything in place? config, git, server, tool calling, commands, the sandbox |
| `ork models [--test]` | which model does each role, on which server; how fast |
| `ork ask "…" --path FILE` | a quick read-only answer about files |
| `ork run …` | run one order: worktree, grunt loop, checks, report; `--detach` for the background, `--role` for the model |
| `ork wait JOB…` · `ork watch JOB` · `ork cancel JOB` | block until jobs end; follow one live; stop one |
| `ork jobs` · `ork status JOB` | every job; one job |
| `ork stats` | the scoreboard: which model does which kind of order well |
| `ork diff JOB` · `ork logs JOB` | the changes; the whole conversation with the model |
| `ork apply JOB…` · `ork discard JOB` | land it in your branch (a merge, one commit, or uncommitted changes; several through the merge queue); drop it |
| `ork plan run PLAN.json` · `ork plan status/wait/retry/drop/add/apply ID` | plans: orders with needs, merged one at a time into one branch with checks after each |
| `ork answer JOB "…"` · `ork verify JOB` | answer a grunt's question; have another model try to break a passed job |
| `ork refresh JOB` · `ork recheck JOB` | bring a stale job up to date; run its checks again |
| `ork eval --role A --role B` | the eval suite on several roles, judged by hidden checks: a table |
| `ork mcp` | the MCP server agents start (eleven tools; MCP Tasks for `ork_delegate`, `ork_plan` and `ork_plan_draft`) |
| `ork guide` | the guide for AI agents |
| `ork update [--check]` | replace ork with the latest release |
| `ork skill install AGENT` | teach your agent to delegate: Claude Code, OpenCode, Codex, Gemini CLI, or any that reads `.agents/skills` |
| `ork` · `ork tui` | the dashboard: jobs, tokens, speed and cost per model (local or cloud); diff and apply on keys; `/` commands |
| `ork serve` | the war room: the same in a browser, and on your phone |

Every command but `ork tui` and `ork serve` takes `--json`: one event per line on stdout, the last one
always `result`; exit codes 0 done, 1 error, 3 waiting for you, 4 checks failed or gave up. The contract is [docs/cli.md](docs/cli.md).

## The dashboard

Run `ork` in a repo and leave it open while your agent works in another terminal:

- **jobs** as they run, a spinner on the running ones, each status as a coloured pill; queued ones
  say which server they wait for and how many are ahead; a plan's jobs under its own row, each
  with its order and why it's held;
- **models**: the live speed in big digits beside an LED meter, and a ledger of every model the
  repo's jobs used: calls, tokens in and out, tokens per second, cost, local or cloud;
- **the selected job**: a clock, the turn-by-turn track (▮ a turn, red if a tool failed, ◆ finish,
  ✓ ✗ checks, ↻ a repair), how full the context is, and its events;
- **keys** to diff, read the transcript, apply, squash, discard or cancel (changes ask first), and
  **`/` commands** with suggestions: `/apply`, `/diff`, `/cancel`, `/stats`, `/skill`, `/doctor`,
  `/theme`, `/help`, …

The first time, it asks which coding agents you use and installs its skill for them. Dark and light
themes in the brand's colours; `NO_COLOR` is respected.

## The war room

New on `main`, in the next release (v0.8). `ork serve` prints a link; open it in a browser:

<p align="center">
  <img src="assets/screenshots/war-room.png" width="100%" alt="The war room: one line says that work is under way and nothing needs you; a plan with two of nine pieces done and four working at once on local and cloud models, and its pieces as a graph">
</p>

- **One line on top** says whether anything needs you: a question, a piece that's stuck, work that's ready
  to apply. Under it, what's going on now; what's finished is one line each.
- **A plan as a graph** of its pieces, each with what it did, its checks and its diff; and every model's
  live speed, tokens and cost.
- **The buttons are the commands**: answer, apply, discard, cancel; and a plan's retry and drop. It starts
  no new work and runs no command of its own.

**On your phone**, at home or away: install [Tailscale](https://tailscale.com) on both, run
`ork serve --phone`, run the `tailscale serve` command it names, and scan the code it prints. ork listens
on your own machine only.

**The link is a key.** Whoever has it can put a job's work on your branch, so don't share it. It's new each
time `ork serve` starts. [SECURITY.md](SECURITY.md) has the details.

## Safety, briefly

Every job runs in its own worktree, paths are guarded, commands are allow-listed and get a scrubbed
environment, and API keys only go to servers your own config names. But the allow-list isn't a
sandbox: checks run code the grunt wrote. Turn the sandbox on to contain them (above; `docker` for
the most), and otherwise use orkestr8R on code whose tests you'd run yourself.
Details, and how to report a problem: [SECURITY.md](SECURITY.md).

## Docs

| | |
|---|---|
| [docs/vision.md](docs/vision.md) | why, principles, vocabulary, what's borrowed from localdub, roadmap |
| [docs/iteration-1.md](docs/iteration-1.md) | the first build: scope, architecture, milestones M0–M5 |
| [docs/plan-v0.1.md](docs/plan-v0.1.md) | v0.1 task by task (T01–T16): contracts, files, acceptance commands, for people and agents |
| [docs/plan-v0.2.md](docs/plan-v0.2.md) | v0.2 task by task: background jobs, a model per order, the queue, the scoreboard |
| [docs/cli.md](docs/cli.md) | the `ork` CLI and MCP contract: commands, orders, reports, events, exit codes |
| [docs/agent-loop.md](docs/agent-loop.md) | what an agent loop is, one turn on the wire, how the grunt's loop works, a learning path |
| [docs/swarm.md](docs/swarm.md) | where it goes next: tiers, plans, parallel grunts, verifiers, merge queue |
| [docs/landscape.md](docs/landscape.md) | what already exists, what's current (Nov 2026), and what we take from it |
| [docs/decisions.md](docs/decisions.md) | decisions so far, open questions |
| [docs/ideas.md](docs/ideas.md) | every idea not built yet: where it came from, an assessment, its issue |
| [docs/brand.md](docs/brand.md) | logo, colours, type |

## Stack

Rust: one binary, `ork`, with tokio, reqwest and serde, and no LLM SDK or agent framework (the loop
is ours, and the wire JSON stays visible). MCP is the official Rust SDK (`rmcp`), the war room's server
axum, its page React and TypeScript, built into the binary: `ork` needs no Node.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md): build and test, conventions, and the notes agents work from
([AGENTS.md](AGENTS.md)).

## License

MIT, see [LICENSE](LICENSE).
