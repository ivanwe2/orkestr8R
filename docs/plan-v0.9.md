# Plan: v0.9, the chief decides, ork does the legwork

Drafted 2026-12-23, after v0.8.0. Ivan: "reduce any of the left over friction", "improve the plan drafting",
and "what would you like this project to do and have that it currently doesn't do?", asked of the chief
itself, since agents like it are who ork is for. Then, on the first version of this plan: "be even more ambitious
[…], reducing the token spend from 50% to 20% or lower".

**v0.9 is meaningful when this works:**

> In a project that isn't ork, the chief writes down what it decided, and nothing else by hand. ork turns that
> into a plan, runs it, has it reviewed, fixes what a test proves wrong, and asks the chief about the rest. The
> chief wrote a fifth of what the agents wrote, or less, and Ivan keeps the result.

## Why: where the chief's work goes

Measured on the chief's own session and ork's logs, 2026-12-21 to 23.

| Plan | Before the run | ork's run | After it | The chief wrote, per token of the agents' |
|---|---|---|---|---|
| the war room, 14 orders | 22 min | 55 min | 23 min | 0.41 |
| widen a held order, 9 | 28 min | 25 min | 8 min | 0.57 |
| a simpler page, 6 | 16 min | 10 min | 12 min | 0.52 |

**The run isn't the bottleneck any more; the chief is, before it and after it.** What it did there:

| What the chief did | What it says |
|---|---|
| Wrote 25 scripts to build, change or read a plan. A third of the last plan's context was the same text in every order | JSON is a bad format to write a plan in, and there's nowhere to say a thing once (T03) |
| Skipped `ork plan draft` for the last two plans | A draft from a sentence doesn't know what was decided. Correcting it cost more than writing it (T06) |
| Read 1.6 MB of source and 0.7 MB of diffs itself; used `ork ask` twice for real work | It answers in prose, about files you have to name. The chief needs the exact lines, and to be told where (T04) |
| Wrote 41 loops that wait for something, and 39 commands that only read `.ork/`'s files | ork doesn't say how a running job is doing, or wake you when something changes (T07) |
| Dug through logs for every job that ran out of turns | ork stops such a job without running its checks. 17 of them had written code; two had every check passing after their last edit (T08) |
| Reviewed every change, and found something in most that passed its checks | Tests don't see it. A second model might (T05) |
| Left four jobs' worktrees open since 2026-12-10 | Nothing says what's still open (T07) |
| Used ork on ork: 167 of the laptop's 238 jobs. The other 71 ran in small repos made to try it | Nobody knows how it does on a real project, or for someone who starts from the README (T02, T10, T12) |

**What the chief writes is a fifth of what it costs.** The same three plans, at the list prices of Claude Opus
5.6 (`scripts/chief-cost.mjs`):

| | Tokens | Cost | What makes it smaller |
|---|---|---|---|
| Written | 269,000 | $5.38 | About 57% was thinking: what to order, whether a change is right. A draft, a review and a proof do part of it (T05, T06, T09) |
| Taken in | 931,000 | $7.45 | Exact lines instead of files, findings beside a diff (T04, T05) |
| Read again, at every step | 64,400,000 | $12.89 | Fewer steps: 159 for 29 orders. A smaller context: it was 400,000 tokens on average, much of it about earlier work (T07) |
| **29 orders** | | **$25.72** | $0.89 an order |

Writing less alone would leave four fifths of the bill, so the first mark below has two numbers.

## Tried before planning

Each idea was tried by hand on old work, where the right answer was known. $0.34 in all; the lists are in
docs/dogfood/v0.9.md.

| Idea | What was tried | Result |
|---|---|---|
| **A cheap model reviews the change** | seven merged changes, with 18 things the chief had found in them by hand | DeepSeek V4.1 Flash found 10 of the 18, for $0.18. That includes two that only pictures had shown the chief, read from the CSS. Muse, free on the local box, found 6; together they have 12. About two thirds of DeepSeek's findings were right. **And both found bugs nobody had seen, still in v0.8.0** (#222) |
| **A cheap model finds the code** | four real questions; the answer is places (file, from, to, why), no prose | 30 to 50 s and under a cent each; 2 to 3 minutes and free on Muse. Every range checked was exact |
| **A draft from decisions** | 300 words: the pieces, and what's decided about each | four orders with the right functions, lines and test names, and four sensible questions. One mistake |
| **A second model checks the draft** | that draft | found that mistake in 54 s for $0.01, and a test that couldn't pass. About half of its six findings mattered |
| A warning when a scope misses a file | all 145 old orders, from the names they mention | **not built:** it flagged 45 orders, to catch 3 of the 5 that did miss one |

Two things to know from the trials: DeepSeek read until it was told to stop (at 80% of its turns), and the one
review that was mostly wrong was about code that came with another order, not merged yet.

## How to work from this file (agents: read this first)

The rules of docs/plan-v0.7.md, "How to work from this file", hold here too. Two more:

- **Build it with ork, and with v0.9's own pieces as soon as they're in.** T03 has a draft already
  (`.ork/drafts/4wbr.json`; it needs one correction, in T03).
- **The chief reviews first, then reads ork's review** (from T05 on), and writes down both counts. That's how
  we learn how far to trust it.

## Progress

- [x] T01 The bugs the trial reviews found (#222), and Apply on Windows (#216)
- [x] T02 A first look at another project
- [x] T03 A plan that's quick to write, and to read
- [x] T04 `ork ask` finds the code by itself · explain
- [x] T05 `ork review`: a second model reads the change before you do · explain
- [x] T06 A draft from your decisions, checked by a second model
- [x] T07 See what's going on: a running job, the next change, everything open
- [x] T08 A stuck order: its checks run, and you can finish it yourself (#218)
- [x] T09 A finding that's proved gets fixed; a report for the pull request · explain
- [x] T10 Setup and README for someone new
- [x] T11 Guide, skill, MCP, dashboard, war room
- [x] T12 The test in another project, and v0.9.0

```mermaid
flowchart LR
  T04 --> T05 --> T06
  T03 --> T06
  T05 --> T09
  T02 --> T10
  T01
  T07
  T08
  T06 & T07 & T08 & T09 & T10 --> T11 --> T12
```

## Done when

1. **The chief costs a fifth**, from the first word of the plan to the pull request, on a plan of five or more
   orders: it writes **at most 0.20 tokens per token of the agents'** (it was 0.41 to 0.57), and all it reads
   and writes comes to **at most $0.18 an order** at the same list prices (it was $0.89).
2. **No detours:** that plan takes the chief **at most 20 steps** (it was 43 to 79), with no script around
   ork, no wait loop, and nothing read in `.ork/`.
3. **ork's review finds at least half** of what the chief's own review finds, for under $0.30.
4. **That plan is in a project that isn't ork, and Ivan keeps the result.**
5. **Someone who isn't Ivan** gets from the README to a first applied change in 15 minutes, with no help.

**How it came out** (two features in localdub, 2026-12-24; docs/dogfood/v0.9.md, T12):

| Mark | Result |
|---|---|
| 1, tokens written | 0.197 on eight orders, met. 0.23 on four orders, just missed |
| 1, cost | **missed:** $1.80 and $1.29 an order. The session's own tools and skills cost more than $0.18 before any work |
| 2, steps | **missed:** 140, then 51 after the fixes |
| 3, the review | **missed:** 7 of 18 in one run (T05); two models' runs together, 9 |
| 4, another project | met: Ivan merged the queue (localdub#67) |
| 5, someone else | open: it needs this release |

## Not in v0.9

- **A scope warning in `ork plan check`.** Tried, too noisy (above). `--scope --keep` handles the rare miss.
- **Findings that hold a merge, or that fix themselves unproved.** About two thirds of a review's were right in
  the trial, half of a draft check's. A test proves one (T09), or the chief picks it.
- **A review instead of the chief's own.** The merge policy stays as it is.
- **Agents that start agents** (#186), other agent CLIs as workers, starting work from the war room, the macOS
  sandbox (#143), a picture as a check: nothing measured needs them for the marks above.
- **v1.0 is the announcement**, once these marks hold. What else it needs is Ivan's to say.

## Decisions made for v0.9 (also in docs/decisions.md)

- **The model points, ork quotes.** `ork ask` answers with places, and ork prints those lines from the disk. A
  model can point to the wrong place; it can't misquote.
- **A finding is an opinion, so it holds nothing up and changes nothing.** A failing test is proof: a
  verifier's holds an order, and one that shows a finding gets it fixed.
- **What's checked is what's handed in.** Places, findings and drafts are all a `finish` whose answer ork
  validates and sends back when it's wrong: one mechanism (`FinishHandler`), no new loop.
- **A job that ran out isn't `passed`, even when its checks pass.** It never said it was done, and the missing
  part may be the test. ork says "its checks pass", and the chief takes it with one command.
- **What a plan file says once is folded in once.** What's read (`PlanFile`) and what runs (`Plan`) are two
  types, so it can't happen twice.

## Tasks

### T01 · The bugs the trial reviews found (#222), and Apply on Windows (#216)

**Branch** `fix/trial-reviews` · **Depends on** nothing · **Who** any, the escalation one frontier

- #222 lists five, each with its place. A test for each that can have one.
- An empty reply (no text, no call) goes into the conversation with a few words in place of nothing ("(empty
  reply)"): no server gets an empty message, and the roles still alternate, which some chat templates
  insist on. Tested on the fake server, and once against Mistral.
- An escalated job: the new rung carries the plan's id, and the message goes out once, from the last rung,
  under the id the job was started as. None when you're watching, as for any job in the foreground.
- **#216:** once the work has landed, a folder that can't be removed is a `worktree_left` warning that names
  it, in `ork plan apply` and `ork apply`, and the plan or job is `applied`.

**Acceptance:** `cargo test --all-features --test it -- grunt:: notify:: tui:: doctor:: apply:: plans::`, the
web checks, and an Apply on Windows with a terminal sitting in a job's folder.

### T02 · A first look at another project

**Branch** `docs/first-look` · **Depends on** nothing · **Who** frontier

Before building more: [localdub](https://github.com/ivanwe2/localdub) (Ivan agreed on 2026-12-23), cloned
fresh. It's public, it isn't ork, and it has a Python engine, a Rust server and a React page, each with tests
that need no GPU. Set ork up from the README alone, as someone new would, with the released binary. Then one
small real order from its issues, and one `ork ask`.

- Write down every stumble in docs/dogfood/v0.9.md as it happens: what the README said, what happened, how
  long.
- Fix nothing on the way, except what stops the test. What's found goes into T10, or an issue.
- Its server is one job at a time, and its GPU models run on the same box as Muse: nothing here starts a dub.

### T03 · A plan that's quick to write, and to read

**Branch** `feat/plan-files` · **Depends on** nothing · **Who** any, through ork from the draft

- **Said once:** a plan takes `context`, put before each order's own, and `defaults` (`role`, `kind`, `paths`,
  `checks`, `max_turns`, `max_repairs`, `max_minutes`, `max_tokens`, `max_cost`, `escalate`, `ask`, `verify`,
  and T05's `review`). An order's own field wins, an `"escalate": false` too; its own `paths` or `checks`
  replace the default's, they aren't added to it.
- **Two types:** `PlanFile` is what's read, `PlanFile::resolve() -> Plan` what runs. plan.json holds the
  `Plan`, so the scheduler, the dashboard and the war room don't change. The plan's folder keeps the file as
  given (`file.json`): `ork plan add` folds the same context and defaults into the new order. Folding works on
  the plain data, before it's typed, so an order's own `false` or empty list wins. (The draft resolved a plan
  that was resolved already, which repeats the context.)
- **A key nothing reads is a problem of `ork plan check` and `run` too**, as it was for a draft: a `depends_on`
  for `needs` was dropped without a word.
- **TOML:** `check`, `run`, `add` and MCP's `file` take a `.toml` file; on stdin, anything that doesn't start
  with `{`. The same fields and validation, and an error names the line. JSON stays.
- **Drafts are written as TOML**, long texts as multi-line strings. The model still hands in JSON.
- **`ork plan show FILE|ID`:** a plan as text: its checks, the shared context once, then each order in running
  order with its needs, role, scope, paths, checks, goal and own context. `--json`: the resolved plan.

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

**Tests:** each field folded in, and won by the order's own; an unknown key in `defaults`; `add` gets the
context once; the same plan from TOML and JSON resolves alike; a broken TOML file names the line; `show` says
the shared text once.

**Acceptance:** `cargo test --all-features --test it -- plans:: draft:: mcp:: guide:: web::`

### T04 · `ork ask` finds the code by itself · explain

**Branch** `feat/ask-places` · **Depends on** nothing · **Who** frontier

- **`ork ask "QUESTION"` with no `--path`** starts a read-only job. Its `finish` hands in `{ answer, places:
  [{ path, from, to, why }] }`: the answer in a few sentences, and where to look, in reading order.
- **ork checks the places:** the file exists and isn't a secret one, the lines are there, at most 12 places.
  What's wrong goes back to the model, as a draft's problems do; after three tries the right ones are kept. A
  place longer than 80 lines is cut, not refused: it points to the right code all the same.
- **ork prints the lines itself**, numbered, from what the job read (your uncommitted work included), up to
  `--lines N` (400) in all; past that, only `path:from-to` and why.
- With `--path` it stays what it is: one request about those files.
- MCP: `ork_ask`'s `paths` become optional. Its description says what you get: exact code, not a summary.
- **The shared part** is a `FinishHandler` for an answer in a set form, with its problems sent back. `Drafter`
  is the first of the kind; T05 and T06 use it too.
- **Explain:** why the model points and ork quotes; what a validated answer changes compared with a prompt
  that asks nicely.

**Tests:** places printed from the disk, not from the reply; a file that isn't there and a range past the end
are sent back; a secret file is refused; uncommitted lines are shown; the line budget; `--path` as before.

**Acceptance:** `cargo test --all-features --test it -- ask:: draft:: mcp:: guide::`, and the four questions
of the trial again.

### T05 · `ork review`: a second model reads the change before you do · explain

**Branch** `feat/review` · **Depends on** T04 · **Who** frontier

- **`ork review JOB|PLAN [--role R]`:** a read-only job is given the order (goal and context) and its diff,
  secret files left out, with the change in the code it reads. It hands in at most six findings, `{ path,
  line, what, case }`: what's wrong, and the exact case in which it shows. Nothing on style.
- **What it's told to look for** comes from the trial: what the order asks for and isn't there; a case the
  code gets wrong; text that says what the code doesn't do; a helper that exists already; a test that would
  pass without the change; a mistake in the order itself.
- **Another model than the author's**, picked as a verifier's is (`verify::pick_role`).
- **In a plan:** `"review": true` or `{ "role": NAME }`, the plan's or an order's. It starts when the order
  has merged, beside the next orders, and doesn't hold them. It's told which orders aren't in yet and what
  they'll do, so that it doesn't report their work as missing. The plan is `done` when its reviews are in too,
  or have run out of time.
- **Where it shows:** the report's `review: { job, findings }`, a `review` event, and `ork plan status` and
  `ork_result`, numbered through the whole plan. No findings and no answer are two different things, and it
  says which.
- **Settled by measuring:** 40 turns (with 25, two of seven gave no answer), and in its last three a read-only
  job is offered only `finish`. Still open: whether a second reviewer is worth it. Two runs of the same model
  found 9 of the 18, one found 6 or 7.
- **`ork review --since REF`** reviews your own branch: what the chief writes by hand needs a second pair of
  eyes as much.
- **Explain:** an opinion and a proof, side by side with verifiers; why a fresh context finds what the
  author's can't.

**Tests:** findings are validated and sent back; a review never holds a merge; the author's model isn't picked
when there's another; a review that gives up says so; a plan waits for its reviews and no longer than their
limit; a cancelled plan stops them.

**Acceptance:** `cargo test --all-features --test it -- review:: plans:: scheduler:: mcp::`, and the trial's
seven changes again (docs/dogfood/v0.9.md): at least 9 of the 18.

### T06 · A draft from your decisions, checked by a second model

**Branch** `feat/draft-outline` · **Depends on** T03, T05 · **Who** frontier

- **`ork plan draft --from FILE`** (`-`: stdin), with or without a goal: your notes on the pieces and what's
  decided. The model is told that the pieces, their ids and the decisions stay, and that its part is what can
  be looked up: signatures, lines, every file a change touches, tests, checks. Where the code contradicts a
  decision, it says so in its questions and doesn't change it.
- **A second model checks the draft against the code** once it validates: wrong names, a missing file, steps
  that contradict each other, a check that proves nothing, a test that expects the wrong thing, an order
  that's too big for one go. On by itself when the pool has another model; `--no-check`.
- **What it finds goes back to the drafter by itself**, once, in the same conversation: it still has the
  code in its head. (The first spec had the chief pick the findings with `--take 1,3`: a step more for
  nothing, since the drafter can tell a wrong finding from a right one.) A valid draft is never lost to it.
- **`--run`:** the plan starts right away when a second model has read the draft and there are no open
  questions. Else it waits for you, as a draft does now. Nothing lands before `ork plan apply` either way.
- **`ork plan draft --revise DRAFT "what to change"`:** the drafter goes on in the same conversation (as a job
  goes on after `ork answer`), with the file as it is now, your edits included. The new draft is a file of
  its own; the one before stays.
- **An answer in a set form has a field of its own** in the `finish` tool. 21 of 26 reviews first handed in
  without the form, because it was asked for in prose, inside a field called "summary".
- MCP: `ork_plan_draft` takes `from` and `revise`; the report has the findings and the questions.

**Tests:** the outline reaches the model as decisions; findings come back with the draft; `--run` starts a
clean draft and holds back one with a question or a finding; `--revise` keeps an edit made by hand; the
version before is there; a check that gives up doesn't lose the draft.

**Acceptance:** `cargo test --all-features --test it -- draft:: mcp::`; then T07 to T09's own plans start this
way, and the edits are counted.

### T07 · See what's going on: a running job, the next change, everything open

**Branch** `feat/status` · **Depends on** nothing · **Who** any

- **A running job:** `ork status JOB` says `turn 12 of 60 · 4 min of 40 · context 31% · 78 t/s`, the files
  changed so far, and its last five steps in words. Now it repeats the goal. `ork plan status` has the first
  line for each running order. `data.progress` in the JSON.
- **The next change:** `ork plan wait ID --change` returns as soon as an order has merged, is held or asks, a
  review is in, or the plan ends, and says which: everything since `--since CURSOR` at once, so that nothing
  between two waits is missed and no step is spent on each. MCP: `ork_wait` with `until: "change"`.
- **Longer waits where the client allows it:** `ork_wait` returns within 50 s because of clients that stop a
  call at 60. For Claude Code, which has no such limit (docs/ideas.md, "MCP"), 10 minutes, also by default.
- **`ork status` with no job: everything that's open**, each with its next command: questions, held orders,
  plans and jobs to apply, drafts not run, what's running, and what was left behind (a worktree whose job
  ended over a week ago). It's what an agent asks first in a new session. MCP: `ork_result` with no job.
- **A fresh session can take a plan over.** Every step reads the chief's whole context again, and after a day's
  work much of that is about something else. So `ork status` lists what's open, `ork plan show ID` has what was
  decided (the notes the plan was drafted from), and `ork plan status ID` ends with the next command. The status
  itself stays short, since a chief asks for it again and again: a line per finding, `--findings` for all of it.
  The guide says when it's worth starting fresh.

**Tests:** progress from a job's events; `--change` wakes for each kind, and `--since` misses none; nothing
open says so; an old worktree is named with its `ork discard`.

**Acceptance:** `cargo test --all-features --test it -- jobs:: plans:: follow:: mcp::`

### T08 · A stuck order: its checks run, and you can finish it yourself (#218)

**Branch** `feat/stuck-orders` · **Depends on** nothing · **Who** frontier

- **A job that runs into a limit runs its checks once**, if it changed files: turns, minutes, tokens, cost, or
  repeating itself. It stays `gave_up`; the report has the checks and `checks_pass`. An order that can write
  is told at 80% of its turns to finish too, as a read-only one is.
- **A job that goes round in circles is told, then stopped.** Counted since it last changed a file: calls it has
  made before with the very same arguments, all of them together (a job goes round between files: in the four
  that did, no single call came more than 4 times). In 190 jobs that passed, none got past 3. So: at 4, it's told
  that it's going round, and to write its change or to call finish with what blocks it in `open_questions`; at 8,
  it ends `gave_up`, `circling: FILE`. (Until now only the same call twice in a row was noticed.)
- **`ork status JOB` on a job that didn't pass** says what's wrong without its logs: the failing check's lines
  that matter, what it did last, its worktree, and the moves.
- **`ork plan retry PLAN ORDER --fixed`:** you finished it in its worktree. ork commits what's there (secret
  files refused), runs the order's checks, and merges it if they pass; if not, it stays held and says what
  failed. It also takes a job that ran out with its checks passing. Files outside the order's scope are
  allowed and named. The scoreboard doesn't count it as the model's (`rechecked` does that).
- **`ork answer JOB "yes" --scope FILE`:** a grunt that asks whether it may change a file outside its scope can be
  given it. (Added while building: it came up three times in this version alone.)
- `ork plan status` offers `--fixed` for a held order whose job didn't pass, with the worktree's path. MCP:
  `ork_plan_act` with `fixed`.

**Tests:** the circling guard: told at 4, stopped at 8, counted again from zero after a change to a file; checks
after each limit, and none when nothing changed; uncommitted work lands and isn't lost when
a check fails; a file outside the scope is named; a new worktree file that's a secret is refused; `--fixed`
doesn't go with `--same-job`, `--keep`, `--role` or `--context`.

**Acceptance:** `cargo test --all-features --test it -- grunt:: checks:: plans:: scheduler:: mcp::`

### T09 · A finding that's proved gets fixed; a report for the pull request · explain

**Branch** `feat/plan-fix` · **Depends on** T05 · **Who** frontier

- **Prove it:** each finding of a plan's review goes to a verifier that's told only this one: write the test that
  fails because of it, or say why there's none. A failing test is proof, and ork adds the fix by itself: an
  order with the finding, the test, and the scope and checks of the order it's about. It merges like any other,
  with the test, so what was found stays found.
  - What no test can show (a style, a text, a wrong idea) stays an opinion, and the chief picks.
  - Limits: three such fixes in a plan, one round (a fix's own review only reports), and each job's
    `max_cost`. `"review": { "prove": false }` leaves it out. One proof at a time: each is a build more beside
    the orders, and a later one sees what the fixes before it changed.
  - The prover is the review's model when you named one, else picked as a verifier is.
  - A fix nobody asked for never makes the plan wait: one that fails is dropped, and its finding says so.
  - The report and `ork plan status` name each one: the finding, the test, the fix. The chief still reads them,
    since a test can also "prove" a wrong finding by asking for the wrong thing.
  - **Tried first** (docs/dogfood/v0.9.md): 6 of 7 right findings proved, none of 3 false ones, for a cent each.
    Two that were true but not wanted were proved as well, each from a loose sentence in a doc or an order. So
    the test quotes what asks for it, ork checks that the quote is there, and the report shows it beside the
    fix: that's what the chief has to judge.
  - **The quote is from before the proof:** the order the code was made for, or a file as it was when the prover
    started. Never the finding, and never a file the prover wrote. (The first version looked in the prover's own
    order, which has the finding in it; the first plan that used it "proved" two findings with the reviewer's
    own words.)
  - **A failing check alone is no proof**, a test that doesn't compile fails too. The verifier hands in the test's
    name and the message it fails with (a form, T04's mechanism); ork finds both in the check's output.
- **`ork plan fix ID 1 3 4`** adds an order that fixes those findings: their text, the goals of the orders
  they're about, those orders' scopes and checks. `--note "…"` adds your own words, or replaces the numbers.
  It works on a plan that's `done`: the plan goes on, and the fix is merged, checked and reviewed like any
  order.
- **`ork plan report ID`:** Markdown for a pull request or a log: what each piece did, the findings and what
  came of them, the questions still open, and the numbers (time, work, width, first-try passes, tokens and
  cost by model). `--json` has the numbers.
- MCP: `ork_plan_act` with `fix`; `ork_result` with `report`.

- **Explain:** what a proof changes: which steps a harness can take without anyone's judgment, and why that
  has a limit on rounds.

**Tests:** a proved finding is fixed once and its test is merged with it; an unproved one changes nothing; the
limits; a verifier that gives up leaves an opinion; the order `fix` writes validates and has the right scope;
a finding that doesn't exist; a done plan goes on; the report of a plan with a retry, a drop and a fix.

**Acceptance:** `cargo test --all-features --test it -- plans:: review:: verify:: scheduler:: mcp::`

### T10 · Setup and README for someone new

**Branch** `docs/start-here` · **Depends on** T02 · **Who** frontier

- **The README starts with what ork is for and how to start.** Its setup is at line 251 now, after the news of
  seven versions. Those go to a CHANGELOG.md.
- **Two ways in, side by side:** you have a local model, or you only have an API key. The second needs no GPU
  and is the faster test.
- **What T02 found** (docs/dogfood/v0.9.md), fixed in the tool first and explained in the README only when it
  can't be:
  - `ork init` reads the model's window from the server and writes `context_tokens`; `ork doctor` warns when the
    config's is a small part of what the server reports, as it does now when it's more.
  - The guessed commands come from the folders one level down too, each as it's run from the root
    (an allowed command is a prefix, so `cargo test` allows `cargo test --manifest-path server/Cargo.toml`), and `ork doctor` says when the
    list is a guess.
  - A refused command says how to allow it: the line for `ork.json`, or `ork init --allow "npm test"`, which
    writes it.
  - ork's own `ork.json`, not committed, doesn't count as uncommitted work.
  - A server is named after its host (`openrouter`), not `box`.
  - A job gets the packages you have installed (`node_modules`, `.venv`) by default, as links, unless it may install
    some itself or runs in a container. Nothing installed: a warning before the check fails.
- Then time it: a clean folder, the released binary, a stopwatch, and someone who hasn't seen ork.

**Acceptance:** `cargo test --all-features --test it -- init:: doctor:: config:: scaffold::`, and the stopwatch.

### T11 · Guide, skill, MCP, dashboard, war room

**Branch** `docs/v0.9` · **Depends on** T03 to T10 · **Who** any

- The guide's plan section starts from decisions: `draft --from`, `show`, `run`, `wait --change`, findings,
  `fix`, `apply`, `report`. It shouldn't grow: what those replace goes.
- The rule in the skill, in `ork init --agent` and in this repo's CLAUDE.md, "ask about big files instead of
  reading them", becomes "ask where it is, read what comes back".
- The dashboard and the war room show findings on a job and a plan, and "checks pass" on a job that ran out.
  Words in `web/src/words.ts`; look at pictures, phone and wide.
- **Over MCP a plan is a brief** (added while building): the whole state of T06's plan was 16 KB and T07's 19, 13 of
  it findings, on every call and every turn after. Now one line per finding, and `ork_result` with `findings: true`
  has them in full. What a passed check printed is left out too.

### T12 · The test in another project, and v0.9.0

**Branch** `release/v0.9.0` · **Depends on** T11 · **Who** Ivan and frontier

**The feature: localdub's queue** ([localdub#46](https://github.com/ivanwe2/localdub/issues/46)). Today it
dubs one video at a time and refuses a second. A 13-minute video took about 35 minutes, so several are a
night's work.

- Drop in several videos or links, each with its channel; they run one after another. The list can be reordered,
  and an entry taken out.
- A run that needs a review steps aside and the next one starts; in the morning the reviews are waiting. Or, set
  per entry, it goes through without stopping (the engine can already).
- It survives a restart: the queue is a file, like everything else there.
- It's the server (Rust), the page (React), the guides and their tests: five orders or more, two languages,
  and nothing that needs a GPU to test.

The chief works in a **fresh session** in that project: decisions in, a pull request out. The five marks under
"Done when" are measured and written down in docs/dogfood/v0.9.md, the missed ones too. **Ivan's part:**
whether he keeps the queue, and someone to try the README. Then the release, as v0.8.0 was.

## Risks

| Risk | What we do |
|---|---|
| Reviews cost time at the end of a plan (1 to 12 min each in the trial) | They start as each order merges, on whatever is free, with fewer turns. Measured in T05 |
| The chief trusts the review and stops looking | It reviews first and compares, for all of v0.9. The merge policy doesn't change |
| Wrong findings waste the chief's time | At most six, each with a place and a case. Count the wrong ones; if more than half are, change the instructions before adding anything |
| The chief's fifth is reached by leaving work out | Mark 4: Ivan keeps the result |
| A fifth is a guess: no plan has come near it | T07 to T09's own plans are measured the same way, so there's a number before T12. A mark that's missed is written down as missed |
| A test "proves" a finding that's wrong, and ork fixes what wasn't broken | The trial decides whether it's built; three fixes at most, each named; the chief reads them |
| Twelve tasks | T09's report, T07's longer waits and T03's `show` can go to v0.9.1 without hurting a mark |
| A paid model's bill | Every paid role has a `max_cost`; reviews go to the local box when it's up |
