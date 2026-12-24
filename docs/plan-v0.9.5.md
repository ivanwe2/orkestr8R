# Plan: v0.9.5, easy to start, and a number for what it saves

Drafted 2026-12-24, the day v0.9.0 came out. It's the first half of what was one plan for v1.0; Ivan: "we could do a
0.9.5 and then 1.0 if that would make more sense?" It does. What we can do ourselves is here. What needs other people,
and what can't be taken back afterwards, is in [plan-v1.0.md](plan-v1.0.md).

He found the first version of it short ("can we like add something from the ideas?"). So all of docs/ideas.md and the open
issues were gone through again, and two of his own came in: the setup menu (T04, T05) and giving a server back (T06).

**v0.9.5 is meaningful when this works:**

> One line puts `ork` on someone's computer, and a few questions set it up: no file to edit, no variable to set. We can
> say what it saved on one real feature, with a number from both ways of building it. And whoever wants their graphics card
> back gets it with one command, while the work goes on elsewhere.

## Why these tasks

| What was seen on 2026-12-24 | What it says |
|---|---|
| The two outside tests (docs/dogfood/v0.9.md): the agents cost $0.56 and $0.22, **the chief around them $14.41 and $5.17** | Nobody has measured what the same features cost without ork, and it's the first thing a reader will ask (T01) |
| 19 of the second run's 51 steps were reading the changes and looking at how things stand | ork has all of that and gives it in pieces (T02) |
| macOS refuses an unsigned program that a browser downloaded, and Windows warns about one | Neither happens to a file fetched by a script (T03) |
| Setting ork up is a line of options to type, after setting a variable. Ivan: "not sure everyone will be happy typing things into config files" | It's the first thing a newcomer meets. **And where a key is kept has to be settled before 1.0 promises what `ork.json` looks like** (T04, T05) |
| Ivan had to switch the local model off in a hurry: three commands a job, and new jobs kept starting there | One switch for the server, one command for a job (T06) |
| The README doesn't say what ork saves; CONTRIBUTING.md sends people to v0.1's plan; SECURITY.md says "pre-1.0" | Someone new reads these first (T07) |

## How to work from this file (agents: read this first)

The rules of docs/plan-v0.7.md, "How to work from this file", hold here too, and v0.9's: build it with ork where a
check can judge the work, review first and then read ork's review.

**From here on a new idea goes to docs/ideas.md, not into this plan.** Only a bug, or something
that keeps a newcomer from their first change, gets in.

## Progress

- [x] T01 Does it pay? The same feature without ork · measure
- [x] T02 The chief reads less and steps less
- [x] T03 One line to install
- [x] T04 A key without a variable (#240) · explain
- [x] T05 `ork init` asks (#240)
- [x] T06 Give a server back while jobs run (#236)
- [x] T07 The first page
- [x] T08 v0.9.5

```mermaid
flowchart LR
  T01 --> T02 --> T08
  T04 --> T05 --> T07
  T01 & T03 --> T07 --> T08
  T06 --> T08
```

## Done when

1. **The README says what ork saves, with a number from the same feature done with and without it**, whichever way it
   comes out, and says when not to use it.
2. **localdub#54 once more, with this version, costs at most $4.20 in all and 25 steps.** It was $5.39 and 51 with v0.9.0's
   ork, $5.56 and 35 without any (T01). Ivan says when: it takes one more session of his plan.
3. **One line installs it** on every system the README names, tried in CI from an empty home folder.
4. **From `ork init` to a green `ork doctor` without opening a file or setting a variable**, for OpenRouter and for a
   local server.
5. **One command clears a server while a plan runs on it:** nothing new starts there, what ran there goes on elsewhere from
   the work it had, and the plan finishes. Tried on Ivan's box, with his word.

## Not in v0.9.5

- **Vendors' own programs as workers** (#235: `agy -p`, `claude -p`). The most tempting one, since people could use the
  subscriptions they have. But ork's limits on files, secrets and commands are in its own tools, which such a program
  doesn't use, and only Google's rules clearly allow it. It needs a trial of its own first.
- **Agents that start agents** (#186): measured, nothing needs it now.
- **A sandbox of macOS's own** (#143): CI has Macs since v0.9.0, so it could be tested now. Still nobody of ours has one.
- **More for the war room** (starting work from the page, several repos, a light theme), **a picture as a check**: neither
  keeps anyone from starting.
- The menu inside the dashboard: first the one in `ork init`.
- Everything else in plan-v1.0.md, "Not in v1.0".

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

**Result (2026-12-24, docs/dogfood/v0.9.5.md): it didn't pay on this feature.** $5.39 with ork and $5.56 without, 35.5
minutes against 19.5, the same quality in a blind review, twice the tests. ork takes over the writing, which was 30% of the
bill, and running ork cost as much as the writing it saved. So T02 is bigger now, and nothing is announced before it.

### T02 · The chief reads less and steps less

**Branch** `feat/fewer-steps` · **Depends on** T01 · **Who** frontier

The first run took 140 steps and the second 51, where 20 were wanted. The waits are fixed (#244), and so are the fixes'
roles (#245), the lost review and the draft that dropped the budget (#248). What's left, by what it took in the second run:

- **Reading the code before writing the notes: 12 steps, $1.87**, a third of the bill, and then the drafter reads it again. The
  guide says to write down what's decided and to put what you don't know as a question; the drafter reads the code and
  answers with places. Two plans of this version were drafted that way (T04, T06), and the second model found the mistakes in
  them, some of them the chief's own. **Reading isn't wrong, reading everything first is:** T06's better design came from
  the 300 lines the chief read after the first draft had shown where to look.
- **From the draft to the run: 8 steps, $0.51.** `ork plan draft --run` starts a draft that was checked and has no open question.
  Nothing says so where the chief looks. And `--revise` takes no notes file.
- **Reading the changes: 11 steps, $1.26.** The chief read the merged work in pieces, twice. `ork diff PLAN` gives it at
  once; see why it wasn't used, then change the guide or the command.
- **Looking at how things stand: 8 steps, $0.68.** What a plan prints when it's done should be all there is to know: the
  findings in full, what each fix did, what to do next.
- **A check that fails once and passes the next time** held an order in the first run, and the chief ran the tests four times
  to see it. When a plan's check fails after a merge, ork runs it once more before it holds the order, and says so
  when it passes.
- **`ork guide` says what changed in the last version**, in a few lines. In the second run the chief wrote its fixes by hand,
  since a note it had kept from the night before was out of date.

That's enough for one task: the first two are the guide's words and small fixes, and they're worth the most.

**What it turned out to be (2026-12-24).** The skill had said "don't go through the code first" and "read one diff" since
#244, and the second run's chief did neither. It wasn't the words:

- **`--run` was blocked nine times out of ten.** It doesn't start a draft with open questions, and the drafter was told to put
  whatever it had settled itself there: 18 of 20 good drafts had some, nearly all "I chose X; say if not". They're
  `assumed` now, which stops nothing. The notes that gave questions four times out of four gave none, and four assumptions.
- **One diff couldn't be read in one step.** An agent's shell shows about 30,000 characters of a command, and that plan's diff
  was 81,000: the chief cut it up itself, in three steps. `ork diff ID --part N` gives it in parts that fit, to read side by side in one step.
- **`ork plan wait` said that a plan had stopped, not why:** the question, the findings and the next command took two more
  looks. It ends with all of them now. (The chief of this version answered the wrong question that way.)
- The skill has the five steps with their commands, so the common case needs no guide of 27,000 characters.

Whether a chief takes that way is what mark 2 measures.

### T03 · One line to install

**Branch** `feat/install` · **Depends on** nothing · **Who** any

- `curl -fsSL … | sh` for Linux and macOS, `irm … | iex` for Windows: finds the right file, checks it against
  GitHub's digest as `ork update` does, puts it in a folder of your own, and asks for no admin rights. On Windows it
  adds that folder to your own PATH; elsewhere, where every shell has its own file, it prints the one line that does.
- Both are short enough to read first, and the README says so. The download by hand stays.
- The CI part changes `.github/workflows/`: Ivan merges it, as a pull request of its own.

**Acceptance:** both run in CI on Linux, macOS and Windows, from an empty home folder to `ork --version`.

### T04 · A key without a variable (#240)

**Branch** `feat/keys` · **Depends on** nothing · **Who** frontier

Today ork stores only the name of a variable, never a key. That stays, and a variable that's set wins. New: ork can keep
the key itself, so nobody has to know what a variable is.

- **Where:** a file of its own in the user's config folder that only they can read, as other command-line tools do. It
  works the same on every system and needs no new library.
- **Tried before building it (2026-12-24, Windows 11, a made-up key):** a program at the low integrity level, as in ork's
  Windows sandbox, reads any file of yours. **But not one with a medium label that says "no read up"**
  (`S:(ML;;NWNR;;;ME)`): reading, copying, hard-linking and relabeling it were all refused, and the user still reads it.
  The label belongs to the file, so a new file renamed over it has none: ork labels it at every write, before the rename.
  No Credential Manager needed. On Linux the sandbox doesn't let a command read your home, and docker doesn't mount it.
- **The same trial read the variable that the README tells people to set:** `setx` keeps it in the registry, where a
  sandboxed command sees it. So on Windows a key that ork keeps is the safer way, and the README says so once it's there.
- A key belongs to the server's address, not its name: a server that moves to another address doesn't take it along, and a
  repo's `ork.json` can't point it elsewhere.
- Never in a repo's `ork.json`, never printed, never in a log or a report; the guard for secret files knows it.
- `ork key set SERVER` takes it as dots or from stdin, `ork key remove SERVER` forgets it, `ork doctor` says where a key
  comes from, not what it is.
- **What the key has left** (#255), where the provider says it (OpenRouter does): beside the server in `ork doctor` and `ork
  models`, and as a warning when a plan may cost more than that. A plan was started on a key with $0.27 left.

**Acceptance:** `cargo test --all-features --test it -- keys::`, one of them a job's command that tries to read the key.

### T05 · `ork init` asks (#240)

**Branch** `feat/setup-menu` · **Depends on** T04 · **Who** frontier the flow, any the screens

`ork init` in a terminal, without options, asks one thing per screen: where the models run (what answers on this machine,
OpenRouter, another service), the key, which model (price and strength beside it, a recommended one on top, checked that
it can call tools), what may run here, and which agents you use. Then the doctor, and a first order to try. Run again, it
shows what's set and changes one thing.

- **With options, or without a terminal, nothing changes:** agents and scripts use that.
- Most parts exist: the skill picker, the doctor, the list of `ork models`, the commands guessed from the project.
- What Ivan's friend stumbles over with v0.9.0 is the first thing to try it against.

**As built (2026-12-24).** One place at a time, not several at once: `ork init` again adds the next one, and puts both in
`routing.pool`. It writes the user file only; the commands go to the repo when they're not what ork finds anyway. The friend's try
with v0.9.0 hasn't happened yet, so the first thing it was tried against is a terminal emulator with a fake Ollama.

**Acceptance:** the marks' two ways through (OpenRouter, a local server) as tests against a fake server; pictures of each
screen at 80 columns looked at.

### T06 · Give a server back while jobs run (#236)

**Branch** `feat/drain` · **Depends on** nothing · **Who** any, by a plan of ork's

- `ork drain SERVER`: nothing new starts there, from routing, plans, reviews, proofs or fixes. What runs there finishes,
  and ork says when it's empty. `--now` moves it to another model with its work kept. `--off` takes the server back.
- `ork move JOB --role X`: the same for one job, in a plan or not.
- In the war room, a button on the server's card: whoever wants to play a game looks there.
- Moving to a paid model keeps to its `max_cost`, and says what it moved where.

**As built (2026-12-24).** The first draft wrote a running plan's state from outside, which the plan's own process would have
overwritten. Instead: a job that hasn't begun is switched by its own worker, the one place every job passes; and one that
runs moves through the link that a climb leaves, which plans, `ork wait` and `ork status` follow already. The first piece was
done by DeepSeek for 3 cents, the rest by hand, since the month's budget was gone.

**Acceptance:** `cargo test --all-features --test it -- drain`, one of them a plan that finishes with its server drained in
the middle.

### T07 · The first page

**Branch** `docs/first-page` · **Depends on** T01, T03, T05 · **Who** frontier

- The README's first screen: what it's for, T01's number, one line to install, `ork init`. What it costs, and when
  not to use it, comes before the feature list.
- CONTRIBUTING and SECURITY are true again.

**Acceptance:** every command in the README is run as it's written, on a clean system.

### T08 · v0.9.5

**Branch** `release/v0.9.5` · **Depends on** T02, T06, T07 · **Who** frontier, on Ivan's word

The marks measured and written down in docs/dogfood/v0.9.5.md, the missed ones too, then the release.

## Risks

| Risk | What we do |
|---|---|
| The measurement comes out against ork | It's done first, and it decides what the README says and how big T02 is |
| It keeps growing | It grew once, on purpose. From here on ideas go to docs/ideas.md. T06 is the one to move to a v0.9.6 if it takes too long |
| A key in a file is read by something that shouldn't | T04 tries that first, and the variable stays as the other way |
| The menu grows into a program of its own | One question a screen, six at most. What it can't do, the options can |
| An install script is a program people run unread | It's short, it's in the repo, it checks the digest, and the download by hand stays |
