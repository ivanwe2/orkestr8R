# ork: the guide for AI agents

orkestr8R (`ork`) runs coding work on a local or a cheaper cloud model. You, the chief, write an
order: a goal, the files it may change, and the commands that prove it's done. A cheaper or local model does the
work in its own git worktree; orkestr8R runs the checks itself, gives the model a couple of tries to
fix failures, and reports back. Nothing reaches your branch until you run `ork apply`.

## What changed

Notes you kept about ork may be older than it is. This is 0.9.10:
- "the checks couldn't run": the job didn't pass, its work is kept. Mend what it says, then `ork recheck JOB`.
- "no model was asked: …": the tests can't pass in a job's folder yet. Do what it says; `ork doctor --try` tries again.
- New names, the old ones still work: `ork plan merge ID ORDER` (`retry --fixed`, `--same-job`), `ork plan resume ID`
  (`run --resume`), `auto_retries` (`recover`), `max_total_tokens` (`max_tokens`). A config needs no role called `grunt`.
- Since 0.9.5: `ork plan draft --from notes.md --run` goes from your notes to a running plan in minutes; `max_parallel` in it
  limits the orders at once; `ork drain SERVER --now` gives a server back while jobs run, `ork move JOB` one job.

## When to delegate

Delegate with `ork run` when the work is mechanical and checkable: tests for existing code, boilerplate and
CRUD, renames and multi-file refactors that follow a pattern, DTOs and mapping code, docs.

Ask where something is with `ork ask` (no `--path`): you get the exact lines. Read what comes back instead of whole files.

Don't delegate architecture decisions, unclear requirements, security-sensitive code, or anything without a
check command.

One goal per order, an explicit scope, at least one check. Small orders pass far more often than big
ones: split a feature into orders the way you'd split it into commits.

The checks prove only what the tests test. Name the edge cases you care about in the order (and ask
for tests of them), then still read the diff: a model's code can pass its own tests and be wrong.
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

A report whose status is `waiting`: the model asked a question; `ork_answer` it. Several orders
that land together: `ork_plan` (see Plans); the job tools take its id (`p-…`), and `ork_plan_act`
makes your moves on it. `ork_verify` has another model try to break a passed job. `ork_review`
has another model read a finished job's change (`job`, or `since` for your own branch) and say
what's wrong, with the exact case: opinions, not a gate. Read the diff first, then the findings,
and check each one in the code before you act on it.

`ork_ask` answers a question about files, read-only; with no paths it finds the code itself and
returns the exact lines. Everything else (`ork stats`, `ork refresh`, `ork recheck`, `ork cancel`,
`ork logs`) is the CLI below.

## Which model

Name a role (`role`, `--role`) when you know which model an order needs. Otherwise leave it out
(or say `auto`): with a `routing.pool` in the config, ork picks the cheapest role there that is up
and free. That's the local model when it's idle, and the cheapest cloud role when it's busy or
off. The `routed` event and `ork status` say which and why; `ork route` shows where an order
would go now. Set `kind`: a role that keeps failing that kind of order in your jobs is skipped for
it. With `escalate`, a failed job climbs to a stronger model from the pool, past a cloud twin as
strong as the one that failed.

**Someone wants a server back** (their graphics card): `ork drain SERVER --now`. Nothing new starts there, in any repo,
until `--off`; what runs goes on with another model from its work, within its `max_cost`. One job: `ork move JOB [--role X]`.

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
- `context`: constraints, conventions, names to use. The model knows only the repo and this order.
- `paths` (`--path`): files to show it up front, relative to where you are or to the repo root
  (stored relative to the root; in an order file, relative to the root). Saves it turns.
  `--scope` globs are always relative to the repo root. Secret files (`.env`, keys, `.npmrc`) are
  refused here and by the model's tools.
- `write_scope` (`--scope`): globs of the files it may change. Every other write is refused.
- `checks` (`--check`): commands that must exit 0. Each must be allowed (`ork doctor` lists the
  commands: the repo's `ork.json` `allow_commands`, else the ones its build files imply, like a
  Node repo's `npm run test` and `npm run lint`). No shell: no pipes, `&&` or redirects; the words
  are split as a shell would, so quote an argument with spaces (`git grep -q "## Usage" --
  README.md`). Prefer narrow, fast checks (one test project, not the whole suite): they run after every
  attempt. Tests that need a build get it as a check before them: a job has only what's in git. Run each
  once yourself first: one that can't run (a typo, a wrong flag) fails every attempt, whatever the model writes.
- `--readonly` (`"mode": "readonly"`): an investigation. No writing tools; the answer comes back in
  the summary, and `files_read` says what it looked at. Checks are optional. Its worktree is
  removed when it ends: there's nothing to apply or discard.
- `--role NAME`: which model runs it, a role from `ork models`, or `auto`: with a `routing.pool` in
  the config, an order with no role goes to the cheapest role that is up and free (the local model
  when it's idle), and the `routed` event says why; `ork route` shows where one would go now. Use a
  bigger or paid role for harder orders, a small one for trivial ones. `ork stats --kind KIND` shows
  how each model has done on that kind of order here. Repeat it (`--role A --role B`) to
  run the same order on each, side by side in the background: `ork wait` them (or add `--wait`),
  read each diff, apply the best and discard the rest.
- `--kind KIND`: `test`, `fix`, `feature`, `refactor`, `docs`, `chore` or `investigate`; it feeds
  the scoreboard that compares models per kind, so set it.
- `--base JOB`: build on another job's work (the next step of a change, before the first is
  applied). Apply them in order: the parent first. Left out, a job starts from your working tree
  when it has uncommitted changes, else from HEAD (`--base head` to leave them out).
- `--escalate` (`"escalate": true`): when the job fails its checks or gives up, ork starts it again,
  fresh from the same base, on the role's `escalate_to` in the config, once by default (`defaults.max_escalations`), with
  a note on how the attempt ended. Wait on the id you got: `ork wait` follows the climb and returns the last job's result, with
  `data.escalated`. With a `routing.pool`, a role with no `escalate_to` climbs to a stronger model
  from the pool (a step up in strength, not its same-strength cloud twin). Use it for orders worth a paid retry; it never climbs on `error`,
  nor when its change made no difference to the failing check (`failing_alike`: it fails on the
  base commit the same way; look at the environment or the check).
- Limits: `max_turns` 40, `max_repairs` 2, `max_minutes` 20 unless the config or the order says
  otherwise. `max_total_tokens` (`--max-total-tokens N`): a token budget, in + out over every request; at 80%
  the model is told to finish, at the budget it stops (`gave_up`, `max_total_tokens`). Worth setting on
  paid roles. `max_cost` (`--max-cost DOLLARS`): a budget in dollars, from the cost the server
  reports per request; better than tokens for paid roles, where cached input is cheap. A role can
  set its own (`roles.<name>.max_cost`); the order's wins.
- **In a sandbox** (`sandbox` in the config; `ork doctor` shows it, and so does the `sandbox` event
  after `start`): the model's commands and the checks can write only in the worktree, its temp dir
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
- `status`: `passed`, `failed_checks`, `gave_up`, `error`, or `waiting` (exit 3): the model asked
  you a question
- `summary`: what the model says it did (the checks are what count)
- `files_changed`, `checks` (each with its exit code and last lines; over MCP only a failed one's), `repairs_used`, `turns`,
  `tokens`, `duration_s` (wall time), `tool_calls` and `failed_tool_calls`; `files_read` for
  read-only orders
- `checks_pass`: it ran out before it was finished, but its checks pass on what it left: look at the diff before a retry
- `open_questions`: what the model needed to know; `reason`: why it stopped, when it didn't pass
- `refused_writes`: files it tried to change outside its `write_scope`; it was refused, and told so
- `outside_scope`: files in its change that a command it ran made or changed, outside its `write_scope`: look at them first
- `summary_unbacked`: files its summary names that it could have changed and didn't: maybe a false claim

Read the report. Look at the diff only if the status isn't `passed`, or the change is risky.

- `waiting`: the model asked a question it can't answer from the repo and the order: it's in
  `open_questions`. Answer with `ork answer JOB "…"` (`ork_answer`): the job goes on from where it
  stopped, the same conversation, then `ork wait` again. An order nobody will answer says
  `"ask": false`.
- `failed_checks`: read the check's tail. If `failing_before` lists it, it fails on the base commit
  too: the model didn't break it (fix the repo first, or pick another check). Otherwise a narrower
  order, more context or a better `--path` often fixes it; or apply it anyway with `--force` and
  finish it yourself.
- `gave_up`: the reason says why. `no_tool_calls` or `malformed_tool_calls` usually means the model
  or its chat template (`ork doctor`), or a `max_output_tokens` too small for its tool calls (the
  server then can't parse them: `bad_tool_call` warnings); `max_turns`, `max_minutes`, `max_total_tokens` or `max_cost` means
  the order was too big.
- `error`: the run itself failed (server down, git trouble); the `error` field says what.

## Then

- `ork diff JOB [--stat]`: the job's changes; with a plan's id, all it has merged.
- `ork apply JOB`: land the job the way it started. From a clean checkout (HEAD) it's a merge
  (`--squash`: one commit; `--patch`: uncommitted changes instead). Started from your uncommitted
  work (the default when your checkout is dirty), its changes land as uncommitted changes in your
  working tree, yours kept, for you to review and commit. It refuses, naming the files, when they've
  changed since the job started. `--force` applies a `failed_checks` or `gave_up` job. `ork apply A
  B C` lands several finished jobs through the merge queue: one at a time, each job's checks (and
  every `--check CMD`) after its merge; the first that conflicts or breaks stops it, and what merged
  before lands.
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
  typo, a flag in the wrong place), run the corrected one in its worktree; the report and status follow, marked
  `rechecked`. `--fresh`: in a new folder with only what's committed. Use it when passing may rest on files that git ignores.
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
  `ork status JOB --json` instead. `ork serve [--port N]`: the war room, the same as a web page, for
  people too. Tell yours about it when they want to watch a plan or act on it from a phone. Its link
  is a key: never put it in a file or a message to anyone else.

## Plans

Send a plan instead of orders when two or more orders land together (a feature in pieces), or one
needs another's work. ork runs each order as a job once what it `needs` is merged, merges each passed
job into the plan's own branch one at a time with the plan's checks after each merge, and gives you
one branch to apply. Two jobs that each pass alone can break together: the checks catch it.

**A feature whose shape is decided takes five steps of yours.** Every step reads your whole conversation
again: fewer steps, and less code read before them, is what makes a plan cheaper than doing it yourself.

1. Write down what's decided, a line or a few for each piece. When someone told you, their words are the
   notes, as they are. In full only what two pieces have to agree on (an API, a file's format), and who
   does the work, reviews it and what it may cost, when that's decided. **Don't read the code first**: the
   drafter does, and a second model checks the draft against it. What you don't know is a question in the notes.
   `ork ask` for what a decision hangs on.
2. `ork plan draft --from notes.md --run` (in the background, if your shell tells you when a command ends): in a few minutes
   the plan is drafted, checked (`--check-role`), corrected and started. Read what it prints while it works: the orders, and what
   the drafter `assumed`. Stopping a wrong one costs cents: `ork cancel JOB`, then `ork plan retry ID ORDER --context "…"`.
   Leave `--run` out when a wrong start would be dear, and read the draft before: a test that expects the wrong thing,
   a helper written twice, a check that proves nothing. Change a detail in the file, or `--revise`; don't rewrite it.
3. `ork plan wait ID`, once, in the background too. Not piece by piece: they're checked without you.
4. Read the parts of the diff it names **side by side, in one step**, and check the findings in the code: they're
   opinions, but for those a test proved, which ork fixed by itself (look at the sentence that test goes by).
   `ork plan fix ID 1 3` has the ones you pick fixed (`--note "…"` adds your words). Wait again.
5. `ork plan apply ID` lands its one branch, the way a job lands (`--squash`, `--patch`, `--force`), and
   `ork plan report ID` is Markdown for the pull request.

Over MCP: `ork_plan_draft` with `from`, `ork_plan`, `ork_wait`, `ork_result` with `diff_part`, `ork_plan_act`, `ork_apply`.
A plan you write yourself (`ork plan check FILE` finds every problem, `ork plan show FILE|ID` prints one to read):

```json
{ "name": "orders-pagination", "checks": ["cargo test -- orders::"],
  "orders": [
    { "id": "query", "goal": "…", "write_scope": ["src/orders/query.rs"], "checks": ["…"] },
    { "id": "api", "needs": ["query"], "goal": "…", "write_scope": ["src/orders/api.rs"], "checks": ["…"] } ] }
```

- Each order is a full order (above) plus `id` and `needs`. `needs` is for order: an order that uses
  another's code. Not for files: orders whose write scopes may overlap never run side by side anyway
  (the second starts from the first's merge).
- Keep the plan's `checks` as narrow as an order's: they run after every merge, and must pass on
  the code as it is now too. Leave them out and only each order's own checks run.
- `"verify": true` (the plan's, or an order's) has another model try to break each passed order
  with a failing test before it merges; a finding holds the order.
- `"review": true` (the plan's, or an order's) has another model read each order's change once it's
  merged and say what's wrong (step 4). It holds nothing up. `{ "prove": false }`: only say it.
- Say a thing once: the plan's `context` goes before every order's own, and `defaults` fills in the
  fields an order leaves out (an order's own value wins). A plan file may be TOML too.
- **The same work for many files is one order:** `"each": ["src/a.ts", "src/b.ts"]`, with `{each.file}` and `{each.name}` in its
  goal, `write_scope` and `checks`; `{ "file": …, "name": …, "context": … }` for one that needs a word of its own. Look at one of the
  files, not at all: the models that do the work read them.

Then `ork plan run PLAN.json --detach`, and on from step 3. `ork plan wait ID --change` returns at each merge, for when you
have something to do there; `ork plan status ID --findings` says the findings again.

Also: `ork plan add ID ORDER.json`, `ork plan drop ID ORDER`, `ork plan cancel ID`, `ork plan discard
ID`, `ork plan list`.

## When a plan is stuck

`ork plan wait` ends `waiting` (exit 3): an order is held, or its model asked. `ork plan status ID`
says which and what to do; `ork status JOB` has the job's report.
- **held: `failed_checks` or `gave_up`**: its job's report says why. `ork plan retry ID ORDER
  --context "what to do differently"` (`--role` for another model). When the report names
  `refused_writes` that the order really needs, allow them and go on from its work instead:
  `ork plan retry ID ORDER --scope FILE --keep`. Often the shortest way is to finish it yourself in
  its worktree (`ork plan status ID` says where), then `ork plan merge ID ORDER`: ork runs
  its checks and merges it. A file it had no business changing is a reason to say so in `--context`.
- **held: `conflict` or `plan_checks`**: it broke something merged before it. Retry it with
  context about what it collided with; or `ork plan add ID FIX.json` a fix and `ork plan retry ID
  ORDER --needs FIX`.
- **held: `environment`**, or the plan itself waits for it: a plan check fails without the order's
  change too, so a new job won't help. Fix what the check needs (or give another check with
  `--plan-check "CMD"`), then `ork plan merge ID ORDER` merges the job it has. With no
  order held, `ork plan retry ID` carries on.
- **held: `verifier`**: read the verifier's test (`ork diff VERIFIER`). A real bug: retry the order
  with the test in the context, or add the test as an order it then `--needs`. A wrong test (it
  changed the code under test, or tests the wrong thing): retry the order (a new verifier starts
  fresh), or drop it and do that part yourself.
- **asks**: `ork answer JOB "…"` (`ork_answer`): the job goes on, and the plan with it. A model
  that asked whether it may change a file outside its scope: `ork answer JOB "yes" --scope FILE`.
- **`"auto_retries": N`** (0 to 2) in the plan (or `ork plan run --auto-retries N`) has ork retry a `conflict`,
  `plan_checks` or `verifier` up to N times by itself before it holds the order, telling the new job
  what broke and what the last attempt changed. Never for `environment` or a job's own failed checks.
  Its next job, yours too, may change the files the others changed, and runs the check that failed.
  `recovered` counts the retries; `max_cost` is per job, so each retry may spend it again.
- `ork plan drop ID ORDER` gives up on an order and those that need it.

Then `ork plan wait` again. Orders that don't need a held one go on meanwhile. A plan whose process
died (`ork plan status` says so) carries on with `ork plan resume ID`.

In `docker` mode, `worktree.warm` in `ork.json` lists commands that build the repo's HEAD once, so
every job starts on that build cache instead of building cold. It does nothing outside `docker`.

`notify` in the user config (a repo's `ork.json` can't set it) sends a message when a background plan
or job waits or ends: `https`, or `http` to a private or local address. A job of a plan sends none of
its own. `ork doctor --notify` sends one test message.

## Starting fresh

Every step reads your whole context again, so late in a long session each one costs several times
what it did at the start. When a piece of work is done and the next one doesn't need what's in your
head, start it in a new session: `ork status` lists everything that's open, each with its next
command, and `ork plan show ID` has what was decided. Nothing of a plan lives only in your
conversation.

## Setup and the rest

- `ork init --url URL --model MODEL`: write the repo's `ork.json` (`--user` for your own; for people, `ork init` alone asks). `ork key` says where each
  server's API key comes from; `ork key set SERVER` keeps one. People type it there: don't ask for a key. `ork init --agent NAME`
  (claude, codex, gemini, antigravity, opencode; repeat it) sets an agent up for the repo: registers `ork mcp`
  with it, writes short delegation rules into the file it reads (CLAUDE.md, GEMINI.md or AGENTS.md),
  installs the skill. A rerun changes nothing.
- `ork doctor`: is everything in place (config, git, server, tool calling, allowed commands)? Run it
  when something looks off; `--try` runs the project's tests as a job would. `ork doctor --role R --parallel N` probes what a local server can take
  (1, 2, 4, … requests at once) and advises a `max_concurrent` for the user config; local only.
- `ork models [--test]`: each role's model and server, its strength, what a typical job costs, and its speed.
- `ork update [--check]`: replace ork with the latest release, or only say whether there is one.
- A cloud role's model usually has a large window: give it a larger `context_tokens` (e.g. 131072).
  With too small a context a model can reread trimmed files in circles (`reread_nudge`).
- A job's worktree has only tracked files. When its checks need untracked ones (`node_modules`,
  a venv, `.env`), people list them in `worktree.link` in ork.json, and install steps in
  `worktree.setup`; a check that fails with "module not found" or the like is the hint. Run a job's checks
  with `ork recheck JOB`, not by hand in its folder: there, linked packages may load your checkout's code. With
  `CARGO_TARGET_DIR` set, each job builds in its own dir under it, so a Rust job's first build
  compiles the dependencies (`worktree.setup`: `cargo build --tests` does it first).
- `ork ask "QUESTION" [--path FILE]… [--lines N]`: a quick read-only answer about files (paths like
  `run`'s), with no tools and no worktree. Without `--path`, a read-only job looks for the answer and
  hands in places; ork checks each one and prints the lines itself from the disk, numbered, up to
  `--lines N` (400) in all.
- `ork guide`: this text. `ork eval --role A --role B`: people rank models with the repo's `eval/` suite.
- `ork mcp`: the same commands as MCP tools (`ork_delegate`, `ork_wait`, `ork_result`, `ork_apply`,
  `ork_discard`, `ork_ask`, `ork_answer`, `ork_verify`, `ork_review`, and for plans `ork_plan` and
  `ork_plan_act`: the job tools take a plan id too), for agents that work through tools; people
  register it once (`ork init --agent claude`, or codex, gemini, antigravity, opencode). A client with MCP Tasks
  (Claude Code) gets a task for `ork_delegate` that completes with the result: no `ork_wait` loop
  needed. `ork_wait` returns within 50 s (600 for Claude Code): call it again while
  `data.timed_out`. For a plan, `until: "change"` returns as soon as something happened;
  `ork_result` with no job lists everything that's open.
- `ork skill install AGENT`: people install the orkestr8r skill (the short form of this guide) with it, once. `ork license`: whose work is in ork.

## Exit codes

- 0: done (for `run`: the checks passed)
- 1: error (a bad order, the server down, git trouble)
- 3: waiting for you: a job asked, or a plan has an order held
- 4: finished, but the checks failed or the model gave up; the report says which
