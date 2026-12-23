# ork: the guide for AI agents

orkestr8R (`ork`) runs coding work on a local or a cheaper cloud model. You, the chief, write an
order: a goal, the files it may change, and the commands that prove it's done. A "grunt" does the
work in its own git worktree; orkestr8R runs the checks itself, gives the grunt a couple of tries to fix failures, and
reports back. Nothing reaches your branch until you run `ork apply`.

## When to delegate

Delegate with `ork run` when the work is mechanical and checkable:
- tests for existing code
- boilerplate and CRUD
- renames and multi-file refactors that follow a pattern
- DTOs and mapping code
- docs

Ask where something is with `ork ask` (no `--path`): you get the exact lines. Read what comes back instead of whole files.

Don't delegate:
- architecture decisions
- unclear requirements
- security-sensitive code
- anything without a check command

One goal per order, an explicit scope, at least one check. Small orders pass far more often than big
ones: split a feature into orders the way you'd split it into commits.

The checks prove only what the tests test. Name the edge cases you care about in the order (and ask
for tests of them), then still read the diff: a grunt's code can pass its own tests and be wrong.
Say the repo's conventions too, e.g. "run `cargo fmt` before you call finish" when a check is
`cargo fmt --check`.

## With the MCP tools

If you have the `ork_*` tools (people register them with `ork init --agent`), use them; the order's
fields are the same as below.

1. `ork_delegate` with the order (`goal`, `write_scope`, `checks`, …; `role`, or leave it out to let
   ork pick; `roles` for a comparison).
   With MCP Tasks (Claude Code) you get a task that completes with the result when the job ends:
   keep working meanwhile. Without them you get the job id: call `ork_wait` with it (it returns
   within 50 s; call it again while `data.timed_out`).
2. Read the report in the result. `ork_result` with `include_diff` shows the changes.
3. `ork_apply`, or `ork_discard` (several ids at once: a comparison's losers).

A report whose status is `waiting`: the grunt asked a question; `ork_answer` it. Several orders
that land together: `ork_plan` (see Plans); the job tools take its id (`p-…`), and `ork_plan_act`
makes your moves on it. `ork_verify` has another model try to break a passed job. `ork_review`
has another model read a finished job's change (`job`, or `since` for your own branch) and say
what's wrong, with the exact case: opinions, not a gate. Read the diff first, then the findings,
and check each one in the code before you act on it.

`ork_ask` answers a question about files, read-only; with no paths it finds the code itself and returns the exact lines. Everything else (`ork stats`, `ork refresh`,
`ork recheck`, `ork cancel`, `ork logs`) is the CLI below.

## Which model

Name a role (`role`, `--role`) when you know which model an order needs. Otherwise leave it out
(or say `auto`): with a `routing.pool` in the config, ork picks the cheapest role there that is up
and free. That's the local model when it's idle, and the cheapest cloud role when it's busy or
off. The `routed` event and `ork status` say which and why; `ork route` shows where an order
would go now. Set `kind`: a role that keeps failing that kind of order in your jobs is skipped for
it. With `escalate`, a failed job climbs to a stronger model from the pool, past a cloud twin as
strong as the one that failed.

## An order

```
ork run --goal "Add pagination to GET /api/orders" \
  --context "Use the existing Page<T> type; page numbers start at 1" \
  --path src/Orders/OrderQuery.cs \
  --scope "src/Orders/**" --scope "tests/Orders/**" \
  --check "dotnet test tests/Orders" \
  --json
```

Or put the order in a file and run `ork run order.json --json` (flags override the file), or pipe it
to `ork run - --json`: no quoting trouble with long goals (PowerShell), and no temp file:

```json
{
  "goal": "Add pagination to GET /api/orders",
  "context": "Use the existing Page<T> type; page numbers start at 1",
  "paths": ["src/Orders/OrderQuery.cs"],
  "write_scope": ["src/Orders/**", "tests/Orders/**"],
  "checks": ["dotnet test tests/Orders"],
  "mode": "write",
  "max_turns": 40,
  "max_repairs": 2,
  "max_minutes": 20
}
```

- `goal`: one task, in plain words. Say what done looks like.
- `context`: constraints, conventions, names to use. The grunt knows only the repo and this order.
- `paths` (`--path`): files to show it up front, relative to where you are or to the repo root
  (stored relative to the root; in an order file, relative to the root). Saves it turns.
  `--scope` globs are always relative to the repo root. Secret files (`.env`, keys, `.npmrc`) are
  refused here and by the grunt's tools.
- `write_scope` (`--scope`): globs of the files it may change. Every other write is refused.
- `checks` (`--check`): commands that must exit 0. Each must be allowed (`ork doctor` lists the
  commands: the repo's `ork.json` `allow_commands`, else the ones its build files imply, like a
  Node repo's `npm run test` and `npm run lint`). No shell: no pipes, `&&` or redirects; the words
  are split as a shell would, so quote an argument with spaces (`git grep -q "## Usage" --
  README.md`). Prefer narrow, fast checks (one test project, not the whole suite): they run after
  every attempt. Run each check once yourself before you send the order: one that can't run (a
  typo, a flag in the wrong place) fails every attempt, whatever the grunt writes.
- `--readonly` (`"mode": "readonly"`): an investigation. No writing tools; the answer comes back in
  the summary, and `files_read` says what it looked at. Checks are optional. Its worktree is
  removed when it ends: there's nothing to apply or discard.
- `--role NAME`: which model runs it, a role from `ork models`, or `auto`: with a `routing.pool` in
  the config, an order with no role is routed to the cheapest role that is up and free (the local
  model when it's idle), and the `routed` event says why; `ork route` shows where one would go now. Use a bigger or
  paid role for harder orders, a small one for trivial ones. `ork stats --kind KIND` shows how each
  model has done on that kind of order here (first-try and pass rates, how often you applied it).
  Repeat it (`--role grunt --role mercenary`) to run the same order on each, side by side in the
  background: `ork wait` them (or add `--wait`), read each diff, apply the best and discard the
  rest. It's how to find out which model to trust with what; passing checks alike can still differ
  in quality.
- `--kind KIND`: `test`, `fix`, `feature`, `refactor`, `docs`, `chore` or `investigate`; it feeds
  the scoreboard that compares models per kind, so set it.
- `--base JOB`: build on another job's work (the next step of a change, before the first is
  applied). Apply them in order: the parent first. Left out, a job starts from your working tree
  when it has uncommitted changes, else from HEAD (`--base head` to leave them out).
- `--escalate` (`"escalate": true`): when the job fails its checks or gives up, ork starts it again,
  fresh from the same base, on the role's `escalate_to` in the config (e.g. the grunt's is a
  mercenary), once by default (`defaults.max_escalations`), with a note on how the attempt ended.
  Wait on the id you got: `ork wait` follows the climb and returns the last job's result, with
  `data.escalated`. With a `routing.pool`, a role with no `escalate_to` climbs to a stronger model
  from the pool (a step up in strength, not its same-strength cloud twin). Use it for orders worth a paid retry; it never climbs on `error`,
  nor when its change made no difference to the failing check (`failing_alike`: it fails on the
  base commit the same way; look at the environment or the check).
- Limits: `max_turns` 40, `max_repairs` 2, `max_minutes` 20 unless the config or the order says
  otherwise. `max_tokens` (`--max-tokens N`): a token budget, in + out over every request; at 80%
  the grunt is told to finish, at the budget it stops (`gave_up`, `max_tokens`). Worth setting on
  paid roles. `max_cost` (`--max-cost DOLLARS`): a budget in dollars, from the cost the server
  reports per request; better than tokens for paid roles, where cached input is cheap. A role can
  set its own (`roles.<name>.max_cost`); the order's wins.
- **In a sandbox** (`sandbox` in the config; `ork doctor` shows it, and so does the `sandbox` event
  after `start`): the grunt's commands and the checks can write only in the worktree, its temp dir
  and its build cache, so don't ask for anything that writes elsewhere (a global install, a file
  in your home). With `sandbox.network: false` they have no network (on Linux not even
  localhost): a check that downloads or starts a server needs it on. In `docker` mode they run in
  the image, with its programs, not yours (`ork run` doesn't look for them on your PATH); on
  Windows the worktree is `/work/repo` in there, so paths in their output look like that;
  dependencies come from `worktree.setup`, which has the network.

## Running it

`ork run … --json` prints one JSON event per line on stdout. The first line is `start` (with the
`job` id); the last line is always `result`. Progress for people goes to stderr.

A run takes minutes, often 5–20. Run it in the background and keep working:

1. `ork run … --detach --json` returns at once. Its `result` has the job id (`job`) and status
   `queued`; the job runs in its own process, which outlives your shell call.
2. Do something else: your own part of the change, or the next order.
3. `ork wait JOB --timeout 540 --json` blocks until the job ends and returns the same result
   `ork run` would have, exit code included. While its `data.timed_out` is true the job is still
   going: run it again. If your shell tool can run a command in the background and tell you when it
   ends, run `ork wait JOB --json` that way instead, with no timeout.

Several orders can run at once: start each with `--detach`. Jobs on the same server take turns
(a local server runs one at a time unless its `max_concurrent` says more), so `queued` can last a
while; jobs on different servers (a local and a cloud role) run side by side. `ork wait A B --json`
waits for all of them (`data.jobs`, the worst exit code); `--any` returns the first to end, with
`data.waiting` for the rest. Orders that touch the same files conflict when applied: give them
separate scopes, or build the second on the first with `--base JOB`.

`ork status JOB --json` gives the same result without waiting. If the process running a job was
killed (a closed terminal, a crash), `status` says `error` with a reason that starts `ork stopped`
after 90 seconds without its heartbeat: `ork discard` it. `ork cancel JOB` stops a job you no
longer want.

## Reading the result

The `result` line carries the `report`:
- `status`: `passed`, `failed_checks`, `gave_up`, `error`, or `waiting` (exit 3): the grunt asked
  you a question
- `summary`: what the grunt says it did (the checks are what count)
- `files_changed`, `checks` (each with its exit code and last lines), `repairs_used`, `turns`,
  `tokens`, `duration_s` (wall time), `tool_calls` and `failed_tool_calls`; `files_read` for
  read-only orders
- `checks_pass`: it ran out before it was finished, but its checks pass on what it left: look at the
  diff before you retry it
- `open_questions`: what the grunt needed to know; `reason`: why it stopped, when it didn't pass
- `refused_writes`: the files it tried to change outside its `write_scope`, each once, in the order
  first tried. The write was refused; it was told to say so instead of trying again.

Read the report. Look at the diff only if the status isn't `passed`, or the change is risky.

- `waiting`: the grunt asked a question it can't answer from the repo and the order: it's in
  `open_questions`. Answer with `ork answer JOB "…"` (`ork_answer`): the job goes on from where it
  stopped, the same conversation, then `ork wait` again. An order nobody will answer says
  `"ask": false`.
- `failed_checks`: read the check's tail. If `failing_before` lists it, it fails on the base commit
  too: the grunt didn't break it (fix the repo first, or pick another check). Otherwise a narrower
  order, more context or a better `--path` often fixes it; or apply it anyway with `--force` and
  finish it yourself.
- `gave_up`: the reason says why. `no_tool_calls` or `malformed_tool_calls` usually means the model
  or its chat template (`ork doctor`), or a `max_output_tokens` too small for its tool calls (the
  server then can't parse them: `bad_tool_call` warnings); `max_turns`, `max_minutes`, `max_tokens` or `max_cost` means
  the order was too big.
- `error`: the run itself failed (server down, git trouble); the `error` field says what.

## Then

- `ork diff JOB [--stat]`: the job's changes.
- `ork apply JOB`: land the job the way it started. From a clean checkout (HEAD) it's a merge
  (`--squash`: one commit; `--patch`: uncommitted changes instead). Started from your uncommitted
  work (the default when your checkout is dirty: the job sees what you haven't committed yet), its
  changes land as uncommitted changes in your working tree, yours kept, for you to review and
  commit. It refuses, naming the files, when they've changed since the job started.
  `--force` applies a `failed_checks` or `gave_up` job. `ork apply A B C` lands several finished
  jobs through the merge queue: one at a time, each job's checks (and every `--check CMD`) after
  its merge; the first that conflicts or breaks stops it, and what merged before lands.
- `ork discard JOB…`: drop the job's worktree and branch (a job still going is cancelled first).
  It takes several ids: the losers of a comparison go in one go. Every id is checked first, so a
  bad one drops nothing.
- `ork cancel JOB`: stop a queued or running job; it ends as `error`, reason `cancelled`.
- `ork verify JOB [--role R]`: another model tries to break a passed job with a failing test
  (`found`, exit 4: read its test with `ork diff VERIFIER`) or finds nothing (`held_up`). Worth it
  for a change that's easy to get subtly wrong; in a plan, `"verify": true` does it before each
  merge.
- `ork review JOB [--role R]`: another model reads a finished job's change and says what's wrong
  with it, as findings (a place, what's wrong, the case in which it shows). Findings are opinions:
  they hold nothing up, so they exit 0 and go into the job's report (`review`); "nothing found"
  and "no answer" (exit 1) are different things. `ork review --since REF [--goal "…"]` reviews
  your own branch from where HEAD left REF to HEAD, told the commits' messages.
- `ork recheck JOB [--check "CMD"]`: when the job looks right but a check of yours was wrong (a
  typo, a flag in the wrong place), run the corrected one in its worktree; the report and status
  follow, marked `rechecked`.
- `ork refresh JOB`: when `ork apply` hits a conflict because your branch moved on, merge it into
  the job and run its checks again; a conflict there changes nothing, and `ork run --base JOB` can
  have a model resolve it.
- `ork logs JOB`: the whole conversation with the model, for when something needs debugging.
- `ork status`: everything that's open, each with its next command. `ork status JOB`: one job, and
  how far it is while it runs. `ork jobs`: every job, newest first.
- `ork watch JOB`: the job's events live, until it ends.
- `ork wait JOB… [--any] [--timeout SECONDS]`: block until the job(s) end; the same result as
  `ork run`.
- `ork stats [--by role] [--kind KIND]`: which model does which kind of order well (first-try and
  pass rates, applied, time, tokens, cost); `~` marks too few jobs to trust. Below it, the tokens
  each model has used in all, asks included, local and cloud apart.
- `ork tui` (and `ork` alone): a live view for people (not for you): jobs, tokens and speed per model. Use
  `ork status JOB --json` instead.
- `ork serve [--port N]`: the war room, the same as a web page, for people too. Tell yours about it when
  they want to watch a plan or act on it from a phone. Its link is a key: never put it in a file or a
  message to anyone else.

## Plans

Send a plan instead of orders when two or more orders land together (a feature in pieces), or one
needs another's work. ork runs each order as a job once what it `needs` is merged, merges each
passed job into the plan's own branch one at a time, runs the plan's checks on the result after
each merge, and gives you one branch to apply. Two jobs that each pass alone can break together:
the plan's checks catch it before it lands.

Start from decisions, not a goal: write the pieces, one line or a few each, with what you decided
and why, then `ork plan draft --from notes.md` (`ork_plan_draft` with `from`). The model reads the
code and looks up the rest, and a second model checks the draft. Read the questions and the
findings, edit the file, or `--revise` it. Never run a draft unread: look for a test that expects
the wrong thing, a helper written twice, and a check that proves nothing. Check the split too:
`needs` only where an order uses another's code, under about 8 files per order, every file that
builds a changed struct or matches on a changed enum in the scope, and a formatter check where the
project has one. When you change what an order has to do, change its `goal`, not only its
`context`: a model follows the goal. Then `ork plan check` it and `ork plan run` it; `--run` starts
a clean draft at once, for when you'd rather read the diffs.

```json
{ "name": "orders-pagination",
  "checks": ["cargo test --all-features --test it -- orders::"],
  "orders": [
    { "id": "query", "goal": "…", "write_scope": ["src/orders/query.rs"], "checks": ["…"] },
    { "id": "api", "needs": ["query"], "goal": "…", "write_scope": ["src/orders/api.rs"], "checks": ["…"] }
  ] }
```

- Each order is a full order (the section above) plus `id` and `needs`. `ork plan check` finds
  every problem before anything runs.
- `needs` is for order: an order that uses another's code. Not for files: orders whose write
  scopes may overlap never run side by side anyway (the second starts from the first's merge).
- Keep the plan's `checks` as narrow as an order's: they run after every merge. They must pass on the
  code as it is now too: ork tries them once as the plan starts. Leave them out and only each order's
  own checks run.
- `"verify": true` (the plan's, or an order's) has another model try to break each passed order
  with a failing test before it merges; a finding holds the order.
- `"review": true` in `defaults` (or on an order) has another model read each merged order's
  change and say what's wrong, as findings in `ork plan status`, numbered. A review is a second
  pair of eyes, not a gate: it holds nothing up. Read the diff first, then the findings, and check
  each one in the code before you act on it.
- `"ask": false` on an order when nobody will be there to answer the grunt's questions.
- Say a thing once: the plan's `context` goes before every order's own, and `defaults` fills in the
  fields an order leaves out (an order's own value wins). A plan file may be TOML too, and
  `ork plan show FILE|ID` prints it as text to read before it runs.

Run it: `ork_plan` (with MCP Tasks a task that completes when the plan is done or waits for
you), or `ork plan run PLAN.json --detach` then `ork plan wait ID --change`,
which returns as soon as something happened (`--since` the last cursor for the next one). It ends
`done` (exit 0): `ork plan apply ID` (`ork_apply` the plan id) lands its one branch. Or
`waiting` (exit 3): an order is held, or its grunt asked. `ork plan status ID` (`ork_result`)
says why and what to do:
- **held: `failed_checks` or `gave_up`**: its job's report says why (`ork status JOB`). `ork plan
  retry ID ORDER --context "what to do differently"` (`--role` for another model). When the report
  names `refused_writes` that the order really needs, allow them and go on from its work instead:
  `ork plan retry ID ORDER --scope FILE --keep`. Often the shortest way is to finish it yourself in its
  worktree (`ork plan status ID` says where), then `ork plan retry ID ORDER --fixed`: ork runs its
  checks and merges it. A file it had no business changing is a reason to
  say so in `--context`, not to allow it.
- **held: `conflict` or `plan_checks`**: it broke something merged before it. Retry it with
  context about what it collided with; or `ork plan add ID FIX.json` a fix and `ork plan retry ID
  ORDER --needs FIX`.
- **held: `environment`**, or the plan itself waits for it: a plan check fails without the order's
  change too, so a new job won't help. Fix what the check needs (or give another check with
  `--plan-check "CMD"`), then `ork plan retry ID ORDER --same-job` merges the job it has. With no order
  held, `ork plan retry ID` carries on.
- **held: `verifier`**: read the verifier's test (`ork diff VERIFIER`). A real bug: retry the order
  with the test in the context, or add the test as an order it then `--needs`. A wrong test (it
  changed the code under test, or tests the wrong thing): retry the order (a new verifier starts
  fresh), or drop it and do that part yourself.
- **`"recover": N`** (0 to 2) in the plan (or `ork plan run --recover N`) has ork retry a `conflict`,
  `plan_checks` or `verifier` up to N times by itself before it holds the order: the new job is told
  what broke and what the last attempt changed. Never for `environment` or a job's own failed checks.
  Its next job, yours too, may change the files the others changed, and runs the check that failed.
  `recovered` counts the retries; `max_cost` is per job, so each retry may spend it again. Use it for
  a plan you leave alone.
- **asks**: `ork answer JOB "…"` (`ork_answer`): the job goes on, and the plan with it.
- `ork plan drop ID ORDER` gives up on an order and those that need it.

Then `ork plan wait` again. Orders that don't need a held one go on meanwhile. A plan whose process
died (`ork plan status` says so) carries on with `ork plan run --resume ID`.

`ork plan check` ends with how wide the plan is (`about N side by side`); `ork plan status` adds a
width line once the plan stops: orders, wall time, work time, average at once, and the share of
the wall time with three or more running.

In `docker` mode, `worktree.warm` in `ork.json` lists commands that build the repo's HEAD once, so
every job starts on that build cache instead of building cold. It does nothing outside `docker`.

`notify` in the user config (a repo's `ork.json` can't set it) sends a message when a background plan or
job waits or ends: `https`, or `http` to a private or local address. A job of a plan sends none of its
own. `ork doctor --notify` sends one test message.

## Starting fresh

Every step reads your whole context again, so late in a long session each one costs several times what
it did at the start. When a piece of work is done and the next one doesn't need what's in your head,
start it in a new session: `ork status` lists everything that's open, each with its next command, and
`ork plan show ID` has what was decided. Nothing of a plan lives only in your conversation.

## Setup and the rest

- `ork init --url URL --model MODEL`: write the repo's `ork.json` (`--user` for your own, and
  `--key-env VAR` for an API key, which only the user file can name). `ork init --agent NAME`
  (claude, codex, gemini, antigravity, opencode; repeat it) sets an agent up for the repo: registers `ork mcp`
  with it, writes short delegation rules into the file it reads (CLAUDE.md, GEMINI.md or AGENTS.md), installs the skill. Files are
  backed up first, and a rerun changes nothing.
- `ork doctor`: is everything in place (config, git, server, tool calling, allowed commands)? Run it
  when something looks off. `ork doctor --role R --parallel N` probes what a local server can take
  (1, 2, 4, … requests at once) and advises a `max_concurrent` for the user config; local only.
- `ork models [--test] [--refresh]`: each role's model and server, its strength (a public benchmark)
  and what a typical job costs; `--test` measures the speed.
- `ork update [--check]`: replace ork with the latest release (it works while an agent's `ork mcp`
  runs); `--check` only says whether there is one.
- A cloud role's model usually has a large window: give it a larger `context_tokens` in the config
  (e.g. 131072). With too small a context a model can reread trimmed files in circles (ork nudges
  it once, `reread_nudge`). A grunt that reads for 12 turns without writing a file is nudged
  once too (`write_nudge`), and every job is told at 80% of its turns to bring it to an end (`turn_budget`).
  One that keeps making the same calls without changing a file is told so, then stopped (`circling`).
- A job's worktree has only tracked files. When its checks need untracked ones (`node_modules`,
  a venv, `.env`), people list them in `worktree.link` in ork.json, and install steps in
  `worktree.setup`; a check that fails with "module not found" or the like is the hint. With
  `CARGO_TARGET_DIR` set, each job builds in its own dir under it, so a Rust job's first build
  compiles the dependencies (`worktree.setup`: `cargo build --tests` does it first).
- `ork ask "QUESTION" [--path FILE]… [--lines N]`: a quick read-only answer about files (paths like
  `run`'s: relative to where you are or to the repo root), with no tools and no worktree. A role
  with a larger `context_tokens` is shown more of each file, so ask it about several big files at
  once. Without `--path`, a read-only job looks for the answer and hands in places; ork checks each
  one and prints the lines itself from the disk, numbered, up to `--lines N` (400) in all.
- `ork guide`: this text.
- Plans (above): `ork plan draft --from notes.md` (`--run` starts a clean draft at once), `ork plan check PLAN.json`, `ork plan show FILE|ID`,
  `ork plan run PLAN.json [--detach] [--recover N]`, `ork plan status ID`, `ork plan wait ID`,
  `ork plan retry ID ORDER --context "…"` (`--same-job`, `--plan-check "CMD"`, `--scope FILE` with
  `--keep`, `--fixed`), `ork plan drop ID ORDER`, `ork plan add ID ORDER.json`, `ork plan cancel ID`,
  `ork plan apply ID` (`--squash`, `--patch`), `ork plan discard ID`, `ork plan list`; `-` for the
  file reads stdin.
- `ork eval --role A --role B`: people run the repo's `eval/` suite on several roles, judged by
  hidden checks, to rank models; you don't need it to delegate.
- `ork mcp`: the same commands as MCP tools (`ork_delegate`, `ork_wait`, `ork_result`, `ork_apply`,
  `ork_discard`, `ork_ask`, `ork_answer`, `ork_verify`, `ork_review`, and for plans `ork_plan` and `ork_plan_act`: the job
  tools take a plan id too), for agents that work through tools; people register it once
  (`ork init --agent claude`, or codex, gemini, antigravity, opencode). A client with MCP Tasks (Claude Code)
  gets a task for `ork_delegate` that completes with the result: no `ork_wait` loop needed. `ork_wait`
  returns within 50 s (600 for Claude Code): call it again while `data.timed_out`. For a plan,
  `until: "change"` returns as soon as something happened; `ork_result` with no job lists everything
  that's open.
- `ork skill install AGENT`: install the orkestr8r skill (the short form of this guide) where an
  agent reads it: claude, opencode, codex, gemini, antigravity, other. `ork skill list` shows where it is.
  People do this once; you don't need to.

## Exit codes

- 0: done (for `run`: the checks passed)
- 1: error (a bad order, the server down, git trouble)
- 4: finished, but the checks failed or the grunt gave up; the report says which
- 3: waiting for a human (reserved)
