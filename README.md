<p align="center">
  <img src="assets/logo/mark.svg" width="120" alt="">
</p>

<h1 align="center">orkestr8R</h1>

<p align="center">
  <b>Frontier plans. Local executes.</b><br>
  A delegation harness: your coding agent (Claude Code, OpenCode, Codex, Gemini CLI, Antigravity) hands
  checkable work to your own models. orkestr8R runs it in a git worktree, checks it with real
  commands and reports back, so you stop copy-pasting plans between them.
</p>

<p align="center">
  <a href="https://github.com/ivanwe2/orkestr8R/actions/workflows/ci.yml"><img src="https://github.com/ivanwe2/orkestr8R/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/ivanwe2/orkestr8R/releases"><img src="https://img.shields.io/github/v/release/ivanwe2/orkestr8R?include_prereleases&label=release" alt="release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/ivanwe2/orkestr8R" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/rust-1.99_·_2024_edition-orange?logo=rust" alt="Rust 1.99, 2024 edition">
  <img src="https://img.shields.io/badge/platform-Linux_|_macOS_|_Windows-informational" alt="Linux, macOS and Windows">
  <br>
  <img src="https://img.shields.io/badge/agents-Claude_Code_·_OpenCode_·_Codex_·_Gemini_CLI_·_Antigravity-5DAE3F" alt="Works with Claude Code, OpenCode, Codex, Gemini CLI and Antigravity">
  <img src="https://img.shields.io/badge/models-any_OpenAI--compatible_server-FFB627" alt="Any OpenAI-compatible server">
</p>

<p align="center">
  <a href="#what-its-for">What it's for</a> ·
  <a href="#start-here">Start here</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#the-dashboard">The dashboard</a> ·
  <a href="#the-war-room">The war room</a> ·
  <a href="docs/cli.md">CLI contract</a> ·
  <a href="docs/ideas.md">Ideas and roadmap</a>
</p>

<p align="center">
  <img src="assets/screenshots/dashboard.png" width="100%" alt="The ork dashboard: the jobs, a live speed meter, tokens and cost per model (local and cloud), and a running job's track, events and context">
</p>

**v1.0.0-rc.1 is out for testers:** what 1.0 is meant to be, with the names that stay, one order for many files, and a check whether tests notice mistakes. Get it with
`ork update --version v1.0.0-rc.1`, or [install it](#start-here), and [tell us](https://github.com/ivanwe2/orkestr8R/issues) what stopped you. Everyone else gets v0.9.10, which closed two serious holes: if yours is
older, `ork update`. [What's new](CHANGELOG.md).

## What it's for

You work with a good, expensive agent (Claude Code, Codex, Gemini CLI, Antigravity, OpenCode), and it spends most of its
tokens on typing: tests, boilerplate, the fifth file of a refactor. With ork it writes an **order** instead: what
to do, which files may change, and the commands that prove it. A cheap model, or the one on your own GPU, does
the work. ork runs the checks and hands back a short report, and nothing reaches your branch until you apply it.

| Good for | Not for |
|---|---|
| Work a command can check: tests, a refactor that follows a pattern, a feature whose shape is decided, docs | Work whose hard part is deciding what to do |
| Several pieces at once: a plan of orders, merged one by one, with your checks after each | A two-line fix: writing the order takes longer |
| Finding where something is in a big repo, without your agent reading it all | Code whose tests you wouldn't run yourself |

### What it saves, and when it doesn't pay

**Wide work: yes.** Tests for twelve modules that had none, in a public project that isn't ours, written three times from the same words:

| | Claude Code alone | With its own cheaper subagents | With ork (the version that becomes 1.0) |
|---|---|---|---|
| Cost, everything included | $3.69 | $5.44 | **$2.43** |
| Time | 43 minutes | 51 minutes | **33 minutes** |
| Of 165 small mistakes put into the code, the tests notice (7 can't be) | 157 | 156 | 157 |

A third cheaper, and the tests are as good, though twice as long. The cheap models' share is $0.12. The rest is your agent reading the code and checking what comes back, and that's where ork's own part counts: it puts the mistakes
in by itself and says which ones the tests miss. That's new in v1.0.0-rc.1: before, the same work cost $4.10 and took 68 minutes. [How we measured, and what it doesn't show](docs/dogfood/v1.0.md#the-number-on-wide-work-2026-12-28).
You can [do it again](scripts/wide-work/).

**One feature that hangs together: hardly.** A form with its server side, guides and tests cost $4.48 with ork 0.9.5 and $5.56 without, but took 52 minutes instead of 20. If you sit and wait for it, it isn't worth it. It may be
when it works while you do something else, or when your agent's limits run out before the month does. [That measurement](docs/dogfood/v0.9.5.md), and [how each version did on real work](docs/dogfood/), the failures too.

One run each is an example, not a proof.

## Start here

You need git, and one of two things: an API key, or a model on your own machine. The key is the faster way to try
it, with no GPU. No model yet? [Your first local model](docs/local-model.md) says what your graphics card can do.

**1. Get `ork`.** One line, on Linux and macOS:

```
curl -fsSL https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.sh | sh
```

On Windows, in PowerShell:

```
irm https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.ps1 | iex
```

It downloads the latest release for your computer, checks it against the release's checksum and puts it in a folder of your
own, without admin rights. Both are short, if you'd rather read them first: [install.sh](install.sh),
[install.ps1](install.ps1). Later, `ork update` gets the next version.

<details>
<summary>The test version, v1.0.0-rc.1</summary>

On Linux and macOS:

```
curl -fsSL https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.sh | ORK_VERSION=v1.0.0-rc.1 sh
```

On Windows, in PowerShell:

```
$env:ORK_VERSION = 'v1.0.0-rc.1'; irm https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.ps1 | iex
```

</details>

<details>
<summary>By hand instead, or on a Mac</summary>

Download your file from the [releases](https://github.com/ivanwe2/orkestr8R/releases), unpack it and put `ork` on your
PATH. The Linux file needs nothing from your system. A Mac may refuse a file that a browser downloaded:
`xattr -d com.apple.quarantine ork`. Our tests pass on Macs, but none of us has one:
[tell us](https://github.com/ivanwe2/orkestr8R/issues) how it goes. Or build it: `cargo install --path . --locked` in a clone.

</details>

**2. Set it up**, in the repo you want to work on:

```
ork init
```

It asks one thing at a time, and tries each answer before it goes on:

- **where the models run:** a server that answers on your machine (Ollama, LM Studio, llama.cpp, llama-swap, vLLM),
  [OpenRouter](https://openrouter.ai), or any other OpenAI-compatible address;
- **the API key**, if it needs one. ork keeps it in a file that only you can read, and sends it nowhere else;
- **which model.** It has to be good at calling tools, with a context of 32k tokens or more. On OpenRouter, the one on top
  does most of ork's own work;
- **what may run here:** it finds your project's test and build commands itself, or asks which one runs your tests, and tries it in a folder like a job's;
- **where a model's code may run:** in a sandbox, or as you. It tries your tests in the sandbox before it turns it on;
- **which agents you use** (Claude Code, OpenCode, Codex, Gemini CLI, Antigravity): they get ork's tools and the rules for
  when to use them.

All ✓ at the end means that it works. Run it again to change something.

<details>
<summary>With options instead, for a script</summary>

```
ork init --user --url https://openrouter.ai/api/v1 --model deepseek/deepseek-v4.1-flash-1214
ork key set openrouter          # reads the key from stdin
ork init --allow "npm test"     # one more command that may run in this repo
ork init --agent claude         # or codex, gemini, antigravity, opencode
ork doctor
```

A key in an environment variable works too: `--key-env OPENROUTER_API_KEY`. On Windows and macOS `ork key set` is the safer way: a
sandboxed job can read a variable that `setx` made, or one that you `export` on a Mac, but not ork's file.

</details>

**3. Try an order.** Pick a file that has no tests yet:

```
ork run --goal "Add tests for the helpers in src/format.ts that have none yet" --path src/format.ts --scope src/format.test.ts --check "npm test"
```

It works in a folder of its own and prints what it does. Then look at the change and take it, or don't:

```
ork diff k7f2
ork apply k7f2        # or: ork discard k7f2
```

**4. Let your agent do it.** Start a new session of it and ask for things as you always do: it hands over what a check
can judge. Leave `ork` open in another terminal to watch, or `ork serve` in a browser.

**The checks run what the model wrote.** Without a sandbox that code can do whatever you can. `ork init` asks about one, and
`ork init --sandbox docker --image <an image with your tools>` runs it all in a container, which keeps the most out
([SECURITY.md](SECURITY.md)).

## How it works

```mermaid
flowchart LR
  chief([chief<br>Claude Code / OpenCode]) -- "ork run --json" --> wt[a worktree<br>on ork/&lt;id&gt;]
  wt --> loop[agent loop<br>read · list · grep<br>write · edit · run]
  loop <--> model[(a cheaper or local model<br>any OpenAI-compatible server)]
  loop -- finish --> checks{checks<br>exit codes}
  checks -- "failed: a repair turn" --> loop
  checks -- "passed, or out of repairs" --> report([report]) --> chief
  report -. "ork apply" .-> branch[your branch]
```

- The model acts only through its tools, inside the worktree: paths are checked, writes must match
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

## What else it does

- **Plans.** Several orders that need each other: `ork plan run` starts each one when what it needs is in, merges
  them one at a time into one branch, and runs your checks after every merge. Two pieces that each pass alone can
  still break together; that's caught before anything reaches you.
- **Drafts.** `ork plan draft` has a model read the code and write the plan. You read it, change it and run it.
- **`ork ask`** finds the code that answers a question and prints the exact lines: the model points, ork quotes.
- **It picks the model.** Name several in `routing.pool` and each order goes to the cheapest one that's free and has
  done that kind of work well. `ork stats` shows how each of them does.
- **A second model tries to break a change** (`ork verify`), by writing a test that fails.
- **Failed work isn't lost.** An order that fails can go to a stronger model, ask you a question and go on with your
  answer, or go on from its own work with more room.
- **Your graphics card back, at once.** `ork drain SERVER --now` moves what runs there to another model, with the work it has.
- **A budget in dollars** per order, and a sandbox (what your system has, or a container).

## Commands

| | |
|---|---|
| `ork init` | the setup: it asks, or takes it as options (`--url`, `--model`, `--allow`, `--agent`, `--sandbox`) |
| `ork key` · `ork key set SERVER` | where each server's API key comes from; keep one |
| `ork doctor [--try]` | is everything in place? config, git, server, tool calling, commands, the sandbox; `--try`: do your tests pass in a job's folder? |
| `ork models [--test]` | which model does each role, on which server; how fast |
| `ork ask "…"` | where something is in the code, with the exact lines; with `--path FILE`, a quick answer about those files |
| `ork run …` | run one order: a model in a folder of its own, checks, a report; `--detach` for the background, `--role` for the model |
| `ork wait JOB…` · `ork watch JOB` · `ork cancel JOB` | block until jobs end; follow one live; stop one |
| `ork drain SERVER --now` · `ork move JOB` | give your graphics card back while jobs run: they go on with another model; the same for one job |
| `ork jobs` · `ork status JOB` | every job; one job |
| `ork stats` | the scoreboard: which model does which kind of order well |
| `ork diff JOB` · `ork logs JOB` | the changes; the whole conversation with the model |
| `ork apply JOB…` · `ork discard JOB` | land it in your branch (a merge, one commit, or uncommitted changes; several through the merge queue); drop it |
| `ork plan run PLAN.json` · `ork plan status/wait/retry/drop/add/apply ID` | plans: orders with needs, merged one at a time into one branch with checks after each |
| `ork answer JOB "…"` · `ork verify JOB` | answer a job's question; have another model try to break a passed job |
| `ork refresh JOB` · `ork recheck JOB` | bring a stale job up to date; run its checks again |
| `ork eval --role A --role B` | the eval suite on several roles, judged by hidden checks: a table |
| `ork mcp` | the MCP server agents start (eleven tools; MCP Tasks for `ork_delegate`, `ork_plan` and `ork_plan_draft`) |
| `ork guide` | the guide for AI agents |
| `ork update [--check]` | replace ork with the latest release |
| `ork skill install AGENT` | teach your agent to delegate: Claude Code, OpenCode, Codex, Gemini CLI, Antigravity, or any that reads `.agents/skills` |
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

`ork serve` prints a link; open it in a browser:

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
environment without your keys, and API keys only go to servers your own config names. But the allow-list isn't a
sandbox: checks run code the model wrote. Turn the sandbox on to contain them (`docker` for
the most), and otherwise use orkestr8R on code whose tests you'd run yourself.

**ork sends nothing to us:** no statistics, no error reports, no check for a new version by itself. Your orders and the code that a model
reads go to the servers you named, and nowhere else. [SECURITY.md](SECURITY.md) lists every address ork ever asks, and says how to
report a problem.

## Docs

| | |
|---|---|
| [docs/vision.md](docs/vision.md) | why, principles, vocabulary, what's borrowed from localdub, roadmap |
| [docs/local-model.md](docs/local-model.md) | your first local model: which one your graphics card can run, step by step |
| [docs/cli.md](docs/cli.md) | the `ork` CLI and MCP contract: commands, orders, reports, events, exit codes |
| [docs/agent-loop.md](docs/agent-loop.md) | what an agent loop is, one turn on the wire, how the grunt's loop works, a learning path |
| [docs/dogfood/](docs/dogfood/) | how each version did on real work, with the numbers and the failures |
| [docs/plan-v1.0.md](docs/plan-v1.0.md) | what's being built now, task by task (the earlier plans are beside it) |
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

MIT, see [LICENSE](LICENSE). `ork license` prints it with the licences of the projects that are in ork.
