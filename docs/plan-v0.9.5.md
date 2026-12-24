# Plan: v0.9.5, what ork saves, and one line to install it

Drafted 2026-12-24, the day v0.9.0 came out. It's the first half of what was one plan for v1.0; Ivan: "we could do a
0.9.5 and then 1.0 if that would make more sense?" It does. What we can do ourselves is here. What needs other people,
and what can't be taken back afterwards, is in [plan-v1.0.md](plan-v1.0.md).

**v0.9.5 is meaningful when this works:**

> We can say what ork saved on one real feature, with a number from both ways of building it. And whoever wants to try
> it needs one line to have `ork` on their computer.

## Why these tasks

| What was seen on 2026-12-24 | What it says |
|---|---|
| The two outside tests (docs/dogfood/v0.9.md): the agents cost $0.56 and $0.22, **the chief around them $14.41 and $5.17** | Nobody has measured what the same features cost without ork, and it's the first thing a reader will ask (T01) |
| 19 of the second run's 51 steps were reading the changes and looking at how things stand | ork has all of that and gives it in pieces (T02) |
| macOS refuses an unsigned program that a browser downloaded, and Windows warns about one | Neither happens to a file fetched by a script (T03) |
| The README doesn't say what ork saves; CONTRIBUTING.md sends people to v0.1's plan; SECURITY.md says "pre-1.0" | Someone new reads these first (T04) |

## How to work from this file (agents: read this first)

The rules of docs/plan-v0.7.md, "How to work from this file", hold here too, and v0.9's: build it with ork where a
check can judge the work, review first and then read ork's review.

**A new idea goes to docs/ideas.md, not into this plan.** Only a bug, or something that keeps a newcomer from their
first change, gets in.

## Progress

- [ ] T01 Does it pay? The same feature without ork · measure
- [ ] T02 Fewer steps for the chief after a plan
- [ ] T03 One line to install
- [ ] T04 The first page
- [ ] T05 v0.9.5

```mermaid
flowchart LR
  T01 --> T02 --> T05
  T01 --> T04
  T03 --> T04 --> T05
```

## Done when

1. **The README says what ork saves, with a number from the same feature done with and without it**, whichever way it
   comes out, and says when not to use it.
2. **Reading a plan's changes and looking at how things stand takes the chief at most 8 steps** on the next real plan
   (it was 19).
3. **One line installs it** on every system the README names, tried in CI from an empty home folder.

## Not in v0.9.5

- **The setup menu** (#240: pick a service, paste a key, pick a model). Ivan's call, 2026-12-24: later. **If his friend on
  Antigravity gets stuck on the config with v0.9.0, it comes in here**, since that's what would stop the others too.
- Everything in plan-v1.0.md, "Not in v1.0".

## Tasks

### T01 · Does it pay? The same feature without ork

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
  Then the README says what ork is good for instead, as far as we can show it (work on your own hardware, several
  pieces at once, a second look at every change), and T02 gets bigger before anything is announced.
- v0.9's cost mark, $0.18 an order, goes: a session's own tools and skills cost more than that before it does anything.
  The new mark is this comparison.

### T02 · Fewer steps for the chief after a plan

**Branch** `feat/fewer-steps` · **Depends on** T01 · **Who** frontier

The first run took 140 steps and the second 51, where 20 were wanted. The waits are fixed (#244), and so are the fixes'
roles (#245), the lost review and the draft that dropped the budget (#248). What's left, by what it took in the second run:

- **Reading the changes: 11 steps, $1.26.** The chief read the merged work in pieces, twice. `ork diff PLAN` gives it at
  once; see why it wasn't used, then change the guide or the command.
- **Looking at how things stand: 8 steps, $0.68.** What a plan prints when it's done should be all there is to know: the
  findings in full, what each fix did, what to do next.
- **A check that fails once and passes the next time** held an order in the first run, and the chief ran the tests four times
  to see it. When a plan's check fails after a merge, ork runs it once more before it holds the order, and says so
  when it passes.

T01 may add one more; four is enough.

### T03 · One line to install

**Branch** `feat/install` · **Depends on** nothing · **Who** any

- `curl -fsSL … | sh` for Linux and macOS, `irm … | iex` for Windows: finds the right file, checks it against
  GitHub's digest as `ork update` does, puts it in a folder of your own, says how to get it on the PATH, and asks for
  no admin rights.
- Both are short enough to read first, and the README says so. The download by hand stays.
- The CI part changes `.github/workflows/`: Ivan merges it.

**Acceptance:** both run in CI on Linux, macOS and Windows, from an empty home folder to `ork --version`.

### T04 · The first page

**Branch** `docs/first-page` · **Depends on** T01, T03 · **Who** frontier

- The README's first screen: what it's for, T01's number, one line to install. What it costs, and when not to use it,
  comes before the feature list.
- CONTRIBUTING and SECURITY are true again.

**Acceptance:** every command in the README is run as it's written, on a clean system.

### T05 · v0.9.5

**Branch** `release/v0.9.5` · **Depends on** T02, T04 · **Who** frontier, on Ivan's word

The marks measured and written down in docs/dogfood/v0.9.5.md, the missed ones too, then the release.

## Risks

| Risk | What we do |
|---|---|
| The measurement comes out against ork | It's done first, and it decides what the README says and how big T02 is |
| "Nothing new" is hard to keep | Ideas go to docs/ideas.md. What gets in has to stop a newcomer |
| An install script is a program people run unread | It's short, it's in the repo, it checks the digest, and the download by hand stays |
