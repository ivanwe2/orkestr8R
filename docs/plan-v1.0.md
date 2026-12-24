# Plan: v1.0, ork for people who aren't us

Drafted 2026-12-24, the day of v0.9's two outside tests. Ivan: "I think we have quite enough for v1.0". So this
plan adds no features. It makes what's there start on other people's computers, says honestly what it saves, promises
what will stay the same, and then tells people.

**v1.0 is meaningful when this works:**

> Someone who has never heard of ork reads one post. Fifteen minutes later, on their own computer, a cheap model's
> first change is in their branch. They know from our numbers what ork saves them, and when it doesn't.

## Why these tasks

Looked up on 2026-12-24, before planning:

| What was checked | What it says |
|---|---|
| The Linux file of v0.8.0, started on five systems | It runs on Ubuntu 24.04 and Debian 13. **On Ubuntu 22.04, Debian 12 and Alpine it doesn't start** (#246): it's built on the newest Ubuntu and needs that one's glibc or newer. CI runs on the same system, so it can't see it (T01) |
| The same code as a static file, on GitHub's machines | Starts on all seven systems tried, from Ubuntu 20.04 on, Intel and ARM. All 1,006 tests pass on Intel; on ARM five fail, all because `ork update` has no file name for it (T01) |
| macOS, on GitHub's machines | Compiles without a change, and all our tests pass, but for the same five as on ARM. There's no file for it, and nobody has used ork on a Mac (T01) |
| The two outside tests (docs/dogfood/v0.9.md) | The agents cost $0.56 and $0.22. **The chief around them cost $14.41 and $5.17.** What the same features cost without ork, nobody has measured, and it's the first thing a reader will ask (T02) |
| `docs/cli.md`, which agents and scripts depend on | Its second line says "Draft, 2026-11-23". Nothing says what may change after 1.0 (T04) |
| CONTRIBUTING.md, SECURITY.md, docs/landscape.md | The first sends people to v0.1's plan, the second says "pre-1.0", the third says to check it again before relying on it (T06) |
| `ork update` from a test version | `1.0.0-rc.1` counts as the same as `1.0.0`: whoever tries a test version would never be offered the real one (T01) |

## How to work from this file (agents: read this first)

The rules of docs/plan-v0.7.md, "How to work from this file", hold here too, and v0.9's: build it with ork where a
check can judge the work, review first and then read ork's review.

**A new idea goes to docs/ideas.md, not into this plan.** Only a bug, or something that keeps a newcomer from their
first change, gets in.

## Progress

- [ ] T01 It starts on your computer: older Linux, ARM, Macs (#246)
- [ ] T02 Does it pay? The same feature without ork · measure
- [ ] T03 What the two outside tests showed the chief still does by hand
- [ ] T04 What 1.0 promises: the contract, and a test that holds it · explain
- [ ] T05 One line to install
- [ ] T06 The first page, and the documents behind it
- [ ] T07 Strangers try it
- [ ] T08 The announcement, and v1.0.0

```mermaid
flowchart LR
  T01 --> T05 --> T06 --> T07 --> T08
  T02 --> T03
  T02 --> T06
  T03 --> T07
  T04 --> T07
```

## Done when

1. **It starts everywhere it says it does.** Each release's files are started on the systems the README names,
   before they're published.
2. **Three people who aren't Ivan** get from the README to a first applied change in 15 minutes with no help, on at
   least two different systems. (v0.9's fifth mark asks for one.)
3. **The README says what ork saves, with a number from the same feature done with and without it**, whichever way it
   comes out, and says when not to use it.
4. **A test fails when something 1.0 promised changes**: a command's JSON, an exit code, a key of `ork.json`, a field
   of an order or a report.
5. **No open bug loses work or keeps ork from starting.**

## Not in v1.0

- **The setup menu** (#240: pick a service, paste a key, pick a model). Ivan's call, 2026-12-24: a next phase. If the
  strangers of T07 get stuck on the config, that's the reason to bring it forward.
- **Vendors' own programs as workers** (#235), **giving a server back while jobs run** (#236), **agents that start
  agents** (#186), a sandbox of macOS's own (#143; docker mode is the answer on a Mac until then).
- **Package managers** (Homebrew, winget, crates.io): each is one more thing to keep up to date per release. When
  someone asks.
- **Signed programs** for Windows and macOS: certificates cost money every year. The README says what the system will
  say, and T05's line avoids most of it.

## Tasks

### T01 · It starts on your computer (#246)

**Branch** `feat/platforms` · **Depends on** nothing · **Who** frontier; **Ivan merges** (`.github/workflows/`)

- The Linux files are static (`x86_64` and `aarch64-unknown-linux-musl`): no system library has to match. The Intel one
  keeps its name, so `ork update` from an older version finds it.
- Macs: one file for Apple's own chips, one for Intel.
- The release starts each Linux file on old and small systems (Ubuntu 20.04, Debian 11, Alpine), and stays a draft
  until the Linux and Windows files are there.
- **A Mac can hold up nothing.** On 2026-12-24 GitHub gave up on our job after 15 minutes without a free one. So
  their files come in a job of their own, added when it's done, and the Mac's CI run isn't a required check.
- `ork update` knows the new files, and that `1.0.0` comes after `1.0.0-rc.1`.
- It can go out with v0.9.0, so the friend who tests that isn't stopped by their computer.

**Acceptance:** CI green on all of them, and `ork --version` on each system the README names.

### T02 · Does it pay? The same feature without ork

**Branch** `docs/does-it-pay` · **Depends on** nothing · **Who** Ivan starts it, frontier measures

One feature, twice: localdub#54 (notifications on the page) was built with ork on 2026-12-24, in 34 minutes, for $5.17 and
$0.22. Now again by Claude Code alone: from the same commit, in a clone of its own that can't see the first one, with the
same decisions, model (Opus 5.6) and effort. It isn't merged.

| Compared | How |
|---|---|
| Cost | `scripts/chief-cost.mjs` on both sessions at list prices, plus the agents' bill |
| Time | from the prompt to the pull request |
| Quality | the same checks, then both changes reviewed by a model that isn't told which is which |

- It costs one Claude Code session of Ivan's plan, so he says when.
- **One pair is an example, not a proof.** It's written down as one: the feature, the numbers, the date.
- **It may come out against ork.** Four small orders carried the whole cost of a session that plans, reads and checks.
  Then the announcement says what ork is good for instead, as far as we can show it (work on your own hardware, several
  pieces at once, a second look at every change), or it waits for T03.
- v0.9's cost mark, $0.18 an order, goes: a session's own tools and skills cost more than that before it does anything.
  The new mark is this comparison.

### T03 · What the two outside tests showed the chief still does by hand

**Branch** `feat/fewer-steps` · **Depends on** T02 · **Who** frontier

The first run took 140 steps and the second 51, where 20 were wanted. The waits are fixed (#244), and so are the fixes'
roles (#245), the lost review and the draft that dropped the budget (#248). What's left, by what it took in the second run:

- **Reading the changes: 11 steps, $1.26.** The chief read the merged work in pieces, twice. `ork diff PLAN` gives it at
  once; see why it wasn't used, then change the guide or the command.
- **Looking at how things stand: 8 steps, $0.68.** What a plan prints when it's done should be all there is to know: the
  findings in full, what each fix did, what to do next.
- **A check that fails once and passes the next time** held an order in the first run, and the chief ran the tests four times
  to see it. When a plan's check fails after a merge, ork runs it once more before it holds the order, and says so
  when it passes.

T02 may add one more; three to four is enough.

### T04 · What 1.0 promises

**Branch** `feat/contract` · **Depends on** nothing · **Who** any, the promise itself frontier

- docs/cli.md stops being a draft. A section on top says what holds until 2.0: the commands and their options, exit
  codes, the JSON of `result` and the events, the fields of an order, a plan and a report, `ork.json`'s keys, the MCP
  tools. New ones may come; none goes away or changes its meaning.
- And what doesn't hold: messages for people, the dashboard and the war room, the files in `.ork/`, prompts, and
  which model a routed order goes to.
- **A test that holds it:** a recorded example of each `result`, order, plan and `ork.json`. A field that's gone, or
  has another type, fails; a new one passes.
- A repo with v0.9's `.ork/` and `ork.json` works with 1.0: old jobs are listed, an old plan can be read and applied.
- docs/cli.md is in the order someone looks things up, not by the version that brought them.

**Acceptance:** `cargo test --all-features --test it -- contract::`.

### T05 · One line to install

**Branch** `feat/install` · **Depends on** T01 · **Who** any

- `curl -fsSL … | sh` for Linux and macOS, `irm … | iex` for Windows: finds the right file, checks it against
  GitHub's digest as `ork update` does, puts it in a folder of your own, says how to get it on the PATH, and asks for
  no admin rights.
- **Why it's worth a script:** macOS refuses an unsigned program that a browser downloaded, and Windows warns about
  one. Neither happens to a file fetched this way.
- Both are short enough to read first, and the README says so. The download by hand stays.

**Acceptance:** both run in CI on every system of T01, from an empty home folder to `ork --version`.

### T06 · The first page, and the documents behind it

**Branch** `docs/v1.0` · **Depends on** T02, T05 · **Who** frontier

- The README's first screen: what it's for, T02's number, a recording of a plan at work (under a minute), one line to
  install. What it costs, and when not to use it, comes before the feature list.
- CONTRIBUTING, SECURITY and docs/landscape.md are true again; the plans of old versions go to `docs/plans/`.
- The repo's own page: a description that names Antigravity, a picture for links.

**Acceptance:** every command in the README is run as it's written, on a clean system.

### T07 · Strangers try it

**Branch** none, a log in docs/dogfood/v1.0.md · **Depends on** T03, T04, T06 · **Who** Ivan finds them, frontier fixes

`v1.0.0-rc.1` is a test version on GitHub. Three people, two systems, the README and a stopwatch. Nobody helps; they say
where they got stuck. What stopped someone gets fixed, then `rc.2`. Ivan's friend on Antigravity is the first, with
v0.9.0.

### T08 · The announcement, and v1.0.0

**Branch** `release/v1.0.0` · **Depends on** T07 · **Who** Ivan posts, frontier drafts

- One post: the problem, what ork does, T02's number with its limits, how to try it in 15 minutes, what it can't do.
- **Ivan decides where and when**, and posts it himself. To pick from: r/LocalLLaMA (the closest to who it's for),
  Show HN, r/ClaudeAI, a post of his own.
- Someone answers issues in the days after. No new version during them, except for a bug that stops people.

## Risks

| Risk | What we do |
|---|---|
| The measurement comes out against ork | It's done early, and it decides what's announced. A post with a claim that doesn't hold is worse than none |
| "No features" is hard to keep | Ideas go to docs/ideas.md. What gets in has to stop a newcomer |
| Nobody of ours has a Mac | CI runs every test on one. T07 looks for one person who has one; until then the README says it's untried by people |
| A promise that's too wide ties our hands | T04 says what isn't promised, in the same place |
| Many people at once, one maintainer | Issue forms that ask for `ork doctor --json`, and a week without other plans |
