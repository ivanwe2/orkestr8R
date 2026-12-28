# Changelog

What each version brought, newest first. The plan behind each one is in [docs/](docs/) (`plan-v0.x.md`), and what
happened when it was used on real work in [docs/dogfood/](docs/dogfood/).

## v1.0.1 (2026-12-29): what a review and the first tester found

A review of everything new in 1.0 made ten findings, all of them right, and the first tester two more. None let work pass that didn't, and none touched your own files. [The list](docs/dogfood/v1.0.md#a-cloud-review-of-whats-new-in-10-2026-12-29).

- **Files in folders like `app/[id]` can be changed.** In a `write_scope` the brackets were only read as a choice of letters, so ork refused every change to such a route of Next.js or SvelteKit.
- **`ork init` sets a second project up in one go,** and says how to add another model, on another server too.
- Another usual model in `ork init` no longer takes a role's name away from a job or a plan that still needs it.
- In a new repo, an order whose own check hangs no longer stops the plan's others.
- A job that's cancelled during its checks leaves no folder behind. `ork discard JOB` also removes one that's there already.
- `covers`: a question from the model reaches you, a program stays one with a mistake in it (its tests looked better than they were), and what the first look found stays in the report.
- `ork plan draft` can use `each` and `covers`. In `ork plan add` and `ork plan retry --needs`, the name of an order with `each` means all that it became.

## v1.0.0 (2026-12-28): what you build on it stays

**What works with 1.0 goes on working until 2.0:** the commands and their options, exit codes, `--json`, the fields of orders, plans and reports, `ork.json` with its defaults, and the MCP tools. A test fails when one of them changes.
[The table](docs/cli.md#what-stays-until-20) says it exactly, and what may change right below it. You can update in the middle of your work.

If something stops you, [tell us](https://github.com/ivanwe2/orkestr8R/issues).

**The names that stay.** Some were confusing. The old ones go on working until 2.0; [docs/cli.md](docs/cli.md#old-names) lists them.

- `ork plan merge PLAN ORDER` takes what's in an order's folder, with your own changes to it (it was `retry --fixed` and `retry --same-job`). `ork plan resume PLAN` goes on with a plan that was stopped.
- `max_total_tokens` is a job's whole budget (it was `max_tokens`, which everywhere else means one reply). `auto_retries` in a plan was `recover`.
- A config needs no role called `grunt` any more: with one role, that's the one. `ork --help` shows the commands in groups, the first ones you need on top.

**Wide work, a third cheaper than your agent alone.** Tests for twelve modules of a project that isn't ours: $2.43 and 33 minutes with ork, $3.69 and 43 minutes with Claude Code alone, and the tests notice as many mistakes. One run each, so
an example and not a proof: [how we measured](docs/dogfood/v1.0.md#the-number-on-wide-work-2026-12-28).

- **`each`: one order for many files.** Your agent writes it once, and ork makes a job for every file in the list.
- **`covers`: do the tests notice mistakes?** Once an order's tests pass, ork puts small mistakes into the code they're for, one at a time, and tells the model which ones its tests miss. The report says how many were noticed.

**A project's first orders**

- ork tries a new repo's tests once, not once for every order that starts. A few that were red before don't stop anybody.
- Tests that need the project built first are tried again once you've allowed the build.
- In a project that has to be built, tests that the model broke were said to "fail on the base commit too: the model didn't break it". ork builds the base commit first now, as the order does. Such a job never passed, but the model was told the wrong thing.
- pnpm and yarn projects in a subfolder: `pnpm --dir web test` may run.

**What a job leaves behind**

- The report names files outside the order's `write_scope` that its commands made (`outside_scope`), and the model can delete what it left.
- On Windows, a job no longer ends because another program is reading ork's files at that moment.

**Answers and plans**

- An answer given at once isn't lost. A job that asked was still tidying up for a moment, with the sandbox on for seconds, and an answer in that moment left it queued with nobody to run it.
- An order that broke something as it was merged may change what others merged after that too, not only before.

## v1.0.0-rc.1 (2026-12-28)

The test version of 1.0.0. From it, `ork update` brings you 1.0.0, which has three fixes more (projects that have to be built, answers given at once, orders that go on after a broken merge), and says what stays until 2.0.

## v0.9.10 (2026-12-27): what a review of the whole for safety found

**Update, whichever version you have.** ork 0.9.9 was read by someone who wants to get past it: by the agent that built most of it, and by three models that had never seen it. What they found, and what
nobody has looked at, is in [docs/dogfood/v1.0.md](docs/dogfood/v1.0.md).

- **A job passes only when its checks ran to their end and passed.** When ork couldn't start them, because the disk was full for example, a job could be `passed` without one check having run, and a plan would
  have merged it. Such a job is an `error` now, with its work kept: `ork recheck JOB` judges it later.
- **Nothing outlives a command in the native sandbox** (Linux and macOS). What a command left running stayed in the sandbox, but it could put a link in a file's place while ork, which isn't in the sandbox,
  read or wrote there. So a hostile model could have read a key of yours or written into your `.bashrc`.
- **`worktree.setup` runs in the sandbox on a model's work.** It ran as you, so a script that one order wrote into `package.json` was started by the next order's `npm ci`. If your setup needs something of your
  home folder there, name it in `sandbox.read`.
- **A repo's `ork.json` can't loosen yours:** not raise a budget (`max_cost`, `max_tokens`), nor swap your container for the native sandbox. When it puts a role of yours on another model or server, ork says so.
- **On a Mac, keep API keys with `ork key set`,** not in a variable that you `export`: a job can read the variables of your other programs, and Apple's sandbox has no rule against it. `ork doctor` says whether it
  concerns you.
- **`ork apply` names changed files that act by themselves:** `.mcp.json`, `AGENTS.md`, `.vscode/tasks.json`, a CI workflow, `ork.json`. Your agent or your editor may run what they say.
- **`ork_ask` reads only the project's files,** so a text in a repo can't have your agent send another file of yours to a model.
- The Linux sandbox closes three more ways out (sockets to a virtual machine's host, external drives, what lies beside a folder of your PATH), and more kinds of secret files are kept from the model.
- New: `ork recheck JOB --fresh` runs a job's checks in a new folder with only its commit, so files that git ignores can't be why they pass. `ork license` shows the notices of what's in ork.

## v0.9.9 (2026-12-27): the setup asks before it runs anything

**If you have v0.9.8 or v0.9.7, update before you run `ork init` in a project that you haven't read.** Since v0.9.8 the setup tries a project's tests, and it did so without asking,
together with the commands that the project's own `ork.json` has for a job's folder (`worktree.setup`). So a cloned repo could run a command on your computer by being set up. In v0.9.7 it could
only when you said yes to the sandbox, but nothing showed the command.

- **`ork init` shows every command it would run, and where, then asks.** In the sandbox or as you, the tests, the build that's tried when they fail, and what the repo adds. Pressing Enter alone runs
  them only when ork found all of them itself or you typed them.
- **What's shown is what runs:** the arguments as ork reads them, with quotes where they matter, and characters that can't be seen written out.
- **A `build` script that you haven't allowed is named, not run.** `ork doctor --try` and the first job of a repo say which `ork init --allow "…"` allows it.

## v0.9.8 (2026-12-26): it works in your project, or says why not

Twenty projects that aren't ours, from click and Express to gson and cJSON, each with two jobs that cost nothing. With 0.9.7 their tests passed in a job in 12 of them, and
in the sandbox in 2. Now it's 19 and 15, and where they can't pass ork says so before it asks a model.

- **A job's tests run the job's code.** In a Python project that's installed in place (`pip install -e`), and in workspaces of npm, pnpm, yarn, bun and composer, they ran your
  checkout's code: a job with broken code could pass. **If you have used ork in such a project, run its tests once on what you applied.**
- **"All set" means that a test has run.** `ork init` tries your tests in a folder made as a job's is, asks which command runs them when it finds none, and says what's missing. `ork doctor --try`
  does it again. The first job of a repo where none has passed yet tries first, before a model is paid.
- **More projects work without a word:** Maven, Gradle, Ruby, PHP, Elixir, Swift and `make` are known by their files, and a job has your submodules, your lock files and the programs of your `.venv`.
- **The sandbox fits more than Rust.** A job has a home folder of its own, with links to your tools and caches that go with the job, so Go, uv, Maven, Gradle and .NET work in it.
- **A job that can't pass stops.** When all of a check's compile errors are in files that the order may not change, it ends at its second try and says which files it needs.
- **Safer:** on macOS a job could get out of the sandbox by putting a link where one of its folders was. On any system ork's git could be led to start a job's program through a submodule's folder. A
  folder on your PATH like `~/.docker/bin` opened the login beside it. If you use the sandbox, update.
- **C# projects work on Windows.** A job's commands didn't get `ProgramFiles(x86)`, and NuGet stops without it.
- Commands no longer run with `NO_COLOR`, which made tests of a project's colours fail.

## v0.9.7 (2026-12-25): plans in minutes, and a setup that asks about the sandbox

- **A plan's draft takes minutes.** From your notes to a plan that a second model has read and the drafter has corrected: 2.5 to 4
  minutes for a small feature, where it took 15 before. Several readers look at once, one for each order; drafts and checks think less; and
  only what changes is written again.
- **A sandbox on macOS,** the system's own (Seatbelt). A job's commands write only in the job's folders and can't read your home folder (but for toolchains), your
  checkout's other files or the keychain.
- **`ork init` asks where a model's code may run,** and tries your project's own tests in the sandbox before it turns it on. Without a sandbox that code can do whatever
  you can, and until now nothing said so when you set ork up.
- **On Linux a Rust project with a named bench or test works in the sandbox.** cargo stopped there before.
- **Installing and updating no longer ask GitHub's API,** which answers 60 times an hour for everyone on your network. A release that has no file for your computer
  yet is passed over.
- **Plans:** `max_parallel` limits how many orders run at once. A draft that still doesn't name who you said should do the work tells you. `ork plan status` and `ork
  plan retry` see that a job has ended while the plan waited.
- A reply that a llama.cpp server can't parse no longer ends the job.

## v0.9.6 (2026-12-25): a safer sandbox, and a first local model

Found by using v0.9.5: on Ivan's own machine, with small models, and with a real Ollama.

- **A command in a job's folder uses your repo's own `ork.json`.** ork suggests finishing a stuck order in `.ork/worktrees/ID`. There it
  read that folder's `ork.json`, which may be missing or written by the job, so `ork plan retry --fixed` could run the checks without the
  sandbox. In older versions, run that command from the repo's own folder.
- **[Your first local model](docs/local-model.md):** which one your graphics card can run, step by step, and when an API key is the better start.
- **A model that keeps too little of a conversation is noticed.** Ollama gives it 4,096 tokens by default, and a job needs 32,768. `ork init` and `ork
  doctor` say so, with the setting that changes it.
- **Small models get further.** Tools understand the names other harnesses use (`line_start`, `search`, `old_string`), and say what they ignore.
- **A summary that names a file the job didn't change** is said so in the report.
- **`ork drain SERVER --now` stops every job at once,** instead of one after the other.
- **A plan says what it's preparing** while it builds the shared cache.
- Each download has a checksum file beside it.

## v0.9.5 (2026-12-24): easy to start, and a number for what it saves

Setting ork up took a line of options and an environment variable, and nobody could say whether it pays. Now it
asks, and there's a number.

- **What it saves, measured: about a fifth of the cost on one feature of 1,000 lines, for more than twice the time.** $4.48 against
  $5.56 without ork, and 52 minutes against 20. With v0.9.0 it was $5.39 and 36 minutes. The README says so on its first page.
- **Setup is one command.** `ork init` in a terminal asks where your models run (it finds Ollama, LM Studio, llama.cpp and
  vLLM on your machine), for the key, which model, what may run, which agents you use. It tries each answer before it's
  written. Run it again to change something. With options it's what it was.
- **One line installs it** on Linux, macOS and Windows.
- **An API key without a variable.** `ork key set SERVER` keeps it in a file that only you can read, sends it to that address
  and nowhere else. On Windows that's safer than `setx`: a sandboxed job can read such a variable, but not this file.
- **Your graphics card back, at once.** `ork drain SERVER --now`, or a button in the war room: nothing new starts there, and what
  runs goes on with another model, from the work it has. A plan that's running just goes on. `ork move JOB` does it for one job.
- **Fewer steps for your agent.** `ork plan draft --from notes.md --run` goes from its notes to a running plan: what the
  drafter settled itself is said and stops nothing. `ork plan wait` ends with all that's needed next, and the diff comes in parts.
  A plan's check that fails once and then passes holds nothing up.
- **Money.** On OpenRouter a job never sends a request that could go over its `max_cost` (one had gone 38% over). `ork doctor` says
  what your key has left, and a plan warns when that won't do. A long conversation is trimmed rarely and a lot, since each
  trim costs the provider's discount.
- **A job keeps its last minutes for the answer,** as it already did with its last turns: a second model once thought for its whole ten
  minutes and handed in nothing.
- **Safer with other people's repos:** `ork init` no longer writes through an `ork.json` that's a link, and only
  `openrouter.ai` itself counts as OpenRouter.

## v0.9.0 (2026-12-24): your agent decides, ork does the legwork

The expensive agent used to write half of what the cheap ones wrote: orders, status checks, reviews. Now it
writes down what it decided, and reads what comes back.

- **A plan from your decisions.** `ork plan draft --from notes.md`: a model reads the code and writes the plan, a
  second one reads the plan against the code, and what it finds is fixed before you see it. Plan files can be
  TOML and say a thing once.
- **A second pair of eyes.** `ork review`, or `"review": true` in a plan: another model reads each change and
  says what's wrong, each with the case in which it shows.
- **What a test can prove gets fixed by itself.** The test lands with the fix. The rest is an opinion:
  `ork plan fix ID 1 3` has the ones you pick fixed.
- **A stuck order costs less.** Finish it by hand and `ork plan retry ID ORDER --fixed` checks and merges it. An agent that
  goes round in circles is told, then stopped. One that ran out says whether its checks pass.
- **`ork status`** lists everything that's open, each with its next command; `ork plan wait --change` returns
  as soon as something happened; `ork plan report` writes the pull request.
- **`ork ask` finds the code itself** and prints the exact lines.
- **Setup:** ork finds the commands your project needs (Rust, Node, Python, Go, .NET) and says how to allow another; a new
  README.
- **Downloads that start.** The Linux file runs on any Linux now, old ones and Alpine too (v0.8.0's didn't start on
  Ubuntu 22.04 or Debian 12), and there are files for ARM and for Macs. Our tests pass on Macs, but none of us has one.
- **Antigravity** can be set up to use ork: `ork init --agent antigravity`. Not tried in Antigravity itself yet.
- **Two of its own goals were missed, by a lot.** In two real features for another project, the expensive agent took 140
  and 51 steps where 20 were wanted, and cost $1.80 and $1.29 an order where $0.18 was. Whether that's less than
  without ork hasn't been measured.
- How it went: [docs/dogfood/v0.9.md](docs/dogfood/v0.9.md).

## v0.8.0 (2026-12-23): the war room

- **`ork serve`: a web page on the repo's agents.** One line says whether anything needs you; each plan as a
  graph; the buttons to answer, retry and apply.
- **On your phone:** `ork serve --phone` prints a code to scan. Tailscale carries it; ork listens on your own
  machine only.
- **A piece that was stuck on a file it wasn't allowed to change** says so, and `ork plan retry --scope --keep`
  goes on from its own work.
- How it went: [docs/dogfood/v0.8.md](docs/dogfood/v0.8.md).

## v0.7.0 (2026-12-23): one goal in, one checked branch out

- **A draft from one sentence.** `ork plan draft "GOAL"` (`ork_plan_draft`) has a model read the
  code and write the plan to `.ork/drafts/<job>.toml`. Read it against the code, edit the file,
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

## v0.6.0 (2026-12-21): plans and the merge queue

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

## v0.5.0 (2026-12-10): sandboxed jobs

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

## v0.4.0 (2026-12-08): ork picks the model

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

## v0.3.0 (2026-12-07): your agent delegates through MCP; models climb a ladder; an eval ranks them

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

## v0.2.1 (2026-11-29): comparing models, a dollar budget, checks you can trust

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

## v0.2.0 (2026-11-29): several models, in the background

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

## v0.1.0 (2026-11-28): one order at a time

- `ork run`: one order for a local model, in a git worktree of its own, judged by real checks, with a couple of
  tries to repair what fails. `ork diff`, `ork apply`, `ork discard`.
- `ork ask`, `ork doctor`, `ork models`, the dashboard, the agent skill.
