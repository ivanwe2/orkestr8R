# Ideas

Everything proposed and not built yet, so nothing gets lost: Ivan's ideas, feedback from test
sessions, and what came up while building. Each has where it came from, an honest assessment (not
just the suggestion) and where it stands. Actionable ones have an issue; when one is decided, the
decision goes to docs/decisions.md; when it's planned, to a plan file.

**Adding one:** a line under its source, with the date. Rejected ideas stay, with the reason, so
they don't come back without it.

## Shipped in v0.5 (docs/plan-v0.5.md)

The sandbox (#20): Landlock and seccomp on Linux (T02), the low integrity level on Windows (T03),
docker mode (T04), `ork doctor` and `ork init --sandbox` (T05); git in a job's worktree that
can't be redirected (T01); `ork ask` routed (T06); `ork update` (T07). The macOS sandbox waits
(#143).

## Shipped in v0.4 (docs/plan-v0.4.md)

Routing (#115, T01–T05), the 500 about a broken tool call (#121, T06), `--wait` for a comparison
(#109, T07), refusing a check that can't start (#130, T08: already built since #57, closed), backups out of git (#125), refresh
naming the conflicts (#128), apply saying what landed (#129) (T09), OpenCode as the client
without Tasks (#124, T11), and the tokens through each model in `ork stats`, asks included (T12,
Ivan during the dogfood).

## Shipped in v0.3

`ork mcp` with MCP Tasks (T01, T02), `ork init --agent` (T03), the escalation ladder (T04), `ork eval`
and its suite (T05, T06), `ork refresh` (#75), the reread nudge (#99), the doctor's Windows key hint
(#87). The entries below that name them are history.

## From the first days of 1.0 (docs/dogfood/v1.0.md, T12)

| Idea | Assessment | Where |
|---|---|---|
| **A key of its own for a project** (Ivan) | To see what a project costs, or to give it a budget. A repo's `ork.json` may not name a key: a cloned one could send yours elsewhere. So it would be your own file that says "in this folder, that key" | after the testers |
| **`each` in an order that's added to a running plan** | Refused, and it says so. The names of an `each` in the plan's file work there since 1.0.1 | when someone needs it |

## From the measurement of wide work (2026-12-28, docs/dogfood/v1.0.md)

| Idea | Assessment | Where |
|---|---|---|
| **The guide in two parts**: the core first, the rest when it's needed | `ork guide` is 29,000 characters. Claude Code shows some 30,000 of a command's output, so together with anything else it's cut, and both sessions with ork read it a second time, from a file. That's a step and some 8,000 tokens of every session's first minute | Before 1.0 if it stays small; after the testers have read it |
| **Read less of what comes back** | What's left of the bill is reading: with `covers` the chief still read every test. Try: the plan's end names two or three files worth a look (the longest, the most repairs, the most mistakes missed at first), so "look at those" has an address | after 1.0 |
| **The first try beside the models, not before them** | In a new repo everyone waits for one run of its tests, three and a half minutes on memos. The models could begin meanwhile, and stop when it turns out that nothing can be checked: that costs cents | after 1.0; `ork doctor --try` does it ahead of time |
| **Shorter tests** | ork's are as good and twice as long, and the reviews say some of it is said twice. A sentence in `first_message` for orders with `covers`, measured on its own | after 1.0 |

## From Ivan

### 2026-12-26

From the trial before v1.0's plan (docs/dogfood/v1.0.md):

| Idea | Assessment | Where |
|---|---|---|
| **A job's tests can run your checkout's code** (Python installed in place, JavaScript workspaces) | A bug, and the worst kind: "passed" for code that never ran. A folder is linked only when nothing in it leads back; otherwise the job installs its own, which takes seconds. | #288, v1.0 T02 |
| **"All set" where no order can work** | Only after a test has passed in a job's folder. And ask for the test command when none is found: one question instead of a list of build tools. | #289, v1.0 T04 |
| **The sandbox fits Rust and plain Node** | Build caches for Go, Maven and Gradle, and a temp folder outside any repo. | #290, v1.0 T05 |
| **Try ork on twenty projects before each release** | Six orders cost 6 cents and found what none of our own tests had. | v1.0 T03 |
| **The notices of the packages in `ork`** | MIT and Apache ask for them in every copy, and ours has none. | done: `ork license` |
| **A job can make its own check pass with files that git ignores** (building T04): a program of its own in `node_modules/.bin`, or a result in a build cache (T05). The diff doesn't show it | A plan checks each merge in a folder of its own, so it's caught there. For a single job: run the checks once more in a fresh folder before it counts as passed, or before `ork apply`. | done: `ork recheck JOB --fresh`, when you ask for it |
| **`worktree.setup` runs outside the sandbox, also for an order that goes on from a model's work** | `npm ci` runs the project's own scripts, and a model may have changed them. Known since v0.5 (SECURITY.md), but nobody has looked at it with plans in mind. | done in v1.0 T10: in the sandbox then |
| **A signature for each download** (the safety review): the sum comes from the same place as the file, so it says nothing about someone who can publish a release | GitHub signs what a workflow built (artifact attestations), and `gh attestation verify` checks it. A line in the release workflow, which is Ivan's. `ork update` would need the check built in, or `gh`. | open, Ivan |
| **`/dev` as a short list in the Linux sandbox** (the safety review): a job may read all of it | Your user rights hold, but a camera or a microphone is yours. The Mac's list is short already. What toolchains need there has to be measured first. | open, low |
| **Say what a job's commands left outside its `write_scope`** (#298): in cobra a `go test -coverprofile` left 1,192 lines that are in the job's commit | The scope binds the model's tools, not its commands. Leaving such files out by itself would be wrong (a test's snapshot, a lock file), so name them, and let the model delete what it made. | done in v1.0 T09: `outside_scope` in the report, `delete_file` for the model |
| **Go's build cache with yours behind it** in the sandbox: a job's first `go test` in gin takes 61 s, with your cache 5 s | Go (from 1.24) can ask a program for its cache (`GOCACHEPROG`): `ork __gocache` would read yours and write the job's. The same thought as Maven's store. Until then `sandbox.write` with the cache is faster, and less safe. | after 1.0 |
| **Poetry's environments outside the project** | Poetry finds one by a hash of the project's path, so in a job's folder there's none (unless `virtualenvs.in-project` is on). ork says that the tests fail there; it could name the checkout's. | open |
| **A job's folder beside the checkout, not in it** (#295): your own vitest and jest look into `.ork/worktrees` and run the jobs' tests too, and Express's tests fail at a path with a dot folder | Three of the twenty projects. It's worst while jobs run and the agent tests its own work. Most agents' worktrees have the same trouble (`.claude/worktrees`). | decided in v1.0 T09: they stay for now, and where they are isn't promised, so a 1.x may move them |
| **Compare with Claude's own cheaper subagents, not only with Claude alone** | It's what everyone will ask, and Ollama's Claude Code plugin makes it as easy with other models. | v1.0 T08 |

### 2026-12-25

| Idea | Assessment | Where |
|---|---|---|
| **The number we have doesn't sell ork** (going through the plan for 1.0): one feature, a dollar cheaper, half an hour slower | ork should be at its best on wide work: the same change in thirty files, tests for many files, several pieces at once. Never measured. Two sessions of Ivan's Claude plan, when he says. | v1.0 T08 |
| **"No money left" with money on the account** (measuring drafts: 16 jobs at once, $1.26 left) | OpenRouter keeps back what each running request could cost at most, and refuses the next. Someone with a few dollars and a plan of several orders meets that. Say it in the error, ask for a shorter reply, or wait for the others to end. | open |
| **The setup never mentions the sandbox**, and it's off by default | After 1.0 defaults stay. Ask, try the project's checks in it, and turn it on when they pass. | v0.9.7 T04 |

### 2026-12-24

| Idea | Assessment | Where |
|---|---|---|
| **Antigravity as a chief**: someone who uses it wants to try ork | It reads AGENTS.md and takes MCP servers, only its settings are in other places than Gemini CLI's. Small. | #234, before v0.9's outside test |
| **All your subscriptions in ork** (Antigravity, Claude, ChatGPT) | Not by taking their logins: Google suspends accounts for that. But ork can start the vendor's own program in a worktree and check what it did; Google's FAQ allows that by name, the others say less. ork's guards inside the loop don't reach there. | #235, after v0.9 |
| **Re-assign jobs in the middle of their work**: the local model has to go off, now | Nearly there: a job stopped and given to another model with `--keep` went on from its work, the same night. But it took three commands a job, and new jobs kept starting on the same server. So: a switch for the server first, a move for one job second. | #236, v0.9.5 T06, built |
| **`ork init` as a menu**: options to choose from, as other programs have | Yes: it's the first thing a newcomer meets, and today it's a line of options to type. Most parts exist (the skill picker, the doctor, the price and strength list). With options it stays as it is, for agents and scripts. | #240, v0.9.5 T05 |
| **Easier input for OpenRouter and other services**, not everyone wants to type into config files | The same menu: pick the service, paste the key, pick a model from its list. Open: where the key is kept, since ork has only ever stored the name of a variable. | #240, v0.9.5 T04 |

From the work, the same day:

| Idea | Assessment | Where |
|---|---|---|
| **The Linux file doesn't start on older systems**, and there is none for ARM or a Mac | A static build starts on all seven systems tried. | #246, in v0.9.0 |
| **The same feature with ork and without it** | The first question anyone will have, and nobody has measured it: in the two outside tests the agents cost $0.56 and $0.22, and the chief around them $14.41 and $5.17. Measured on localdub#54: no cheaper with ork, and nearly twice the time. | v0.9.5 T01, done |
| **A draft drops the roles, the budget and the review its notes ask for** (localdub's second run) | Its brief said there were no such fields. Now it says when there are, and ork reminds it once. | #248 |
| **An agent's memory of ork goes out of date**: localdub's chief wrote its fixes by hand, since a note from the night before said `ork plan fix` ignores the role | `ork guide` is always current, a note isn't. Maybe the guide names what changed in the last version, so an agent can check its notes against it. | v0.9.5 T02, built |
| **`ork plan draft --revise` takes no notes file** (drafting T06): the correction was 90 lines, and only `--from` reads a file | Let `--from` go with `--revise`. Small. | v0.9.5 T02, built |
| **Say what the key has left** (a plan of seven orders was started on a key with $0.27) | OpenRouter tells: beside the server in `ork doctor`, and a warning before a plan that may cost more. | #255, v0.9.5 T04 |
| **Introduce people to local models first** (Ivan: his friends have none yet) | They'd stop at the README's second step. A page that starts from nothing, and `ork init` that notices when a server keeps too little of the conversation. | #268, v1.0 T01 |
| **A summary that claims what isn't there** (Qwen3.5 9B: "added a test", and the file is unchanged) | The report compares the files the summary names with the ones that changed. No model needed. | #270, built |
| **A draft that leaves out who does the work, twice** (2026-12-24): the drafter was reminded once, put the role into the plan's name instead of `defaults`, and that was accepted | Say it to the chief at the end of `ork plan draft`, when a role the notes name is still in no field. | v0.9.7 T02 |
| **"At most two at once" can't be said in a plan** (the notes asked for it; there's no such field) | `max_parallel` in the plan. Until then the server's `max_concurrent` decides. | v0.9.7 T02 |
| **A plan that waits for its checks says an order "is running" long after its job has given up**, and refuses `retry --fixed` for it until the plan itself is retried | Take in the jobs that ended before saying what's held. | v0.9.7 T02 |
| **A Mac gets nothing while a release waits for GitHub's Macs** (v0.9.6: the job was cancelled, half an hour without Mac files) | The install script and `ork update` take the newest release that has a file for this computer, and say so. | v0.9.7 T05 |
| **The check of a draft takes longer than the plan** (17 of the first 26 minutes, third run of localdub#54) | Less thinking for it, fewer turns, or start the first orders while it reads. Measure which of the three. Ivan, 2026-12-25: "plan drafts need to be fast so thats a must have!" | v0.9.7 T01 |
| **Trim a long conversation rarely and a lot**, and stop before a request that goes over the limit | A trim loses the provider's discount for what it has seen; ork trims a little at every turn. $0.83 spent with a limit of $0.60. | #256, built in v0.9.5 |
| **A plan that says "pending" while it builds the shared cache** (two minutes, T06) | One line in `ork plan status`: what it's preparing. | built |
| **Install with one line** | macOS refuses an unsigned program a browser downloaded, and Windows warns; a file fetched by a script has neither. | v0.9.5 T03, built |
| **A limit on how many jobs build at once, for the whole machine** | Three Rust builds side by side ran out of memory (exit 137), and a limit per model doesn't see that: jobs on different models build at once. Reviews and proofs add to it; a plan now proves one finding at a time. Looked at again on 2026-12-25: there is one, `defaults.max_concurrent_commands`, two at once over every repo, and every job, check and warm build keeps to it. Which three built side by side that day isn't written down; if it happens again, look at that first. | dropped: it's there |
| **A check that fails once and passes the next time** held an order in localdub's queue: the chief ran the tests four times by hand to see it | When a plan's check fails after a merge, run it once more before holding the order. Passes: merge, and say that the check is flaky. | v0.9.5 T02, built |

### 2026-12-23

| Idea | Assessment | Where |
|---|---|---|
| **Less friction for the agent that drives ork, better drafts**: "what would you like this project to do and have that it currently doesn't do?" | Measured on the chief's own session, and the ideas tried on old work first: a review by a second model, code found and quoted, drafts from decisions, a plan format without repetition, progress you can see. | v0.9, docs/plan-v0.9.md |
| **An agent goes round in circles**: two models read the same file 52 and 20 times and never wrote a line; the order asked for something that can't work, and `"ask": false` kept them from saying so (2026-12-23, building T04) | A count of repeated calls since the last change separates the jobs that passed from those that gave up, in all 174. And don't set `ask` to false on an order nobody has checked. | v0.9 T08; the draft's check, T06 |
| **"Be even more ambitious": the chief's share from 50% to 20% or lower** | Written tokens were only a fifth of the chief's cost, so the mark also counts what it reads: fewer steps, a fresh session per plan, and findings that prove themselves and get fixed. | v0.9, marks 1 and 2, T06, T07, T09 |
| **ork on a project that isn't ork, for someone who isn't Ivan** | 167 of the laptop's 238 jobs were on ork itself, the rest in repos made to try it. Before v1.0 is announced. | v0.9 T02, T10, T12 |
| **The war room is "a bit confusing", "not too user friendly"** (after his first look on the phone) | One sentence on what's going on, plain words, finished work folded, details last. | v0.8 T06, #215 |
| **Hand back a fix**: finish a stuck order's work yourself and let the plan take it (the scope plan: a two-minute fix went back as 500 pasted lines) | Two steps do it today, by the code: commit in the job's worktree and `ork recheck JOB`, then `ork plan retry … --same-job`. Make it one step that `ork plan status` and the guide offer, and that can't lose uncommitted work. | v0.9 T08, #218 |
| **Announce v1.0** | Ivan, 2026-12-24: there are enough features for it. Open: where to announce it and to whom. | with v1.0; not filed |

### 2026-12-21

| Idea | Assessment | Where |
|---|---|---|
| **Subagents ("agentmaxxing")**: many agents at once, started by more than the chief | Width is there (plans, several models, the merge queue). Missing, smallest first: a plan drafted by a model, several slots on the local server, then sub-orders that write and other agent CLIs as workers. Scouts for a grunt: measured, not needed now. | v0.7 T01, T02, T06; the rest #186 |
| **Use the new local model's long context** (Muse Glimmer 1.5, 512K) | `ork ask` and an order's `paths` are cut at fixed sizes, whatever the model: derive them from `context_tokens`. | v0.7 T04, #185 |

### 2026-12-09

| Idea | Assessment | Where |
|---|---|---|
| **Don't drop the sandbox, and don't make Docker a must:** something lighter, Docker optional or smarter | Researched and prototyped: Landlock + seccomp on Linux, the low integrity level on Windows, Docker as an optional mode with a warm container per job. | shipped in v0.5 |
| **The sandbox on macOS** | Seatbelt (`sandbox-exec`) works and Claude Code and Codex use it, but there's no Mac or macOS CI to test on. CI has Macs since v0.9.0. | #143, v0.9.7 T03, built |
| **Plans and the merge queue** ("a must") | docs/swarm.md's plan as data: orders with `needs`, an integration branch, merges one at a time with checks after each. It fixes two jobs passing alone and breaking together (the v0.4 dogfood's lost brace). | shipped in v0.6 |
| **The war room** (`ork serve`), and how its access works | Localhost with a token in the link; Tailscale from other machines; ntfy for notifications. | v0.8, #31 (the notifications: v0.7 T09) |

### 2026-12-06

| Idea | Assessment | Where |
|---|---|---|
| **Keep `ork init --agent`'s `.ork-backup` files out of git** (from the dogfood) | Small: add `*.ork-backup` to `.git/info/exclude` when a backup is written inside the repo. | #125 |
| **ork picks the role itself**, not the chief: local while the box is up, the cloud twin when it is down or busy, both for a ranking | Planned: v0.4 T01–T05 (the pool, benchmarks and prices, climbing by strength). Ranking is by real applied work, not a synthetic suite (Ivan, 2026-12-07). The original assessment: worth discussing. A pool of roles in the config and `--role auto`: skip a server that is down, prefer a free slot, weigh the scoreboard per `kind` within a `max_cost`; the escalation ladder (T04) then climbs from there. Today the chief juggles roles, box state and the memory limit by hand. | #115 |

### 2026-11-29

| Idea | Assessment | Where |
|---|---|---|
| **A "tokens saved" counter for the chief** (the frontier model driving ork) | Worth it: it's the case for delegating, in numbers. It can only be an estimate, and must say so (`≈`): a job's tokens minus what the chief spent on it (the order it wrote, the report and diff it read; ork has that text, ≈ bytes / 4). At the chief's price (a `chief` price in the user config) it's dollars. Count applied jobs only, since a redone job saved nothing. In `ork stats` and the dashboard header. Built: `ork stats` (the estimate, and dollars with `chief` prices) and a `≈ N saved` pill on the dashboard. | #81 |
| **A task's cost shown in ork** | Everywhere now: the report, the dashboard, `ork stats`, `ork jobs`, `ork status`, the end of `ork run`, and plans. | shipped, #82 |
| **A couple of mercenaries, used side by side** | Yes: the bake-off showed three cheap cloud models doing real orders for cents. Keep sending real orders to several to fill the scoreboard; #80 makes it one command. | the user config (`mercenary`, `merc-deepseek`, `merc-qwen`), #80 |

### 2026-11-27

| Idea | Assessment | Where |
|---|---|---|
| **A ranking of which model does which tasks at what level**, the "self-improving" part | Yes. The data mostly exists: every job records model, turns, repairs, checks, time, tokens, cost, and whether the chief applied or discarded the work. A scoreboard first, routing suggestions next, automatic routing last. It's the harness learning which model to trust with what (the models don't change). Needs volume (show n; nothing under ~10 jobs per cell), a task kind the chief sets on the order, and at least two models. Escalation stays a fixed rule (docs/swarm.md). | shipped in v0.2: `ork stats`, `/stats` (#50, T13) |
| **Several endpoints for tasks** (OpenRouter, the local box, another Qwen), so the orchestrator delegates to many | Half there: the config holds several servers and roles; v0.1 always uses `grunt`. Needs a role or tier per order (the tiers in docs/swarm.md: goblin, grunt, mercenary) and background jobs to run them at once. | shipped in v0.2: `--role` per order, roles on any server (#49, T01) |
| **Parallel execution** | Worth it, but one GPU splits its speed across jobs unless the server has parallel slots, so it's about scheduling: a queue with per-server limits, stacked orders, overlap warnings. | shipped in v0.2: background jobs, the per-server queue, `--base JOB`, overlap warnings (#51, T06–T11) |
| **Is "harness" the right word?** ("harness delegator"?) | Decided: "a delegation harness"; see [Naming](#naming) below. | done: README, vision, repo description |

### 2026-11-26

| Idea | Where |
|---|---|
| A TUI before the web UI | shipped: `ork tui` (#36) |
| Token and model stats from wherever the model runs, local or cloud; localdub-inspired, own theme | shipped in the TUI (#36); the web UI is #31 |
| `ork` should install the skill itself, for the agents you pick (Claude Code, OpenCode, …), not a manual copy | shipped: `ork skill install` (#37), the picker (#38) |
| Run `ork`, pick the agents, keep it open as the dashboard while the agent runs in another window | shipped: `ork` alone opens the dashboard; first run asks (#38) |
| More flair in the TUI, a definitive style; slash commands | shipped (#38) |
| Docker for builds, not local toolchains | how it's built: `scripts/dcargo.sh`, `scripts/build-windows.sh` |

## From the first outside test (2026-11-27)

A fresh Claude Code session, given only the skill, used `ork` in a Next.js + Payload repo
(kc-commerce) and reported back. Its verdict: easy to use; the friction is where `ork` meets the
environment, not in the order, check, report loop. It hadn't run a write order yet.

| Its suggestion | Assessment | Where |
|---|---|---|
| Start from the uncommitted working tree; apply onto a dirty tree | The top one. Its plan had two holes: `git stash create` skips untracked files (the new code you want tests for), so snapshot with a temporary index; and apply must lay on the job's own diff, not merge a branch built on the snapshot. | shipped in v0.2: a dirty checkout starts from a snapshot, lands as uncommitted changes (#47, T10) |
| The allow-list as a one-liner for the human (`ork allow`); doctor reading `package.json` | Mostly fixed: a repo's commands now come from its build files (#39). The refusal already names the command and lists what's allowed. `ork allow CMD --repo` maybe later: editing `ork.json` is meant to be the human's control. | #39 (done) |
| Test the checks before spending model time | Running every check first doubles check time on every job. Instead: resolve the check programs up front (cheap), and on failure re-run the checks on the base commit to tell "already failing" from "the grunt broke it"; `--baseline` opt-in. | done (#45): the program check and the base-commit re-run; `--baseline` not built until needed |
| Worktree setup: link `node_modules` and `.env`, run setup commands | Real (it works today only because worktrees sit inside the repo). Linking `.env` hands secrets to the model, so the guard must refuse secret files first. | shipped in v0.2: `worktree.link`, `worktree.setup`, the secret-file guard (#48, T05, T12) |
| `ork wait JOB… [--any] [--timeout]` | Fine; part of v0.2's background jobs. Claude Code's background shells already notify. | shipped in v0.2 (T08) |
| A queue with per-server concurrency; stacked orders (`--base JOB`); overlap warnings | Agreed, after background jobs. | shipped in v0.2 (#51, T09, T11) |
| Wall time and tool-call counts in the report; `files_read` for read-only | Yes, cheap. | done (#40) |
| Tell the grunt to describe the code, not its comments; cite line numbers | Yes, a prompt change. | done (#44) |
| A short file tree up front | It exists, but only two levels deep, which is why it guessed `Pages.ts`. Fill the 200-entry budget instead. | done (#43) |
| Clean up read-only jobs (or `ork gc`) | Yes: they show as YOUR TURN with nothing to apply. | done (#41): removed when they end, ANSWERED in the TUI |
| The order on stdin (`ork run -`) | Yes: PowerShell quoting. | done (#42) |
| `--events FILE` | Not needed: every job's events are already in `.ork/jobs/<id>/events.jsonl`, written line by line. `start` comes after the worktree exists by design. The guide should say so. | rejected |
| `ask` and `run` consistent: `--path` relative to the same place | Yes, both relative to where you are. (`data.answer` vs `report.summary` can stay: different commands.) | done (#46) |

## Came up while building

| Idea | Assessment | Where |
|---|---|---|
| **More for the war room** (2026-12-23) | Start work from the page (a goal, a draft): it would let whoever has the link run programs, so it needs more than a link. Several repos on one page. The full transcript. A light theme. | after v0.8 |
| **A picture as a check** (2026-12-23) | The page's 191 tests passed while its header was unreadable on a phone: jsdom has no layout. A headless browser in the sandbox, and a model that can see, could catch it. | open |
| **Apply lands the work, then fails on Windows** when a program sits in a job's folder (2026-12-23, found reading the code) | A `worktree_left` warning instead of an error, once the work has landed. | v0.9 T01, #216 |
| **A held order whose scope was too small** (the v0.7 dogfood): it can't say which file it needs, and a retry starts from nothing | Built, as one plan landed from the phone: the report's `refused_writes`, and `ork plan retry --scope --keep`. Left: a draft that names every file matching on an enum it adds to. | shipped in v0.8 (#203); the rest v0.9 T06 |
| **`ork ask` isn't routed**: with the box off it fails, and it's the tool the rules point agents to (the v0.4 dogfood) | Route it like an order of kind `investigate`, without a claim. | v0.5 T06 |
| **Updating ork on Windows**: the installed `ork.exe` is locked while an agent's `ork mcp` runs (the v0.4 release) | `ork update`: download the release, rename the running file aside, move the new one in. | v0.5 T07 |
| **A job's worktree `.git` file could redirect ork's own git calls** (found planning the sandbox) | Without a sandbox it's no escalation (the model's commands already run as you); with one, it's the way out. Take the paths from the job, run no hooks. | v0.5 T01 |
| **Orders must name every file that builds a changed struct**, tests included, or the checks fail outside the scope (the v0.3, v0.4 and v0.9.7 dogfoods) | ork could suggest them: grep the scope's types for struct literals and list the files outside `write_scope`. A hint, not a rule. Tried on all 145 old orders (2026-12-23): it flagged 45 of them to catch 3 of the 5 that had missed a file. A second model that checks the draft does better. **In v0.9.7 two orders of three ran out of turns over it,** though the drafter's brief and the readers' both say to look for those files. So ork has to: when a check fails in a file the order may not write (the compiler names it), stop at once and offer `ork plan retry --scope` with that file. | the hint: rejected; stopping while it runs: #282 |
| **A network allow-list for the sandbox** (a proxy that lets some hosts through, as Claude Code does) | Later: v0.5 has the network on or off. | not filed |
| **A checksum file beside each file of a release** | Small, in the release workflow (Ivan's file). The install scripts now ask GitHub's API for the checksum, which answers 60 times an hour per network: a shared one runs out (seen on GitHub's own Macs, 2026-12-24). With `ork-….tar.gz.sha256` beside each archive they need no API at all. | the files since v0.9.6; reading them: v0.9.7 T05 |
| Set up the server from the dashboard (an `ork init` screen in the TUI: url, model, key variable, then a doctor run) | Fits "setup inside the tool" like the skill picker. | #240 |
| `/run` in the TUI: write and start an order from the dashboard | Needs runs that don't block the TUI and survive quitting it (#27, #21). The chief starting orders is the main path. | not filed |
| `ork allow CMD [--repo]` | Only if editing `ork.json` turns out to be a real hurdle. | not filed |
| `ork refresh JOB`: merge your branch into a stale job branch, re-run its checks (a job that passed couldn't apply after `main` moved: a doc conflict, dogfooding v0.2) | Built (v0.3 T07): `ork refresh JOB [--onto REF]` merges in the worktree and re-runs the checks; a conflict changes nothing and points to `ork run --base JOB`. | #75 |
| `ork run … --role A --role B`: the same order on several roles at once, apply the best, discard the rest (picking a cloud model, dogfooding v0.2, took four runs, four reviews and three discards by hand) | Built: one job per role on one base, a group; siblings don't warn about each other, and a lost sibling isn't a rejection on the scoreboard. Left: a group budget, discarding the losers in one go. | #80 |
| **Checks ran another worktree's build** when jobs shared `CARGO_TARGET_DIR` (#82's four runs) | A bug: cargo names outputs by workspace-relative paths and trusts mtimes. Fixed: a build cache per worktree (Ivan: correctness over speed). Several builds at once is the price: now limited by `defaults.max_concurrent_commands` (#91, default 2). | #83 |
| Run a failing check on the base at its first failure, not at the end (a broken check of mine cost four models their repairs) | Cheap: the run happens anyway when a check fails, only earlier. Built through ork (the local grunt's, the best of three passes). | #85 |
| `ork recheck JOB --check CMD`: re-run a finished job's checks, corrected; keep the chief's mistakes out of the scoreboard | Built through ork (the grunt's, finished by hand): a rechecked job counts in cost and applied, not in the pass rates. | #86 |
| A dollar budget (`max_cost`) per order and per role, instead of tokens, for paid roles (DeepSeek hit a 600k-token budget at $0.0064: cached input is nearly free) | Yes: dollars are what to protect. Built through ork: four models, the same order, all passed; DeepSeek's applied. | shipped after v0.2.0 |
| `ork doctor` on Windows: a key set for the user after the agent started isn't in its environment | A hint: look in `HKCU\Environment`, say "open a new terminal". | #87 |
| Try a model without editing the config (`ORK_CONFIG` replaces both files, so a one-off needs a full copy) | Maybe `ork run --model SERVER:MODEL`; or #80 takes care of most of it. Wait and see. | not filed |
| `ork stats` minutes mix the model's time with the checks' (parallel jobs queue for one cargo lock) | Built in the v0.5 dogfood (Qwen4 Max's, in the native Linux sandbox): `ork stats` has a `checks min` column, `avg_check_minutes` in the JSON. | shipped in v0.5 |
| The grunt rereads files whose output was stubbed, and never writes (DeepSeek on #86: 98 calls, no edit) | Built (v0.3 T08): one nudge after the second reread of a stubbed file, a `reread_nudge` warning, and the guide's advice on `context_tokens` for cloud roles. | #99 |
| **The grunt reads for 30+ turns without writing** (v0.5: a 35B model on T06 read tests for 29 turns after writing correct code; on T07's tests, 37 turns of grep, stopped by `repeating`; Qwen4 Max did that order first try) | Built in the v0.5 dogfood (the 35B twin's, in docker mode, a stacked fix on top): one nudge after 12 turns with no `write_file` or `edit_file` in an order that can write, and a `write_nudge` warning. Left: a nudge to finish once the checks pass. | #152 |
| **The warm build cache natively, and on Linux at one path** (v0.7 T05: docker mode only; on Linux a container's worktree is at its own path, so the compiler's incremental cache isn't reused) | Natively it would save the dependencies: a copy, or hard links a job could write through. On Linux, mounting every worktree at `/work/repo` as on Windows would save the rest, for paths in the output that aren't yours. For when someone runs jobs there. | later |
| **Build the warm cache again once the code has moved far from it** (v0.7 T05) | It's rebuilt when the dependencies change, not at each commit; the further HEAD is from it, the more of our crate a job compiles again. Look at first builds over time before adding a rule. | later |
| **Don't escalate when the failing checks failed on the base commit too** (the v0.5 dogfood: $0.55 of $0.75 went on climbs into environment failures) | Skip the climb when every failing check is in `failing_before`, and say why. | shipped in v0.6 (#161, narrowed) |
| **`edit_file` could show the closest lines** when `old` isn't found (the v0.5 dogfood: 25 turns on one wrapped line) | A few lines most like `old`, with their numbers. | shipped in v0.6 (#163) |
| **Apply a stack whose last job passed** without `--force` on its failed parent (the v0.5 dogfood: yvjk, then 8qqx) | The child carries the parent's work and passed on all of it. | shipped in v0.6 (#164) |
| Warn about unknown config keys (a typo in `max_cost` means no budget, silently) | Warnings, not errors: an older ork must still read a newer config. Built through ork (Qwen4 Max's, the best of four on an open order); "did you mean" for near misses is left. | #88 |

Tracked elsewhere: the web UI (#31, later), MCP (#27, v0.3; background jobs moved to v0.2), a dead
run stays "running" (#21, fixed with a heartbeat), a thinking switch per role (#33), a
token budget per order (#24) and shrinking big tool arguments (#23), all shipped in v0.2, sandboxing
(#20, shipped in v0.5), Rust checks on Windows without MSVC (#19).

## Naming

Ivan asked whether "harness" is the right word, or something like "harness delegator".

docs/vision.md already says orkestr8R is two things: **a harness** (the grunt's own agent loop:
tools, guards, context, checks, in a worktree) and **an orchestrator between models** (the chief
hands it orders; it picks the model, checks the result, reports back).

- "Harness" alone is accurate for half of it, but people read it as "another Claude Code", which
  it isn't: it doesn't replace your agent, it works for it.
- "Orchestrator" alone hides the harness, which is where most of the work and the reliability are.
- "Harness delegator" reads awkwardly and doesn't say who delegates to whom.
- **Suggestion: "a delegation harness"**: a harness whose job is taking work handed down by your
  frontier agent. One line: *"orkestr8R is a delegation harness: your frontier agent hands it
  checkable coding work, and it runs that work on your own models, in worktrees, checked by real
  commands."* The tagline stays: frontier plans · local executes.

**Decided 2026-11-27** (Ivan: "update the readme and description"): README, vision and the repo
description say "a delegation harness".

## Model benchmarks, for v0.4 (research, 2026-12-07)

Ivan: rank models with official benchmarks and real applied work, not synthetic tasks. Checked
against the live APIs:
- **OpenRouter `GET /api/v1/benchmarks`** (any OpenRouter key; 30 requests a minute, 500 a day):
  one endpoint for three sources, keyed by `model_permaslug` (dated, e.g.
  `qwen/qwen4-35b-a3b-20261203`; map through `/api/v1/models`' `canonical_slug`). The
  `citation` must be shown with the data.
  - **Artificial Analysis** (`source=artificial-analysis&task_type=intelligence`): the
    Intelligence Index, 0–100, and domain indexes. Its coding and agentic indexes are always null:
    Artificial Analysis stopped publishing them. 76 models on 2026-12-07, both Qwen4s included
    (Max 43, 35B A3B 25; DeepSeek V4.1 Flash 32, GLM-5.3 32).
  - **Design Arena** (`task_type=coding`): Elo from votes on generated UIs. No Qwen4 yet, and not
    our kind of work.
  - **OpenRouter's own evals:** tau-bench (agents with tools, the closest to ork's work) and GPQA.
    Last run 2026-11-17, so no Qwen4.
- **Hugging Face** (`/api/datasets/{id}/leaderboard`, e.g. SWE-bench Verified; `evalResults` on a
  model): scores come from model cards and submissions, mostly self-reported, and patchy.
- **Aider's polyglot leaderboard** (a YAML file in its repo): not refreshed for the current models.
- **Artificial Analysis' own API:** a free key, 100 requests a day, with the same indexes.

So v0.4 reads one number, the Intelligence Index via OpenRouter, as a prior. The v0.3 dogfood shows
its limit: on exact orders the 35B (25) did as well as Max (43).

## MCP, for v0.3 (research, 2026-11-28)

What `ork mcp` will build on, checked before v0.2 was planned (sources: the rmcp repo and
crates.io, modelcontextprotocol.io, code.claude.com/docs/en/mcp.md, each client's docs):

- **rmcp 3.12.0** (2026-11-26; 3.12.1 on 2026-12-06, the same API, used by T01), Rust 1.88+, edition 2024. A stdio server needs the features
  `server`, `macros`, `transport-io` (stdio isn't a default feature); no HTTP crates. Tools:
  `#[tool_router]` + `#[tool]`, arguments as `Parameters<T>` (`T: Deserialize + JsonSchema`);
  `X.serve(stdio()).await?.waiting().await?`; logs to stderr.
- **Tasks** are an extension since spec 2026-07-28 (`io.modelcontextprotocol/tasks`): the client
  sends a normal `tools/call`, the server may answer with a task; the client polls `tasks/get` and
  cancels with `tasks/cancel` (`tasks/result` and `tasks/list` were removed). rmcp has them in
  `rmcp::task_manager`. **Its task TTL defaults to 5 minutes and fails longer tasks**: use
  `TaskOptions::new().with_ttl_ms(None)`. Tasks live in memory, so they die with the stdio process:
  `ork_delegate` should submit a real background job (v0.2's `--detach`) and the task only wait on it.
- **Clients:** only Claude Code supports Tasks (v2.1.304+, interactive sessions); OpenCode, Codex
  CLI and Gemini CLI don't yet (open issues). Without Tasks, `ork_delegate` returns the job id and
  `ork_wait(timeout ≤ 50 s)` polls, as docs/cli.md already plans.
- **Time limits:** Claude Code has no hard limit by default (`MCP_TOOL_TIMEOUT` unset ≈ 28 h), an
  idle limit of 30 minutes for stdio, and moves a call still running after 2 minutes to the
  background. Codex's default tool timeout is 60 s (`tool_timeout_sec`), Gemini CLI's 10 minutes.
  So short waits plus background jobs, never one 20-minute call.
- **Registration** (for `ork init` / `ork skill`-style setup): Claude Code `claude mcp add -s user ork
  -- ork mcp` or `.mcp.json` `{"mcpServers": {"ork": {"command": "ork", "args": ["mcp"]}}}`;
  OpenCode `opencode.json` `mcp.ork` (`type: local`, `command: ["ork", "mcp"]`; checked 2026-12-06, there's no `servers` level); Codex
  `~/.codex/config.toml` `[mcp_servers.ork]`; Gemini CLI `settings.json` `mcpServers.ork`.
