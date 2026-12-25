# Plan: v1.0, ork for people who aren't us

Drafted 2026-12-24. Ivan: "I think we have quite enough for v1.0". So this plan adds no features. Other people try
[v0.9.5](plan-v0.9.5.md), what stops them is fixed, then ork promises what will stay the same, and then we tell people.

**v1.0 is meaningful when this works:**

> Someone who has never heard of ork reads one post. Fifteen minutes later, on their own computer, a cheap model's
> first change is in their branch. They know from our numbers what ork saves them, and when it doesn't.

**Why the promise comes after the people:** what they stumble over may need a command, a key or a default to change, and
after 1.0 those stay as they are. Before it, a change is one line in the changelog.

**First v0.9.7** (2026-12-25): while nobody new has tried ork yet, [v0.9.7](plan-v0.9.7.md) makes drafts fast and has the setup ask about the
sandbox, since defaults stay after 1.0.

## How to work from this file (agents: read this first)

As in plan-v0.9.5.md. **A new idea goes to docs/ideas.md, not into this plan.**

## Progress

- [ ] T01 A first local model (#268)
- [ ] T02 Strangers try it
- [ ] T03 What stopped them
- [ ] T04 What 1.0 promises: the contract, and a test that holds it · explain
- [ ] T05 The announcement, and v1.0.0

```mermaid
flowchart LR
  T01 --> T02 --> T03 --> T04 --> T05
```

## Done when

1. **Three people who aren't Ivan** get from the README to a first applied change in 15 minutes with no help, on at
   least two different systems. (v0.9's fifth mark asks for one.)
2. **A test fails when something 1.0 promised changes**: a command's JSON, an exit code, a key of `ork.json`, a field
   of an order or a report.
3. **No open bug loses work or keeps ork from starting.**

## Not in v1.0

- **Vendors' own programs as workers** (#235), **agents that start agents** (#186). A sandbox of macOS's own (#143) moved into v0.9.7.
- **Package managers** (Homebrew, winget, crates.io): each is one more thing to keep up to date per release. When
  someone asks.
- **Signed programs** for Windows and macOS: certificates cost money every year. The install line avoids most of it.

## Tasks

### T01 · A first local model (#268)

**Branch** `docs/first-local-model` · **Depends on** v0.9.5 · **Who** frontier

Ivan, 2026-12-24: his friends have no local model yet, and he'd like to introduce them to that first. The README says "a server that
answers on your machine" and leaves someone who has none alone with it.

- **A page, docs/local-model.md:** what fits on which graphics card, said honestly, also when an API key is the better start;
  one program to begin with, step by step on Windows; how to see that it's fast enough.
- **`ork init` and `ork doctor` notice a server that cuts the conversation short.** Ollama's own documentation gives a model 4,096
  tokens on a card under 24 GB, and ork needs 32,768: the setup's small try passes, and the first job fails. Say it, with the
  one setting that changes it.
- `ork init` that finds nothing on the machine says where to begin.

**Built 2026-12-24,** but for the last line: nobody has followed it yet. What came out: below 24 GB of graphics memory no model we tried was good enough
for ork (docs/dogfood/v1.0.md), so the page sends those people to an API key first.

**Acceptance:** the page followed on a computer that had none of it, by someone who hadn't done it before.

### T02 · Strangers try it

**Branch** none, a log in docs/dogfood/v1.0.md · **Depends on** T01 · **Who** Ivan finds them, frontier writes it down

Three people, two systems, the README and a stopwatch. Nobody helps; they say where they got stuck. Ivan's friend, on a
Mac with an API key, is the first, and counts as one of the three if it went without help.

### T03 · What stopped them

**Branch** one per fix · **Depends on** T02 · **Who** frontier

Only what stopped someone, or nearly did. The rest goes to docs/ideas.md. If two of the three needed help, it's fixed,
released as another v0.9.x and tried by someone new.

### T04 · What 1.0 promises

**Branch** `feat/contract` · **Depends on** T03 · **Who** any, the promise itself frontier

- docs/cli.md stops being a draft (its second line says "Draft, 2026-11-23"). A section on top says what holds until 2.0:
  the commands and their options, exit codes, the JSON of `result` and the events, the fields of an order, a plan and a
  report, `ork.json`'s keys, the MCP tools. New ones may come; none goes away or changes its meaning.
- And what doesn't hold: messages for people, the dashboard and the war room, the files in `.ork/`, prompts, and
  which model a routed order goes to.
- **A test that holds it:** a recorded example of each `result`, order, plan and `ork.json`. A field that's gone, or
  has another type, fails; a new one passes.
- A repo with v0.9's `.ork/` and `ork.json` works with 1.0: old jobs are listed, an old plan can be read and applied.
- docs/cli.md is in the order someone looks things up, not by the version that brought them.

**Already there (2026-12-24, while v0.9.5 waits for its release):** the test and the old repo, `tests/it/contract.rs`. It holds what's
recorded today; what 1.0 promises is recorded again after T03, once strangers have shown what has to change. Until then a
change is allowed, but nobody makes one without seeing it. docs/cli.md is in its new order, too. Still to do: the section on
top of it that says what holds until 2.0.

**Acceptance:** `cargo test --all-features --test it -- contract::`.

### T05 · The announcement, and v1.0.0

**Branch** `release/v1.0.0` · **Depends on** T04 · **Who** Ivan posts, frontier drafts

- **First, the number on wide work** (2026-12-25). What the README has is one feature: a dollar cheaper, half an hour slower. That says when
  not to use ork. The same change in many files, or tests for many files, with ork and without it, as in v0.9.5's T01: two sessions of
  Ivan's Claude plan, when he says. Whichever way it comes out, it goes into the post.
- One post: the problem, what ork does, v0.9.5's number with its limits, how to try it in 15 minutes, what it can't do.
- For whoever follows the link: a recording of a plan at work (under a minute), a picture for links, a description that
  names Antigravity, docs/landscape.md checked again, the plans of old versions in `docs/plans/`.
- **Ivan decides where and when**, and posts it himself. To pick from: r/LocalLLaMA (the closest to who it's for),
  Show HN, r/ClaudeAI, a post of his own.
- Someone answers issues in the days after. No new version during them, except for a bug that stops people.

## Risks

| Risk | What we do |
|---|---|
| Three people don't turn up | Ivan's friend and one more, on two systems, and the post says how many tried it |
| Nobody of ours has a Mac | CI runs every test on one, and the first of T02 has one. Until then the README says it's untried by people |
| A promise that's too wide ties our hands | T04 says what isn't promised, in the same place |
| Many people at once, one maintainer | Issue forms that ask for `ork doctor --json`, and a week without other plans |
