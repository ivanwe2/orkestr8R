# Plan: v1.0, ork for people who aren't us

Drafted 2026-12-24, and again on 2026-12-26 after a trial that changed it. Ivan: "I think we have quite enough for v1.0", and
"planning is crucial for this one as it is arguably the most important version". So this plan adds no features. It makes what's there
hold in projects that aren't ours, says what it's worth, and promises what stays.

**v1.0 is meaningful when this works:**

> Someone who has never heard of ork reads one post. Fifteen minutes later, on their own computer and in their own project, a cheap
> model's first change is in their branch, **and "passed" means that their tests ran on that change**. They know from our numbers what
> ork saves them, and when it doesn't.

## Why this plan

**The trial (2026-12-26, [docs/dogfood/v1.0.md](dogfood/v1.0.md)).** Of the 315 writing jobs on Ivan's laptop, 220 were on ork itself, 60 in repos made
for trying it and 35 on localdub. So: six well-known projects it had never seen, set up as the README says, for 6 cents.

| What was seen | What it says |
|---|---|
| `ork init` ended with "All set" in all six. An order could really work in **one** of them | A stranger's first job fails, for a reason that has nothing to do with the model. T04 |
| **In a Python project installed in place, and in JavaScript workspaces, a job's tests ran the code in your checkout, not the job's.** Broken on purpose, 46 of 46 still passed | "Verify, don't trust" is the one thing ork is for, and here "passed" was false. T02, before anything else |
| `uv run`, typed in a job's folder, changed the project's own environment | A job must not touch what's yours, nor must whoever finishes it by hand. T02 |
| The sandbox stopped the tests in four of six: Go's build cache, Maven's folder, a temp folder inside a repo, an environment that leads to the checkout | It was made to fit Rust and plain Node. T05 |
| Where the tests could run, the model's work passed: three of three | What's missing is around the model |
| A job's own install took 0.04 to 5 seconds with uv, pnpm, npm, pip and bundler | The cure is cheap (T02 found a cheaper one) |

**What else there is today** (looked up the same day): several small tools hand work from Claude Code to a cheaper model. Of the four closest, two use a
worktree and three run a test command; none has plans with a merge queue, and **none says what it saves with a measurement**. Ollama's own Claude Code plugin
(a preview, December) sends Claude's subagents to any model that Ollama serves, in two commands. That's what people will compare ork with, together
with Claude's own cheaper subagents. The answer has to be: ork proves the work, and here is what it saves. T02 to T05 are the first half, T08 is the second.

## How to work from this file (agents: read this first)

As in plan-v0.9.5.md. **A new idea goes to docs/ideas.md, not into this plan.** Only what the marks below need gets in.

## Progress

**Part 1: "passed" is true in a project we've never seen** (released as v0.9.8, v0.9.9 with a fix and v0.9.10 with T10's; Ivan's friend starts with v0.9.10)

- [x] T01 A first local model (#268). Built; somebody new follows it in T12
- [x] T02 A job runs its own code (#288) · explain
- [x] T03 Twenty projects nobody here has seen: the trial as a script
- [x] T04 "All set" means a test has run (#289)
- [x] T05 A sandbox that fits more than Rust (#290) · explain
- [x] T06 An order that can't pass stops (#282)
- [x] T07 v0.9.8

**Part 2: what it's worth**

- [x] T08 The number on wide work

**Part 3: what we promise**

- [x] T09 What we'd regret
- [x] T10 A look at the whole for safety
- [x] T11 v1.0.0-rc.1

**Part 4: v1.0.0, then people** (Ivan, 2026-12-28: release first, fix what the testers find after)

- [x] T14 The contract, and a test that holds it · explain
- [x] T15 v1.0.0
- [ ] T12 Strangers try it
- [ ] T13 What stopped them
- [ ] T16 The announcement

```mermaid
flowchart LR
  T02 --> T04 --> T07
  T03 --> T04
  T02 --> T05 --> T07
  T06 --> T07
  T07 --> T08 --> T16
  T07 --> T09 --> T11
  T07 --> T10 --> T11
  T11 --> T14 --> T15 --> T12 --> T13 --> T16
```

**The promise was to come after the people,** since what they stumble over may need a command, a key or a default to change. Now it comes first. A name that
turns out wrong gets a better one, and the old one goes on working until 2.0, as with the names of T09. A default stays. **Why the number comes early:** if it's bad, that's a reason to change ork, not a line in a post.

## Done when

1. **Twenty well-known projects, in at least seven languages:**
   - a job whose code is broken on purpose never passes: 20 of 20;
   - a job changes nothing of yours: 20 of 20;
   - the first order ends in a change that passed, or ork says what's missing before a model is asked: 20 of 20, and at least 16 passed;
   - with the sandbox on, the project's tests run in at least 14.
2. **The README has a number for wide work,** measured against Claude Code alone and against Claude Code with its own cheaper subagents.
   Whichever way it comes out.
3. **Before the announcement: three people who aren't Ivan** get from the README to a first applied change in 15 minutes with no help, on at least two different systems.
4. **A test fails when something 1.0 promised changes**: a command's JSON, an exit code, a key of `ork.json`, a field
   of an order or a report.
5. **No open bug loses work, says "passed" when it isn't so, or keeps ork from starting.**

## Not in v1.0

- **Vendors' own programs as workers** (#235), **agents that start agents** (#186).
- **Package managers** (Homebrew, winget, crates.io): each is one more thing to keep up to date per release. When someone asks.
- **Signed programs** for Windows and macOS: certificates cost money every year. The install line avoids most of it.
- **Every build tool by name.** ork knows the common ones and asks for the rest: one question works for all of them.
- **Another name for the command.** At least one other small tool for agents installs an `ork`, too. `orkestr8r` is free on crates.io, npm and Homebrew.

## Tasks

### T01 · A first local model (#268)

**Built 2026-12-24:** [docs/local-model.md](local-model.md), a warning when a server keeps too little of a conversation, and where to begin when `ork init`
finds nothing. Below 24 GB of graphics memory no model we tried was good enough for ork (docs/dogfood/v1.0.md), so the page sends those people to an API key first.

**Acceptance:** the page followed on a computer that had none of it, by someone who hadn't done it before (T12).

### T02 · A job runs its own code (#288)

**Branch** `fix/own-code` · **Depends on** nothing · **Who** frontier

A worktree has only what git tracks, so a job needs the installed packages from somewhere. ork links your `node_modules` and `.venv` into it. That's quick, and
wrong when something in there points back at your code: Python writes the path of your `src` into the environment, and a JavaScript workspace links its own
packages.

- **ork links a folder only when nothing in it leads back into your checkout.** It looks: links in `node_modules` that end in the checkout, `.pth` files and
  editable installs in an environment.
- **Otherwise the job gets its own install,** from the project's lock file: uv, pnpm, npm, yarn, bun, poetry, bundler. As with `worktree.setup`: before the
  model starts, outside the sandbox, with the network, and shown in the job's events. pnpm always, since it refuses a linked folder.
- **An environment with no lock file** (plain pip): to try, whether putting the job's own folders first on `PYTHONPATH` is enough. If it isn't, a new
  environment with what yours has.
- **Your environment is never written to.** A tool that would (`uv run`) gets one of the job's own.
- Your own `worktree.link` stays your decision, but it's looked at the same way, with a warning.
- Plans, `ork verify`, the base-commit run and the setup's trial use the same code.

**As built (2026-12-26): nothing is installed a second time.** An install per job has three things against it that the plan hadn't seen:

- It runs the packages' install scripts outside the sandbox. In a job that goes on from another one's work, a model may have written them.
- pnpm and uv fill the new folder with hard links to their own store, so a job that changes such a file changes it in all your projects. With copies instead, hono's
  folder alone is 2 GB a job.
- It needs the network.

So the job borrows yours, and only what leads back to your code is led to the job's copy: `node_modules` in a workspace is a folder of the job's own, with a link
for each entry, and Python looks in the job's folders first (`PYTHONPATH`). hono's took 37 links and 85 ms. `src/packages.rs` says how, and
docs/cli.md what it means for `worktree.link`. ork's own git and `worktree.setup` get none of it: they run outside the sandbox, and a Python program there would load a job's files.

**Found on the way,** and fixed with a test each: ork forgot which folders it had linked when a job went on after an answer, or a plan was resumed. The link would have been committed with the
job's work, and on Windows removing the job's folder could have gone through it. And between two merges of a plan, cleaning the folder took the link to `node_modules` on Linux.

Still open: a package that has to be built first (`dist/`, not in git) is missing in a job, where its tests ran on your old build before. `worktree.setup` can build it; T04 says so.

**Acceptance:** tests with made-up projects, on all three systems: a job that breaks its code fails, and your folders are byte for byte the same. Then the
real ones: click, hono, and a uv project.

### T03 · Twenty projects nobody here has seen

**Branch** `feat/strangers` · **Depends on** nothing · **Who** frontier

The trial of 2026-12-26 as a script, `scripts/strangers/`, so that it can be run before every release.

- **A line for each project:** the repo at a fixed commit, how its own docs say to install it, the command that runs its tests, a line that breaks its code,
  and one order. Python (pip, uv, poetry), JavaScript (npm, pnpm, yarn, workspaces), Go, Rust, Java (Maven, Gradle), C#, Ruby, PHP, C or C++; big and small.
- **Two halves.** The first needs no model and no money: install, `ork init`, do the tests run in a job's folder, does a broken copy fail, is the checkout
  unchanged. The second gives each project one order, with the model the setup suggests. Six orders cost 6 cents, so twenty are some 20 cents.
- **In containers, as a normal user,** never with the key in reach of a project's own scripts. (As root, cobra's tests fail for reasons of their own.)
- **The first half also on GitHub's Windows and Mac machines,** by a workflow that's started by hand (Ivan merges it: `.github/workflows/`). A container says
  nothing about Windows.
- The table goes to docs/dogfood/v1.0.md: before T04 and T05, and after.

**Acceptance:** one command prints the table.

**As built (2026-12-26).** `node scripts/strangers/run.mjs --ork PATH`, some 40 minutes for all twenty, packages included.

- **A stand-in for the model** (`servers.mjs`) does the edit that the order names and calls `finish`. So every job is a real one, and the first half costs nothing.
- **What's broken on purpose has to fail,** with the sandbox and without. That's the line that found #288.
- **The key never enters a container** (from the security review): they run other people's code. ork talks to a small server outside, which has the key and stops at a limit in dollars.
- It found more than it was made for: a check that hangs (Express) was only noticed after a model had been paid, now before; and your own vitest runs the tests in jobs' folders (#295).
- Windows and Mac machines come in a PR of their own, since Ivan merges workflows.

### T04 · "All set" means a test has run (#289)

**Branch** `feat/proof-of-setup` · **Depends on** T02, T03 · **Who** frontier

- **`ork init` finds no test command: it asks for one,** and tries the answer in a job's folder. It knows Maven, Gradle, Ruby, PHP and `make test` by their files, too.
- **"All set" only after a check has passed in a job's folder.** If none did: what it said, and what to do, at the end and not in the middle.
- `ork doctor` has a line for it, with the date. "None allowed" is a ✗.
- **In a repo where no check has ever passed, the first job runs the project's tests before it asks a model anything.** If they fail, the job ends with the reason,
  at no cost. Once one has passed, it isn't tried again.
- **What a job's commands get to know:** `JAVA_HOME`, `GEM_HOME`, `GEM_PATH`, bundler's folders and their like. Names of folders, never a token.
- A lock file that git ignores is copied into the job's folder.
- The setup's options stay as they are: agents and scripts use them.

**As built (2026-12-26).** What T03's first runs showed went in with it, since a job's folder missed more than packages:

- **Submodules** (tomlkit's test data), at the right commit and without cloning. **Lock files that git leaves out** (rack). **The programs of a project's `.venv`**, first on the PATH.
- **A project that has to be built first** (hono, eslint/rewrite: `dist/` isn't in git). ork finds out by running its `build` script and trying again, and says that the order needs both checks.
  Building once in `worktree.setup`, as this plan first had it, would test an old build whatever the job changes: "passed" for code that never ran, again.
- **`node_modules` is always a folder of the job's own** (T02 did it for workspaces and pnpm only): a test runner kept its cache in immer's. A thousand links take half a second on Windows.
- **Your environment's programs come first by their place in your checkout,** never by the one in the job's folder: a model could put a `pytest` of its own there, and git wouldn't show it.
- **The first job of a repo is stopped once,** not for good: whoever gave the order may know that the tests are red. And only where ork knows the project's tests; an order's own check often
  fails at first because it's about something new.
- `ork doctor --try` is new.
- **v0.9.8's setup ran the tests without asking,** and what the repo's `worktree.setup` has with them; a `build` script nobody had allowed ran too. Found by the security review right after the release.
  Since then it shows every command and asks, and a build that isn't allowed is only named.
- **An old way out of the sandbox is closed,** which filling submodules would have made easier (from the security review of the commit): git asks a submodule for its state by running in its folder, with the
  settings its `.git` leads to, and a job can write there. ork's own git runs outside the sandbox. It never looks into a submodule of a job's folder now, and what ork puts there is files, no repository.
- `worktree.setup` now also runs in the folders where a plan's work is merged and where a failed check is looked at on the base commit. Without it their checks failed in a project that needs it.

**Acceptance:** mark 1's third line, on T03's twenty.

### T05 · A sandbox that fits more than Rust (#290)

**Branch** `fix/sandbox-fits` · **Depends on** T02 · **Who** frontier

- **Go, Maven, Gradle:** a build cache that a job may write. Not yours, and not one that the next job trusts: what a job leaves in a shared cache, the next one
  runs. The simplest is one per job, which builds from nothing each time; measure on a big project before doing more.
- **A job's temp folder outside any repo.** Tests that make a folder of their own must not find themselves in yours.
- The setup's trial says which file was refused, when the system tells.
- Windows and macOS get the same, as far as it applies.

**Acceptance:** mark 1's last line; the sandbox's own tests stay as strict as they are.

**As built (2026-12-26).** A variable for each tool would never have been enough, so a job gets **a home folder of its own**.

- **What a job may read of yours is there as a link, what it may not isn't there.** "Permission denied" was half of the trouble: Maven stops at a `settings.xml` that it can't read, bundler at its config, and
  both go on when there's none.
- **Caches start empty and go with the job.** Measured: a job's first `go test` takes 12 s instead of 2 in cobra, and 61 s instead of 5 in gin. Maven, Gradle and NuGet have a setting for a store that's only read, so theirs needn't be downloaded again.
- **Each round of checks has a home folder of its own** (from the security review): a model could have left a line in `~/.npmrc` that makes every test pass.
- **A way out of the Mac's sandbox is closed,** there since v0.9.7: rights go by the path, so a job could remove a folder of its own and put a link to `~/.ssh` there, and the next command could write in it.
- **Tighter than before:** `~/.docker/bin` on the PATH had opened `~/.docker`, login included, and Go projects in `~/go/src` could be read by any job.
- **`NO_COLOR` is gone** for every command, sandbox or not: a project's tests of its colours failed. ork takes the codes out of the output itself.
- The temp folder is in the system's own. A file of the checkout that the job has as well can be read (`nuget.config`), and the names of the checkout's files can be listed (npm and yarn look there).
- **Left as it is:** Unix sockets stay refused, since Docker's is one and Linux can't tell them apart yet. So gin's two tests of them fail in the sandbox, and petclinic's with Mockito; .NET builds with one
  process. The setup says so and leaves the sandbox off.

### T06 · An order that can't pass stops (#282)

**Branch** `feat/hold-early` · **Depends on** nothing · **Who** any, by a plan of ork's

Of the 37 writing jobs on ork itself that failed without being stopped by hand, 20 ran out of turns. In v0.9.7 two orders of three did, for the same reason: the check failed in a
file the order may not write.

- When every error of a failed check is in files the order may not write, the job ends at once: the report names them, and in a plan
  `ork plan retry PLAN ORDER --scope FILE --keep` is ready to copy.
- ~~A check that also fails without the change, with the same output, gets no repairs.~~ Dropped: an order that fixes a bug starts with a check that fails, and a first try that changes nothing about it
  is what repairs are for. That nothing can pass in a folder at all is found before the job starts (T04).

**As built (2026-12-26).** Written by Muse on Ivan's server from one order, in 14 minutes at the first try, with its own tests; the chief corrected it. Four things its tests didn't show: it counted files where rustc
counts errors, so three errors in one file never stopped a job; a path from inside a container counted as "not in the scope", which would have stopped good jobs; an output that was cut could hide the one error
the job can fix; and the reason didn't name the files when the repairs ran out first. The job isn't stopped at the first failure but at the second: its own change may be what has to give way.

**Acceptance:** `cargo test --all-features --test it -- blame:: run::`.

### T07 · v0.9.8

**Branch** `release/v0.9.8` · **Depends on** T04, T05, T06 · **Who** frontier

T03's table with the new version, then the usual release steps. After that Ivan's friend can start. If the rest takes long, T02 is released alone.

**As built (2026-12-26).** Mark 1 is reached: broken code failed in 20 of 20, the checkout stayed as it was in 20 of 20, the first order passed in 19 and ork said why not in the last one, and 15 pass in the
sandbox. The nineteen orders cost 11 cents. The same projects on GitHub's Windows and Mac machines are in docs/dogfood/v1.0.md; Windows found one more mistake (#299).

**v0.9.9 (2026-12-27)** has one fix (#302): v0.9.8's setup ran the tests, and what the repo's `ork.json` adds, without asking. See T04.

**v0.9.10 (2026-12-27)** has what T10 found. It didn't wait for the names (T09), because two of the finds were serious and Ivan's friend starts now.

### T08 · The number on wide work

**Branch** none, a log in docs/dogfood/v1.0.md · **Depends on** T07 · **Who** Ivan starts the sessions, frontier prepares and measures

What the README has is one feature: a dollar cheaper, half an hour slower. That says when not to use ork. It should be at its best where typing is most of the
work, and nobody has measured it.

- **The work:** tests for a dozen modules that have none, or the same change in some thirty files, in a public project that isn't ours, so that anyone can do it again.
- **Three times, from the same commit and the same words:** Claude Code alone; Claude Code told to use its own cheaper subagents; Claude Code with ork. Three
  sessions of Ivan's Claude plan, when he says.
- Measured as in v0.9.5's T01: cost, time, and the changes read by two models that don't know which is which.
- **What would be good:** half the cost of Claude alone, in no more than one and a half times the time, and the reviews see no difference that matters. **If it isn't so:** look at
  where the money went, one round of work on that, and measure once more. Then the number stands, and the post is about what ork is good at by then.

**Result (2026-12-28, docs/dogfood/v1.0.md): $2.43 and 33 minutes with ork, $3.69 and 43 alone, $5.44 and 51 with Claude's own subagents,** and the tests are equally good: of 165 small mistakes they notice 157, 157 and 156.
A third cheaper, not half. It took the round of work: the first run with ork cost $4.10 and 68 minutes. What came of it: a repo's tests are tried once (#313), `each` (#314), `covers` (#315), and no job lost when Windows holds a file
(#316). A cheaper writer saves at most what the writing costs, $1 of $3.69; the rest is what the chief reads. That's where any further saving is.

### T09 · What we'd regret

**Branch** `feat/before-the-promise` · **Depends on** T07 · **Who** frontier proposes, **Ivan decides the names**

After 1.0 nothing goes away until 2.0. So once through all the commands (some fifty, with a plan's), their options, the keys, the fields and the MCP tools, with one question:
would we call it that today? Old names go on working until 2.0. Found so far:

- **`grunt` has to exist** in every `ork.json`. A newcomer has one model and no reason to know the word. A config with one role should just use that one.
- **Three ways to go on with a stuck order,** `--keep`, `--same-job` and `--fixed`, and seven words that begin with "re": recheck, refresh, retry, review, and the options resume,
  revise, recover.
- **Seconds and minutes in many spellings:** `duration_s`, `seconds`, `timeout_s`, `max_minutes`, `check_timeout_seconds`.
- The contract test misses an option (`ork update --version`).
- The first screen of `ork --help` lists 32 commands. A newcomer needs six.
- docs/decisions.md's open question about goblin, grunt and mercenary.
- **Where a job's folder is** (#295): in your checkout, so that your own vitest or jest runs the jobs' tests too.
- **What `write_scope` promises** (#298): it binds the model's tools, and what its commands write is committed all the same.

**As built (2026-12-27).** Ivan took all eight proposals; they're in docs/decisions.md with their reasons, and in docs/cli.md under "Old names".

- **One role is enough, whatever it's called.** Your own file decides before a repo's which role that is, or a cloned repo with a role called `grunt` would get everyone's orders.
- **`ork plan merge` and `ork plan resume`, `auto_retries`, `max_total_tokens`, and `ork --help` in groups.** The old names are read until 2.0, and the contract test has them.
- **What a job's commands leave outside its scope** is in the report (`outside_scope`) and said at a plan's end. The model has a `delete_file`, for files in its scope and for those that weren't there when the job began. On the first
  real order Muse deleted its coverage file by itself.
- **Left as it is:** where jobs' folders are, which isn't promised now, and the spellings of time.

**Acceptance:** a list with a decision for each, in docs/decisions.md, and what was decided is built.

### T10 · A look at the whole for safety

**Branch** one per fix · **Depends on** T07 · **Who** frontier

Every change was read when it came in. Nobody has read the whole, and v0.9.7's worst mistake was one that every reader of the change had missed.

- **Each place where trust is decided, read as someone who wants to get past it:** what may be merged, the sandbox, keys, the war room's token, the `ork.json` of a
  cloned repo, the MCP tools, the install scripts. By frontier, and by a second model that knows nothing of ork.
- **Known already:** the setup's list of what may run cuts a long command at the terminal's edge, and a cloned repo can fill that list; a job's own caches and the files git ignores can make its check pass
  (docs/ideas.md); `worktree.setup` of an order that goes on from a model's work.
- **SECURITY.md** says what holds in 1.x, and which versions get fixes.
- **The licences of what's in the file:** ork contains some 270 packages and React. All may be used, but most ask for their notice to come along, and it doesn't. A file in each
  download, made by the release (Ivan merges the workflow).
- The README says that ork sends nothing to us: no statistics, no reports. Check it, then write it down.

**As built (2026-12-27).** What was found is in docs/dogfood/v1.0.md: nine things, two of them serious (#304 to #309).

- **`passed` means now that the checks ran to their end and passed.** Before, it meant that nothing spoke against it.
- **Nothing outlives a command in the native sandbox** (#307). It took a supervisor beside each command, and a third small module with `unsafe`, for macOS (docs/decisions.md).
- **`ork recheck JOB --fresh`** runs a job's checks where only its commit is, so files that git ignores can't be why they pass. Not by itself before every apply: that would double the time of each job, and a plan checks
  its merges in a folder of its own anyway.
- **The licences are in the program, `ork license`,** not in a file beside it made by the release: so they're there however ork came to someone, and no workflow had to change. `scripts/licences.mjs` writes them; a test
  fails when a package is missing.
- **SECURITY.md** says what leaves your computer, and that only the latest release gets fixes.
- **One hole stays open, and is said:** on macOS a job can read the variables of your other programs. Apple's sandbox has no rule against it; `ork key set` keeps a key out of its reach.

**Acceptance:** what was looked at and what was found, in docs/dogfood/v1.0.md; no open finding that matters.

### T11 · v1.0.0-rc.1

**Branch** `release/v1.0.0-rc.1` · **Depends on** T09, T10 · **Who** frontier

A test version with the final names, for T12. `ork update` offers it to nobody who doesn't ask for it by name.

**Out on 2026-12-28,** with T08's `each` and `covers`. Tried before it on the twenty projects, in Linux containers: docs/dogfood/v1.0.md. Whoever has a test version is offered the next one by `ork update` (T13 needs that).

### T12 · Strangers try it

**Branch** none, a log in docs/dogfood/v1.0.md · **Depends on** T15 · **Who** Ivan finds them, frontier writes it down

Three people, two systems, their own projects, the README and a stopwatch. Nobody helps; they say where they got stuck. Ivan's friend, on a
Mac with an API key, starts with v1.0.1 and counts as one of the three if it went without help. If there aren't three among friends: one post that looks for testers, which isn't the announcement.

### T13 · What stopped them

**Branch** one per fix · **Depends on** T12 · **Who** frontier

Only what stopped someone, or nearly did, as 1.0.1 and so on (1.0.1 is out, 2026-12-29: a review's ten findings and Ivan's first two). The rest goes to docs/ideas.md. If two of the three needed help, it's fixed,
released and tried by someone new.

### T14 · The contract

**Branch** `feat/contract` · **Depends on** T11 · **Who** any, the promise itself frontier

- A section on top of docs/cli.md says what holds until 2.0: the commands and their options, exit codes, the JSON of `result` and the events, the fields of an
  order, a plan and a report, `ork.json`'s keys, the MCP tools. New ones may come; none goes away or changes its meaning.
- And what doesn't hold: messages for people, the dashboard and the war room, the files in `.ork/`, prompts, and
  which model a routed order goes to.
- **A test that holds it,** `tests/it/contract.rs`: a recorded example of each `result`, order, plan and `ork.json`. A field that's gone, or
  has another type, fails; a new one passes. It's there since v0.9.5. T14 added the words that scripts compare (`failed_checks`, `held`) and what ork makes of what's left out.
- A repo with v0.9's `.ork/` and `ork.json` works with 1.0 (in the same test).

**Acceptance:** `cargo test --all-features --test it -- contract::`.

### T15 · v1.0.0

**Branch** `release/v1.0.0` · **Depends on** T14 · **Who** frontier, on Ivan's word (2026-12-28)

What rc.1 was, with the contract, the fix for projects that have to be built (#321) and one for answers that got lost, which the release's own checks found. The README names one version again, and links to what stays until 2.0.

**Acceptance:** all five files with their checksums; the install line on each system; `ork update` from v0.9.10 and from v1.0.0-rc.1.

### T16 · The announcement

**Branch** `docs/announcement` · **Depends on** T08, T13 · **Who** Ivan posts, frontier drafts

- **One post:** the problem, what ork does, how "passed" is earned, T08's number with its limits, how to try it in 15 minutes, what it can't do, and why not simply Claude's
  own subagents or Ollama's plugin.
- **The README for someone who has a minute:** what it is, the number, three steps. The rest one click away.
- For whoever follows the link: a recording of a plan at work (under a minute), a picture for links, a description that
  names Antigravity, docs/landscape.md checked again, the plans of old versions in `docs/plans/`.
- **Ivan decides where and when**, and posts it himself. To pick from: r/LocalLLaMA (the closest to who it's for),
  Show HN, r/ClaudeAI, a post of his own.
- Someone answers issues in the days after. No new version during them, except for a bug that stops people.

## Risks

| Risk | What we do |
|---|---|
| An install per job is slow, or fails, in a big project | It's only for projects where a link is wrong. The setup tries it once and says how long it took; `worktree.link` and `setup` stay as the way to say it yourself |
| Twenty projects download several gigabytes | Slim images, one project at a time, once per release |
| The number on wide work is bad | T08 says what happens then, before anyone knows it |
| Three people don't turn up | Ivan's friend and one more, on two systems, and the post says how many tried it |
| Nobody of ours has a Mac | CI runs every test on one, T03 runs there too, and the first of T12 has one |
| A promise that's too wide ties our hands | T14 says what isn't promised, in the same place |
| Many people at once, one maintainer | Issue forms that ask for `ork doctor --json`, and a week without other plans |
