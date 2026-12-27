# Security

## Reporting a problem

Please report security problems privately, through
[GitHub's private vulnerability reporting](https://github.com/ivanwe2/orkestr8R/security/advisories/new),
not as a public issue. You'll get an answer within a few days. A fix goes into the next release, which comes as soon as it's tested.
**Only the latest release gets fixes:** `ork update` brings it, and what worked with one 1.x version works with the next.

## What orkestr8R protects, and what it doesn't

orkestr8R runs a model's tool calls and your checks on your machine, so it's worth being precise.

**It does:**
- Run every job in its own git worktree, on its own branch. Nothing reaches your branch until you
  run `ork apply`.
- Resolve every path the model names, refuse anything outside the worktree or inside `.git` (links
  are judged by where they really lead), and refuse writes outside the order's `write_scope`.
- Run commands without a shell, only when they're on the `allow_commands` list, with a timeout, and
  kill the whole process tree when it's over.
- Pass commands a scrubbed environment: a short list of named variables (PATH, HOME, toolchain
  paths), no API keys or tokens.
- Send an API key only to a server whose URL and key variable your own user config names, so a
  cloned repo's `ork.json` can't redirect it. It can't raise a role's budget either, widen your sandbox or choose which roles get your
  orders. It may put a role of yours on another model or address, and then ork says so when you use that role.
- Keep a key you give it (`ork key set`, v0.9.5) in a file that only you can read, by the server's address: it goes nowhere
  else, and it's never printed, logged or written into a report. On Windows the file has a label that stops programs
  at the low integrity level from reading it, which is where a sandboxed job's commands run. It isn't encrypted: a
  program that runs as you, outside a sandbox, can read it, as it can your other tools' keys.
- Send notifications only to a `notify.url` from your own user file, with the token from the
  variable its `key_env` names. A message carries only ids, counts and order ids — never a goal, a
  path, code or output — and sends go only to `https` or a private/local address, with no redirects.
- Keep the war room (`ork serve`, v0.8) to who has its link. It listens on 127.0.0.1 only, and every
  request for data or for a move needs a random token, new at each start, in a header. The token is
  after the link's `#`, which browsers don't send, so it's in no log or `Referer`. There are no cookies
  and no CORS headers, so another site's page can't use yours. The page can't start work or bring a
  command to run. Whoever does have the link can apply, discard and answer, as you can.
- Keep secret files from the model: the tools never read, write or grep `.env` files (not
  `.env.example`), private keys (`*.pem`, `*.key`, `id_rsa`, …), `.npmrc`, `.netrc`, `.pgpass`,
  `.git-credentials`, `*.tfvars`, `*.tfstate` or ork's own `keys.json` (docs/cli.md has the whole list), however a path or a link leads there. Your config can add
  patterns (`secrets.deny`); only your own file can make exceptions (`secrets.allow`), so a repo can
  tighten the list but not loosen it. The same goes for `extra_body`, which is sent with your key.
- Check job ids and job files before they reach a path or a git argument, and escape control
  characters in everything shown in your terminal.
- With `sandbox` on (v0.5; off by default), confine the model's commands and the checks. On Linux
  (Landlock and seccomp) they can write only the job's folders, read only system and toolchain
  folders and the repo's `.git` (and see the names of the files in your checkout), can't use Unix sockets (the Docker socket) or push keystrokes
  into your terminal, and have no network if you say so. **If a remote's address in `.git/config` has a token in it** (`https://NAME:TOKEN@…`),
  a job can read that: let git's credential helper keep it. On macOS (Seatbelt, v0.9.7) the same, but that they can read
  everything outside home folders, other volumes, temp folders and your checkout; the keychain is out of reach, **the variables of your other programs aren't** (see below). In `docker` mode they see only what's
  mounted, with `.git` read-only, and no command gets more rights than it starts with (v0.9.10). Nothing outlives a command, natively
  since v0.9.10: before, a process left running could swap a file for a link while ork, which isn't in the sandbox, read or wrote it. On Windows, natively, they
  can't write outside the job's folders. A job has a home folder and build caches of its own, new for each job, and the checks
  have a home folder that the model's commands haven't touched (v0.9.8). A job's own caches and the files that git ignores in its worktree are
  shared by both: a model that sets out to fool a check still can, so read the diff. `ork recheck JOB --fresh` (v0.9.10) runs the checks where only the commit is. Git in a job's worktree can't be redirected by the job,
  runs no hooks and never looks into a submodule's folder there (before v0.9.8 a job could use one to start a program outside the sandbox).

**It doesn't:**
- **Sandbox by default.** `ork init` asks (v0.9.7), and tries your tests in it first. Without `sandbox`, the command allow-list stops accidents (`git push`,
  `rm`), not a hostile model: allowed commands have flags that run other programs, and every check
  runs code the model wrote. A process started by a check can do whatever your user account can.
  That includes reading the secret files the tools refuse: the guard covers the model's tools, not
  the commands it runs.
- **Confine reads or the network on Windows, natively.** The low integrity level stops writes
  only; use `docker` mode for the rest. **That includes your API key if you set it with `setx`:** Windows
  keeps such a variable in the registry (`HKCU\Environment`), where any command that runs as you can
  read it, a job's too. ork doesn't pass it on, but it can't hide it there: `ork key set` keeps it where a sandboxed job can't
  read it (then delete the variable). Sandboxed jobs on Windows aren't kept apart from each
  other while they run.
- **Hide your other programs' variables on macOS, natively.** The system tells any program of yours how the others were started, with their variables,
  and its sandbox has no rule against that. So a job there can read an API key or a token that you `export` in your shell. `ork key set` keeps
  ork's keys where it can't; `docker` mode hides the rest. On Linux the sandbox stops it.
- **Confine `worktree.setup` on your own commits, natively:** its commands are your config's and may need your logins. Where a job goes on from
  a model's work they run in the sandbox (v1.0; before, a script that a model put into `package.json` ran as you with the next order's `npm ci`).
- Make an untrusted repo safe. Its build and its tests run, and so does its `ork.json`'s
  allow-list, in the container image it names, with its `worktree.setup` outside the native sandbox: a job runs them, and so do `ork doctor --try` and `ork init`, which shows them and asks
  first (v0.9.8 didn't).

So: turn the sandbox on (`docker` for the most), or use orkestr8R on code whose tests you'd run
yourself.

## What leaves your computer

ork has no server of its own and sends nothing to its makers. These are all the addresses it asks by itself:

| Where | What goes there | When |
|---|---|---|
| The servers in your `ork.json` | your orders, the files a model reads or is shown, diffs, what commands printed; your key for that server | a job, `ork ask`, a draft, a review; and which models it has, before an order goes there and for `ork doctor`, `ork models` and the setup |
| `openrouter.ai` | your key for it, if you have one | prices, benchmarks and what's left on the key, when one of your roles is there or has a `benchmark`; kept for a day |
| `github.com` | nothing about you | `ork update`, only when you run it |
| Your `notify.url` | the name or the id of a plan or a job, and counts | only if you set one |

The setup also looks for a model server on your own computer (Ollama, LM Studio and others, on their usual ports). In `docker` mode your container
engine gets the image you named. What your own commands and tests contact is up to them; in the sandbox `network: false` stops it.
