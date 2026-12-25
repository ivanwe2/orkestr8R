# Plan: v0.9.7, fast plans, and a safe start

Drafted 2026-12-25, while v1.0 waits for its first strangers ([plan-v1.0.md](plan-v1.0.md), T02). Ivan, about the list of
ideas that were left: "plan drafts need to be fast so thats a must have!"

**v0.9.7 is meaningful when this works:**

> You hand ork your notes, and a few minutes later a plan runs that a second model has read. Someone new is asked by the setup
> whether what a model writes may run outside a sandbox, on a Mac too, and ork installs on a network that GitHub has
> stopped answering.

## Why these tasks

| What was seen | What it says |
|---|---|
| The third run of localdub#54: two drafts, 15.5 and 7.7 minutes. **17 of the first 26 minutes were the check by a second model** | The wait before anything runs is longer than the work (13 minutes). T01 |
| All checks of drafts we have on disk: Mistral wrote 17,000 to 79,000 tokens for one, nearly all of it thinking, in 2.4 to 10 minutes. Qwen4 35B wrote 7,000, in 50 and 76 seconds, and by our notes all of its first six findings were right | It isn't the reading that takes the time, it's thinking without a limit. T01 |
| Eleven replies in nine of those drafts and checks hit their limit of tokens and handed in nothing, up to two minutes each | After such a reply the next one goes out with the same freedom to think. T01 |
| **The sandbox is off unless someone turns it on, and `ork init` never mentions it.** On macOS there's none but docker | It's the first question of anyone careful, and 1.0 promises that defaults stay. T03, T04 |
| The install scripts ask GitHub's API, which answers 60 times an hour per network. v0.9.6 had no Mac files for half an hour, since GitHub had no Mac free | A stranger's first command fails for a reason that isn't theirs. T05 |

## How to work from this file (agents: read this first)

The rules of docs/plan-v0.7.md, "How to work from this file", and docs/plan-v0.9.5.md's hold here too. **A new idea goes to
docs/ideas.md, not into this plan.** Only what the marks below need gets in.

## Progress

- [x] T01 Fast drafts · measure, explain
- [ ] T02 Three small things about plans
- [x] T03 A sandbox of macOS's own (#143) · explain
- [x] T04 The setup asks about the sandbox
- [x] T05 Install without asking GitHub's API
- [ ] T06 v0.9.7

```mermaid
flowchart LR
  T01 --> T06
  T02 --> T06
  T03 --> T04 --> T06
  T05 --> T06
```

## Done when

1. **localdub#54's notes, drafted again: a plan that a second model has read in at most 5 minutes.** One draft took 15.5, and its
   check gave up. The same notes, the same commit, three times in a row.
2. **The fast check still finds what would make an order fail.** Eight of the plans whose checks are on disk are checked again: of the
   findings that mattered, at least as many as the slow check had. Written down one by one, in docs/dogfood/v0.9.7.md.
3. **`ork init` asks about the sandbox, tries the project's own checks in it, and turns it on only when they pass.** Tried on three kinds
   of project (Rust, Node, Python).
4. **On a Mac a job can't write outside its worktree or read `~/.ssh`,** by the same tests as on Linux, on GitHub's Macs.
5. **The install line works while GitHub's API refuses,** and on a system that the newest release has no file for.

## Not in v0.9.7

- **Orders that start while the check still reads.** It would hide the wait instead of ending it, and a finding would have to stop
  work that's under way. Only if mark 1 can't be met without it.
- **The sandbox on by default,** without a question. It needs settings in many projects (docs/decisions.md, v0.5), and a first job that fails for
  that reason is worse than a question.
- What plan-v1.0.md leaves out.

## Tasks

### T01 · Fast drafts

**Branch** `feat/fast-drafts` · **Depends on** nothing · **Who** frontier

Measure first: every check we have can be replayed, since a check's order holds the plan it read, and its job the commit. Then keep
what helps, and only that:

- **A limit on thinking.** A check and a draft say how much of it they need. OpenRouter takes an effort or a number of tokens, llama.cpp a
  budget of its own; a server that knows neither is left alone.
- **After a reply that was cut off in the middle of a thought, the next one thinks less.** This holds for every job.
- **The checker starts with the code in front of it:** the files the plan names are in its first message, as far as they fit, instead
  of ten turns of reading.
- **The quicker model checks,** when the pool has one that's good enough: the scoreboard knows how long each takes.
- **One checker per order, side by side,** if the above isn't enough: each has less to read.
- **A revision hands in what changed,** not the whole plan again.
- The check gets a time limit that fits: 3 minutes instead of 10. What it has by then is handed in.

**As built (2026-12-25).** Marks 1 and 2 are met, the numbers are in docs/dogfood/v0.9.7.md. What helped, by how much it did:

- **The limit on thinking, and one checker per order side by side.** Not the quicker model by itself: alone with a whole plan, Qwen4 35B took
  25 to 88 seconds and found 8 of the 31. The same model with one order each finds more than the slow check did.
- **Fields in the order they're written** (#278). ork sent every form with its fields sorted by name, and llama.cpp holds a
  model to that order: a plan's orders came before what they share, and a model that got to `needs` too late could only write `needs_`,
  three times out of three. The other models wrote every edit's new text before the old one.
- **Fewer turns.** With 40, a drafter that had seen all it needed after 27 seconds went round for two minutes more. Now 16.
- **Only what changes** in a revision, and the files the notes name in the first message.
- Found on the way: a draft waited for the project's setup and a container it had no use for (19 seconds here), and a plan whose checks can't
  find their project was valid.

A quicker model isn't picked by itself: ork takes the cheapest one that's free, as always. With a local one that's a check of about three
minutes, with Qwen4 35B by key about half a minute, for 2 to 5 cents.

**Acceptance:** marks 1 and 2; `cargo test --all-features --test it -- draft:: critic::`.

### T02 · Three small things about plans

**Branch** `fix/plan-papercuts` · **Depends on** nothing · **Who** any, by a plan of ork's

- **A draft that still leaves out who does the work** after its reminder says so at the end of `ork plan draft`, to the one
  who asked for it, and `--run` doesn't start it.
- **`max_parallel` in a plan:** at most so many of its orders at once, whatever the servers allow. The drafter knows the field.
- **A plan that waits says what's true:** a job that has ended since is taken in before `ork plan status` or `retry` says what's held
  or running.

**Acceptance:** `cargo test --all-features --test it -- plans:: draft::`.

### T03 · A sandbox of macOS's own (#143)

**Branch** `feat/macos-sandbox` · **Depends on** nothing · **Who** frontier

Left out of v0.5 because there was no Mac to test on. CI has had Macs since v0.9.0.

- `sandbox.mode: native` on macOS runs each command through `/usr/bin/sandbox-exec`, with a profile made from the same policy as on
  Linux: writes only in the worktree, the job's temp folder, its build cache and `sandbox.write`; no network when it's off. Reads: everything but what's private
  (home folders, other volumes, temp folders, the checkout), with what a job may read on Linux let back in. The plan said "as on Linux", a list of
  what may be read; Xcode, frameworks and Homebrew are in too many places for that.
- The same hidden helper as on the other systems (`ork __sandbox`), so everything around it stays as it is.
- Apple calls `sandbox-exec` deprecated and has no replacement for it. When it's missing, ork says so and starts no job.

- **The keychain is out of reach:** agents keep their logins there, and `security` hands them to any program that asks as you.

**Acceptance:** the Linux sandbox tests that aren't about Landlock run on CI's Macs. They may not skip there.

### T04 · The setup asks about the sandbox

**Branch** `feat/setup-sandbox` · **Depends on** T03 · **Who** frontier

- One more question in `ork init`, after the commands: may what a model writes run as you, or in a sandbox? It says in a sentence what
  either means.
- **A yes is tried before it's written down:** the project's own checks run in a worktree inside the sandbox. They pass: it's on. They don't, and they
  pass outside: ork says what was refused and leaves it off, with docker as the other way. The question says beforehand that a check
  which fails inside runs once more outside.
- **A check that fails both ways** says nothing about the sandbox: ork shows why it failed (a job's would too), turns the sandbox on, since that's what they
  chose, and says that no test has shown it to fit.
- `ork doctor` says when it's off, once, as a note and not as an error. The README says it where the first job is.

**Acceptance:** mark 3, and tests of the question with a fake project whose check passes only outside.

### T05 · Install without asking GitHub's API

**Branch** `fix/install-no-api` · **Depends on** nothing · **Who** any

- The scripts and `ork update` take the file and its `.sha256` from the release's own download address, which has no hourly
  limit. Releases before v0.9.6 have no `.sha256`: those are downloaded by hand (decided while building; asking the API for them was the plan).
- **When the newest release has no file for this computer yet, they take the one before** and say so.

**Tried (2026-12-25):** on Debian with curl and Alpine with wget while api.github.com didn't answer; with a newest release that has no files,
it said so and took the one before; on Windows in both PowerShells.

**Acceptance:** `install.yml` passes; a run with the API blocked; `cargo test --all-features --test it -- update::`.

### T06 · v0.9.7

**Branch** `release/v0.9.7` · **Depends on** T01, T02, T04, T05 · **Who** frontier

The marks measured and written down in docs/dogfood/v0.9.7.md, the missed ones too, then the release.

## Risks

| Risk | What we do |
|---|---|
| Less thinking finds less | Mark 2, on plans whose mistakes are known. If the fast one misses what matters, the time limit grows, not the list of excuses |
| A change that helps one model breaks another | Every setting is tried on the cheap cloud models and on the local one, and a server that doesn't know it never sees it |
| A sandbox refuses something a project needs | That's why the setup tries the project's checks first. `sandbox.read` and `sandbox.write` add folders |
| Apple takes `sandbox-exec` away | A clear error, and docker mode |
