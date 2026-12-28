# Decisions

Newest first. Each line: what was decided, and why. Open questions at the bottom.

## 2026-12-29

- **A release's tag is final** (Ivan: "make sure the repo is safe"). GitHub refuses to move or delete a `v*` tag, for everyone: `ork update` and the install lines trust what's behind it. A broken release
  gets a new version. And `main` also needs the war room's check to be green.
- **1.0.1 doesn't wait for the testers.** What a review found on the first day would have been in their way.

## 2026-12-28

- **v1.0.0 comes before the testers, not after** (Ivan). What they find is fixed in 1.0.1 and so on. The names were gone through already (T09, below), and one that
  still turns out wrong can get a better one with the old one read until 2.0. The announcement waits for them.
- **What stays until 2.0 is a table on top of docs/cli.md,** and what may change stands right below it, so that nobody relies on a text or on a file in `.ork/`.
  Defaults are in it, ork's own numbers aren't: how many turns are enough changes with the models. A security hole is closed even if that breaks something.

## 2026-12-27

- **The names of 1.0** (T09 of docs/plan-v1.0.md; Ivan decided all eight). Old names go on being read until 2.0, and the help doesn't show them.
  1. **No role has to be called `grunt`.** An order that names none gets the only role there is, else `grunt`; with a pool, one of the pool. `ork init` calls
     a role after its model. Your user file goes before a repo's here: a cloned repo that brings a role called `grunt` would otherwise get your orders.
  2. **`ork plan merge PLAN ORDER`** is the one way to take what's in a stuck order's folder, where `retry --fixed` and `--same-job` were two. `retry` always means
     that a model does it again. `merge` runs the job's checks if anything changed there since it passed, so nobody has to say which case it is.
  3. **`ork plan resume`** instead of `ork plan run --resume`, and **`auto_retries`** in a plan instead of `recover`, which didn't say what it counts.
  4. **`max_total_tokens`** for a job's budget. Everywhere else `max_tokens` is the length of one reply. The reason a job gives when it's used up has the new name too.
  5. **`ork --help` in groups,** the six commands someone needs first on top. A test puts each new command into one.
  6. **What a job's commands leave outside its `write_scope` is said, not taken out** (#298): a check may have passed because of it. And the model can delete what
     its commands made, which it had tried in vain.
  7. **Jobs' folders stay in `.ork/worktrees`** for now (#295), but that isn't promised: a job's `worktree` (in `ork status JOB --json` and in its `start` event) says where its folder is.
     So they can move beside the checkout in a 1.x if your own test runner's trouble with them turns out to matter.
  8. **`duration_s`, `seconds`, `max_minutes`** stay as they are. Each says its unit, and renaming fields that every script reads costs more than it gives.
- **Each command in the native sandbox has a supervisor, and nothing outlives a command** (v1.0 T10). A process that a command left running stayed
  confined, but ork, which isn't, went on working in the same folder. It could put a link to one of your files in the way at the right moment, and
  ork read or wrote that. Opening files more carefully would have mended the model's tools, not git, which ork runs there too. So the
  processes go: on Linux they become the supervisor's own children (a subreaper), on macOS the command's profile has a mark to find them by.
- **A third module may use `unsafe`:** src/sandbox/marks.rs, macOS only. Asking the kernel whose sandbox a process is in takes one C function with
  no Rust wrapper, which Apple doesn't document (browsers use it). Without it a command's process group is still killed, and `ork doctor` says what's
  missing. The other two are Windows'.
- **`worktree.setup` runs in the sandbox where a model has worked.** Who typed a command isn't who wrote what it runs.
- **A repo's `ork.json` may put a role of yours on another model, and ork says so.** Refusing it would have broken teams' files, and our own.

## 2026-12-26

- **v1.0 begins with projects that aren't ours** (docs/plan-v1.0.md, drafted again). The first plan went from a page about local models straight to strangers. A
  trial on six projects showed what they would have met: one of six worked, and in one "passed" was false. So that's fixed first, and tried on twenty.
- **The number on wide work comes before the promise,** not with the announcement. If it's bad, it says what to change.

## 2026-12-25

- **Nobody asks GitHub's API any more** (v0.9.7 T05): not the install scripts, not `ork update`. It answers 60 times an hour per network. The
  project's feed of releases and the `.sha256` file beside each download say the same without a limit. Both come from the
  release, as the API's digest did: they protect against a broken or swapped download, not against someone who can publish a release.
  For releases before v0.9.6, which have no such file, there's the download by hand; a way back to them through the API wasn't worth keeping.

## 2026-12-24

- **v0.9.0 is released** (Ivan) with two marks missed by a lot, the chief's cost and its steps. The numbers are in
  docs/dogfood/v0.9.md. It waited for the fixes from the first outside run and a second run (Ivan: "lets proceed").
- **The cost mark was the wrong one.** A Claude Code session costs more than $0.18 an order before any work, for its own
  tools and skills. What matters is what the same feature costs without ork, and nobody has measured that.
- **The Linux files are static (musl), and the Mac ones hold nothing up** (#246): v0.8.0's file didn't start on Ubuntu
  22.04 or Debian 12. GitHub's Macs can be busy for long, so theirs are added to the release when they're done.
- **v0.9.5 comes before v1.0** (Ivan's idea). First what we can do ourselves: the number, fewer steps, one line to install.
  Then other people try it, and only then does ork promise what stays the same: what they trip over may need to change.
- **ork didn't pay on the feature we measured** (localdub#54: $5.39 with it, $5.56 without, nearly twice the time, the same quality).
  It takes over the writing, and that's a third of the bill. So the next work is on what the chief reads and how often it
  steps, and there's no announcement before it's measured again.
- **The setup menu and giving a server back come into v0.9.5** (#240, #236; Ivan found the first plan short). Where a key
  is kept belongs before 1.0, since `ork.json` is part of what 1.0 promises.

## 2026-12-23

v0.9, planned (docs/plan-v0.9.md), from what the chief did by hand in the last plans:
- **The theme is the chief's own work, and a project that isn't ork** (Ivan: "reduce any of the left over
  friction", "features you can actually use"). For each token the agents wrote, the chief still wrote 0.41 to
  0.57, most of it before and after the run. The mark is 0.20 (Ivan: "20% or lower").
- **The mark counts what the chief reads too.** What it writes was a fifth of its cost at list prices; half was
  its own context, read again at each of 159 steps. So: at most $0.18 an order (it was $0.89) and 20 steps.
- **The outside test is localdub, and the feature its queue** (localdub#46): videos dubbed one after another,
  overnight. Ivan agreed on the project and left the feature to the chief.
- **Ideas were tried on old work before they were planned.** A cheap model's review found 10 of the 18 things
  the chief had found in seven changes, and bugs nobody had seen (#222). A warning about files missing from a scope
  flagged 45 of 145 orders to catch 3, so it isn't built.
- **A review is an opinion and holds nothing up; a verifier's failing test is proof and does.** So a finding that
  a test proves may be fixed without asking, if the trial in v0.9 T09 holds.
- **A finding that a test proves gets fixed without asking** (tried on twelve old claims: 6 of 7 right ones proved,
  none of 3 false ones). The test has to quote what asks for it, since a loose sentence can be "proved" too.
- **For "where is it?", the model points and ork quotes:** it hands in places, ork prints those lines from the disk.
- **A job that ran out of turns isn't `passed` even when its checks pass:** it never said it was done. ork says
  that they pass, and the chief takes it with one command.

- **v0.8.0 is released** (Ivan): the war room, and `ork plan retry --scope --keep`. He watched and applied a
  plan of nine orders from his phone (docs/dogfood/v0.8.md).
- **The page has plain words of its own** (v0.8 T06, after Ivan found it "a bit confusing"): pieces that are
  done, stuck or need you, for orders that are `merged`, `held` or `waiting`. One file translates; the
  commands, the API and the logs keep theirs, so agents and scripts see no change.
- **A retry can keep the last job's work, but only when that job didn't pass** (#203): what stopped a job that
  passed is on the plan's branch, and its own work doesn't have it.
- **The war room is a page that asks, not a socket that pushes** (v0.8 T01): `GET /api/state` once a second,
  about 40 ms for 150 jobs. There's no connection to lose when a phone sleeps, and no daemon.
- **Its key goes in a header, never in a cookie or the address** (v0.8 T01): cookies on localhost go to every
  port of it. The link has it after the `#`, which browsers don't send. A new one at every start.
- **The page can't start work or bring a command** (v0.8 T01): `add` and `--plan-check` are left out. A
  stolen link can land or throw away work that exists, not run programs.
- **The built page is committed** (`assets/web/`), so `cargo build` and the release need no Node.
- **v0.7.0 is released** (Ivan): everything in docs/plan-v0.7.md. Its main test, one sentence in and one
  checked branch out, gave the war room: 14 orders in 51 minutes, the full suite green. One of its three
  marks was missed and the release says so: three or more agents ran for 22% of the time, not 50%
  (docs/dogfood/v0.7.md).

## 2026-12-22

- **ork's own notifications are an optional extra, not part of what v0.7 has to show** (Ivan: Claude Code
  "can be the driver with the notifications"). The chief waits on a plan and says when it needs you or is
  done; `notify` (T09) helps only when no chief's session is open, and stays off by default. The war
  room's access (below, 2026-12-09) doesn't change.
- **Jobs share one warm build cache as a read-only layer; it isn't copied to each** (v0.7 T05). The plan
  said copies, and that they cost the SSD nothing extra. Measured, lint and tests of this repo: from
  nothing 113 s and 2.5 GB written; from a copy 26 s and 3.2 GB; on a shared layer 24 s and 1.7 GB.
- **On Windows every container has its worktree at `/work/repo`**, not `/work/<job>`: the compiler's
  incremental cache is only good at the path it was made at (71 s without it).
- **Commands get `CARGO_INCREMENTAL=1`**: ork sets `CI=true` for them, which turns that cache off.
- **The warm cache is built from HEAD**, not from the job's base commit: a plan's has a model's work in it.
- **A plan whose own check fails before any merge waits at once** (v0.7 T07), unless every order that can
  merge first runs that check itself: then fixing it is what they're for. Its running jobs go on, since
  `--same-job` can merge them later.
- **A diff that ork shows another model leaves out secret files** (recovery and verifiers): its tools would
  refuse it those files, and the next role may be in the cloud.
- **After a broken merge, an order may change the files the others changed, and runs the check that
  failed** (found dogfooding v0.7: a rename broke a file another order had added meanwhile, and its
  recovery wasn't allowed to touch it). That's no more than the chief allowed the plan as a whole. Its
  own scope can't have those files from the start: they may not exist when it's written.
- **`ork doctor --parallel` advises more at once only for a fifth more in total** (v0.7 T06), compared with
  what it advised so far; the plan compared with the level just before, which gives up on several small
  gains in a row.
- **A notification is for someone who isn't looking** (v0.7 T09): only background plans and jobs send
  one, never a plan's own job or what you cancelled. A plan whose process stops with an error sends one
  too: nothing else would say that it stands still.
- **A `notify.url` that ork would never send to is a config error**, not a warning when the first message
  fails; the error doesn't show the URL (on ntfy, whoever knows the topic reads your messages).
- **One reply may be an eighth of the role's context** (8,192 to 32,768 tokens; it was 8,192 for every
  role). With three Muse agents thinking at once, one reply in every draft neared or passed 8,192.

## 2026-12-21

v0.7, planned (docs/plan-v0.7.md), from Ivan's answers and ork's own numbers:
- **The theme is one goal in, one checked branch out; the war room moves to v0.8.** It's meaningful
  when Ivan can type one sentence for a real feature, walk away, and come back to one tested branch of
  five or more orders, with three or more agents running at least half the time (Ivan: "that's exactly
  what I was envisioning").
- **No scouts for grunts**, though they were proposed first: jobs' contexts peak at 29k tokens
  (median). The bottlenecks measured are the chief writing orders and each job's cold build.
- **The local server is Ivan's to change** (several slots, maybe not llama.cpp): ork asks only for the
  OpenAI API with tool calls and usage, listed in the plan.

- **Debug builds keep line tables only** (`[profile.dev] debug`). Ivan asked whether Rust builds wear an
  SSD out. Measured, two builds side by side with 6 CPUs each: a cold test build wrote 3.1 GB, 2.0 GB
  with line tables (133 s and 118 s); one edited line and a rebuild wrote 1.3 GB, 0.7 GB with them.
  Backtraces keep their file and line.
- **v0.6.0**: the dogfood (docs/dogfood/v0.6.md) ran real plans on this repo and the scratch repo,
  and found four bugs, each fixed before the release (#181, #182, #183, #187). Two only showed in
  docker mode with slow checks, so CI now runs a whole plan in docker mode.
- **A plan is live as a job is**: `running` keeps its container, and its heartbeat is a task of its
  own, not a step of its loop.
- **Muse Glimmer 1.5 30B replaces Qwen4 35B as the local model** in Ivan's pool (his pick): one local
  role in the pool per box, since two would make llama-swap load models back and forth.

## 2026-12-11

What building v0.6 settled (T01–T13; the rest is in docs/plan-v0.6.md's "settled in the build"):
- **Ten MCP tools** (v0.3 had six): `ork_plan`, `ork_plan_act`, `ork_answer`, `ork_verify`. Plans
  reuse the job tools for their ids (`p-…`) rather than adding wait/result/apply/discard of their
  own; each description is context on every turn.
- **A verifier has no repairs, no climb and no `ask`**: a repair would "fix" its own failing test.
  A `held_up` verifier's job is discarded, a `found` one kept for its test.
- **The plan's checks run in the merge worktree in the sandbox** (when the repo has one), and the
  merge queue puts back whatever a check moved (the branch, HEAD, the `.git` file): the security
  review of T02.
- **A lock just let go can read as held for an instant** on Unix (a process forked by another
  thread holds the file until its exec): the plan's and the merge queue's locks wait up to 0.5 s.
- **The dashboard's plan rows aren't selectable**: every key acts on a job; `/plan ID` focuses one.

- **The answer to `ask` is the call's tool result** (v0.6 T08), not a user message as the plan
  said: the chat protocol wants a result for every tool call before the next request. The resumed
  run is the same job and the same conversation, rebuilt from the transcript; its report adds up
  both runs.

- **The chief's moves reach a plan as request files** (v0.6 T04): `ork plan retry`, `drop` and
  `add` check the move at once, then leave a file in `.ork/plans/<id>/requests/` that the plan's
  process applies at its next look. It keeps the process the only writer of the plan's state (it
  holds the state in memory and saves after every step, so a command writing `state.json` would be
  overwritten). With no process (a waiting plan), the move starts one.

- **No climb when the job's change made no difference to the failing check** (v0.6 T10, #161;
  Ivan: "narrow it"). The plan said "when every failing check fails on the base too", but that's
  how feature orders start (the v0.3 decision). Built: the check fails on the base *the same way*
  (the exit code and the last 10 lines, words with digits set aside) and the job changed files.
  A job that changed nothing still climbs.

## 2026-12-10

The v0.6 plan (docs/plan-v0.6.md), from Ivan's answers:
- **v0.6 is plans and the merge queue** (Ivan: "a must"), with the queue for loose jobs
  (`ork apply A B C`), the waiting pause, verifiers, and #161, #163, #164 from the v0.5 dogfood.
- **Plans are JSON**, an order's fields plus `id` and `needs` (Ivan: "JSON only"). This settles the
  open question "Plan format: YAML or JSON?".
- **A broken merge holds the order for the chief** (Ivan: "stop it, ask the chief"): a conflict,
  plan checks that break after the merge, a failed order that didn't climb, a verifier's finding.
  Orders that don't need it go on; fixer orders started by ork are later.
- **One squash commit per order on the plan's branch `ork/p-<id>`**, the plan's checks after each
  merge in a worktree of that branch; undoing a merge is a reset.
- **Write scopes that may overlap never run side by side**, by a conservative test of the globs'
  literal prefixes.
- **A plan's state is a file**, so a dead plan process resumes from it (`--resume`).
- **The waiting pause resumes the conversation** from the transcript; **a verifier's finding is a
  failing test**, by another model when the pool has one.
- **The sandbox stays off by default**: the v0.5 dogfood showed each mode needs settings per repo.

## 2026-12-09

What building v0.5 settled so far (T01, T02, T06):
- **ork's git calls in a job's worktree go by git's record in the repo's `.git`** (T01):
  `GIT_DIR` and `GIT_WORK_TREE` from `.git/worktrees/*/gitdir`, no hooks, no fsmonitor; a changed
  `.git` file is put back. Apply keeps your hooks and warns when a job changed hook files.
- **The sandbox's helper runs before the async runtime** (T02): `ork __sandbox` is handled first in
  `main`, so it restricts a single-threaded process and then `exec`s; Landlock and seccomp apply
  per thread.
- **A job's native sandbox needs Landlock 2, Linux 5.19** (T02, measured in Docker Desktop's 5.15
  kernel): Landlock 1 refuses every move between folders and rustc moves its metadata out of a
  temp folder, so builds fail. On Landlock 1 the job is refused. Cargo is fine with `CARGO_HOME`
  read-only once dependencies are fetched.
- **A sandboxed command can't open a Unix socket, network on or off** (T02, from the security
  review of the PR): Landlock doesn't cover connecting to one before very new kernels, and
  `/var/run/docker.sock` is root on the machine. `socketpair` stays. The read set lost the whole
  checkout (only its `.git` and linked folders: a `.env` stays out), all of `~/.cargo` (its
  `credentials.toml`) and of `~/.local`, and any PATH entry that is `/`, the home folder or above.
- **Sandboxed commands get their own session and no terminal** (T02, a second review): a command
  in ork's session could open `/dev/tty` and push keystrokes into your shell (`TIOCSTI`). The
  runner starts them with `setsid` (process-wrap's `ProcessSession`), seccomp refuses `TIOCSTI`
  and `TIOCLINUX` and datagram socketpairs, and every policy path is resolved before it's checked.
- **`ork update` checks the digest GitHub gives each release asset** (T07, from the security
  review): the release workflow publishes no checksum file, but GitHub's API has a `sha256` digest
  per asset; the download must match it and come from this repo's release downloads on github.com,
  or nothing is replaced. The tests were written by Qwen4 Max (job 3xjq, $0.10) after the 35B twin
  read for 37 turns without writing (9yxy, `repeating`).
- **v0.5.0** (2026-12-10): the dogfood (docs/dogfood/v0.5.md) ran real orders under each sandbox
  and found seven bugs and gaps, each fixed before the release (#157, #158, #160). For this repo the
  sandbox settings that work are docker mode with `/usr/local/rustup` and the cargo registry in
  `cache` and `cargo fetch` as setup; on native Linux, `network: false` stops its tests' local
  servers.
- **Linux: the files tools look for above the worktree are readable** (found dogfooding v0.5):
  the worktree is inside the checkout, and cargo stops when it can't read the checkout's
  `Cargo.toml` in its workspace search; a fixed list of such files (`Cargo.toml`, `package.json`,
  `go.mod`…), only where they are, nothing secret (`.npmrc`, `NuGet.Config` can hold tokens).
  Landlock's rules don't take on Docker Desktop's 9p shares (everything refused, tested): the
  probe checks the job's folders can be listed with the rules on, and the job is refused.
- **Docker mode: one container per job, an `exec` per command** (T04). Measured on Docker
  Desktop: an exec 0.25 s, a fresh container 0.6 s. Killing `docker exec` leaves its process
  running inside (tested), so each command runs under a shell that, when it ends, kills everything
  in the container but the init and the idle process (one command at a time per job), and a
  command ork kills gets the same sweep from outside. Setup gets a container of its own with the network on; the job's
  starts after with the network as configured (no `network disconnect`, which rootless podman
  lacks). `.git` is mounted read-only; `cache` volumes are per repo and read-only to the job's
  commands (security review). No `GIT_DIR` for the commands (found dogfooding: it took over a test
  suite's own temp repos); on Windows a `.git` file of ork's goes over the worktree's instead. The container goes when its last handle drops (RAII).
- **On Windows the helper lowers its own token** (T03), instead of starting the command with a new
  one (`CreateProcessAsUserW`): std's `Command` then quotes the command line and runs `.cmd` files
  (`npm.cmd`) right. Tested: git, npm, `node --test`, piped children work; writes outside the
  labeled folders and to `HKCU` are refused. A label set on a folder reaches the files already in it
  but not through a junction (tested), so a linked `node_modules` stays medium. Jobs aren't kept
  apart from each other (any low process may write a low folder); when the run ends the job's
  temp dir is removed and its worktree and build cache go back to medium, `network: false` is
  refused rather than warned about (it can't be kept), the cleanup is a guard (RAII: an error or a cancel can't skip it) that a recheck uses too, and the base run's worktree is labeled like the job's (else a check there can't write and "fails on the base" for the wrong reason; found reading the code for T04), and a `write` entry that is `/`, a drive root or the home folder is dropped
  (from the security review).
- **On CI the Linux sandbox tests don't skip** (T02): with `CI` set they fail when Landlock is off
  or too old, so a green CI means the sandbox was really tested.

v0.5, planned (docs/plan-v0.5.md), from Ivan's answers and the research of the day:
- **The theme is the sandbox; plans and the merge queue are v0.6, the war room v0.7** (Ivan: "theme B
  is a must, and the war room sounds cool … these can be left for 0.6").
- **Native first, Docker optional** (Ivan: "most other harnesses run as programs … either make it
  optional or do it smarter"). Docker mode is one warm container per job, not one per command.
- **Linux: Landlock + seccomp**, not bubblewrap: no install, no user namespaces. Tested in Docker
  Desktop's kernel (5.15): writes outside the worktree and reading `/root` denied, a real
  `cargo build` passed, the network cut.
- **Windows: the low integrity level** (Ivan: "a workaround but is the best we can do right
  now"). Tested on Windows 11: writes outside and to the registry denied, git, node, npm and
  `node --test` working. A write-restricted token breaks every child with piped output (named
  pipes); AppContainer needs every toolchain folder granted; Codex's final design needs admin
  rights. Reads and the network stay open on native Windows, and ork says so.
- **macOS waits** (Ivan: "lets skip mac for now"): #143 has the research.
- **Opt-in in v0.5; setup runs outside the native sandbox** (config's commands on your own code,
  before the model); the network stays on unless turned off (off cuts localhost too).
- **ork's git calls in a job's worktree never follow its `.git` file and run no hooks**: a
  sandboxed command could otherwise point git at a repository of its own and run a program
  outside the sandbox through ork.
- **The war room's access, for v0.7** (Ivan asked how): `ork serve` listens on localhost only,
  with a random token in the link it prints (as Jupyter does); from the phone or another machine,
  through Tailscale; notifications go out through ntfy, so the UI never has to be exposed.

## 2026-12-08

- **v0.4.0 is released** (Ivan): everything in docs/plan-v0.4.md (routing with the pool, strength
  and prices from OpenRouter, the record override, climbing by strength, the 500 about a broken
  tool call, `--wait` for comparisons, the v0.3 dogfood fixes, the token totals), and the dogfood
  (docs/dogfood/v0.4.md): the four routing cases went where the plan says, and OpenCode delegated
  through plain MCP tools (#124).

From the v0.4 dogfood (T11, T12):
- **`ork stats` totals the tokens through each model** (T12, Ivan: "so i can track how many
  tokens go through my local model and others"): every job that got a report, errors and
  rechecked ones too (like the cost), and every `ork ask`, now kept in `.ork/asks.jsonl`; local
  and cloud from the server's url, as the dashboard does. The scoreboard keeps its mean per job:
  that compares models, the totals track use.

What building v0.4 settled (T01–T09):
- **The worker holds the claim, not `ork run`** (T02): a detached `ork run` exits at once, so the
  job's worker locks the claim from its start, through its worktree and `worktree.setup`, until
  it has its slot; a claim nobody holds counts for 30 s.
- **`routed` comes after `start`** (T03): `start` stays the first event, as docs/cli.md promises.
  The reason goes in `state.json` and `ork status`, not the report.
- **Routing's record counts only jobs ork made** (T04, from two security reviews): a repo whose git tracks files under `.ork/`, in any case, is left out, since a
  commit could carry made-up failures to send your orders to a paid role. `ork stats` still shows
  every job: it decides nothing.
- **A role with no strength climbs only by `escalate_to`; no climb is a `no_climb` warning**
  (T05): the report is written before the climb is decided.
- **A 5xx about parsing the model's tool call is the model's failure** (T06): not retried, a
  malformed call; three in a row end `gave_up`, which the ladder climbs.
- **T08 was already built** (#57): `ork run` finds each check's program on PATH before anything is
  created. The friction behind #130 (tests needing python and node) needs runtimes in the job's
  environment, not a lookup.
- **The typical-job price ignores prompt caching**: it orders the roles; real costs run lower.
- **On Windows a refused local connection takes the probe's 2 s timeout** (it retries connecting to a
  closed port), so a down box takes up to 2 s to route around.

v0.4, planned (docs/plan-v0.4.md), from Ivan's answers:
- **The theme is "ork picks the model"** (#115): an order with no role, or `role: auto`, goes to
  the cheapest role in `routing.pool` that is up and free. A local server is free, so the local
  model comes first. A fixed rule, logged with what it skipped and why, like the escalation ladder.
- **When the local model is busy or off, the cloud** (Ivan): the cloud twin takes the order instead
  of it waiting.
- **No role means auto** (Ivan): the guide asks agents to name a role or `auto`; when they leave it
  out, ork routes. Without a pool, auto is `grunt`, as before.
- **Public benchmarks as the prior, applied work as the evidence; no synthetic eval tasks** (Ivan:
  "i dont think wasting time for this should be something we do"). The prior is Artificial
  Analysis' Intelligence Index through OpenRouter's `/api/v1/benchmarks`, the only index that
  already covers new models (both Qwen4s). A role failing a kind in your own jobs (10+ jobs, under
  half passed) is skipped for that kind. `ork eval` stays as built.
- **A climb goes up in strength, not down a list:** the cheapest role that is up and stronger than
  the failed one, so a local model and its cloud twin count as one rung.

## 2026-12-07

- **v0.3.0 is released** (Ivan): everything in docs/plan-v0.3.md (`ork mcp` and MCP Tasks, `ork init
  --agent`, the escalation ladder, `ork eval` and its suite, `ork refresh`, the reread nudge, the
  doctor's Windows hint), the fixes found while building it (#111, #121 filed, #123), and the
  dogfood: a fresh Claude Code session delegated through MCP Tasks unprompted. Step 3 (a client
  without Tasks) couldn't run: Gemini CLI's individual sign-in is gone and Codex isn't installed
  (#124).

## 2026-12-06

MCP Tasks (v0.3 T02):

- **`call_tool` is ours; the router does the rest.** `#[tool_handler]` only writes the methods an
  impl leaves out, so `ServerHandler` keeps `list_tools` from the router and gets its own
  `call_tool`: `ork_delegate` from a client that declared Tasks becomes a task, every other call goes
  to the router as before.
- **A task is a future that runs `ork wait` on the job** (no timeout, following escalations), in
  rmcp's `TaskManager`; `tasks/cancel` makes it run `ork cancel`. No TTL: rmcp's default of 5
  minutes would fail most jobs. The poll hint is 5 s.
- **A bad order is a plain error result, not a task:** the agent should see the problem at once,
  not after polling.

`ork eval` (v0.3 T05):

- **A task's config is yours plus its commands, outside its repo:** the throwaway repo has no
  ork.json, so loading the config there gives the user file (or `ORK_CONFIG`) and nothing of the
  repo `ork eval` runs in; the task's `checks` and `verify` are added as `allow_commands`, and
  the result goes to a file beside the repo, passed as `ORK_CONFIG`. The model never sees it.
- **The jobs run through `ork run`'s own code** (`run::run` with `--detach`, then `follow::wait`),
  in a quiet context, as the MCP tools do; `ORK_EVAL` keeps the throwaway repos out of the list
  `ork stats --all` reads.
- **The exit code is 0 when the eval ran,** whatever the cells say: a failed cell is a result, not
  an error.

`ork init --agent` (v0.3 T03):

- **The server is registered as `ork`** in every agent (the plan's name), checked against each
  client's docs on 2026-12-06: Claude Code `claude mcp add -s user ork -- ork mcp` when `claude`
  is on PATH, else the repo's `.mcp.json`; Codex `[mcp_servers.ork]` in `$CODEX_HOME/config.toml`;
  Gemini CLI `mcpServers.ork` in `~/.gemini/settings.json`; OpenCode `mcp.ork` in the repo's
  `opencode.json`.
- **Never through a link a repo ships.** A cloned repo could make `CLAUDE.md` or
  `AGENTS.md.ork-backup` a link to a file of yours: a repo file (or a directory on its way) that
  is a link is refused, and a linked backup is replaced, not written through. The agents' own
  files in your home may be links (dotfiles often are).
- **The rules go where each agent reads by default** (found in the v0.3 dogfood): CLAUDE.md for
  Claude Code, GEMINI.md for Gemini CLI (it reads AGENTS.md only when `context.fileName` says so),
  AGENTS.md for Codex and OpenCode.
- **No picker yet:** `--agent` names the agents. `ork skill install`'s picker needs a terminal;
  agents run `ork init` without one.
- **`ork doctor`'s `agents` check never fails:** which agents are "found" depends on the machine,
  so it informs, with a hint naming the ones to register.

The escalation ladder (v0.3 T04):

- **A check failing on the base doesn't hold a climb back,** against the plan. The plan said not
  to climb when every failing check failed on the base too (#85: a broken check is the order's
  fault). But most feature orders start with a check that fails on the base (the test or the grep
  for the new code), so "failed on the base" can't tell a broken check from unfinished work, and
  the rule would almost never let a feature order climb. A wrong climb costs one capped run of a
  ladder the order opted into; the report's `failing_before` still tells the chief.
- **The climb happens before the failed job's status is final:** the next rung is made and linked
  between writing the report and the status, so whoever sees the job end also sees its
  `escalated_to`. A waiter can't return the failure as if it were the end.
- **`ork run` in the foreground follows the ladder** like `ork wait`, so `--escalate` gives the
  last rung's result without a second command.

`ork mcp` (v0.3 T01):

- **rmcp 3.12.1**, checked against the research (3.12.0): the same API. Default features off
  (`server`, `macros`, `transport-io`), which also leaves chrono out; `schemars` comes through
  rmcp's re-export, with no direct dependency. The tests use rmcp's own client (`client`,
  `transport-child-process`, dev only).
- **A tool runs the command's own function through `cli::settle`**, the half of `complete` that
  turns errors and panics into a `CommandResult`, in a `CliContext` with `--json` whose output is
  captured and dropped. So a tool and its command can't differ, errors included.
- **The tool's result is the command's `result` JSON**, as text and as `structuredContent`;
  `isError` when its status is `error`. A job that failed its checks is a normal result.
- **`ork_delegate` fills an `Order`** (the compiler checks the field names) and passes it as the
  stdin of `ork run -`, with `--detach` always on.

## 2026-11-29

v0.3, planned (docs/plan-v0.3.md), from Ivan's answers:

- **In v0.3:**
  - `ork mcp` with MCP Tasks;
  - `ork init` registering the MCP server with the agents you pick and writing the delegation
    rules;
  - the escalation ladder;
  - the eval;
  - three leftovers from the dogfood: `ork refresh` (#75), the reread nudge (#99) and the Windows
    doctor hint (#87).
- **Claude Code first:** built and dogfooded with Claude Code, the only client with Tasks; plain
  tools for the others, one smoke-tested.
- **Six thin tools** (delegate, wait, result, apply, discard, ask); everything else stays on the
  CLI. A task watches a background job; it isn't the job.
- **Escalation is opt-in per order,** one rung by default, starting fresh from the same base with
  the failed attempt's reason in its context. Never on a check that fails on the base, never on an
  error.
- **The eval runs in throwaway repos** with hidden checks, so every model gets the same work and
  can't pass by editing the test it was shown.

What building v0.2 (T06–T14) settled or changed:

- **The `unsafe` module was needed.** On Windows, `ork run --detach` stayed open until the worker
  ended (14.4 s in the test) because the worker had inherited its stdout pipe. With
  `src/process/no_inherit.rs` it returns in 1.3 s, proven by a test on Windows CI.
- **The snapshot's temporary index lives in the git dir**, not `.ork/`: inside the working tree,
  `git add -A` took the index in with the rest. `.ork/` is then taken out with `rm --cached`. An
  `:(exclude).ork` pathspec doesn't work: git refuses one that names an ignored path. The same goes
  for `commit_all` leaving out `worktree.link` paths.
- **A job whose base isn't in your history lands its own commits only** (`cherry-pick --no-commit
  base..tip`, as one commit), not `merge --squash`. Found in T11: a child of a squashed parent
  conflicted, because the merge from the older common base brought the parent's work in twice.
- **`worktree.link` checks the real path.** The canonical path must be inside the repo and outside
  `.git`/`.ork`, and names Windows would rewrite (`.git.`, `a:b`) are refused. From a security
  review: on Windows, `.git.` and `GIT~1` both open `.git`. A path the checkout lacks is skipped,
  not refused (setup may install it).
- **Watch reads the status before the file**, and moves its offset by what it read: a job that has
  ended has written everything by then. Found reviewing the grunt's T08 code.
- **Orders for the local grunt work when they're exact.** It ran three v0.2 orders. Two passed on
  the first try: the scoreboard's numbers and `ork stats`. T08 (`watch`, `wait`) left it room to
  explore and ran out of 50 turns before its tests. An order that names the functions, the lines to read and the tests
  finished in ~40 turns. Every one still needed review fixes, all small.

Releasing v0.2.0 (T16, [docs/dogfood/v0.2.md](dogfood/v0.2.md)):

- **The GPU box stays at one slot** (Ivan). `max_concurrent` keeps a local server's default, 1;
  measuring `--parallel 2/4` waits until more than one local job at a time is worth the VRAM.
- **Cloud models come from OpenRouter, picked by running them.** Three cheap Chinese coding models
  (DeepSeek V4.1 Flash, GLM-5.3, Qwen4 Max) and the local grunt ran the same real order side by
  side. All passed, for $0.035 in all; GLM-5.3 wrote the best tests for about a cent. One order
  doesn't rank models; the scoreboard will, as real orders come in. Comparing them by hand was
  enough work to be worth a command (#80).
- **Costs under a cent show four decimals** in `ork stats`, as the dashboard already did: a cheap
  model's jobs are mostly under a cent.
- **Not done at the release:** a fresh Claude Code session, given only the skill, delegating two
  orders in the background (the last "done when"). Every step of it was done separately, from this
  session.

After v0.2.0 ([docs/dogfood/v0.3.md](dogfood/v0.3.md)):

- **A build cache per worktree, not a shared one** (#83, Ivan: correctness over speed). With
  `CARGO_TARGET_DIR` set, a worktree's commands build in `<it>/ork/<worktree>-<hash>`, removed with
  the worktree. Sharing the dir let a check run another worktree's build: cargo names outputs by
  workspace-relative paths and trusts mtimes. The price is a full dependency build per job; warm
  it with `worktree.setup`. The other way (touch the sources under a lock) still raced with your
  own builds. Several jobs now mean several builds at once; a limit on those is open (#91).
- **A dollar budget, `max_cost`, per order and per role.** Tokens were the wrong unit for paid
  models: cached input is nearly free, so a token budget stopped a $0.0064 job.
- **Unknown config keys warn, never fail** (#88): an older ork must keep reading a newer config,
  but a typo in a budget mustn't pass in silence.
- **v0.2.1 is the end of v0.2** (Ivan): the comparisons (`--role` several times, `ork discard`
  several jobs), `max_cost`, `ork recheck`, what delegating saved, the command limit and the
  build-cache fixes, released together before v0.3 is planned. The cloud roles got a 128k context
  (`context_tokens`): with the grunt's 65k, DeepSeek reread stubbed files in circles (#99).
- **Exact orders for the scoreboard, and open ones too.** With every change named, four models
  wrote the same code, and only price and time differed. On an open order, the passes differed in
  quality, which `passed` can't see and only the review did.

## 2026-11-28

- **v0.2 is "several models, in the background"** (Ivan): background jobs, a model per order, a
  per-server queue, stacked orders, starting from the working tree, the scoreboard, plus the token
  budget, the thinking switch, worktree setup with a secret-file guard, and shrinking old tool
  arguments. **MCP moves to v0.3**, the web UI (`ork serve`) later, and escalation stays manual (the
  chief picks `--role`). The plan: docs/plan-v0.2.md; its "Decisions made for v0.2" section has the
  design decisions:
  - no daemon: a background job is its own `ork __work` process;
  - cancel is a file;
  - the queue is machine-wide, made of OS file locks with FIFO tickets;
  - `queued` is the one new status;
  - apply lands a job the way it started;
  - a fixed set of order kinds.
- **A job starts from the working tree when it's dirty** (Ivan): a snapshot made through a temporary
  index (untracked files included, the user's index and files untouched), applied back as
  uncommitted changes; `--base head` keeps v0.1's behaviour.
- **One reviewed `unsafe` module is allowed if Windows needs it** (Ivan): std lets a child inherit
  every inheritable handle (`inherit_handles` is unstable), so a background worker would hold
  `ork run --detach`'s stdout pipe open. If T07's test shows it, a Windows-only module clears the
  inherit flag on ork's own std handles; `unsafe_code` goes from `forbid` to `deny` for that module
  alone.

## 2026-11-27

- **v0.1.0 is released** with done-criterion 4 met in part: a fresh Claude Code session, given only
  the skill, delegated with `ork run --json` and read the report (a read-only order); reviewing and
  applying a write order wasn't done by a fresh session (Ivan ended that test). What dogfooding and
  that test changed before the release: commands from the repo (#39), the report's counts and
  read-only cleanup (#40, #41), orders on stdin (#42), the deeper tree and a code-reading prompt
  (#43, #44), checks found before the run and tried on the base commit (#45), `--path` from where
  you are (#46), stopped runs reported (#21), `ork` inside a worktree (#22).
- **orkestr8R is "a delegation harness"** (Ivan asked whether "harness" fits): it's a harness (the
  grunt's own loop) whose job is taking work handed down by your frontier agent; "harness" alone
  reads as another Claude Code, "orchestrator" alone hides the harness. Reasoning in
  docs/ideas.md (Naming).
- **A repo's allowed commands come from the repo** (#39): its `ork.json`, else its build files
  (a Node repo's test, lint and typecheck scripts with the lockfile's package manager, cargo, go,
  dotnet, pytest), added to the user file's. The user file no longer gets one repo's commands.

## 2026-11-26

- **`ork` alone opens the dashboard; it sets up the agents on its first run** (Ivan: one command,
  pick the agents, keep it open, start the agent in another window). Only when a person is at a
  terminal; scripts and agents still get the help. The TUI gets `/` commands (a command line with
  suggestions, like a chat box) and a bolder look: solid tabs and status pills, a header band, a
  block-letter wordmark.
- **`ork` installs its own skill: `ork skill install AGENT`** (Ivan: copying the folder by hand
  isn't elegant). The text is compiled in rather than downloaded, so it works offline and always
  matches the binary. It goes only to the agents named (Claude Code, OpenCode, Codex, Gemini CLI,
  or `other` for the shared `.agents/skills`), each in its own skills folder, for you or with
  `--repo` for a repo. Codex's docs now name only `~/.agents/skills`, so that's where its copy goes.
- **A TUI first, in v0.1: `ork tui`** (Ivan: "how about a TUI? can we squeeze that in?"). It reads
  the job files, so it needs no daemon and fits v0.1; the web UI (#31) stays with `ork serve` in
  v0.2.
  - ratatui 0.30 (crossterm backend, the default features off). Windows Terminal and any Unix
    terminal; `NO_COLOR` gets a plain theme.
  - Its numbers come from `src/stats.rs` (pure: a job's events in, totals, a ledger per model and
    the turn-by-turn track out), which the web UI will share.
  - Its actions (`diff`, `logs`, `apply`, `discard`) run the CLI's own commands in-process, so the
    rules (a clean checkout, `--force` for failed checks) live in one place. Changes ask y/n first.
  - **Local or cloud** comes from the server's url: loopback, private, link-local and Tailscale
    addresses, and `.local`/`.lan`/`.ts.net`/dotless names, are local; the rest is cloud.
  - The look: localdub's control-room ideas (the status lamp, a big readout beside an LED speed
    meter on a log scale, the timeline track, timecode clocks) in orkestr8R's palette.
- **Events have times; calls have costs** (#32): `ts` is every event's second key, `call` carries
  `cost` when the server reports `usage.cost` (OpenRouter does), and `state.json` has
  `finished_at`. Additive to the `--json` contract.
- **The web UI shows token and model stats for every model, local or cloud** (Ivan; #31): per
  job and per model, tokens in and out, seconds, tokens per second, and the server it ran on. It
  takes its cues from localdub's control-room UI but follows orkestr8R's own theme
  (docs/brand.md), not localdub's look. The `call` events already carry the numbers.
- **Repo settings:** squash-only merges with the PR body as the message, branches deleted on merge,
  Dependabot (cargo, GitHub Actions), secret scanning with push protection, private vulnerability
  reporting. Releases come from `v*` tags (`.github/workflows/release.yml`).

## 2026-11-24

- **Stack: Rust, not .NET/C#** (replaces the 2026-11-23 decision). Ivan: C# is too boring for
  this; Rust is his pick if it fits, Go the alternative. It fits:
  - one static binary `ork`, no runtime to install on the laptop or the GPU box;
  - serde maps the contracts 1:1 (one internally tagged enum is exactly the JSON Lines events);
  - the pieces exist and are first-rate: clap, tokio, reqwest, `globset` (from ripgrep), axum
    for the fake server and later `ork serve`, and the official MCP SDK `rmcp`, which implements
    MCP 2026-07-28 with long-running Tasks;
  - localdub's server is already Rust.
  - The cost: slower to write, and local models write worse Rust than Go or Python, which matters
    when the grunt works on this repo (T16).
  - **No Python.** Its pull is the LLM and agent libraries, which the plan avoids on purpose, and a
    second language breaks the one-binary story. Maybe later for the v0.3 eval analysis.
- **The Rust shape** (details in docs/plan-v0.1.md):
  - one package: a library plus the `ork` binary; tests in one integration-test binary,
    `tests/it/`;
  - `anyhow` for errors; tool failures are results the model reads, not Rust errors;
  - `ModelClient` is a plain struct, not a trait: tests swap the server, not the client;
  - tools are a closed `enum Tool` dispatched with `match`, no trait objects;
  - the process-test helper is a second binary, `ork-testtool`, behind the `testtool` feature, so
    `cargo install` never installs it;
  - `process-wrap` kills whole process trees (process group on Unix, Job Object on Windows);
  - CI runs on pull requests and on pushes to `main`.
- **The command allow-list is a guardrail, not a sandbox** (from a security review of T09). It
  stops accidents (`git push`, `rm -rf`), not a hostile grunt: allowed commands have flags that
  run other programs (`git grep -O<cmd>`, `cargo test --config build.rustc-wrapper=…`), and every
  check runs code the grunt wrote. Deny-listing flags would be whack-a-mole. The real boundary is
  OS isolation (bubblewrap, v0.3); until then: the worktree, the path guard, the scrubbed
  environment, and not running orkestr8R on code you wouldn't run yourself.
- **Nothing from disk or the model is trusted on the way out** (from a security review of T14):
  job ids and job files are checked before they reach a path or a git argument (a cloned repo
  could carry its own `.ork/`), git calls put revisions after `--end-of-options`, and every line
  shown to people is cleaned of control characters (`text::clean`).
- **The path guard judges the real path.** The `.git` and scope checks run on the canonical path
  (the existing part canonicalized, the rest put back on), so a link is judged by where it leads.
- **A repo's `ork.json` can't direct API keys.** A key is only sent to a server whose `url` and
  `key_env` the user's own file (or `ORK_CONFIG`) sets exactly; otherwise it's dropped with a
  warning. A cloned repo could otherwise point a server at its own host, or name any variable
  (`AWS_SECRET_ACCESS_KEY`) as the key, and receive it as a Bearer token. So `ork init --key-env`
  needs `--user`.
  - The repo file may still set `allow_commands`: running a repo's checks (`cargo test`, build
    scripts) already runs that repo's code, so an allow-list from it adds no new power. Use
    orkestr8R on repos whose tests you'd run yourself.
- **Process environment:** the allow-list no longer passes every `NUGET_*` variable (they can carry
  tokens, e.g. `NUGET_AUTH_TOKEN`); it passes named toolchain variables instead (`CARGO_HOME`,
  `RUSTUP_HOME`, `GOPATH`, `NUGET_PACKAGES`, …) plus `DOTNET_*`.
- **License: MIT**, like localdub (`LICENSE`, copyright ivanwe2).
- **Merges into `main` are configurable, in AGENTS.md** (`merge_policy: ivan | frontier | any`).
  It's set to `frontier`:
  - the smarter, frontier agent reviews and merges, local agents' PRs included;
  - local agents open PRs and stop;
  - no agent merges changes to the merge policy, `LICENSE` or CI workflows.
  - The product follows the same idea: grunts never apply their own work; the chief (or Ivan) runs
    `ork apply`. A configurable apply policy (e.g. auto-apply when checks pass) is a later option,
    not v0.1.
- **v0.1 is the CLI with blocking runs** (docs/plan-v0.1.md). Calling `ork` from the shell, with
  the skill, is the default way in. Running in the background and over MCP comes together in v0.2,
  since MCP mostly matters for long calls (MCP Tasks).
- **Model calls use a raw HTTP client + JSON** (now `reqwest` + `serde_json`), not an LLM SDK or
  agent framework.
  - The wire JSON stays visible, which is the learning goal.
  - We get full control over malformed arguments, think blocks, tool calls written into the text,
    and llama.cpp extras.
  - It can sit behind a trait later, if a second kind of client appears.
- **Job state is files in `.ork/jobs/<id>/`, not SQLite.** SQLite only if the v0.2 daemon needs it.
- **Commands run without a shell.** The command line is split into arguments, allowed by token
  prefix, and refused if it has shell metacharacters. Checks pass the same policy.
- **`write_file` only creates new files**; changes to existing files go through `edit_file` (exact
  match, once). Whole-file rewrites are where local models mangle code.
- **`.ork/` goes into `.git/info/exclude`**, so the user's `.gitignore` stays untouched.
- **Tests:**
  - The CLI runs in-process (`cli::run`).
  - A fake OpenAI-compatible server (axum on port 0) replies from scripts.
  - `git grep` is the check command, so tests are fast and the same on Linux and Windows.
- **The ACP and A2A order.** Handing a task over like a tool call is MCP and the CLI (the agent as a
  tool). ACP (other harnesses as grunts) comes in iteration 2, A2A only if orkestr8R goes networked
  (iteration 4). Keep the job model (id, status, events, result, waiting = exit code 3) clean so
  both map onto it.

## 2026-11-23

- **Start with coding tasks.** Ivan: any tasks could work, but coding first. Code has tests, so
  delegated work can be checked automatically. General tasks with MCP tools come in iteration 4.
- **Build our own agent loop.** It's the learning goal (Ivan: "definitely an agent loop … hope to
  learn") and the source of control. No agent framework. The harness study found none of the
  eleven harnesses use one either.
- **CLI first, for people and agents.** Ivan: besides a UI, command-line control is a must, so AI
  agents can drive it. Contract taken from localdub: `--json` JSON Lines, last line `result`, exit
  codes 0/1/3 plus 4. MCP and the UI sit on the same core (docs/cli.md).
- **The swarm is the direction**: several orders at once, a model per order by difficulty. Planned
  as tiers with escalation, plans as data, a scheduler within each server's capacity, verifiers and
  a merge queue (docs/swarm.md, iteration 3). Iteration 1 stays one grunt, but the order format and
  events leave room for it.
- **Take localdub's patterns** (docs/vision.md): models per role on any server, call events, guide
  + skill, fake model servers in tests, llama-swap on the GPU box, notifications, the control-room UI.
- **A web UI in iteration 2**, served by `ork serve`, React + TypeScript (localdub's stack for the
  page).
- **Name: orkestr8R.** Replaces "vassal". Display name `orkestr8R`; package and repo ids lowercase
  `orkestr8r`; command `ork`. A search found no other software with this name; the neighbour to stay
  distinct from is Orkestra (andyyaro/orkestra).
- **Brand: an original orc head.** Its topknot is three nodes: one amber chief over two green grunts
  (docs/brand.md).
- ~~**Stack: .NET 10 / C#** for the core, CLI and MCP (official MCP C# SDK 2.x), shipped as a dotnet
  tool.~~ Replaced on 2026-11-24: Rust.
- **Every job in its own git worktree; checks judged by exit codes; bounded repair turns.**
- **Jobs run in-process in iteration 1** (inside `ork mcp` / `ork run`); the `ork serve` daemon comes
  in iteration 2.

## Open questions

- ~~**Plan format** (iteration 3): YAML or JSON?~~ Settled 2026-12-10: JSON (docs/plan-v0.6.md).
- **Models.** Which small model for goblins, and does it fit beside the grunt on 2× 16 GB, or swap
  through llama-swap?
- ~~**The orc names.** Does goblin / grunt / mercenary stay in the config, or only in the UI and docs?~~ Settled 2026-12-27: they're
  names in our examples, the dashboard and the code. ork needs none of them, and what a newcomer reads says "the model".
