# Plan: v0.8, the war room

Started 2026-12-22. Ivan: "open a web address on the home network and be able to see and control
things", and "can't you use v0.8 as the test, do it entirely using ork?" So T01 is also v0.7's last test
(docs/plan-v0.7.md, T11): his sentence goes in, one checked branch comes out.

The rules of docs/plan-v0.7.md, "How to work from this file", hold here too.

## Progress

- [x] T01 `ork serve` and the page, as one plan of ork's · explain
- [x] T02 The web checks in CI (Ivan's: `.github/workflows/`)
- [x] T03 README, the guide's section, a screenshot
- [x] T05 `ork serve --phone`: the phone's link as a code to scan
- [x] T06 The page for someone who's new to it: what's going on in one sentence, plain words, details last (#215)
- [x] T04 Dogfood on the laptop and the phone, release v0.8.0

## What it is

`ork serve` prints a link. The page behind it shows this repo's work live and lets you act on it:

- **What needs you**, on top: a job that asks, an order held, work that's ready to apply.
- **Jobs**, a plan's together, as in `ork tui`: the turn-by-turn track, the context, the checks, the diff.
- **A plan as a graph**: its orders, what needs what, how each stands.
- **Models**, local or cloud: how fast they run right now, tokens, cost, how often they pass.
- **Your moves**: answer, apply, discard, cancel; and a plan's retry, drop, apply, discard, cancel.

**Done when:**
1. A plan of five or more orders can be watched and landed from the phone, no terminal needed.
2. The page's numbers are the ones `ork tui` and `ork stats` give.
3. Without the token, nothing but the empty page is served.

## Not in v0.8

- Starting work from the page (a goal, a draft, an order), and moves that take a command (`add`,
  `--plan-check`): whoever has the link could run programs on your machine.
- Several repos on one page; the full transcript (`ork logs` has it); a light theme.
- Notifications: Claude Code does that (docs/decisions.md, 2026-12-22).

## How it's built

- **A third thin adapter** (after the CLI and MCP) over the commands' own functions: `CliIo::capture`, a
  `CliContext`, `settle`. The live numbers come from `tui::app::App`, which has no terminal in it and
  re-reads only the logs that grew. No daemon: `ork serve` can stop and start while jobs run.
- **The page** is React and TypeScript in `web/`, built into `assets/web/` (committed, so cargo needs no
  Node) and carried in the binary. It asks once a second; there's no socket to lose when a phone sleeps.
- **`web/src/types.ts` is the contract**, for both sides.

| Route | Answers |
|---|---|
| `GET /`, `/app.js`, `/app.css`, `/icon.svg` | the page: the same for everyone, no data in it, no token needed |
| `GET /api/state` | `State` |
| `GET /api/jobs/{id}` | `JobDetail` |
| `GET /api/jobs/{id}/diff` | `Diff` |
| `GET /api/plans/{id}` | `PlanDetail` |
| `GET /api/scoreboard` | `Scoreboard` |
| `POST /api/jobs/{id}/{answer,apply,discard,cancel}` | the command's `result` event (docs/cli.md) |
| `POST /api/plans/{id}/{retry,drop,apply,discard,cancel}` | the same |

An answer that isn't a 2xx is `{ "error": "…" }`: 401 without the token, 404 for an unknown job, plan or
route, 400 for a body that doesn't fit, 409 when the command itself refused (its message).

## Who gets in

The page can put code on your branch, so:

- **It listens on 127.0.0.1 only**, port 6757 or `--port N`. There's no option for another address. The
  phone comes in through Tailscale (`tailscale serve 6757`), at home or away. `ork serve --phone` asks
  Tailscale for this machine's name and prints that link as a QR code (nobody types a key of 64
  characters on a phone). It doesn't run `tailscale serve` for you: that changes the machine's Tailscale.
- **A token**, 32 random bytes from the operating system, new at each start, in the link it prints. Every
  `/api` route wants it in `Authorization: Bearer`, and compares it in constant time. The check is a
  layer of the API's own router, so no way of writing a path goes around it.
- **It's in the link after a `#`**, which browsers never send: not in a log, a proxy or a `Referer`. The
  page keeps it in `sessionStorage` and takes it out of the address bar.
- **No cookie.** Cookies on localhost go to every port of it, and come along with requests from other
  pages. A header that only our page can set needs no CSRF defence.
- **No CORS headers**, so no other site's script can read an answer. A strict `Content-Security-Policy`
  (own files only, no inline script, no framing), `nosniff`, `no-referrer`, `no-store` on `/api`.
- Everything a model wrote is shown as text, never as HTML.

## T01, how it was built

One plan of ork's, p-ryvz: 14 orders from a draft of the local Muse model, in 51 minutes for $0.53
(docs/dogfood/v0.7.md has the numbers). The chief wrote the toolchain, `types.ts` and this file before,
and changed after:

- the token check sits on the API's router instead of reading the path; nine handlers with the same
  checks became three extractors; `ork serve` waits for an apply under way before it stops;
- `App.tsx` was one component of 200 lines: now five;
- what only a picture shows: arrows drawn as filled shapes, list rows wider than the list, and on a phone
  the repo's name one letter per line. **Tests in jsdom have no layout: look at the page.**
- a plan that waits because its own checks fail can be tried again from the page.

Then a live plan with a question, a held order and a drop was finished and applied from the page alone, at
a phone's size, in a headless browser. A real phone over Tailscale is T04.

## T06, the page for someone who's new to it

Ivan, after his first look on the phone: "a bit confusing", "not too user friendly". One more plan of ork's,
p-w4sy: six orders in 9.8 minutes for $0.13, nobody stepping in. The chief wrote `web/src/words.ts` first.

- **The page translates, in one place.** `words.ts` turns ork's states into waiting, working, checking, done,
  stuck, needs you, ready, applied; one word has one look. The commands and the API keep their words.
- **On top, one line**: does anything need you. A plan under way is one card with a sentence and a bar, its
  pieces under it; what's finished is folded into a line each.
- **What it did first, the numbers last**: folded parts have an arrow, the strip of turns has a legend, and
  what throws work away comes after everything else.

Every test passed on the plan's branch, and pictures still showed: the same plan three times on the first
screen, a plan's page 360 pixels wide on a computer (the order said "nothing wider than 360 px"), and folded
parts that looked like plain text. Reading the code found a question that counted as two things. Fixed by
hand after.
