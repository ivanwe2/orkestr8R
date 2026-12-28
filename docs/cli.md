# The `ork` CLI and MCP contract

This is a contract: agents, scripts, the MCP server and the web UI all depend on it. It changes in the same PR as the
code. `(v0.9)` says since when something is there.

- [What stays until 2.0](#what-stays-until-20)
- [Commands](#commands)
- [`--json`](#--json)
- [Exit codes](#exit-codes)
- [Setting up](#setting-up)
- [A job](#a-job)
- [The order](#the-order)
- [The report](#the-report)
- [Plans](#plans)
- [Giving a server back](#giving-a-server-back)
- [Notifications](#notifications)
- [The dashboard and the war room](#the-dashboard-and-the-war-room)
- [Config: ork.json](#config-orkjson)
- [MCP tools](#mcp-tools)
- [For agents: the skill](#for-agents-the-skill)
- [The eval](#the-eval)

## What stays until 2.0

What works with ork 1.0 goes on working with every 1.x. A new version may bring something new; of what's in this table nothing goes away,
gets another type or means something else.

| | What stays |
|---|---|
| **Commands** | Names, arguments and options, the [old names](#old-names) too. What you may leave out today you may always leave out |
| **Exit codes** | 0, 1, 3 and 4, and [what each means](#exit-codes) |
| **`--json`** | An object per line, `result` last; the fields of `result` and of every event; the words in `status`, and the ones that this file gives for `reason` |
| **Orders, plans and reports** | Every field |
| **`ork.json`** | Every key, what it means when you leave it out (so the sandbox stays off until you turn it on), and where your own file is |
| **MCP** | The tools, what they take, and that they answer with the command's `result` |
| **Variables** | `ORK_CONFIG` and `ORK_STATE_DIR`; for the install scripts `ORK_VERSION` and `ORK_INSTALL_DIR` |
| **Your work** | You can update in the middle of it: ork goes on with the jobs and plans that an older one left, back to v0.9 |

**So that yours lasts too:** go by `status` and the exit code, not by a text, and pass over a field, an event or a word that you don't know.

**What may be different in any version:**

- what's written for people or for a model: messages, `error`, a `summary`, a check's `tail`, the help, the guide, the skill;
- the dashboard and the war room, with the addresses its page asks;
- the files in `.ork/` and in the state dir, and [where a job's folder is](#where-a-jobs-folder-is);
- ork's own numbers, where neither you nor the order says one: turns, minutes, retries, how much of a file a model sees. And which model an order goes
  to when it names none, and which mistakes `covers` tries;
- `ork eval`: how a suite is written, and its results file;
- commands that begin with `__`, any other `ORK_…` variable, and the Rust library.

**One exception:** a security hole gets closed, even if something in the table has to give. The changelog says so first.

`tests/it/contract.rs` holds the table with an example of each (the install scripts' variables aside), and fails when one no longer fits. If ork
does something else than this file says, that's a bug: [tell us](https://github.com/ivanwe2/orkestr8R/issues).

## Commands

### Setting up

```
ork init                                   alone, in a terminal: it asks (v0.9.5): where the models run, the key, which model, what may run in
                                           this repo, which agents; then the doctor. Run again, it changes one thing
ork init --url URL --model MODEL [--key-env VAR] [--context-tokens N] [--user] [--force]
                                           write ork.json (the repo's, or the user's with --user); add .ork/ to .git/info/exclude.
                                           Without --context-tokens, it asks the server for the model's
                                           context window (at most 5 s) and writes it, capped at 131,072;
                                           when the server can't be reached or doesn't say, it warns and
                                           writes the file without it (jobs then use 32,768). The server
                                           is named from its URL: `box` for a local address, else the label
                                           before the last dot of the host (openrouter.ai gives `openrouter`)
ork init --allow CMD…                      allow commands in the repo's ork.json (allow_commands; repeat for more); without --url and --model, only this
ork init --agent NAME… [--url … --model …] set an agent up for this repo (claude, codex, gemini, antigravity, opencode, other): register
                                           ork mcp with it, write the delegation rules into CLAUDE.md, GEMINI.md or AGENTS.md, install the
                                           skill; each file backed up before it changes, a rerun changes nothing
ork doctor [--role NAME] [--try] [--parallel N] [--notify]    is everything in place? (config, git, the role's server and tool calling, allow-listed commands, the sandbox, whether the project's tests pass in a job's folder); --try runs them there now (v0.9.8); --parallel probes what a local server can take; --notify sends one test notification
ork models [--test] [--refresh]            each role's model, server, strength and price; --test sends a tiny request
ork key [list] · ork key set SERVER · ork key remove SERVER
                                           where each server's API key comes from (v0.9.5), never the key; set keeps one: asks in a terminal,
                                           else reads a line from stdin; remove forgets it
ork update [--check] [--version vX.Y.Z]    replace ork with the latest release (or that one): the archive for this OS, checked
                                           against the .sha256 file beside it, must start and say its version before it replaces
                                           this binary (on Windows the running one moves aside to ork.exe.old, removed at the
                                           next start); --check only says whether a newer one exists. Linux and macOS
                                           (x86_64, arm64), Windows (x86_64). A test version (1.0.0-rc.1) comes before its release:
                                           `--version` gets it, and who has one is offered the next one too (v1.0).
                                           A release that has no file for this computer yet is passed over, and that's said (v0.9.7).
                                           result.data: current, latest, newer (--check) or updated, version (the one it took), path
ork license                                ork's licence, and those of the projects it's made with (v0.9.10)
ork route [--kind KIND]                    where an order with no role would go now (routing.pool), and why;
                                           creates nothing
ork skill install AGENT… [--repo]          install the skill for the agents you use: claude, opencode, codex, gemini, antigravity, other, all
ork skill list [--repo]                    each agent: on this machine?, the skill missing, current or outdated, its path
```

### A job

```
ork ask "QUESTION" [--path FILE]… [--role NAME] [--lines N]
                                           a one-shot, read-only answer; without --path, ork finds the code itself
ork run [ORDER.json | -] [--goal "…"] [--context "…"] [--path FILE]… [--scope GLOB]… [--check "CMD"]…
        [--covers FILE]… [--readonly] [--role NAME]… [--kind KIND] [--max-turns N] [--max-repairs N] [--max-minutes N]
        [--max-total-tokens N] [--max-cost DOLLARS] [--escalate] [--base head|worktree|JOB] [--detach] [--wait [--timeout S]]
                                           run one order: worktree, grunt loop, checks, report (flags override the file)
ork jobs                                   every job, newest first
ork status [JOB]                           one job: how far it is while it runs, how it ended after; without a job, everything that's open
ork watch JOB                              follow a job's events live until it ends
ork wait JOB… [--any] [--timeout SECONDS]  block until the job(s) end; the same result as ork run
ork diff JOB|PLAN [--stat | --part N]      the job's changes; all a plan has merged so far; --part: a long diff in parts that fit an agent's shell
ork logs JOB                               the transcript: every message to and from the model
ork apply JOB… [--check CMD]… [--squash | --patch] [--force]
                                           land the job (a merge, one commit, or uncommitted changes), then clean up;
                                           several jobs land one at a time through the merge queue, each checked after its merge
ork discard JOB…                           drop the worktrees and the branches (a job still going is cancelled first);
                                           several ids go together, all checked before any is dropped
ork cancel JOB                             stop a queued or running job: error, reason cancelled; its work stays on its branch
ork move JOB [--role NAME]                 stop a job, keep its work, and go on from it with another model (v0.9.5): the role, or whichever the pool offers
ork answer JOB "ANSWER" [--scope GLOB]…     a job whose grunt asked (waiting, exit 3) goes on from where it stopped, with the answer;
                                            --scope adds each glob to what it may write from here on (a plan's order too)
ork verify JOB [--role R]                   another model tries to break a passed job: a test that fails because of the change
                                           (found, exit 4), or none (held_up, exit 0)
ork review JOB [--role R] [--max-cost USD] another model reads a finished job's change and says what's wrong with it
                                           (findings, exit 0; no answer, exit 1)
ork review --since REF [--goal "…"] [--role R] [--max-cost USD]
                                           the same, for your own branch: the change from where HEAD left REF to HEAD
ork recheck JOB [--check "CMD"]… [--fresh]    run a finished job's checks again in its worktree (the order's, or corrected ones);
                                         the report and status follow, marked `rechecked`
ork refresh JOB [--onto REF]              bring a stale job up to date: merge your branch (or REF) into the job's branch
                                         in its worktree, then run its checks again; a conflict changes nothing
```

### A plan

```
ork plan draft ["GOAL"] [--from FILE] [--context "…"] [--path FILE]… [--role NAME] [--max-cost USD] [--no-check | --check-role NAME] [--out FILE | --detach | --run]
ork plan draft --revise DRAFT ["what to change"] [--from FILE] [--role NAME] [--max-cost USD] [--out FILE | --detach | --run]
                                            go on in a draft's own conversation (v0.9): the plan file as it is now, your edits included
                                           a model writes the plan (v0.7): a read-only job whose answer is a plan that validates
ork plan check PLAN.json                    validate a plan (v0.6): its orders, what they need, what may not run side by side
ork plan show FILE|ID                       a plan as text to read before it runs (v0.9): its checks, the shared context once, each order in running order
ork plan run PLAN.json|- [--detach] [--auto-retries N] · ork plan resume ID [--detach]
                                           run a plan: its branch, its orders as what they need merges, the merge queue; carry on with one whose process
                                           stopped (v1.0)
ork plan status ID [--findings] · ork plan wait ID [--timeout S] [--change [--since CURSOR]]
                                           one plan: each order, what's held and why; wait until it's done (0) or waits for you (3)
ork plan retry ID [ORDER] [--role R] [--context "…"] [--needs ORDER]… [--plan-check "CMD"]… [--scope GLOB]… [--keep]
ork plan merge ID ORDER [--plan-check "CMD"]… · ork plan drop ID ORDER
ork plan add ID ORDER.json · ork plan fix ID [N]… [--note "…"] · ork plan cancel ID
                                           your moves on a plan: have a model do a held order again, merge one as it is in its job's folder (v1.0),
                                           drop one (and what needs it), add one, stop it
ork plan apply ID [--squash | --patch] [--force] · ork plan discard ID · ork plan list
                                           land a done plan's branch on yours (as a job lands); drop a plan; every plan
ork plan report ID                         the plan as Markdown for a pull request: what it does, what the reviews found and what came of it, what it took by model (v0.9)
```

### Models and servers

```
ork stats [--by model|role] [--kind KIND] [--all]
                                           the scoreboard: per model (or role) and kind, how often its jobs pass and land, and the
                                           minutes its jobs and their checks took;
                                           the tokens each model has read and written (every job with a report, errors too,
                                           and every `ork ask`, kept in `.ork/asks.jsonl`), local and cloud added up apart;
                                           and what delegating saved the chief (an estimate: the applied jobs' tokens against
                                           its orders and reports, in dollars with the chief's prices). JSON: `data.rows` (the
                                           scoreboard), `data.tokens` (`rows`, `total`, `places`), `data.saved`
ork drain [SERVER [--now] [--wait] | SERVER --off]
                                           give a server back while jobs run (v0.9.5): nothing new starts there until --off; --now moves what runs there,
                                           --wait returns once nothing does; without a server, which are drained
ork eval [--suite DIR] --role A [--role B…] [--task NAME…] [--keep]
                                           a suite of tasks on several roles, each in a throwaway repo, judged by hidden
                                           checks; a table (a row per task, a column per role) and a results file (The eval below)
```

### For people: the dashboard and the war room

```
ork tui                                    a live view for people: jobs, the models' tokens, speed and cost (local or cloud),
                                           the turn-by-turn track; diff, logs, apply and discard on keys; / commands
ork serve [--port N] [--phone]             the war room, for people: a web page on this repo's jobs and plans, on this machine
                                           only (port 6757); it prints the link, with a new key in it at each start
ork                                        alone, in a terminal: the same as ork tui; anywhere else, the help (exit 1)
```

### For agents

```
ork guide                                  the guide for AI agents (this file is the one for people)
ork mcp                                    the MCP server over stdio: agents start it to delegate through tools (MCP tools below)
```

### Old names

What someone wrote with these goes on working until 2.0; the help and the guide don't show them.

| Until v0.9.10 | Now |
|---|---|
| `ork plan retry ID ORDER --same-job`, `--fixed` (`same_job`, `fixed` in `ork_plan_act`) | `ork plan merge ID ORDER` (`action: merge`) |
| `ork plan run --resume ID` | `ork plan resume ID` |
| `recover` in a plan, `ork plan run --recover N` | `auto_retries`, `--auto-retries N` |
| `max_tokens` in an order, a plan's `defaults` and `ork.json`'s, `ork run --max-tokens N` | `max_total_tokens`, `--max-total-tokens N` |

A job that used up its token budget says `max_total_tokens` as its `reason`, where it said `max_tokens`.

## `--json`

Every command but `ork tui` and `ork serve` takes `--json`. Messages for people go to stderr. stdout
carries one JSON object per line, and the last line is always `result`.

Every event has `event` first and then `ts`, when it happened (RFC 3339, UTC, milliseconds); the
examples below leave `ts` out after the first two.

```
{"event": "start", "ts": "2026-11-26T16:02:11.123Z", "command": "run", "job": "k7f2", "branch": "ork/k7f2", "worktree": ".ork/worktrees/k7f2", "role": "grunt", "model": "qwen-27b", "server": "box"}
{"event": "call", "ts": "2026-11-26T16:02:15.301Z", "turn": 1, "model": "qwen-27b", "server": "box", "tokens_in": 6120, "tokens_out": 212, "seconds": 4.1, "tokens_per_second": 51.7}
{"event": "tool", "turn": 1, "name": "read_file", "args": {"path": "src/Orders/OrderQuery.cs"}, "ok": true, "ms": 3}
{"event": "tool", "turn": 6, "name": "edit_file", "args": {"path": "src/Orders/OrderQuery.cs"}, "ok": true, "ms": 2}
{"event": "finish", "turn": 9, "summary": "Added page and pageSize …"}
{"event": "check", "cmd": "dotnet test tests/Orders", "exit": 1, "seconds": 14.2, "tail": "Failed: 1, Passed: 17"}
{"event": "repair", "attempt": 1}
{"event": "check", "cmd": "dotnet test tests/Orders", "exit": 0, "seconds": 13.8, "tail": "Passed: 18"}
{"event": "result", "status": "passed", "exit_code": 0, "job": "k7f2", "report": {…}}
```

| Event | When |
|---|---|
| `start` | the command started; for `run`: job, branch, worktree, role, model, server, base (`head`, `worktree`) |
| `call` | every model request: model, server, tokens in/out, seconds, tokens per second; `cost` in US dollars when the server reports one (OpenRouter does) |
| `tool` | every tool call: name, short args, ok, ms (errors carry `error`) |
| `finish` | the grunt called `finish` |
| `check` | every check: command, exit code, seconds, last lines |
| `repair` | a repair turn starts |
| `queued` | waiting for a slot on a full server: `server`, `ahead` (jobs before it), `max`; again when `ahead` changes |
| `slot` | got a slot after waiting: `server`, `waited_s` |
| `escalated` | a failed job started again on the next role: `from`, `to` (job ids), `role`, `reason`; in both jobs' events |
| `moved` | a job was moved to another model (v0.9.5): `from`, `to` (job ids), `role`; in both jobs' events |
| `drained` | the job's server was given back before it began (v0.9.5): `server`, `role` (the one it had), `to` (the one it has now; none: nothing else was up) |
| `routed` | an order with no role was routed (v0.4), right after `start`: `role`, `reason`, `skipped` (`[{role, why}]`: `not up (…)`, `record: …`, `busy (N running, M waiting)`, `pricier`, `weaker`, `later in the pool`) |
| `sandbox` | the job's commands run in a sandbox (v0.5), after `start` (and `routed`): `mode`, `enforced` (`full` or `partial`), `missing` (what this machine can't enforce), `network` |
| `setup` | a `worktree.setup` command ran: `cmd`, `exit`, `seconds`, `tail` |
| `warm` | the warm build cache a job or plan starts on (`worktree.warm`, v0.7): `key`, `status` (`waiting` for another job that builds it, `building`, `built`, `reused`), `seconds` since it asked |
| `asked` | the grunt asked a question (`ask`, v0.6): `question`; the job is now `waiting` |
| `draft` | a draft job handed in a plan (`ork plan draft`, v0.7): `job`, `ok`, `problems` (sent back with them, or kept with them after the third) |
| `draft_check` | a second model read a draft (v0.9): `job` (the draft's), `critic` (its job), `findings` (how many). One for each that read it side by side (v0.9.7) |
| `verify` | a verifier's verdict (v0.6): `job` (the verified one), `verifier` (its job), `verdict` (`held_up`, `found`, `none`), `test` (the files it wrote) |
| `review` | a reviewer's findings (v0.9): `job` (the reviewed one, or `head` for `--since`), `review_job` (the reviewer's job), `findings` (how many), `no_answer` (it gave no answer, which is not the same as finding nothing) |
| `proof` | a proof of one finding (v0.9): `job` (the finding's order's job), `proof_job` (the prover's), `proved`, `test` (the test's name, when one showed it) |
| `plan` | a plan started (v0.6): `plan`, `name`, `orders` (ids), `branch`, `base` |
| `order` | one of a plan's orders moved: `plan`, `order`, `status`, `job`, `reason` (held) |
| `merge` | an order's job was merged into the plan's branch: `plan`, `order`, `job`, `commit`, `checks` (the plan's, `[{cmd, exit, seconds, tail}]`), `ok` (false: a conflict or a failed check undid it) |
| `warning` | e.g. a malformed tool call, a truncated output, a think block stripped; `bad_tool_call`: the server couldn't parse the model's tool call (llama-server answers 500 when a call is cut off mid-JSON), which counts as a malformed call, not retried, so a run of them ends `gave_up` (`malformed_tool_calls`), not `error` |
| `result` | always last: `status` (`ok`, `passed`, `failed_checks`, `gave_up`, `waiting`, `error`; for a job or a plan that hasn't ended or was decided on also `queued`, `running`, `done`, `applied`, `discarded`; `ork verify` says its verdict), `exit_code`; then, as needed, `job`, `report` (`run`, `status`), `data` (other commands' output) and `error` (the message, when the status is `error`) |

`call` events add up to the token ledger: what each job cost on which model.

## Exit codes

| Code | Means |
|---|---|
| 0 | done (for `run`: checks passed) |
| 1 | error (bad order, server down, git trouble) |
| 3 | waiting for a human: a job whose grunt asked a question (`waiting`, v0.6), or a plan that waits for you |
| 4 | finished, but the checks failed or the grunt gave up; the report says which |

## Setting up

### `ork init` asks

**`ork init` alone, in a terminal, asks (v0.9.5).** One question at a time, under the prompt; Esc stops.

1. **Where the models run:** what answers on this machine (Ollama 11434, LM Studio 1234, llama.cpp or llama-swap 8080, vLLM 8000),
   OpenRouter, or an address you type.
2. **The key,** when the service wants one. It's tried at once, then kept (`ork key`). `OPENROUTER_API_KEY`, when it's set, is used for
   OpenRouter's own address without asking.
3. **Which model:** the service's list, searched by typing; for OpenRouter with price and strength, a recommended one on top, and
   without the models that can't call tools. Yours is tried: it has to call one. On your own machine it also has to keep 32,768
   tokens of a conversation (v0.9.6); else ork says which setting to change, and looks again.
4. **What may run in this repo:** the commands ork finds, and yours. The repo's `ork.json` is only written when that's something else
   than what ork finds by itself. Where it finds none, it asks which command runs your tests (v0.9.8). Commands that only the repo's
   `ork.json` names are printed in full first, and marked in the list.
5. **Where a model's code may run** (v0.9.7): in the native sandbox, or as you. Your tests call what a model changed, so it runs there. A yes
   is tried first, as a job would run it: each part's tests (three at most), in a worktree of your last commit, in the sandbox. One
   that fails there runs once more as you. When it passes that way, ork shows what it said in the sandbox and leaves the sandbox off;
   when it fails both ways, in a fresh copy of your last commit, ork shows why: a job's check would fail as well. Otherwise `sandbox.mode: native` goes into the repo's `ork.json`.
   A sandbox that's on already is left alone, and where there can't be one ork says why.
6. **Whether to run your tests now,** in a job's folder (v0.9.8), unless the last question has shown that they pass there. It prints every command that would run, as its arguments are read, and where: the tests, the
   `build` script that's tried when they fail, and what `worktree.setup` has, which may be the repo's. Enter alone means "Run them now" only when ork found all of them itself or you typed them. The
   sandbox's own trial asks the same first, since `worktree.setup` and a test's second try are outside the sandbox; a "Not now" there turns the sandbox on without a trial. (v0.9.8 itself ran them
   without asking.) When they fail ork shows what they said. One that passes once the project's `build` script has run is said so.
7. **Which agents you use,** as `ork init --agent` does it.

It ends with "All set" only when a test has passed in a job's folder.

It writes the user file and keeps the rest of it (the one before is `ork.json.ork-backup` beside it). Run again, it shows what's set and
changes one thing: another model beside the first, on that server or another (a role named after it, and both in `routing.pool`), the usual model, a key, the
commands, the sandbox, the agents. Without a terminal, with `--json` or with any option nothing asks; with `ORK_CONFIG` set it refuses.

### API keys

**`ork key`: where the API keys are (v0.9.5).** One line per server of the config: its name, its address, and
`key: NAME (set)` (a variable), `key: kept by ork`, `key: NAME (NOT set)` or `no key`; never the key or a part of it. JSON:
`data.servers` (`server`, `url`, `key`).

- `ork key set SERVER` asks for it in a terminal, with a star per character. Otherwise it reads one line from stdin. There's no
  option that takes the key: it would stay in the shell's history. An empty line, or one with a space in it, is refused.
- **Where it's kept:** `keys.json` beside your user file (`~/.config/orkestr8r`, on Windows `%APPDATA%\orkestr8r`), readable only by
  you: mode 0600, on Windows a label that a sandboxed job's commands can't read past. A file that can't be read is an error,
  never "no keys", so nothing is written over it.
- **A key belongs to an address**, scheme included, and goes nowhere else. A server whose address comes from a repo's `ork.json`
  gets none, and `set` refuses it.
- **A variable that's set wins** over a kept key (`servers.<name>.key_env`); `set` says so.

### Is everything in place?

**`ork doctor`** also says where each server's key comes from (the checked role's server first; only that one fails without
one), and what's left on it where the provider tells (OpenRouter: `$0.27 left of $10.00 this month`; `ork models` too). When the key
variable isn't set in this environment it says so, and on Windows whether it's set for your user (then a new terminal sees it), or
that a sandboxed job's commands can read it in the registry.
It lists the agents found on this machine (Claude Code, Codex, Gemini CLI, Antigravity, OpenCode) and whether
`ork mcp` is registered with each; `ork init --agent NAME` registers it. When `GET /v1/models`
reports a context limit for the role's model (`meta.n_ctx`, then `context_length`, then
`max_model_len`) and the role's `context_tokens` exceeds it, the `server` check still passes but
carries a hint naming both numbers: the role asks for more context than one slot has. The other
way round, when `context_tokens` is at most half of what the server reports (counting at most
131,072), the check passes with a hint saying the model has room for N tokens and the config uses
M, and to set `roles.<role>.context_tokens`.

**`tests`** (v0.9.8): whether a test of the project has passed in a job's folder, and when; `ork doctor --try` runs them there now, each part's first one
(three at most), in a worktree of your last commit made as a job's is: its links, `worktree.setup`, the sandbox. What's known is in `.ork/ready.json`; jobs
whose tests pass write it too. It holds for the way jobs run now: another `worktree.link`, `setup` or sandbox starts from nothing.
- **The first job of a repo where nothing is known tries it itself,** before it asks a model: the order's own tests, then the project's, on the code as it
  is (a `first_job` warning says so). None passes: the job ends as `error`, "no model was asked: …", and costs nothing. Started again, it
  goes on (`unproven`), without another try (v1.0): tests can be red for a reason of their own. Only when the project's build has been allowed since, as ork said, it's tried once more, with that. A check of the order's that doesn't end in time ends the job the same way;
  that all the project's tests take too long doesn't. A repo whose tests ork doesn't know isn't tried.
- **Once for all that begin together** (v1.0): a plan's orders wait for the first one's try, and what it found holds for them. Before, each order ran the whole suite
  itself, all of them at once.
- **A few red tests don't stop anybody** (v1.0): when at least 19 of 20 pass, a job's folder has what they need, so the orders go on, with a `partly_red` warning. ork reads the numbers from what the
  test runner says (vitest, jest, pytest, cargo, go, mocha, rspec, minitest, dotnet, Maven). Only an order whose own check is that suite ends: it would still be red after the best of changes, so give it a check
  that runs less.
- **Tests that need the project built first** (`dist/` isn't in git): when the `build` script of `package.json` is allowed, ork runs it and tries once more; else it names it. When that helps, the
  order needs both checks, in that order. In `worktree.setup` it would build once, and the tests would run on that build, whatever the job changes after.

**`context`** (v0.9.6): how much of a conversation the server really keeps with the model it has loaded, when it says so (Ollama's `/api/ps`, LM Studio's
`/api/v1/models`; only servers on your own machines are asked). The check fails when that's less than the role's `context_tokens`, with the
setting that changes it. It's asked after the try, once the model is loaded, and there's no such line when the server doesn't say.

**`ork doctor --notify`** sends one test notification to `notify.url` and reports it as a `notify`
check (last in the list); plain `ork doctor` sends nothing. With no `notify.url` the check fails
and nothing is sent; a failed send fails only that check, never the others. The test message is
`ork test notification` / `ork doctor --notify: notifications are on`.

### What a local server can take

**`ork doctor --role R --parallel N`** probes what a local server can take, instead of the checks
above. After one small warmup request (not measured, so a server that loads models on demand
loads this one first), it sends levels of 1, 2, 4, … requests at once, doubling up to N (plus N
itself when N isn't a power of two). Each request has a different ~4,000-token prompt and one
`probe` tool to call. It prints a row per level: seconds, tokens per second per request and in
total, and how many called the tool correctly. Then it advises a `servers.<name>.max_concurrent`
for the user config: it goes up a level when that one's total tokens/sec is at least a fifth more
than at the level advised so far. A level that loses a request is never advised, and is the last one
tried. Run it while the server has nothing else to do. A cloud server is refused (exit 1, no
requests sent): it has no slots to measure and costs money. With `--json`, `result.data.parallel` has `role`,
`server`, `levels` (each with `n`, `seconds`, `tokens_per_second`, `total_tokens_per_second`,
`tool_calls_ok`, `requests`, `failed`), `advice` and `config`. N is 1 to 64.

### What ork needs from a server

**What ork needs from a server** (any OpenAI-compatible one):

| Need | Why |
|---|---|
| `GET /v1/models` answers within 2 s and lists the model's id | routing decides from it whether the server is up |
| `POST /v1/chat/completions`, not streamed, with `tools` and `tool_choice: "auto"`, answering with `tool_calls` | the loop is tool calls. On vLLM that's a start option (`--enable-auto-tool-choice` with the model's `--tool-call-parser`) |
| `usage.prompt_tokens` and `usage.completion_tokens` | context trimming and token budgets read them |
| `chat_template_kwargs` accepted | only when a role sets `thinking` |
| `reasoning_content` or `reasoning`, if it splits thinking out | either works |

Context per slot: 128K is plenty (p90 of past jobs: 51k). A role's `context_tokens` must fit in
one slot; `servers.<name>.max_concurrent` in the user config is the number of slots.

## A job

### Where it starts, and how it lands

**Where a job starts, and how it lands.** With uncommitted changes in your checkout, a job starts
from **your working tree**: a snapshot of it (modified, deleted, staged and untracked files; not
ignored ones, nor `.ork/`) committed on top of HEAD through a temporary index, so your files and
your index are never written. A clean checkout starts from HEAD; an untracked `ork.json` in the
root alone doesn't count as uncommitted changes. `--base head` (or the order's
`base`) starts from HEAD anyway, with the `dirty_checkout` warning; more than 1,000 untracked
files or 100 MB of them are refused (add them to `.gitignore`, or `--base head`). `start.base`
says which, and the human line ends `· from your working tree`. The job's diff is only its own
work. `ork apply` lands it the way it started:

| The job started from | `ork apply` | `--squash` | `--patch` |
|---|---|---|---|
| HEAD | a merge commit | one commit | its changes in your working tree, uncommitted |
| your working tree | its changes in your working tree, uncommitted | refused | the same as plain |

- **A merge or one commit** works onto a dirty checkout, as long as nothing is staged and none of
  your uncommitted files are ones the job changed (refused, naming them; `--patch` is the way
  then). If the commit the job started from is no longer in your branch's history (you rebased,
  or the job it built on was squashed), only its own commits are applied (`cherry-pick
  --no-commit`), as one commit, with a note.
- **Uncommitted changes:** every file the job changed must be as the job found it, or it's
  refused, naming them, and nothing is touched. Then its patch (`.ork/jobs/<id>/apply.patch`) is
  laid onto your working tree with `git apply`: all or nothing, nothing staged, your own changes
  kept. Review them, then commit.
- `result.data`: `job`, `mode` (`merge`, `squash` or `patch`), `landed` (`commit` or `uncommitted`),
  `branch`, `commit` (the new commit; `null` when it landed uncommitted), `job_tip` (the job's own
  last commit, on ork's branch), `squash`, `files`.

**Several jobs: `ork apply A B C [--check CMD]…`.** Several finished jobs land one at a time
through the merge queue (as a plan's orders do): each is merged onto a temporary branch from your
branch's tip, and its own checks and every `--check` run after its merge, on the merged result.
The first job that conflicts or breaks a check stops it; what merged before lands on your branch
as one merge (`--squash`: one commit). The rest are reported: `result.data` has `applied` (ids),
`stopped` (`job` and `why`, or `null`), `not_tried` (ids), `branch` and `commit`. Exit 4 when not
all landed. `--patch` is for one job; a job that started from your working tree or another job, a
read-only one, or a plan's order is refused (apply it alone, or with its plan).

### In the background, and following it

`ork run` blocks until the job ends. **`ork run --detach`** returns at once instead: it validates the
order, makes the job and its worktree, prints `start`, starts a background worker (`ork __work JOB`,
hidden, cut off from the terminal, its output in `.ork/jobs/<id>/worker.log`) and ends with a
`result` whose status is `queued` (exit 0) and whose `job` is the id. The worker runs the job exactly
as `ork run` would, writing its events to `events.jsonl`. Poll `ork status JOB --json`: its `result`
has the job's status (`queued`, then `running`) and, once it has ended, the same report and exit
code `ork run` gives. While it runs, `data.progress` has `turn`, `max_turns`, `elapsed_s`,
`max_minutes`, `context_pct`, `tokens_per_second`, `files_changed` and `steps`, its last five in words;
`ork plan status ID` says the first line of it under each running order. A job is `queued` from when it's made until it starts (a background worker
starting, a server with no free slot: v0.2), then `running`. `ork cancel JOB` asks it to stop (a
`cancel` file in its job directory, checked every second) and waits up to 30 s: it ends as `error`,
reason `cancelled`, with its work committed on its branch and a report. A running job keeps a heartbeat (`.ork/jobs/<id>/heartbeat`, rewritten
every 10 s); one quiet for 90 s is reported as `error`, reason `ork stopped: …`, by `status`, `jobs`
and the TUI. That's computed, not written: if the run was only asleep, its final status still lands.

**`ork watch JOB`** prints the job's events as they come (from the first; with `--json`, its
events.jsonl lines as they are) and ends, once the job has, with the same result `ork status`
gives; Ctrl+C stops the watching, not the job (exit 0). **`ork wait JOB…`** blocks until the job
has ended and returns that same result, exit code included. For several jobs it returns when all
have ended, status `ok`, `data.jobs: [{job, status, exit_code, report}]` and the worst exit code
(1 before 4 before 0); `--any` returns the first to end, with `data.waiting` (the ids still
going). `--timeout SECONDS` (or Ctrl+C) returns the state so far with `data.timed_out: true`, exit
0: wait again. An agent with a time limit on its shell runs `ork wait JOB --timeout 540 --json`
in a loop instead of polling `ork status`. **`ork recheck JOB`** runs a finished job's checks
again in its worktree (the order's, or the corrected ones given with `--check`), updates its
report and status, and marks the report `rechecked`, so the scoreboard doesn't count it as the
model's first try. With **`--fresh`** (v0.9.10) they run in a new folder made from the job's commit, so files that git ignores (a package
that the job installed, something it left in a cache) can't be why they pass. A plan checks every merge in a folder of its own anyway.

**`ork status` without a job** (v0.9) lists everything in this repo that's open, a line each with its next
command: `data.open[]` with `kind`, `id`, `detail` and `next`. The kinds, in this order: `asks` (a question),
`stuck` (a held order, a job that failed, a plan whose process is gone), `apply` (a plan or a job that's
done), `draft` (a valid one nobody ran), `running`, and `left_behind` (it failed over a week ago and its
worktree is still there). A plan speaks for its jobs. It's what an agent asks first in a new session.

### One that builds on another

**Building on another job.** `--base JOB` (or `ork/JOB`) starts from that job's branch, so the
new job sees its work; its own diff is only its own. The job must have ended (not `queued` or
`running`), not be read-only, and still have its branch (not applied or discarded); one that
didn't pass gives the `base_not_passed` warning. `start.base` is its id; the state has
`base: job`, `base_job`. Applying a passed job applies the unapplied jobs it builds on first, the
oldest first, failed ones included, since its checks ran on all of their work; then the child
lands: after a merged parent it merges, after a squashed one its own changes go in as one commit;
a chain that starts from your working tree lands as uncommitted changes. A child that didn't pass
(failed its checks or gave up) still needs its parent applied first: `ork apply CHILD --force` is
refused (`apply PARENT first: CHILD starts from its work`). A discarded parent: `discard` warns
(`base_discarded`), and the child can
only be applied with `--patch` (its own changes alone; `--patch` never needs the parent applied).

At apply, other open jobs that change files this one changed (their branch so far, or, while
queued or running, their `write_scope`) give a `scope_overlap` warning naming them and the files;
the apply goes on. Its parent and the jobs built on it are left out. A job that changed files
that configure git hooks (`.husky/**`, `.githooks/**`, `.pre-commit-config.yaml`,
`lefthook.yml`) gives a `hook_files_changed` warning: apply runs in your checkout with your hooks,
and they would run what the job wrote. `watched_files_changed` (v0.9.10) names what other programs of yours act on by themselves: `ork.json`,
what your agents read (`.mcp.json`, `.claude/**`, `AGENTS.md`, …), your editor's folder and your CI's files. Both lists are in
`result.data.watched`.

### Reading the change

**A long diff in parts (v0.9.5).** `ork diff JOB|PLAN --part N` prints part N, at most 28,000 bytes: an agent's shell
shows about 30,000 characters of a command, so it can ask for all parts side by side and read a plan's whole
change in one step. Whole files go together while they fit; a longer one is cut between hunks, its name on every
piece. Lock files and those that `.gitattributes` calls `linguist-generated` are left out and named. `result.data`: `diff`,
`part`, `parts`, `files`, `left_out`. Without `--part` the diff is whole, as git prints it.

### A second model

**Verifiers.** `ork verify JOB [--role R]`, or `verify` in a plan (`true` or `{ "role": NAME }`,
for every order; an order's own `verify`, `false` included, wins): after a change passes,
another model gets the order, the change (its diff) and the checks, and must write a test that
fails because of the change, or say why it finds none. It's a job built on the verified one, with
the order's scope and checks, no repairs (a repair would "fix" its own test), no climb and no
`ask`. Its checks failing is a finding (`found`: exit 4, the verifier's job kept for its test);
passing, `held_up` (exit 0, its job discarded); a verifier that gave up or failed gives no
verdict (`none`). The role: `--role` (or the setting's), else the cheapest free role in the pool
whose model isn't the verified job's, else the verified job's own. In a plan the order is
`verifying` after its job passes; `found` holds it (reason `verifier`, the check and the test in
`detail`), anything else lets it merge. The verifier's test isn't merged: add it as an order if
you want it.

**Reviews.** `ork review JOB [--role R]`: after a job has ended and its branch is still there,
another model reads the change (the diff from its base to its tip, secret files left out) with the
order it was made for, in a read-only job built on the reviewed one, and hands in at most six
findings: where it is, what's wrong, and the case in which it shows. A finding is an opinion: it
holds nothing up and changes nothing, so findings still exit 0. The findings go into the reviewed
job's report (`review`), and the reviewer's job is discarded when it answered. "Nothing found"
(exit 0) and "no answer" (exit 1, the reviewer's job kept) are two different things. The role:
`--role`, else the cheapest free role in the pool whose model isn't the author's, else the author's
own. `ork review --since REF [--goal "…"] [--role R]` reviews your own branch instead: the change
from where HEAD left REF (`git merge-base`) to HEAD, told the `--goal` or the commits' messages
(`REF..HEAD`); based on `head`, with any role in the pool. Exactly one of JOB and `--since`.

### Asking instead of changing

**Asking without paths (v0.9).** `ork ask "QUESTION"` with no `--path` starts a read-only job
that looks for the answer and hands in places: a file, first and last line, and why. ork checks
each one: the file is there and isn't a secret one, the lines exist, at most 12 places. What's wrong
goes back to the model, and it hands in again; after three tries ork keeps the places that are
right. It then prints the lines itself from the disk, numbered, at most 80 of one place and
`--lines N` (400) in all, so a model can point to the wrong place but can't misquote. With `--path` it stays a one-shot answer about those files. `--json`
without paths has `data.answer` and `data.places[]` (`path`, `from`, `to`, `why`, `text`: the
exact lines, numbered, or `null` when a place doesn't fit in `--lines`), plus `job`, `model`,
`role`, `tokens_in`, `tokens_out`, `cost` and `seconds`.

### Where a job's folder is

A job works in a git worktree of its own, today `.ork/worktrees/ID` in your checkout. That isn't promised (v1.0): it may
move beside the checkout one day (#295). What to go by is the job's `worktree`, in `ork status JOB --json` (`data.state`), `ork jobs` and the
`start` event. In the same way the files in `.ork/` are ork's own: read a job or a plan through the commands.

### Git in a job's worktree

**Git in a job's worktree.** ork's own git calls there (committing the job's work, `ork
refresh`'s merge, listing files for the model) name the worktree's git dir and work tree
themselves (`GIT_DIR`, `GIT_WORK_TREE`, from git's record in the repo's `.git`), never by the
worktree's `.git` file, and run no hooks and no fsmonitor. The job's commands can write that file;
if one changed it, ork puts it back before committing or removing the worktree, with a
`git_file_changed` warning.

`ork run -` reads the order JSON from stdin (no quoting trouble with long goals). `--path`, for
`run` and `ask`, is relative to where you are, else to the repo root; `run` stores it relative to
the root. `--scope` globs and an order file's `paths` are always relative to the root.

## The order

```json
{
  "goal": "Add pagination to GET /api/orders",
  "context": "Constraints and conventions from the chief, in plain words",
  "paths": ["src/Orders/OrdersController.cs", "src/Orders/OrderQuery.cs"],
  "write_scope": ["src/Orders/**", "tests/Orders/**"],
  "checks": ["dotnet build", "dotnet test tests/Orders"],
  "mode": "write",
  "max_turns": 40,
  "max_repairs": 2,
  "max_minutes": 20,
  "role": "grunt",
  "kind": "feature"
}
```

- **Required:** `goal`; `checks` (at least one) and `write_scope`, unless `mode` is `readonly`.
- **`write_scope`**: globs from the repo's root; `*` stays in one folder, `**` goes through all. Brackets mean a name as well as a choice of letters
  (v1.0.1): `app/[id]/page.tsx` is that file.
- **`max_total_tokens`** (`--max-total-tokens`): the job's token budget, tokens in + out over every request,
  repair turns included; `defaults.max_total_tokens` in the config when the order has none (no budget
  when neither does; a repo's `ork.json` may set less than your user file, not more or none: `max_total_tokens_ignored`). At 80% the grunt gets one message telling it to finish (a `token_budget`
  warning); at the budget the run stops before that reply's calls run: `gave_up`, reason
  `max_total_tokens`, exit 4.
- **`max_minutes`** (`--max-minutes`): the job's time, with its checks. A read-only job has only `finish` for the last third of it, one
  that writes is told once at 80% (v0.9.5, a `time_budget` warning); at the end the run stops: `gave_up`, reason `max_minutes`.
- **`max_cost`** (`--max-cost`): the job's budget in US dollars, from the cost the server reports per
  request (OpenRouter does; a local server reports none, so it never stops a local job). The order's
  wins over the role's `max_cost`. At 80% the grunt gets one message telling it to finish (a
  `cost_budget` warning); at the budget the run stops: `gave_up`, reason `max_cost`, exit 4. On OpenRouter ork knows the
  price (v0.9.5), so no request goes out that could end over the budget: a reply may only be as long as what's left pays for,
  the last request that fits is for the answer in a read-only job, and one that doesn't fit isn't sent.
- **`escalate`** (`--escalate`): when the job ends `failed_checks` or `gave_up`, ork starts the same
  order again from the same base, on the role's `escalate_to`, up to `defaults.max_escalations` times
  (default 1). Never on `error` (infrastructure). The next job's context says how the attempt
  ended and what it asked; its budget is its role's `max_cost`. `ork run` in the foreground, and
  `ork wait` and `ork status` on the first job's id, follow the ladder to the last rung and end
  with its result, with `data.escalated`: the ids it climbed through. With a `routing.pool` (v0.4),
  a role with no `escalate_to` climbs to the cheapest role in the pool that is up and stronger by
  the Intelligence Index (`ork models`), so a local model's cloud twin, as strong as it, is
  skipped; the `escalated` reason adds `stronger: 25 → 43`. A role with no strength (a local one
  without `benchmark`) climbs only by `escalate_to`; when nothing stronger is up, it stays put with
  a `no_climb` warning.
- **`ask`** (v0.6; default true): a write order's grunt gets an `ask` tool, for a question it
  can't answer from the repo and the order (not for permission). It ends the run: the job is
  `waiting` (exit 3), the question in the report's `open_questions`, an `asked` event, its work
  so far committed on its branch. `ork answer JOB "…"` starts its worker again and the same
  conversation goes on from the transcript: the answer is the `ask` call's result, and the turns,
  tokens and cost count on from the first run (`max_turns` covers both; the report adds them
  up). `--scope GLOB` (repeatable) also adds each glob to what the job may write from here on,
  so a resumed grunt is not refused for a file it wanted before it asked; a plan's order gets
  them too. A secret file stays refused whatever the scope says. `"ask": false` leaves the tool
  out, for an order nobody will be there to answer. A read-only order never has it.
- **`role`** (`--role`): the role that runs it, a name in the config's `roles`, or `auto`. Left
  out (or `auto`), with a `routing.pool` in the config, ork picks it (Routing, below); with no
  pool, it's the only role there is, or `grunt` when there are several (Config, below). An unknown role is a problem with the
  order. `ork models` lists the roles. Their names are yours: `ork init` calls one after its model; goblin (small,
  fast), grunt (the big local model) and mercenary (a paid cloud model) are the ones in our examples. The job's `state.json` records the role and the model and server it resolved to, and the
  report says `role`.
- **Several roles** (`--role A --role B`, flags only): the same order on each, side by side, to
  compare them. One job per role on one base (a snapshot is taken once), all in the background
  (`--detach` is implied): a `start` for each, then one `result`, status `queued`, with
  `data.jobs` (their states) and `data.group` (the first job's id, in each one's `group`). Wait
  for them with `ork wait A B`, apply the best, discard the rest. With `--wait` (and `--timeout S`),
  `ork run` waits for them itself and ends with `ork wait`'s result (one `result` line, the
  `start`s before it). Siblings give no `scope_overlap` warning about each other, and on the
  scoreboard one discarded after a sibling was applied isn't counted as rejected. A role given
  twice, or one not in `roles`, is a problem with the order.
- **`kind`** (`--kind`): what kind of work it is, for the scoreboard (v0.2): `test`, `fix`, `feature`,
  `refactor`, `docs`, `chore` or `investigate` (a read-only order's default). Never sent to the model.
- The limits are optional; the config's defaults fill them in.
- Every check must pass the command allow-list. A repo's `ork.json` that lists `allow_commands`
  sets it (replacing the user file's). Otherwise it's the user file's plus the commands the repo's
  build files imply (`config::detect_commands`: a Node repo's test, lint and
  typecheck scripts with its package manager, `cargo test`, `go test`, `dotnet test`, `pytest`),
  from the root and each folder directly below it. One of pnpm's or yarn's from a folder has it in it, since checks run in the root (v1.0):
  `pnpm --dir web test`, `yarn --cwd web test`.
  `ORK_CONFIG` is exact: nothing is added. `ork doctor` shows which commands came from the repo.
- A check whose program isn't on PATH (looked up the way the run will, with `PATHEXT` on Windows)
  is a problem with the order: refused before any job or model request. So is one whose project isn't in the repo's root, where checks run
  (v0.9.7): `cargo test` with the only `Cargo.toml` in `server/` needs `--manifest-path server/Cargo.toml`; `npm` takes `--prefix`,
  `pnpm` `--dir`, `yarn` `--cwd`, `go` `-C`.
- **`covers`** (v1.0, `--covers FILE`): the files that the order's tests are for. A test that passes says little by itself, so once the checks pass, ork puts small mistakes into
  those files, one at a time, and runs the order's tests: `<=` for `<`, `&&` for `||`, `true` for `false`, a number that's one off, another word.
  - Each should make a test fail. When some don't, the model hears which, once, and gets up to eight turns more to add to its tests; then only those are tried again. What's still not noticed is in the report. It never
    fails a job: some mistakes make no difference that a test could see. If the work no longer passes after that second go, the job keeps what had passed.
  - At most 12 in a file and 24 in an order, the same every time, and no more than four minutes of them: where each needs a build, as in Rust, that's a few. The run before them, without a mistake, comes on top (in a new folder, a whole
    build). One that doesn't build counts as neither. The order needs a check that runs tests; its linters and type checks aren't asked.
  - They're only ever in a throwaway worktree of the job's own commit (`.ork/baseline/`), never in the job's.
  - Rust, TypeScript, JavaScript, Python, Go, Java, Kotlin, C#, C, C++, Swift, Dart, PHP, Ruby, Scala, Elixir. In a file of any other kind there's nothing to try.
- **`mode: readonly`** removes every writing tool. Use it for investigations ("find every place
  that…"): the answer comes back in the summary.
- **`draft`** (v0.7): a read-only order whose answer is a plan, set by `ork plan draft`.

## The report

Aim for under ~400 tokens: this is what the chief reads instead of the work.

```json
{
  "job": "k7f2",
  "status": "passed",
  "summary": "≤ 5 lines from the grunt",
  "files_changed": [{ "path": "src/Orders/OrderQuery.cs", "added": 42, "removed": 3 }],
  "checks": [{ "cmd": "dotnet test tests/Orders", "exit": 0, "tail": "Passed: 18" }],
  "repairs_used": 1,
  "turns": 11,
  "duration_s": 402.5,
  "tool_calls": 23,
  "failed_tool_calls": 2,
  "tokens": { "in": 61234, "out": 4810 },
  "model": "qwen-27b",
  "branch": "ork/k7f2",
  "open_questions": []
}
```

- `checks_pass` (left out when false): the job ran into a limit (turns, minutes, tokens, cost) or went
  round in circles, had changed files, and its checks, run once on what it left, all pass. It's still
  `gave_up`: whether it's finished is yours to say. `checks` has that run either way.
- `duration_s`: wall time from the job's start to its report. `tool_calls` and `failed_tool_calls`
  count the grunt's tool calls (`finish` isn't one).
- `files_read` (read-only orders only, left out when empty): the files the grunt read, each once,
  so the chief can judge how far it looked.
- `failing_before` (left out when empty): when the checks failed, the failing one is run once more
  on the base commit, in a throwaway worktree, after what the order builds before it (`npm run build`);
  it's listed here if it fails there too, so the grunt didn't break it. A warning event (`already_failing`) says the same.
- `verification` (left out when none ran): a verifier's verdict on the job (`ork verify`, or a
  plan's `verify`): `verdict` (`held_up`, `found`, `none`), `job` (the verifier's), `check` and
  `detail` (the check its test failed, and its tail), `files` (its test).
- `review` (left out when none ran): what a reviewer made of the job (`ork review`): `job` (the
  reviewer's), `findings` (each: `path`, `line`, `what`, `case`; left out when it found nothing),
  `no_answer` (why there is no answer, when it gave none).
- `failing_alike` (left out when false): the failing check fails on the base commit the same way
  (the exit code and the last 10 lines, words with digits set aside), though the job changed
  files: its change made no difference to it, so it's the environment or the check. Such a job
  doesn't climb (`escalate`); an `escalation_skipped` warning says why.
- `refused_writes` (left out when empty): the files the job tried to change outside its
  `write_scope`, each once, in the order first tried. The write was refused and the job was told
  to say so instead of trying again. `ork status JOB` and `ork plan status ID` show them too.
  So are the files that a check's compile errors are in, when the order may write none of them (v0.9.8): the job is told once, and
  when that's still so at its next `finish` it ends as `failed_checks`, repairs left or not, and its `reason` names them. Only
  errors of a compiler or type checker count (rustc, tsc, go, gcc, clang, javac, Maven, mypy), not failing tests, and only when all of
  them are known. A plan offers `ork plan retry PLAN ORDER --scope FILE --keep`.
- `outside_scope` (v1.0, left out when empty): the files of its change that its `write_scope` doesn't name. The scope binds the model's
  tools; a command it runs, or a check, may make or change others (a coverage file, a lock file). They're in the
  commit, since a check may have passed because of them: look at them before you apply. For a plan, `ork plan wait` says them at
  the end (`data.outside_scope`: per order).
- `covers` (v1.0, only when the order has `covers`): `tried`, `noticed`, and `unnoticed`, one line each: `src/tags.ts:12: `<=` instead of `<` in …`.
  `ork run`, `ork status JOB` and, for all its orders together, `ork plan wait` say it too (`data.covers`, with `unnoticed` per order).
- `summary_unbacked` (left out when empty): the plain files in the order's `write_scope` that
  the summary names, by whole path or by file name alone, but that did not change (`src/x/mod.rs` doesn't name another
  `mod.rs`). Write orders only; it changes no status or exit code. `ork run` and `ork status JOB` print one line per
  entry: `the summary names {entry}, which didn't change`.
- A read-only job's worktree and branch are removed when it ends: `ork apply` and `ork diff`
  refuse it (it changed nothing), and the TUI shows it as answered, not waiting on you.

## Plans

A plan is an order file's shape plus `id` and `needs` per order, and checks for the whole plan:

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
- `assumed` (v0.9.5): what the drafter settled itself, a line each, for people.
- `notes`: what the draft was asked for, for people: the goal, and after an empty line the notes
  from `--from` (or the context, for a plain draft). Written by `ork plan draft`, over whatever the
  model wrote there; no order gets it. Optional.
- `checks`: run on the plan's branch after each merge. Optional (then only each order's own).
- `base`: `head` (default) or `worktree` (a snapshot of your uncommitted work, as an order's
  `base`). Not a job id.
- `verify`: `true`, or `{ "role": NAME }`: a verifier after every order passes. An order's own
  `verify` (the same values, or `false`) wins.
- `review`: `true`, or `{ "role": NAME }`: a review after every order merges. An order's own
  `review` (the same values, or `false`) wins. A review may also carry `prove`: `{ "prove": false }`
  leaves proving its findings out (on by default); `prove` in a `verify` is a problem.
- `auto_retries`: 0 (the default) to 2: how many times each order may run again by itself after its merge
  broke something ("Recovery", below). `ork plan run --auto-retries N` sets it for one run.
- `max_parallel` (v0.9.7): at most so many orders at once, from 1 up. Left out: no limit of the plan's own. An order counts while its own
  job runs, not while it's reviewed or waits for an answer. A drafter sets it when the notes say how many.
- `orders`: at least one. Each is an order (docs/cli.md) plus:
  - `id`: `[a-z0-9-]{1,32}`, unique in the plan;
  - `needs`: ids of orders that must be **merged** first.

  `base` isn't allowed in a plan's order: the scheduler sets it. `mode: readonly` isn't either: a
  plan changes code; send investigations with `ork_ask` or `ork run --readonly`.

**Said once (v0.9).** A plan file may be JSON or TOML (`.toml`, or on stdin anything that doesn't
start with `{`), and it may have two keys of its own: `context`, put before every order's own, and
`defaults`, values for the fields an order leaves out (`role`, `kind`, `paths`, `checks`,
`max_turns`, `max_repairs`, `max_minutes`, `max_total_tokens`, `max_cost`, `escalate`, `ask`, `verify`,
`review`).
An order's own field wins, `"escalate": false` too; its own `paths` or `checks` replace the
default's, they aren't added to it. `plan.json` in the plan's folder holds the plan as it runs, with
those folded in; `file.json` holds the file as you gave it, so `ork plan add` gives a new order the
same shared context and defaults, once.

```toml
name = "orders-pagination"
checks = ["cargo test -- orders::"]
context = '''
Page numbers start at 1. Use the existing Page<T>.
'''
[defaults]
kind = "feature"
max_cost = 0.3

[[orders]]
id = "query"
goal = "Add page and page_size to OrderQuery"
write_scope = ["src/orders/query.rs"]
checks = ["cargo test -- orders::query"]
```

**One order for many files (v1.0).** `each` lists them, and the plan gets one order for each: tests for twelve modules, one change in thirty places.

```toml
[[orders]]
id = "tests"
kind = "test"
each = [
  "web/src/lib/tags.ts",
  { file = "web/src/map/index.ts", name = "map", context = "Its export `zoom` is deprecated: leave it out." },
]
goal = "Write web/tests/{each.name}.test.ts for {each.file}: every function it exports, edge cases included."
paths = ["{each.file}", "web/tests/dates.test.ts"]
write_scope = ["web/tests/{each.name}.test.ts"]
checks = ["pnpm --dir web exec vitest run tests/{each.name}.test.ts"]
```

- `{each.file}` is the file as it's listed, `{each.name}` its name without the extension, or the `name` that's given with it, `{each.dir}` its folder. They're filled in everywhere in the order, also in what comes from
  the plan's `context` and `defaults`. The goal has to have one of them. A plain `{name}` stays as it is.
- An entry's own `context` goes after the order's. The files needn't exist yet; `paths` have to, as always.
- From there on they're ordinary orders, each with its job and its merge: `tests-tags`, `tests-map`. An id is at most 32 characters, so a long one is cut, and a second of the same name gets a number.
- `needs = ["tests"]` in another order means all of them.

### Written by a model

**Drafts (v0.7).** `ork plan draft "GOAL"` has a model write the plan. It's a read-only job (kind
`investigate`, routed like any other) that starts from HEAD, as a plan does, reads the code and hands
in a plan with `finish`, in its field `answer`. ork checks it as `ork plan check` does, and refuses a field nothing reads
(`depends_on` for `needs`). Problems go back to the model, all at once, in the same conversation; the
third draft that still has some ends the job `gave_up` (exit 4).
- **Fast (v0.9.7), since someone waits for it:** the project's rules (AGENTS.md, CLAUDE.md, CONTRIBUTING.md) and the files your
  words name are in its first message (up to 30,000 bytes each and 120,000 together; no secret ones); it looks things up in at most
  16 turns; it's asked to think less, where the server takes that (`reasoning_effort`, on OpenRouter `reasoning`; a role's own
  `thinking` or `extra_body` wins); and neither `worktree.setup` nor the sandbox is prepared, since it runs no command.
- **A plan that's sent back is put right with what changes**, not written again: `answer` is then
  `{ "changes": { … } }`, with the plan's fields that change, under `orders` those that change (their `id` and the fields that change;
  one with a new `id` is added), and in `drop` the ids of orders to take out. A field that's `null` goes away.
- With `--from FILE` (`-` reads stdin), the goal is optional: the file is your notes on the pieces
  and what's decided about each. The model is told the pieces, their ids and every decision stand,
  and that its part is what can be looked up: names and signatures, line numbers, every file a change
  touches, the tests to add and what they expect, the checks. Where the code contradicts a decision,
  it keeps the decision and says so in `assumed`, with `path:line`. Empty notes are an error.
  Who does the work, what it may cost and who reviews it go into the plan's `defaults` when the notes say so;
  a draft that leaves out a role they name is reminded once.
  The file's `notes` keeps what the draft was asked for: the goal, and after an empty line the notes
  (or the context, for a plain draft), so whoever takes the plan over sees what was decided.
- **What it settled itself is in the plan's `assumed`** (v0.9.5), a line each: where the notes could be read two ways, or
  the code contradicts them. `ork plan draft` prints them (`~ assumed: …`, `data.assumed`), `ork plan show` and
  `ork plan report` too, and nothing waits for them. `open_questions` is for what it couldn't choose: those keep
  `--run` from starting. (Before, both were questions: 18 of 20 good drafts had some.)
- **A second model reads it** (v0.9), once it validates and when the pool has another model: names and
  lines that aren't so, files missing from a scope, orders that contradict each other or are too much
  for one go, checks that prove nothing. What it finds goes back to the drafter once, which fixes what's
  right and says what it left. If no valid plan comes after that, the one from before is kept and
  `open_questions` says so. `data.checked` (in the report, `draft.checked`) has `job`, `model`,
  `findings[]` (`order`, `what`, `fix`), or `unchecked`: why nobody read it.
  **Several read it side by side** (v0.9.7): as many jobs as that model's server has room for (a cloud one without `max_concurrent`:
  up to 8, and no more than `max_cost` is enough for, at 2 cents each). One looks at how the orders fit together, the others at an order or a few each. They
  share the `max_cost`, each has 4 minutes, half of them for its answer, and `data.checked` has all of their `jobs` and, in `missed`, the parts that
  one of them didn't get to the end of, and why. With room for one, it reads the whole plan, in 5. `--no-check` leaves it out; `--check-role NAME` says who reads it,
  else ork picks another model from the pool.
- It runs here, like `ork run`, or with `--detach` in the background: the job's id at once, then
  `ork wait JOB`, whose report says where the plan is.
- The plan is written to `.ork/drafts/JOB.toml`, valid or not, and with `--out` to that file too
  (JSON when it ends in `.json`). A draft that isn't a plan file is kept as it came, at
  `.ork/drafts/JOB.json`.
- `result.data`: `job`, `file`, `plan`, `notes` (which orders won't run side by side, and how wide
  the plan is), `problems`
  (empty when it's valid). The job's report has `draft`: `file` and `problems`.
  `left_out`, in both (v0.9.7): the roles the notes name that the plan has in no field (`role`, `review.role`,
  `verify.role`), though the drafter was reminded once. ork says so in a line for each.
- It never starts the plan. A plan that validates has sound ids, commands and paths; whether the
  split and the tests are right is for whoever reads it. Then `ork plan run FILE`. `--run` is the
  exception: when the draft passed, was checked by a second model (its findings sent back to the
  drafter), and has no open questions, it starts at once, in the background, and `data.started` is
  the plan's id. Otherwise it says what's in the way (the questions,
  that nobody checked it, or a role the notes name that the plan has in no field (v0.9.7)) and what to do: read it, edit it, `ork plan run FILE`. Nothing lands
  before `ork plan apply` either way.
- `--revise DRAFT "what to change"` (or `--from FILE`, or both) goes on in the drafter's own conversation, with the plan file
  as it is now, your edits included. `DRAFT` is a draft's job id, or its file under `.ork/drafts`.
  The draft's job must have ended and still have its transcript, else an error says so. The new job
  is a draft order with the old one's context, the old one's role unless `--role` is given, and a
  fresh budget; its goal is what to change. It takes no `--from`, `--context` or `--path`, and the goal argument is what
  to change. The new draft is a file of its own (`.ork/drafts/<new job>.toml`); the old one stays
  as it was, and the new one's `notes` get the change on a line of its own at the end
  (`Then: <the text>`). The new job's transcript starts with the messages it took over, so it can
  be revised again.

### Checking and running it

`ork plan show FILE|ID` prints a plan as text to read before it runs: its name and checks, the
shared context once, then each order in running order with what it needs, its role and kind, what
it may change, what it reads, its checks when they aren't the default ones, its goal and its own
context. `--json` gives the resolved plan in `data.plan`.

`ork plan check PLAN.json` finds every problem at once (an order's own problems prefixed with its
id, a duplicate or malformed id, a `needs` naming no order, a cycle, a plan check the allow-list
refuses or that isn't on PATH, a role that doesn't exist), or prints the orders in the order of
their needs, each with what it needs and the orders it may overlap (write scopes that may overlap
never run side by side). A file in `paths` that isn't there yet is fine when an order it needs,
directly or through others, may write it. It ends with how wide the plan is, `at most 3 side by
side` (`result.data.width`): the most orders that would run at once if every job took the same time.
When orders have a `max_cost`, it also says the most those can spend, recoveries and verifiers included.

**A plan and your key (v0.9.5).** `ork plan check`, `draft` and `run` ask OpenRouter what the key has left: the first two say it, and
all three warn (`low_budget`) when it's less than the plan's jobs usually cost (each known role's typical job, `ork models`), not when
it's less than their `max_cost` allows, which it nearly always is. A provider that refuses for lack of money (402, or 403 for a key at
its limit) ends the job as `error` with `no money left on this key`.

`ork plan run PLAN.json` checks the plan the same way, then runs it. It waits, like `ork run`, or
with `--detach` it starts the plan's own process (`ork __plan ID`) and returns at once:
- **The plan's branch**, `ork/p-<id>`, starts from the plan's base. Each order starts as a
  background job (as `ork run --detach`, routed when it names no role) once everything it `needs`
  is merged, from the branch's tip then. Orders whose write scopes may overlap never run side by
  side; the servers' queue decides when each job really runs.
- **The merge queue.** A passed job is merged into the branch as one commit (`<order id>: <goal>`),
  one at a time, in a worktree of the plan's own (`.ork/plans/<id>/merge`); then the plan's
  `checks` run there, in the sandbox when the repo has one. A conflict, or a plan check that fails,
  undoes that merge. First the check that failed runs again on the same commit (v0.9.5): when it passes then, the
  merge stands, with a `flaky_check` warning and the check's name in the plan's `flaky`. If it fails again, it runs
  once more on the branch without the change: if it fails there the same way, the order isn't why.
- **The plan's checks, before any merge.** They also run once on the branch as the plan starts, while
  the first orders work. One that fails there makes the plan wait at once (reason `environment: …`;
  the check and its tail are the last of `data.plan.start_checks`): it would hold every order after its
  merge. The jobs that run go on. The exception is a check that the orders which can merge first have
  among their own `checks`: they're there to fix it, so the plan goes on with a warning
  (`plan_check_failing`). A plan isn't `done` while one of its checks fails on its branch.
- **Held orders.** A job that ends `failed_checks`, `gave_up` or `error` (after its escalation
  ladder, when the order says `escalate`), a conflict, or plan checks that break hold that order
  for you, with a `reason`: `failed_checks`, `gave_up`, `error`, `conflict`, `plan_checks`,
  `environment` (the plan check fails without this change too: the machine, or the check itself),
  `verifier`.
  Orders that don't need it go on.
- **Recovery.** With `auto_retries`, an order that would be held for `conflict`, `plan_checks` or `verifier`
  runs again by itself first: a new job, from the branch as it is now, told what broke (the
  conflicted files, the check and the end of its output, or the verifier's test), what the last
  attempt changed (its diff, up to 400 lines, without secret files) and which orders were merged since
  that one started. Its `order` events say `reason: "recover"`, and `recovered` counts it. Out of recoveries, the order is
  held as above. Never for `environment`, nor for a job that failed by itself. An order's `max_cost` is
  per job, so each recovery may spend it again.
- **After a broken merge an order may do more**, whether `auto_retries` or `ork plan retry` starts its next
  job: what it broke may be in files that weren't there when its scope was written. Its write scope
  gets the files that the plan's other orders changed since its last job started (`also_scope` in the
  state), so never more than the plan's orders may change together, and never a secret file. And it runs
  the plan's check that failed as one of its own (`also_check`), as long as the plan has that check.
- **The end.** `done` (exit 0) when every order is merged: the branch is what lands, and the merge
  worktree is removed. `waiting` (exit 3) when the rest are held or need a held order. `error`
  (exit 1) when the plan itself failed or was cancelled. The result's `data.plan` is the state.
- **How wide it ran.** When it stops, `data.plan.width` has `wall_s` (from its first job's start to its
  last one's end), `job_s` (every job's time added up: retries, escalations and verifiers too),
  `average` (`job_s / wall_s`) and `share_3` (the share of `wall_s` with three or more jobs running).
  `ork plan status`, `wait` and `run` say it in a line: `5 orders in 14.0 min · 31.2 min of work · 2.2 at
  once · 3 or more for 52%`.
- **The report.** `ork plan report ID` prints Markdown for a pull request or a log, with whether the tests notice mistakes when orders have `covers`: `## What it does` (the
  first line of each order that landed, and which ones aren't in it), `## What the
  reviews found` (each finding, with its test and its fix, or why there's none), `## Still open` (what the
  jobs that landed asked) and `## What it took` (a table by model: jobs, work, orders at the first try,
  tokens, cost; reviews, proofs and jobs that didn't land count too). `--json` has the same as `data`; over
  MCP it's `ork_result` with `report: true`.

### When it waits for you

**Your moves.** When a plan waits (exit 3), `ork plan status ID` says what's held, why (the job's
end, the conflicted files, the plan check that broke and its tail) and what you can do. An order's job may end after the plan
began to wait; `status` and `retry` see that (v0.9.7): one that didn't pass makes its order held, as when the plan goes on; for one
that passed `status` says `passed, merges when the plan goes on`.
- `ork plan retry ID ORDER`: a new job for it, from the plan's branch as it is now. `--context`
  adds to its context (what to do differently), `--role` runs it on another role, `--needs ORDER`
  makes it wait for another order (one you added, say).
- `ork plan retry ID ORDER --scope GLOB…`: its next jobs may change those files too, in addition to
  its `write_scope`. `--keep` starts the next job from the work of the last one, with the plan's branch
  merged into it, instead of from the plan's branch alone; its diff still shows the whole change. It
  needs a last job that didn't pass (`failed_checks`, `gave_up` or `error`). When that work conflicts
  with the branch, the order is held again and says so: retry without `--keep`.
- `ork plan merge ID ORDER` (v1.0; `retry --fixed` and `--same-job` before): the order as it is in its last job's folder
  (`ork plan status ID` says where), with no new job.
  - **You finished or mended it there:** ork commits what's there, runs the order's checks, and merges it when they pass. When
    they don't, it stays held and says what failed; your work is on the job's branch. Files outside the order's
    scope are taken and named; a secret file is refused before anything is committed. The scoreboard
    doesn't count such a job as the model's (`rechecked`).
  - **Its job ran out with its checks passing** (`checks_pass`): the same, with nothing of yours to commit.
  - **Its job passed and nobody touched it since** (held for `conflict`, `plan_checks` or `environment`, and what stopped it is
    mended elsewhere): merged as it is, without its own checks once more. Not while a verifier's test fails on it.
- `ork plan retry ID [ORDER] --plan-check "CMD"` (`merge` takes it too): the plan's checks from now on, instead of the ones it
  has. They run on the branch before the next merges, as at the start.
- `ork plan retry ID`: a plan that waits for `environment` carries on. The check runs again first; if it
  still fails as before, the plan goes on anyway, and the next merge has to make it pass.
- `ork plan drop ID ORDER`: drops it and the orders that need it, all the way down. A plan whose
  other orders are merged is then `done`.
- `ork plan add ID ORDER.json`: a new order (an order with its `id` and `needs`, as in a plan),
  checked with the rest: typically a fix that a retry then `--needs`.
- `ork plan fix ID 1 3 [--note "…"]`: one order fixing the findings you pick, by their number in
  `ork plan status` (their text, the goals of the orders they're about, those orders' scopes and
  checks; the note goes in as its own line). With no numbers, `--note "…"` alone is the whole goal.
  It works on a plan that's `done`: the plan goes on, and the fix is merged, checked and reviewed
  like any order, on the role its orders were given. A finding that has a fix already is refused, unless that one was dropped. ork leaves a
  finding alone that you're having fixed.
- `ork plan cancel ID`: stops the plan and its running jobs (`error`, reason `cancelled`); their
  work stays, and `ork plan resume ID` carries on.

A move is checked at once, against the plan as it will be once the moves before it are applied,
then left for the plan's process as a file in `.ork/plans/<id>/requests/`. The process applies
them at its next look (within a second), so it stays the only writer of the plan's state. A plan
that waits has no process: the move starts one. `ork plan wait ID [--timeout S]` returns when the
plan is `done` (0), waits for you (3) or failed (1); with `--timeout`, the plan as it is, marked
`timed_out` (exit 0). For people and agents who read the text, it ends with all the next move needs (v0.9.5): what
each stuck order asks or why it's held, with its commands; the findings in full; and for a `done` plan the commands
that print its diff in parts (`data.diff_parts` says how many, `data.next` is the next command). A plan whose process is gone (its heartbeat stopped) is an error that says
`ork plan resume ID`; `ork plan status` says so too.

`ork plan wait ID --change [--since CURSOR]` returns as soon as something happened that whoever waits
may act on: an order merged, is held or asks, a review is in, or the plan ended (then with its own exit
code). `data.changes` has everything since the cursor: `kind` (`merged`, `held`, `asks`, `review`),
`order`, `job` and `detail` (why it's held, how many findings). `data.cursor` goes into the next wait's
`--since`, so nothing between two waits is missed; without one, the changes since the plan started.
Also `data.merged` and `data.orders` (how many of how many) and `data.next`, the next command.

### Landing it

**Landing it.** `ork plan apply ID` lands a `done` plan's branch on your branch the way `ork
apply` lands a job: a merge (`ork plan <id>: <name>`), one commit with `--squash`, or uncommitted
changes with `--patch` (always, for a plan whose `base` is `worktree`), with the same checks on
your checkout (nothing staged, none of your uncommitted files among its). When its branch
conflicts with yours, nothing changes: `git merge ork/p-<id>` by hand, settle the conflicts,
commit, then apply again to close the plan. A plan that waits, or was cancelled, applies what's
merged only with `--force`. Then the plan is `applied`, the job whose work each order merged is
`applied` and the other attempts `discarded`, and every worktree and branch goes (the merge
worktree's links first). A folder that can't be removed, because a program sits in it on Windows,
is a `worktree_left` warning that names it (a branch: `branch_left`): what landed stays landed,
and the same goes for `ork apply` and `ork discard`. `ork plan discard ID` stops a running plan,
then discards its jobs and removes its branch and worktrees. `ork plan list` shows every plan,
newest first: id, status (`stopped` when its process is gone), orders merged out of all, cost,
name.

A plan's status: `running`, `waiting`, `done`, `error`, `applied`, `discarded`. An order's:
`pending` (what it needs isn't merged), `ready` (waiting for an order whose scope may overlap),
`running`, `verifying`, `merging`, `merged`, `held`, `waiting` (its grunt asked: `detail` has the question;
`ork answer JOB` lets it go on, and the plan with it), `dropped`. A waiting order's write scope
stays taken: no other order writes there meanwhile. `ork answer JOB --scope GLOB` widens it.
While the scheduler builds the shared build cache, the state carries
`preparing: "the shared build cache"`; `ork plan status ID` prints `preparing the shared build
cache` for a running plan while it is set (and `ork status` shows it on the plan's line). A plan
whose process is gone does not show it.

## Giving a server back

**`ork drain SERVER`: give a server back (v0.9.5).** For whoever wants their graphics card, now. The server is named
as in the config; the switch is a file in ork's state folder, by the server's address, so it holds for every repo of this machine
and after a restart, until `ork drain SERVER --off`.

- **Nothing new starts there.** Routing skips it (`drained` in `ork route`). A command that names a role on it is refused,
  with the two ways out. A job that hasn't begun goes to another role from `routing.pool` by itself, within its `max_cost`, also
  while it stands in line: a plan's order, its review, a proof, a fix. A `drained` event says so. With nothing else in the pool it
  ends as `error`, reason `drained: …`, and a plan holds the order.
- **What runs there finishes**, or with `--now` moves, all at the same time: `ork move` for each, in every repo that ork ran in on this machine
  (but none whose `.ork/` came with a commit), each under its repo's own config. A job that
  was started with another config than it would go on with (`ORK_CONFIG`) stays, and is named: its sandbox could differ. `data`: `server`, `drained`, `moved` (`from`, `to`, `role`), `stayed` (`job`, `why`).
- `ork status`, `ork doctor` and `ork models` name a drained server, and don't send it anything.
- ork doesn't unload the model from the card: that's up to the server (llama-swap and Ollama do it after a while).

**`ork move JOB [--role NAME]` (v0.9.5)** stops a job and goes on with another model **from its work**. The next job is told what the
last one changed. The old one ends as `error`, reason `moved`: it isn't on the scoreboard, and it's no climb. The two are linked as a
climb is (`escalated_to`), so `ork wait`, `ork status` and a running plan follow by themselves. A job that ended by itself in the
meantime stays as it is.

## Notifications

**Notifications (v0.7).** One message when a plan that runs in the background waits for you, is done or
stops with an error, and when a background job that isn't a plan's ends or asks. What runs in the
foreground sends none, nor does what you cancel. `notify` goes in the user file only: a repo's `ork.json` can't set it, so a
cloned repo can't choose where your messages go. `url` is the ntfy-style endpoint, `key_env` (optional)
names the variable holding the bearer token, and `on` lists which kinds to send (`waiting`, `done`,
`error`); `on` defaults to all three. Sends go only to `https`, or to `http` on a private or local
address (loopback, private or link-local IPs, `localhost`, `.local`/`.lan`/`.home`/`.internal`); a
plain `http` to a public host is a config error. No redirects are followed (the token would go with
them), and a send waits at most 5 s. A failed send is a warning (`notify_failed`), never the plan's
or the job's failure. The `notify` event carries only `on` and `ok` — never the URL or the token.
A message contains only the plan's or job's name and id, counts and order ids (e.g.
`p-243j · held: store · 3 of 4 merged · 14 min`) — never a goal, a path, code or output.

## The dashboard and the war room

`ork tui` takes no `--json` (it refuses it, as `ork serve` does): it's for people, and needs a terminal
(stdin and stdout). `ork` alone opens it too. It reads the same job files as `ork jobs` and
`ork status`, and its actions run the same commands as typed:

- keys: `d` diff, `l` logs, `a`/`s` apply or squash, `x` discard (on a job still going: cancel and
  discard), `c` cancel (changes ask y/n first). A job from your working tree has no squash: it
  lands as uncommitted changes;
- jobs waiting for a slot show as `QUEUED` (`◌ n QUEUED` in the header) with `WAITING for a slot
  on SERVER · n ahead`; a job's clock runs from when it started, not while it waited;
- a plan (v0.6) has a row of its own above its jobs: its status (`PLAN` while it runs, `WAITS` when
  it waits for you, `DONE`), orders merged out of all, its id and name. Its jobs come right under
  it, in the plan's order, each with its order's id, and `merged`, `held: REASON` (in red),
  `asks` or `verifying` when that's how the order stands; a verifier's job says `verifier`;
- `≈ 4.2M saved` in the header: the tokens of work the applied jobs did instead of you, the
  chief (`ork stats` has the estimate in full, against your own tokens on them);
- `/` opens a command line with suggestions: `/apply [job]`, `/squash`, `/discard`, `/cancel`, `/diff`,
  `/logs` (a job id or the start of one, else the selected job), `/stats` (the scoreboard),
  `/plan ID` (only that plan's jobs, and its orders and events in the pager; `/plan` alone: every
  job), `/skill`, `/doctor`, `/models`, `/guide`,
  `/theme [dark|light]`, `/help`, `/quit`. Tab completes; Enter runs the highlighted one;
- the first time, when no agent has the skill, it asks which agents you use and runs
  `ork skill install` for the ones you pick (`/skill` asks again).

**`ork serve`: the war room (v0.8).** A web page with what `ork tui` shows, for a browser: what needs you,
the jobs, a plan as a graph, the models' live speed, tokens and cost. Its buttons run the same commands
as typed: `answer`, `apply` (merge, squash or patch), `discard`, `cancel`, and a plan's `retry`, `drop`,
`apply`, `discard` and `cancel`. It starts no new work and takes no command to run (no `add`, no
`--plan-check`).

- It has plain words of its own for what the commands say: a plan's pieces (its orders) are waiting, working,
  checking, done (`merged`), stuck (`held`) or need you (`waiting`).
- It serves the repo you start it in, until Ctrl+C. Jobs and plans don't need it: it can stop and start
  while they run.
- It listens on 127.0.0.1 only. **From your phone:** run `ork serve --phone`, run the `tailscale serve`
  command it names, and scan the code it prints. It needs Tailscale on both, with MagicDNS on.
- **The link is a key**: whoever has it can put a job's work on your branch. It's new at every start, so
  an old link says so and shows nothing. The page keeps it for its tab only and takes it out of the
  address bar.
- What it serves, and who gets in: docs/plan-v0.8.md.

## Config: ork.json

The user file (`%APPDATA%\orkestr8r\ork.json` on Windows, else `$XDG_CONFIG_HOME/orkestr8r/ork.json`
or `~/.config/orkestr8r/ork.json`), then the repo's `ork.json`, each key overriding the one before
(`ORK_CONFIG` replaces both). `ork init` writes one; every key is optional, but it takes one role with its server.

**Which role an order gets that names none:** one of `routing.pool` (Routing, below). Without a pool, the only role there is, or
the one called `grunt` when there are several (v1.0: until then `grunt` had to exist). What your user file says goes first: a role that only
a repo's `ork.json` has gets no order that doesn't name it. Several roles with no pool and no `grunt` are a problem, and ork says so.

In a job's folder (`.ork/worktrees/ID`, where you finish one by hand) or a plan's (`.ork/plans/ID/merge`), the `ork.json` of the repo itself counts, not
that folder's: the job could have written it.

```json
{
  "servers": {
    "box": { "url": "http://gpu-box:9876/v1", "key_env": "LLAMA_API_KEY" },
    "router": { "url": "https://openrouter.ai/api/v1", "key_env": "OPENROUTER_API_KEY" }
  },
  "roles": {
    "grunt": { "server": "box", "model": "qwen3-coder", "context_tokens": 65536, "thinking": false,
               "benchmark": "qwen/qwen3-coder" },
    "mercenary": { "server": "router", "model": "z-ai/glm-5.3" }
  },
  "routing": { "pool": ["grunt", "mercenary"] },
  "allow_commands": ["npm run test", "npm run lint"],
  "defaults": { "max_turns": 40, "max_repairs": 2, "max_minutes": 20, "max_total_tokens": 400000 }
}
```

- `servers.<name>`: `url` (OpenAI-compatible, ending in `/v1`); `key_env`, the variable holding the
  API key (only from the user file: a repo can't send your key elsewhere; without one, or when it isn't set, the key
  that `ork key set` keeps for the address); `max_concurrent`, how
  many jobs it runs at once (llama.cpp's `--parallel N`). The rest wait their turn, first come first
  served, as `queued`. Left out: 1 for a local server (one GPU), no limit for a cloud one. The queue
  is shared by every repo on the machine (it lives in the state dir: `ORK_STATE_DIR`, else
  `%LOCALAPPDATA%\orkestr8r` on Windows, `$XDG_STATE_HOME/orkestr8r` or `~/.local/state/orkestr8r`),
  so set it in your user file. On llama-swap, jobs on different models swap the loaded model on
  every request: keep it at 1 there unless the models share a group.
- `roles.<name>`: `server`, `model`; `context_tokens` (32768), `temperature` (0.2),
  `max_output_tokens` (one reply at most, thinking included: an eighth of `context_tokens`, from
  8192 to 32768).
  - `context_tokens` is also the window the role's files are cut to: `ork ask` and a job's first
    message show at most 48,000 chars (40,000 for a job's `paths`) and 400 lines a file at 32768,
    and both grow in proportion above it. `ork init` asks the server for the model's window and
    writes it (capped at 131,072); left out, a role runs with 32,768, whatever its model has.
  - `thinking`: `true`/`false` turns a reasoning model's thinking on or off; left out, the server's
    default. OpenRouter gets `reasoning: {enabled: true}` / `{effort: "none"}` (models whose
    reasoning is mandatory reject `none`); llama.cpp, llama-swap, vLLM and SGLang get
    `chat_template_kwargs: {enable_thinking}`.
  - `max_cost`: a default dollar budget for this role's jobs, for paid roles; the order's
    `max_cost` wins over it. A repo's `ork.json` may set less than your user file, not more or none
    (`max_cost_ignored`).
  - A repo's `ork.json` may put a role of yours on another model or server, a server of yours at another address, or have a failed job
    climb elsewhere. `ork run`, `ork ask` and `ork plan run` say so with a `role_changed` warning when they use it, and `ork doctor`
    always (v0.9.10): your key may pay for that model, and whatever answers there sees the code and makes the tool calls.
  - `escalate_to`: the role a failed job of this role climbs to when the order sets `escalate`.
  - `benchmark`: the OpenRouter model id whose scores stand for this role, for a local model
    (`"qwen/qwen4-35b-a3b"` for a local Qwen4 35B). A role on OpenRouter uses its own `model`.
  - `extra_body`: an object merged into every request last, for what a server spells its own way
    (not `model`, `messages`, `tools`, `tool_choice` or `stream`). Only your own file (or `ORK_CONFIG`) sets
    it: it's sent with your API key, so a repo's `ork.json` can't (it's dropped with a warning).
- `allow_commands`: what checks and the grunt may run (see The order). `ork init --allow CMD`
  (repeat for more) adds commands to the repo's `ork.json`, keeping the rest of the file; a file
  with no `allow_commands` yet starts from the commands the build files imply. When the repo's
  file lists none, those commands are guessed from the root and each folder directly below it
  (except folders starting with `.` and `node_modules`, `target`, `dist`, `build` and `vendor`).

**Routing** (`routing.pool`, v0.4). An order with no role, or `role: auto` (`--role auto`, or an
`ork_delegate` without `role`), goes to a role from the pool, by a fixed rule:
1. Of the pool's roles, those that are **up**: a cloud role when there's a key for it (never
   probed); a local one when its server answers `GET /models` within 2 s and lists the model.
2. Of those, the ones that are **free**: a server with no limit always is; one with a limit when a
   slot is free and no job waits for it.
3. The **cheapest** of those: a local server's roles cost nothing, a cloud role a typical job at
   its OpenRouter price (Strength and price, below); ties go to the stronger model, then to the
   pool's order. So the local model takes the order when it's idle, and the cheapest cloud role
   when it's busy or off.
4. Your record overrides the price: a role with `routing.min_jobs` (10) or more finished jobs of the
   order's `kind` and a pass rate under `routing.min_pass_rate` (0.5) is skipped for that kind
   (`record: 3/12 passed on test`), unless that would leave no role that is up (a
   `routing_record_ignored` warning). Only jobs ork made count: a repo whose git tracks files under
   `.ork/` is left out, since a commit could carry made-up records.
5. When every role that is up is busy, the order waits for the cheapest of them. When none is up,
   it's an error that says why for each, and no job is made.

The pick goes in a `routed` event (after `start`), the human line (`routed to twin: the cheapest
free role (~$0.02 a job); grunt busy (1 running, 0 waiting)`), the job's `state.json`
(`routed`: the reason) and `ork status`. Routing to a server with a limit writes a claim in the
state dir (`queue/v1/<server>/claims/`) that the job's worker holds until it has its slot, so two
orders routed at once don't both take the local model. `ork route [--kind KIND]` shows the pool as
routing sees it now, and the pick, without making a job; `result.data`: `pick`, `reason`,
`roles[]` (`role`, `up`, `detail`, `queue`, `price`, `strength`, `skipped`). Only your own file
sets `routing.pool` (a repo's is dropped with `routing_ignored`): it decides where your orders
go, paid roles included. A comparison (`--role A --role B`) isn't routed. `ork ask` with no `--role`
is, as an order of kind `investigate`, without a claim (it's one request); its result has
`data.role` and `data.routed`.

**Strength and price** (`ork models`). When a role is on OpenRouter or has a `benchmark`, ork
fetches OpenRouter's prices (`GET /models`) and the Artificial Analysis Intelligence Index
(`GET /benchmarks`, which needs an OpenRouter key: the first OpenRouter server's `key_env`, else
`OPENROUTER_API_KEY`). Both are cached in the state dir (`openrouter/v1/`) for a day;
`ork models --refresh` fetches them now, and a failed fetch keeps the older copy with an
`openrouter_stale` warning. A config with neither never calls OpenRouter.
- **Strength** is the index (0–100), a general score for the model as its maker serves it: a
  quantized local model isn't what was measured. Your own record (`ork stats`) is the better
  guide once there is enough of it.
- **`~/job`** is what a typical job (200k tokens in, 5k out, as most jobs read their context
  again on every turn) costs at the OpenRouter price. A local server's roles are free.
- `result.data.roles[]` adds `strength`, `price` and `benchmark` (the row it matched);
  `data.benchmarks` has `as_of`, `citation` and `fetched_at`. The citation is shown with the
  scores, as OpenRouter asks.
- `secrets`: files the grunt's tools never read, write or grep, beyond the built-in list (`.env`,
  `.env.*` but not `.env.example`/`.sample`/`.template`, `*.pem`, `*.key`, `*.p12`, `*.pfx`,
  `id_rsa`, `id_dsa`, `id_ecdsa`, `id_ed25519`, `.npmrc`, `.pypirc`, `.netrc`, `.pgpass`,
  `.git-credentials`, `*.tfvars`, ork's `keys.json`; v0.9.10: `.envrc`, `.htpasswd`, `*.tfstate`, `*.jks`, `*.keystore`, `*.ppk`, and the logins of
  aws, cargo, docker and kubectl). `deny` adds glob patterns (a pattern without `/` matches at any
  depth) and adds up over the files; `allow` makes exceptions and counts only from your own file (a
  repo's is dropped with an `allow_ignored` warning). Order `paths` and `ork ask --path` refuse them
  too. Commands and checks aren't covered: they can read anything.
- `.ork/` is ork's own folder in the repo, kept out of git. A repo that tracks files in it is refused by
  `ork run`, `ork plan run` and the rest that start work: a cloned one could keep a link there, under a
  name ork writes, to a file of yours.
- `worktree`: what a job's worktree needs beyond git's files (it has only tracked files).
  - `link`: untracked paths of your checkout, relative to the repo, inside it, not `.git` or
    `.ork`. A directory is linked (a symlink on Unix, a junction on Windows: no admin rights
    needed), so the checks use your installed `node_modules` or venv; a file is copied (`.env`,
    for the checks: the grunt's tools still refuse it). A path your checkout lacks, or the worktree
    has already (a tracked file), is skipped with `link_skipped`. Links are never committed and are
    removed before the worktree (by apply, discard and the read-only cleanup), so what they point
    to is never touched; they're recorded in `.ork/jobs/<id>/links.json`. The check on the base
    commit (`failing_before`) gets them too.
    - **What in a linked folder leads back to your code leads to the job's copy** (v0.9.8; until then a job's tests could run yours, #288):
      - `node_modules` in a workspace, with a package from a folder of the repo (`file:../lib`), or made by pnpm is a folder of the job's own,
        with a link for each entry: an installed package leads to yours, one of the project's own to the job's. The packages of a workspace get theirs with
        it. composer's `vendor` the same way, with its own copy of `autoload.php` and `composer/`. Caches in there (`.cache`, `.vite`) start empty.
      - A Python job's commands look in the job's folders first (`PYTHONPATH`): `src`, or the project's folder without one, and whatever an environment in
        use (`.venv`, an active one, the one `python` belongs to) has installed in place from your checkout.
      - Nothing gets installed into yours: `uv run` and `pnpm test` don't install first there (`UV_NO_SYNC`, `pnpm_config_verify_deps_before_run`).
      - By hand in a job's folder none of this holds: `ork recheck JOB` runs its checks as the job did.
    - When `link` is empty, ork fills it in by itself: `node_modules` beside a `package.json`, `vendor` beside a `composer.json`, and
      `.venv` or `venv` beside a `pyproject.toml`, `setup.py` or `requirements.txt`, in the root
      and each folder directly below it, when the folder is there. It is off when `ORK_CONFIG` is
      set, when `sandbox.mode` is `docker` (a container is another system), or when
      `allow_commands` or `worktree.setup` can install packages (an install in a job would empty
      the linked folder, which is yours). `ork doctor` says which folders it linked.
  - **What else a job's folder gets by itself** (v0.9.8): the files of your submodules, at the commit the job starts from (from the submodule's own repository:
    nothing is cloned; what a job changes there isn't part of its work), and copies of lock files that git doesn't track (`Cargo.lock`, `Gemfile.lock`, … of a library), never committed. The programs of a
    `.venv` or `venv` in the project come first on its commands' `PATH`, as when it's active.
  - `setup`: commands run in the worktree, in order, before the job starts (and before it waits
    for a slot), e.g. `npm ci`. Allowed by `allow_commands` and found on PATH at submit, like
    checks; each gives a `setup` event; one that fails ends the job as `error`
    (`setup: npm ci exited 1`) before any model request. Timeout: `check_timeout_seconds`.
  - `warm` (v0.7, docker mode): commands that fill the build cache every job starts on, so none
    builds from nothing, e.g. `["cargo clippy --all-targets", "cargo test --no-run"]`: the
    commands your checks run, with the same flags. From `allow_commands`, like `setup`.
    - They run once, after `setup`'s, on your HEAD in a worktree and a container of their own. What
      they leave in `CARGO_TARGET_DIR` is a read-only layer under each job's own build cache (and a
      plan's, and a base run's): a job sees it, and its writes go to its own layer. Never a job's or a
      plan's code: what a build leaves, the next job runs.
    - Built again when the image, the commands or a file at the repo's root that decides the
      dependencies changes (`*.lock`, `*-lock.json`, `Cargo.toml`, `.cargo`, `package.json`, `go.mod`,
      `go.sum`, `rust-toolchain*`), not at every commit. The first job builds it and the others wait
      (a `warm` event); the old one goes once nothing runs on it.
    - A job's files are dated newer than all of it, so a build tool rebuilds your own code and takes
      only the dependencies from it (#83).
    - If it can't be built, or the engine can't mount it (as an overlayfs volume), the job starts cold
      with a `warm_failed` warning. A failed build is tried again after an hour, or once your
      HEAD moves. A read-only job, which runs nothing, doesn't wait for one.
    - `ork doctor` shows it. It's the volume `ork-<repo>-seed-<key>-target`; taking `warm` out of the
      config removes it at the next job's start, but deleting the repo doesn't.
  - The build cache: with `CARGO_TARGET_DIR` set (an absolute path), each worktree's commands
    build in their own dir under it, `<it>/ork/<worktree>-<hash>`, removed with the worktree (the
    job records your dir in `.ork/jobs/<id>/cache`, so it's found from any shell). A
    shared one isn't safe: cargo names its outputs by paths relative to the workspace and trusts
    an output newer than the sources, so a job's check could run another worktree's build, or
    yours (#83). The check on the base commit gets its own too. A job's first build compiles the
    dependencies; `"setup": ["cargo build --tests"]` does that before the job waits for a slot.
- `sandbox` (v0.5): where the grunt's `run` commands and the checks run (the base-commit rerun
  and `ork recheck` too; ork's own git doesn't go through it, nor, natively, `worktree.setup`).
  Off by default.
  ```json
  { "sandbox": { "mode": "native", "network": false, "read": ["~/.config/mytool"], "write": ["~/.cache/mytool"] } }
  ```
  - `mode`: `off`, `native` or `docker`. Natively each command
    goes through a helper, `ork __sandbox --policy FILE -- PROGRAM ARGS…`, that restricts itself
    and then becomes the program, so everything it starts is restricted too. The policy is
    `.ork/jobs/<id>/sandbox.json`.
  - `ork init --sandbox native|docker|off [--image IMAGE]` writes it into the repo's `ork.json` (a
    rerun changes nothing); `ork doctor` shows what this machine enforces.
  - **A home folder of its own** (v0.9.8): on Linux and macOS a job's `HOME` is a new folder, removed when the job ends (in ork's state
    folder, `~/.local/state/orkestr8r/homes`). What a job may read of yours is there as a link: installed languages and their versions, downloaded packages, browsers
    for tests, what's on your `PATH`, your `sandbox.read`. What it may not (`~/.npmrc`, `~/.ssh`) isn't there at all, so tools go on without it instead of stopping.
    - **The build caches are the job's own** and start empty, since what one job leaves in a shared cache the next one runs: Go's, uv's, npm's, pnpm's, Deno's.
      Maven, Gradle and NuGet get a store of their own with yours behind it, read only (Maven from 3.9). A cache in `sandbox.write` stays yours: faster, and every job can change it.
    - **Every round of checks has another one,** where nothing of the job's has been, with the same caches. A line in `~/.npmrc` can make any test pass.
    - git commits there as `ork`, with nothing of your global config. Every JVM prints `Picked up JAVA_TOOL_OPTIONS`: Java doesn't go by `HOME`.
    - On Windows, where only writes are limited, `HOME` stays and the caches and stores move.
  - **The temp folder** (`TMPDIR`, `TEMP`, `TMP`) is a new one in the system's own, not in your checkout (v0.9.8): tests that look for a git repo above it found yours.
  - **What doesn't work in the native sandbox:** Unix sockets (below), so no Testcontainers, no Mockito 5 that isn't set up as an agent, and .NET builds with
    one process; a tool that has to open folders above the job's. `ork init` and `ork doctor --try` find out. `docker` mode has its own of all that.
  - **Linux:** Landlock for files, seccomp for the network. The commands may write the worktree,
    the job's home and temp folders, its caches and
    `/dev/null` and friends. They may read the system folders (of `/run` only what names on the internet and NixOS need: your USB disks are in
    `/run/media`); of your checkout, its `.git` and
    the folders the worktree links to (`worktree.link`), not the rest (its `.env`); each folder
    on `PATH`, and what lies beside it when that's an installed tool's, by a `lib`, `libexec`, `pkg`, `conf`, `packages` or
    `components` there (v0.9.10: `~/flutter/bin` brings `~/flutter`, `~/Dropbox/bin` only itself; never `/`, your home folder or
    a folder above it; beside one in a folder with a dot in your home,
    `~/.docker/bin`, only `lib`, `libexec` and `share`: your login is often there too); and the parts of your home folder with languages and packages in them
    (`src/sandbox/home.rs` has the list; of `~/go` only `bin` and `pkg`, of `~/.cargo` not
    `credentials.toml`, of `~/.m2` not `settings.xml`). The rest of your home folder
    (`~/.ssh`, `~/.aws`) isn't readable. Above the worktree (it's inside your checkout,
    `.ork/worktrees/<id>`), only the files tools look for in parent folders are readable where
    they are: `Cargo.toml`, `.cargo/config.toml`, `rust-toolchain.toml`, `package.json` (each of a workspace),
    `go.work`, `go.mod`, `pyproject.toml`, `setup.cfg`, `pytest.ini`, `tox.ini`, .NET's
    `Directory.*.props` and `global.json` (cargo stops when it can't read your checkout's
    `Cargo.toml`); and any file right in your checkout that the job has with the same content (v0.9.8). What your checkout's files and folders are called can be listed, not
    what's in them. Landlock's rules don't take on every
    filesystem: on a folder Docker Desktop shares from Windows (9p) everything would be refused,
    so ork checks that the job's folders can be used once the rules are on, and refuses the job
    (an `error` result) when they can't; keep the repo on a Linux filesystem, or use `docker`.
    Needs Landlock 2, Linux 5.19 or later: Landlock 1 refuses every move of a file between
    folders, and compilers move their output out of a temp folder (rustc's metadata, measured), so
    a job on an older kernel is refused, not started. Newer kernels enforce more; what this one
    can't (truncate before 6.2, device ioctl before 6.10, signal and abstract socket scoping
    before 6.12) is in the `sandbox` event's `missing` and a `sandbox_partial` warning.
  - **Nothing outlives a command** (v0.9.10): when it ends, so does whatever it started, in the background or not. ork itself isn't in the sandbox
    and works in the same folder afterwards; a process that's still there could put a link to a file of yours in its way. So a server that a test
    leaves running is gone for the next command. If something can't be ended, the job stops as `error` and its folder is left as it is.
  - **Unix sockets:** a command can't open one, network on or off (seccomp), nor any other but internet and netlink ones (v0.9.10:
    `AF_VSOCK` leads from WSL to Windows). Landlock doesn't cover
    connecting to a Unix socket on today's kernels, and the Docker socket (root on the machine),
    the SSH agent and D-Bus are Unix sockets. A stream `socketpair`, which node and Python use to
    talk to their children, works; a datagram one doesn't (it could still send to a socket by its
    path).
  - **macOS** (v0.9.7): Seatbelt, through `/usr/bin/sandbox-exec`. The commands may write what they may on Linux. **Reading is the
    other way round:** everything but what's private, since toolchains are in too many places there. Private are `/Users` and your home
    folder, `/Volumes`, the temp folders, `/Library/Keychains` and your checkout; of those, a job may read what it may on Linux (the
    toolchains' homes, the folders on `PATH`, the checkout's `.git`, the files above the worktree). What's there and what it's called can be
    seen everywhere, not what's in it. The network is on or off as a whole, localhost included; Unix sockets are out of reach either way, but for the one that
    looks up names. Of the system's services only a few can be talked to: not the keychain, not the ones that open apps or
    control them, not the clipboard. Not hidden: the variables of your other programs (SECURITY.md). A folder the job may write can't be removed or renamed by it, and one that has become a link gives no right (v0.9.8): rights go by the path there. A program that runs as root (`ps`, `sudo`) doesn't start. Apple calls `sandbox-exec`
    deprecated and has nothing in its place; when it's gone, or ork runs in a sandbox itself, the job is refused and says why.
  - **No terminal:** the commands run in their own session, so they can't open `/dev/tty` or push
    keystrokes into the shell ork runs in (seccomp refuses `TIOCSTI` and `TIOCLINUX` too). Every
    folder in the policy is resolved (links, `..`) before it's checked.
  - **Windows:** the low integrity level. The helper lowers its own token to low and then starts
    the command, so the command and everything it starts can't write anything labeled higher:
    your files, the registry under `HKCU`, other processes. ork labels the job's folders low first
    (the worktree, its temp dir, its build cache, and your `write` folders), so those stay
    writable; a junction in the worktree (`worktree.link`) doesn't pass the label on, so what it
    points to stays yours. **Writes only:** reads and the network stay open (the `sandbox`
    event's `enforced` is `partial`; `network: false` is refused, since it can't be kept),
    and sandboxed jobs aren't kept apart from each other: any low-integrity process can write in a
    sandboxed job's folders while they exist. Labeling takes the right to change a folder's
    owner, which a second drive's permissions often don't give (`D:\` gives users Modify): ork
    then grants the folder's owner (you) full control on it, inherited, and labels it. A label on
    your `write` folders stays; when the run
    ends, the job's temp dir is removed and its worktree and build cache go back to medium, so a
    finished job's work can't be changed by a low process before you look at it.
    For full isolation on Windows, `docker`.
  - **Docker** (`mode: docker`, any OS with docker or podman): each job gets a container of
    `image`, started before its first command and removed when it ends (however it ends), by
    `ork discard`, and, if ork was killed, when the repo's next job starts (a running plan's
    container, where its checks run, is kept; a resumed plan replaces the one it left). Every
    command is a `docker exec` into it (an exec costs about 0.25 s, a new container about 0.6 s),
    and its programs are the image's: your PATH isn't checked for them. It sees:
    - the job's worktree, read-write (on Linux at its own path; on Windows at `/work/repo`);
    - the repo's `.git`, **read-only**: git in the worktree finds it (on Windows through a `.git`
      file of ork's, read-only, over the worktree's, which names a Windows path), and your
      `core.autocrlf` is passed on; no `GIT_DIR` is set, so a command's own repos (a test suite's)
      stay its own;
    - the build cache (`CARGO_TARGET_DIR=/ork/target`) in a volume of the job's own, on the repo's warm
      one with `worktree.warm`;
    - each `cache` path in a named volume of the repo's, kept from one job to the next: written by
      `worktree.setup`, **read-only** to the job's commands (as your caches are natively);
    - each `worktree.link` folder, read-only, where the link is;
    - nothing else of your machine; its own `/tmp`.
    `worktree.setup` runs in a container of its own, of the same image, with the network on, on
    the same worktree and build cache. On Linux the commands run as you (your uid; rootless podman
    with `--userns=keep-id`), so what they write is yours; on Windows as root, which Docker
    Desktop's file sharing turns into you. Nothing outlives its command, as natively: when a
    command ends, everything it left running in the container is killed (a job's commands run one
    at a time), and a command that times out or is cancelled the same (killing `docker exec`
    alone wouldn't). The image needs `sh`, and `tail` to idle on. `ork doctor` says whether the
    engine answers and the image is here; `ork run` pulls a missing image before it makes the job.
    Keys: `image` (required), `engine` (`docker` or `podman`; the first on PATH), `cache` (paths
    inside). With `network: false` whatever the commands would download must be there already:
    list where it goes in `cache` and fetch it in `worktree.setup`. For Rust, `cache:
    ["/usr/local/cargo/registry", "/usr/local/rustup"]` and `setup: ["cargo fetch"]`: rustup
    installs a `rust-toolchain.toml`'s components on first use, which needs the network
    (found dogfooding).
  - `network` (true): false cuts the network for the commands: seccomp refuses every socket and
    io_uring, on every kernel, **localhost included** (a test that starts a server fails); in
    docker, `--network none` (setup keeps it).
  - `read`, `write`: more folders (`~/` is your home, `HOME` or `USERPROFILE`), from your user
    file only; a `write` entry that is `/`, a drive root, your home folder or above is dropped. Your caches
    aren't writable unless you list them: `worktree.setup`, which runs outside the sandbox, fetches
    dependencies (cargo builds with `CARGO_HOME` read-only once they're fetched, measured).
  - **`worktree.setup` runs in the native sandbox where a job goes on from a model's work** (v0.9.10: `--base JOB`, a plan's order that
    needs another): `npm ci` starts the scripts that `package.json` names, and a model may have written them. The network is on there, also with
    `network: false`. What it needs of your home folder goes into `sandbox.read` (`~/.npmrc` for a private registry). On your own
    commits, and on work you've applied, it runs as you. A job that goes on after an answer isn't set up a second time.
  - A repo's `ork.json` may turn the sandbox on, choose `mode` and set `network: false`; it can't
    turn off one your user file turns on, swap its `docker` for `native`, turn its network on, or add `read` or `write`
    (each dropped with a `sandbox_ignored` warning).
  - Each job says it: the `sandbox` event after `start` (`mode`, `enforced`: `full` or `partial`,
    `missing`, `network`), `state.sandbox` in `ork status`, and a line in the model's first
    message saying where its commands can write. A sandbox this machine can't run (Landlock off or
    too old, a mode not built yet here) is an `error` result, not a job.
- `defaults`: the limits an order doesn't set; `max_total_tokens` has no default.
  `max_concurrent_commands` (default 2) is how many of the jobs' commands (setup, the grunt's `run`
  tool, checks) run at once on this machine, over every repo, so parallel jobs don't run that many
  builds at once; set it in your user file.
  `max_escalations` (default 1) is how many times one order may climb to the next role; 0 = never.
- `chief`: the chief's own model's prices, for what delegating saved (`ork stats`) only:
  `{ "price_in": 5, "price_out": 25 }`, US dollars per million tokens.
- A key ork doesn't know is ignored, with an `unknown_key` warning naming the file and the key's
  full path (a typo like `max_cots` would otherwise mean no budget). Keys under
  `roles.<name>.extra_body` are free-form and never warned about.

## MCP tools

`ork mcp` serves the same commands as twelve MCP tools, over stdio (JSON-RPC 2.0: `initialize`,
`tools/list`, `tools/call`). An agent starts it in its project, and every tool works on that repo.
`ork init --agent claude` (or `codex`, `gemini`, `antigravity`, `opencode`) registers it as `ork`, where each
agent keeps its MCP servers:

| Agent | Where |
|---|---|
| Claude Code | `claude mcp add -s user ork -- ork mcp` when `claude` is on PATH; else the repo's `.mcp.json`, `mcpServers.ork` |
| Codex | `$CODEX_HOME/config.toml` (`~/.codex`), `[mcp_servers.ork]` |
| Gemini CLI | `~/.gemini/settings.json`, `mcpServers.ork` |
| Antigravity (app, IDE and `agy`) | `~/.gemini/config/mcp_config.json`, `mcpServers.ork`, with a `timeoutSeconds` of 20 minutes (its own limit is 3, and a review takes longer) |
| OpenCode | the repo's `opencode.json`, `mcp.ork` (`type: local`) |

Only ork's entry changes, after a backup (`<file>.ork-backup`; one inside the repo is kept out of
git with a line in `.git/info/exclude`); a file that doesn't parse is left alone, and ork prints the entry to add. It also writes a short delegation rules block between
`<!-- orkestr8r:begin -->` and `<!-- orkestr8r:end -->` in the repo's CLAUDE.md (Claude Code), GEMINI.md (Gemini CLI) or
AGENTS.md (the others), replaced in place on a rerun. It never writes through a link inside the
repo. Twelve tools, because every tool's description costs the agent
context on every turn: six for jobs (v0.3); two for plans, `ork_answer` and `ork_verify` (v0.6);
`ork_plan_draft` (v0.7) and `ork_review` (v0.9); the plan ids (`p-…`) go through the job tools.

| Tool | Arguments | Same as | Returns |
|---|---|---|---|
| `ork_delegate` | the order: `goal`, `context`, `paths`, `write_scope`, `checks`, `mode` (`write` or `readonly`), `kind`, `role` or `roles[]`, `base`, `max_cost`, `escalate`, `max_turns`, `max_minutes` | `ork run - --detach` (several roles: a comparison) | `run`'s `queued` result: `job` (or `data.jobs` and `data.group`) |
| `ork_wait` | `jobs[]` (or one plan id), `timeout_s` (default 45, at most 50; 600 for Claude Code), `any`, `until` (`end` or `change`, plans only), `since` (with `until: "change"`) | `ork wait … --timeout` (`ork plan wait [--change --since CURSOR]`) | `wait`'s result; while the jobs are still going, `data.timed_out`: call it again. With `until: "change"` on a plan: `data.changes` and `data.cursor` (pass the cursor back as `since`) |
| `ork_result` | `job` (or a plan id; leave it out for everything open), `include_diff` (default false; with a plan id all it has merged), `max_diff_lines` (default 300), `diff_part` (v0.9.5: only that part of a long diff, whole; a finished plan's result says how many in `diff_parts`), `report` (with a plan id: its report), `findings` (with a plan id: only its reviews' findings, in full: `data.findings[]` with `number`, `order`, `path`, `line`, `what`, `case`, `outcome`, `proof`) | `ork status` + `ork diff` (`ork plan status`, `ork plan report`) | the state and the report; `data.diff` when asked (cut: `data.diff_truncated` and `data.diff_lines`). With no `job`: `data.open` |
| `ork_apply` | `job` (or a plan id), `mode` (`merge`, `squash` or `patch`), `force` | `ork apply` (`ork plan apply`) | `apply`'s result |
| `ork_discard` | `jobs[]` (plan ids too) | `ork discard` (`ork plan discard`) | `discard`'s result |
| `ork_ask` | `question`, `paths[]` (the project's own files only, unlike `ork ask --path`; leave out and ork finds the code itself), `role`, `lines` (without paths, default 400) | `ork ask` | with paths: the answer; without: `data.places[]` (`path`, `from`, `to`, `why`, `text`: the exact lines, numbered) and `data.answer`; without paths it takes a minute or so: with MCP Tasks a task, without them the call runs that long |
| `ork_answer` | `job`, `answer`, `scope[]` (globs it may change too from here on) | `ork answer` | `queued`: the job goes on; `ork_wait` it again |
| `ork_verify` | `job`, `role` | `ork verify` | the verdict (`held_up`, `found`, `none`) in `data.verification`; it takes minutes: with MCP Tasks a task, without them the call runs that long |
| `ork_review` | `job` or `since`, `goal` (with `since`), `role`, `max_cost` (the reviewed order's when left out) | `ork review` | `data.review` (`findings` and `checked`, or `no_answer` when the reviewer gave no answer) and `data.checked`; it takes minutes: with MCP Tasks a task, without them the call runs that long |
| `ork_plan` | `plan`: the plan file's JSON (`name`, `checks`, `base`, `orders[]` with `id` and `needs`), or `file`: a path in the repo that has it, JSON or TOML (one outside is refused) | `ork plan run … --detach` | `running`, `data.plan` (its id: `data.plan.id`) |
| `ork_plan_draft` (v0.7) | `goal` (optional with `from` or `revise`), `from` (the decisions, as text, not a file name), `revise` (a draft's job id; `goal`, `from` or both say what to change), `context`, `paths[]`, `role`, `check_role`, `max_cost` | `ork plan draft --detach` | `queued`, `job`: `ork_wait` it; the plan is the file in its report's `draft.file`, for `ork_plan` |
| `ork_plan_act` | `plan`, `action` (`retry`, `merge`, `drop`, `add`, `fix`, `cancel`), `order`, `role`, `context`, `needs[]`, `scope[]`, `keep` (retry), `plan_checks[]` (retry, merge), `new_order` (add), `findings[]`, `note` (fix) | `ork plan retry/merge/drop/add/fix/cancel` | the command's result |

- A tool's result is the command's `result`, as `--json` prints it (without `ts`): as text, and
  the same as `structuredContent`. Shorter in two places, since the agent pays for it on every turn after: a
  plan is a brief (`id`, `name`, `status`, `reason`, `branch`, `merged`, `orders[]`, `findings[]` with one line each and
  their `outcome`, `unreviewed`) with the move to make in `data.next`; and a check that passed has no `tail`.
- A command error is a tool result with `isError: true` and the message in `error`, never a
  protocol error, which clients hide from the agent. A job that failed its checks isn't an error:
  its report says what happened.
- `ork_wait` returns within 50 s, because Codex gives a tool call 60 s by default. For
  Claude Code, which has no such limit, both the default and the most are 600 s.
- stdout carries only the protocol; messages for people go to stderr.

**MCP Tasks.** The server advertises the `io.modelcontextprotocol/tasks` extension. A client that
declares it (Claude Code does) gets a *task* for `ork_delegate` instead of a job id: the job is
submitted as usual, and the client polls `tasks/get`. `ork_plan_draft` is the same. `ork_plan` too: its task completes with
`ork plan wait`'s result when the plan is `done`, waits for you, or failed; `tasks/cancel` cancels
the plan.

- `working` while the job is queued or running; `completed` when it ends, whatever its status (even
  `failed_checks`: the agent reads the report), with `ork wait`'s result as the tool result. An
  escalated job's task follows the climb and completes with the last rung's result.
- A comparison (`roles[]`) is one task, completed when every sibling has ended.
- `tasks/cancel` runs `ork cancel` on the job(s); the task ends `cancelled`.
- No TTL: a job takes as long as it takes. A bad order is a plain error result, not a task.
- The task only watches the job: if the MCP server goes away, the job runs on, and `ork wait` (the
  CLI or a new server) still finds it.

## For agents: the skill

`skills/orkestr8r/SKILL.md` says when to delegate (the rules in docs/iteration-1.md) and to run
`ork guide` for the commands. Same shape as localdub's skill. A test checks that `ork guide`, the
skill and this file name the same commands.

The skill is compiled into `ork`, so it always matches the binary. `ork skill install AGENT…`
writes it to `<dir>/orkestr8r/SKILL.md`, for the agents named and no others:

| Agent | id | For you | With `--repo` (commit it: everyone's agent gets it) |
|---|---|---|---|
| Claude Code | `claude` | `~/.claude/skills` (`$CLAUDE_CONFIG_DIR/skills`) | `.claude/skills` |
| OpenCode | `opencode` | `~/.config/opencode/skills` (`$XDG_CONFIG_HOME/opencode/skills`) | `.opencode/skills` |
| Codex | `codex` | `~/.agents/skills` | `.agents/skills` |
| Gemini CLI | `gemini` | `~/.gemini/skills` | `.gemini/skills` |
| Antigravity | `antigravity` | `~/.agents/skills` | `.agents/skills` |
| any other | `other` | `~/.agents/skills`, the shared location | `.agents/skills` |

`~` is `%USERPROFILE%` on Windows. With `--repo`, nothing below the repo root may be a link: a cloned
`.claude/skills` that points into your home would otherwise get one of your files overwritten. Installing again updates an outdated copy (an older `ork`'s, or
an edited one) and leaves a current one alone. Without agents, a person at a terminal gets a
picker (the agents found on this machine start ticked); anywhere else it's an error that names
the ones found (their program on PATH, or their config folder). `result.data`:

- install: `{"installed": [{"agent", "path", "change": "installed" | "updated" | "unchanged"}]}`;
- list: `{"agents": [{"agent", "name", "found", "skill": "missing" | "current" | "outdated", "path"}]}`.

## The eval

`ork eval` runs a suite of tasks on several roles and judges them by checks the models never see:
the scoreboard's controlled experiment (`ork stats` counts real work, where every order differs).

```
eval/                  (the suite; --suite DIR for another)
  <task>/
    task.json          { "name", "kind", "requires": ["cargo"], "order": { … }, "verify": ["cargo test --test hidden"] }
    repo/              the fixture project
    hidden/            copied into each job's worktree after the job ended, before `verify`
  results/             one JSON file per run (git-ignored)
```

- Each task gets a throwaway git repo: `repo/` copied, one commit. The order runs on every role
  side by side (a comparison group) from that commit, with the same budget. Its config is yours
  (the user file, or `ORK_CONFIG`; nothing from the repo you're in), with exactly the task's
  `checks` and `verify` allowed.
- When every job has ended, `hidden/` goes into each finished worktree and `verify` runs there with
  the job's own runner. `verified`: every hidden check passed (no `verify`: the job passed).
- A task whose `requires` aren't on PATH is skipped, and the table says why.
- The cells: `✓ 3.1m $0.01` (verified), `✗ verify` (passed its checks, not the hidden ones), or the
  job's status. The total row: verified out of the tasks that ran, and the summed cost.
- `result.data`: `tasks[]` (`task`, `kind`, `skipped`, `cells[]`: `role`, `job`, `status`,
  `verified`, `turns`, `minutes`, `tokens_in`, `tokens_out`, `cost`), `totals[]`, `results_file`.
- The throwaway repos (and the jobs' build caches) are removed at the end, unless `--keep`. Their
  jobs never reach `ork stats`. Ctrl+C cancels the jobs still going and writes what there is.
- What it can't tell: one run per cell is noise, and a small suite ranks roughly.
