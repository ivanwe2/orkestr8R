# Plan: v0.5

Drafted 2026-12-09, after v0.4.0, from Ivan's answers and a day of research and prototypes. The
theme is **the sandbox**. Today ork lets the model run only allow-listed commands, and its file
tools only touch the order's scope, but an allowed `cargo test` still runs any code (build
scripts, tests) with your full rights. From v0.5 the model's commands and the checks can run in
a sandbox:
- **native**, with what the operating system already has (Landlock and seccomp on Linux, the low
  integrity level on Windows), no install, no admin rights;
- or **in a container** (Docker or Podman), when you want full isolation or a toolchain your machine
  doesn't have.

Also `ork ask` gets routed like an order, and `ork update` replaces ork with the latest release.
Like docs/plan-v0.4.md, it's written so that an agent can pick up one task at a time and finish
it without asking.

## How to work from this file (agents: read this first)

The same rules as docs/plan-v0.4.md:

1. Read `AGENTS.md`, then this whole file once. The contracts below are shared by every task.
2. Take the **first task in Progress that isn't ticked and whose dependencies are ticked.** One task
   = one branch (named in the task) = one PR into `main`.
3. Build exactly what the task says. If something belongs to a later task or version, leave it. If
   the spec is wrong or unclear, fix this file in the same PR and say so in the PR description.
4. A task is done when its acceptance commands pass, on Linux and Windows CI. Tick it in Progress in
   the same PR. Who merges follows the merge policy in `AGENTS.md`.
5. Tasks marked **explain** are the heart of the harness. Ivan wants to learn them, so explain each
   piece as it goes in: what it does, why it's there, and the Rust idiom used. Briefly.
6. **Who:** *any* is mechanical and fully specified, fine for a local model or a mercenary;
   *frontier* needs judgment. Ivan: use the local model while the box is up, the cloud twin when
   it's down, both when there's a lot to do.
7. **Orders to models** follow docs/dogfood/v0.3.md's lessons: name the functions, the lines to
   read and the tests; put every file that builds a changed struct in `write_scope`, tests
   included; run each check yourself first; keep an order under ~8 files; give paid roles a
   `max_cost`.

## Progress

- [x] T01 Git in a job's worktree can't be redirected, and runs no hooks · explain
- [x] T02 The sandbox: the contract, the helper, and Linux (Landlock + seccomp) · explain
- [x] T03 The sandbox on Windows: the low integrity level · explain
- [x] T04 Docker mode: a warm container per job · explain
- [x] T05 `ork doctor` shows the sandbox; `ork init --sandbox`
- [x] T06 `ork ask` is routed
- [x] T07 `ork update`
- [x] T08 Guide, skill, README, decisions
- [x] T09 Dogfood and release v0.5.0

```mermaid
flowchart LR
  T01 --> T02
  T02 --> T03
  T02 --> T04
  T02 & T03 --> T05
  T06
  T07
  T04 & T05 & T06 & T07 --> T08 --> T09
```

T06 and T07 don't depend on the sandbox and can go alongside T01 and T02.

## What v0.5 is

- **A sandbox for the model's commands and the checks**, opt-in per repo (`sandbox.mode`):
  - **`native` on Linux:** Landlock lets the commands write only in the job's worktree, its temp
    dir and its build cache, and read only the system, the repo and the toolchains, not the rest
    of your home folder. seccomp cuts the network when `sandbox.network` is false.
  - **`native` on Windows:** the commands run at the low integrity level, so they can write only
    where ork allows (the worktree, its temp dir, its build cache). Reads and the network stay
    open: Windows offers nothing lighter without admin rights, and ork says so.
  - **`docker`:** one container per job, from the image you name (`rust:1.99.1`, say), kept warm
    while the job runs; every command runs in it. Docker or Podman.
  - Each sandboxed job says what is enforced (`sandbox` event, `ork status`). A command the sandbox
    stops fails like any other, and the model is told up front where it can write.
- **Git in a job's worktree can't be redirected** (T01): ork's own git calls there ignore the
  worktree's `.git` file and run no hooks, so a sandboxed command can't reach outside through ork.
- **`ork ask` is routed** like an order, so it answers from the cloud twin when the box is off.
- **`ork update`** downloads the latest release for your OS and replaces the running ork, also on
  Windows while an agent's `ork mcp` holds the file.

**v0.5 is done when:**
1. Every task is ticked and CI is green on Linux and Windows.
2. The v0.5.0 GitHub release has `ork` binaries for Linux and Windows.
3. **On Linux** (CI, and ork in a container on the laptop), a sandboxed job's commands can't write
   outside its worktree, temp dir and build cache, can't read the home folder, and with
   `network: false` can't reach the network; a real Rust order passes its checks sandboxed.
4. **On Windows** (the laptop), a sandboxed job on the JavaScript scratch repo passes
   `node --test`, and a command that writes to the home folder is denied.
5. **This repo's dogfood runs from the native Windows ork** with `sandbox.mode: docker` and the
   `rust:1.99.1` image: Claude Code delegates Rust orders through `ork_delegate`, without the
   container wrapper the v0.4 dogfood needed, and the jobs' cargo checks pass.
6. With the box off, `ork_ask` answers from the cloud twin.
7. `ork update --check` against the real releases says the v0.5.0 binary is current.

## Versions

| Version | What |
|---|---|
| v0.1 | released 2026-11-28: one blocking run at a time |
| v0.2 | released 2026-11-29 (v0.2.0, v0.2.1): background jobs, a model per order, the queue, the scoreboard, comparisons, `max_cost`, `ork recheck` |
| v0.3 | released 2026-12-07: `ork mcp` and MCP Tasks, `ork init` for agents, the escalation ladder, the eval, `ork refresh` |
| v0.4 | released 2026-12-08: ork picks the model (the pool, benchmarks and prices, climbing by strength), the token totals |
| **v0.5** | the sandbox (native on Linux and Windows, Docker mode), git in worktrees hardened, `ork ask` routed, `ork update` |
| v0.6 | plans and the merge queue (docs/swarm.md; Ivan: "a must") |
| v0.7 | the war room: `ork serve` (#31), notifications |
| later | the sandbox on macOS (#143), a network allow-list, verifiers |

## Not in v0.5

- **macOS** (#143): Seatbelt (`sandbox-exec`) works, but there's no Mac to test on and no macOS CI
  runner. Ivan: skip it for now.
- **A network allow-list** (a proxy that lets some hosts through, as Claude Code does): the
  network is on or off.
- **Limiting reads or the network on native Windows.** That needs a separate Windows user and admin
  rights (Codex's design) or AppContainer (every toolchain folder granted by hand). Docker mode is
  the full isolation on Windows.
- **bubblewrap**: Landlock and seccomp need no install and no user namespaces (see Decisions).
- **Sandboxing ork's own file tools**: the path guard already keeps them to the order's scope.
- **The sandbox on by default**: v0.6 decides, after the dogfood.
- Plans and the merge queue (v0.6); the war room (v0.7).

## Decisions made for v0.5 (also in docs/decisions.md)

- **Native first, Docker optional** (Ivan: "most other harnesses run as programs … either make it
  optional or do it smarter"). Claude Code (Seatbelt, bubblewrap) and Codex (Seatbelt, its own
  Linux and Windows sandboxes) run as programs and use what the OS has.
- **Linux: Landlock + seccomp, not bubblewrap.**
  - Landlock is in the kernel since 5.13, works unprivileged, is allowed by Docker's default
    seccomp profile, and has a maintained Rust crate.
  - bubblewrap needs an install and user namespaces, which some distros restrict.
  - Landlock can't carve a read-only folder out of a writable one (Codex uses bubblewrap to keep
    `.git` read-only inside your checkout). ork's worktrees keep their git data outside the
    worktree, and T01 covers the `.git` file.
  - Network rules came in Landlock with kernel 6.7, so seccomp blocks the network on every kernel.
  - **A job's sandbox needs Landlock 2 (Linux 5.19)** (found building T02): Landlock 1 refuses
    every move of a file between folders, and rustc writes a library's metadata in a temp folder
    and moves it into `deps/` (`Invalid cross-device link`, measured). On Landlock 1 the job is
    refused, not started. Cargo builds fine with `CARGO_HOME` read-only once dependencies are
    fetched.
  - Tested 2026-12-09 in Docker Desktop's kernel (5.15, WSL2): writes outside the worktree and
    reading `/root` were denied, a real `cargo build` passed, and curl couldn't resolve a host.
- **Windows: the low integrity level** (Ivan: "sounds like a workaround but is the best we can do
  right now"). Tested 2026-12-09 on Windows 11:
  - writes outside the allowed folders and to the registry were denied;
  - git, node, npm, `node --test` and child processes with piped output worked.
  - A write-restricted token (Codex's first prototype) breaks every child with piped output: named
    pipes grant write only to their creator's owner, and the restricted check fails. Tested: cargo,
    npm and test runners would all break.
  - AppContainer needs every toolchain folder granted read access by hand.
  - Codex's final design needs admin rights and two Windows users.
  - The price: a folder labeled low is writable by any low-integrity process, so ork labels the
    job's own folders, not your caches, unless you list them in `sandbox.write`.
- **Opt-in in v0.5**, per repo or for all of them in the user file; on by default only after the
  dogfood.
- **Setup runs outside the native sandbox.** `worktree.setup` commands come from the config, not
  the model, and run on your own code at the base before the model has touched anything. They
  fetch dependencies into your caches with your rights. The model's commands and the checks then
  read those caches and can't write them. In Docker mode, setup runs in the container.
- **The network is on unless `sandbox.network: false`.** Turning it off also cuts localhost, since
  seccomp can't tell `127.0.0.1` from the internet, so it would break tests that start a server.
- **ork's git calls in a job's worktree never follow its `.git` file and run no hooks** (T01).
  Otherwise a sandboxed command could rewrite that file to point git at a repository it made,
  with settings that run a program, and ork's next git call would run it outside the sandbox.
- **`ork ask` is routed** like an order (it failed when the box was off).
- **`ork update` uses the system `tar`** (Windows 10 and later ship one that reads zip): no
  archive crates.

## Contracts (shared by every task)

### Config (T02, T03, T04)

```json
{
  "sandbox": {
    "mode": "native",
    "network": true,
    "read": ["~/.config/mytool"],
    "write": ["~/.cargo/registry"],
    "image": "rust:1.99.1",
    "engine": "docker",
    "cache": ["/usr/local/cargo/registry"]
  }
}
```

- `mode`: `"off"` (the default), `"native"` or `"docker"`.
- `network` (true): false = no network for the model's `run` and the checks.
  - native Linux: seccomp refuses IPv4 and IPv6 sockets, localhost included;
  - native Windows: not possible; the job runs and warns `sandbox_network_open`;
  - docker: `--network none`.
- `read` (native, Linux): more folders to read. Built in:
  - the system: `/usr`, `/bin`, `/sbin`, `/lib*`, `/etc`, `/opt`, `/proc`, `/sys`, `/dev`, `/run`,
    `/var`, `/nix`, `/snap` (those that exist);
  - the repo (read-only);
  - each folder on `PATH` and its parent (so `~/.cargo/bin` brings `~/.cargo`);
  - the toolchain homes that exist: `RUSTUP_HOME` or `~/.rustup`, `CARGO_HOME` or `~/.cargo`,
    `NVM_DIR` or `~/.nvm`, `GOROOT`, `GOPATH` or `~/go`, `~/.local`;
  - the job's own folders.
  - Not the rest of the home folder (`~/.ssh`, `~/.aws` and the like).
  - On native Windows reads aren't limited.
- `write`: more folders to write. Built in:
  - the worktree;
  - the job's temp dir, `.ork/jobs/<id>/tmp`, given as `TMPDIR`, `TEMP` and `TMP`;
  - its build cache (`CARGO_TARGET_DIR`);
  - `/dev/null`, `/dev/zero`, `/dev/tty` (Linux).
  - On Windows the `write` folders get the low label. **Any low-integrity process can then write
    there**: the docs say so next to the key.
- `image` (docker, required); `engine` (`docker` or `podman`; the default is the first one on
  `PATH`, docker first); `cache` (container paths kept in named volumes, `ork-cache-<hash>`, from
  one job to the next).
- **Who may set what:**
  - the user file, or the repo's `ork.json`;
  - a repo's file may turn the sandbox on, pick `mode`, `image` and `cache`, and set
    `network: false`;
  - it can't turn off a sandbox the user file turns on (`sandbox_ignored` warning);
  - `read` and `write` come only from the user file, as `secrets.allow` does.
- Config validation: `mode` is one of the three; `docker` needs `image`; `native` on macOS is an
  error naming #143.

### The helper (T02, T03)

```
ork __sandbox --policy FILE -- PROGRAM ARGS…     (hidden, like __work)
```

- `FILE` is `.ork/jobs/<id>/sandbox.json`, written when the job starts: the resolved policy, with
  absolute paths (`mode`, `network`, `read`, `write`).
- **Linux:** `no_new_privs`, then Landlock (the newest rights the crate knows, best effort), then
  seccomp when the network is off, then `exec` of `PROGRAM`. These are syscalls the helper makes on
  itself, so no `unsafe` and no `pre_exec`. Children inherit the rules, and they can't be undone.
- **Windows:**
  - a low-integrity copy of ork's own token;
  - `CreateProcessAsUserW` with only the three std handles inherited (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`,
    the v0.2 handle lesson);
  - wait, then exit with the program's code.
  - The helper runs in the runner's Job Object, and the child does too, so a kill reaches both.
- **The runner:** `ProcessRunner::with_sandbox(Sandbox)` puts the helper in front of every argv.
  Docker mode puts `ENGINE exec …` there instead.
  - `worktree::job_runner` passes it to the model's `run` tool and the checks: the base-commit
    rerun of a failing check and `ork recheck` too.
  - Native `worktree.setup` doesn't get it (Decisions).
- **The environment:** the sandboxed command also gets the job's temp dir and
  `GIT_OPTIONAL_LOCKS=0`, so `git status` doesn't try to write the index.

### What the job says (T02)

- **Event** `sandbox { mode, enforced, missing, network }`, after `start` (and `routed`):
  - `enforced`: `full` or `partial`;
  - `missing`: what this kernel can't enforce, for example
    `["truncate (Linux 6.2)", "network rules (Linux 6.7: seccomp blocks instead)"]`;
  - human line: `  sandbox: native · writes: the worktree, its temp dir and build cache · network: off`.
- **Warnings:** `sandbox_partial`, `sandbox_network_open` (Windows), `sandbox_ignored` (a repo
  tried to turn it off).
- **No sandbox possible → an `error` result, not a job:** native where Landlock is off,
  missing or version 1 (Linux before 5.19), native on macOS (#143), docker with no engine or an
  image that won't pull.
- `JobState.sandbox: Option<String>` (the mode); `ork status` shows it.
- **The model is told**, in the first message, when the sandbox is on: `Commands run in a sandbox:
  they can write only inside the worktree and its temp dir; the network is off.` (The last clause
  only when it is.)

### Git in a job's worktree (T01)

- Every git command ork runs in a job's worktree gets:
  - `GIT_DIR=<repo>/.git/worktrees/<id>` and `GIT_WORK_TREE=<worktree>`, taken from the job, not
    from the worktree's `.git` file;
  - `-c core.hooksPath=<the job dir>/no-hooks` (a folder that doesn't exist: no hook runs) and
    `-c core.fsmonitor=false`.
- Before ork commits a job's work, it checks the worktree's `.git` file still holds what git wrote
  there. If not, it puts it back and warns `git_file_changed`.
- **`ork apply`** runs in your checkout with your hooks, as today. It warns `hook_files_changed`
  when the job changed `.husky/**`, `.githooks/**`, `.pre-commit-config.yaml` or `lefthook.yml`:
  your hooks would run what the job wrote.

### Commands (T05, T06, T07)

```
ork doctor                         also: what the sandbox enforces here (Landlock ABI, what's missing; Windows; the engine and image)
ork init --sandbox native|docker|off [--image IMAGE]   write the repo's sandbox setting
ork ask … [--role NAME]            no --role, with a pool: routed (kind investigate)
ork update [--check] [--version vX.Y.Z]   replace ork with the latest release (or that one)
```

## T01 · Git in a job's worktree can't be redirected, and runs no hooks · explain

**Branch** `fix/worktree-git` · **Depends on** - · **Who** frontier

**Files:** `src/git.rs` (a `Git::in_job(repo, id, worktree)` that sets the environment and the
`-c` flags), the callers that run git in a job's worktree (`src/work.rs`, `src/worktree.rs`,
`src/cli/commands/jobs.rs`, `src/cli/commands/run.rs`, `src/snapshot` if any), tests, docs/cli.md.

**Details**
- Every git call ork makes in a job's worktree, as in the contract: `commit_all`, `has_staged`,
  diffs, `refresh`, `recheck`.
- The check and restore of the `.git` file before the commit; `git_file_changed`.
- `hook_files_changed` at `ork apply`.
- **Explain:** how a worktree's `.git` file works (a pointer to `.git/worktrees/<id>`), how
  rewriting it would turn ork's next `git add` into a program of the attacker's choosing
  (`core.fsmonitor`, hooks), and why taking the paths from the job closes that.

**Tests:**
- a job whose worktree `.git` file was rewritten (to a repo with `core.fsmonitor` set to a script
  that writes a marker file) still commits to the right branch; the script never runs; the file
  is restored and the warning is there;
- a `post-commit` hook in the repo doesn't run when ork commits a job's work;
- apply of a job that changed `.husky/pre-commit` warns.

**Acceptance:** `cargo test --all-features --test it -- git:: worktree:: jobs::`

## T02 · The sandbox: the contract, the helper, and Linux (Landlock + seccomp) · explain

**Branch** `feat/sandbox` · **Depends on** T01 · **Who** frontier

**Files:**
- a new `src/sandbox/mod.rs` (the policy, building it from the config and the job, the runner
  hook) and `src/sandbox/linux.rs`;
- `src/config.rs` (`sandbox`, validation, the repo rules);
- `src/process/runner.rs` (`with_sandbox`), `src/worktree.rs` (`job_runner`);
- `src/cli/mod.rs` (`__sandbox`), `src/cli/commands/run.rs` (the policy file, the event);
- `src/events.rs`, `src/jobs.rs` (`sandbox`), `src/grunt/first_message.rs`;
- `Cargo.toml`: Linux-only `landlock` 0.4, `seccompiler` 0.5, `libc`;
- tests, docs/cli.md.

**Details**
- Everything in the contract's Config, The helper and What the job says, for Linux.
- `missing` from the Landlock ABI the kernel has, against the rights ork asks for:
  - cross-folder rename and link (ABI 2, Linux 5.19);
  - truncate (ABI 3, 6.2);
  - network rules (ABI 4, 6.7);
  - device ioctl (ABI 5, 6.10).
- seccomp: `socket` with `AF_INET` or `AF_INET6`, and `io_uring_setup`, answer `EACCES`.
  x86_64 and aarch64; elsewhere `network: false` is an error.
- **Measure and document what toolchains need:** run `cargo build` and `cargo test` of a crate
  with a registry dependency, and `npm test`, under the sandbox with the caches read-only. If cargo
  needs to write its package-cache lock in `CARGO_HOME`, docs/cli.md says which `sandbox.write`
  entry to add, and why that one is safe or not.
- **Explain:**
  - Landlock: allow-lists of folder trees, inherited by children, never undone;
  - seccomp: a small filter program the kernel runs on each system call;
  - `no_new_privs`;
  - why a helper process that restricts itself and then execs, instead of a hook in the parent.

**Tests** (Linux; each one skips, and says so, when Landlock isn't on in the kernel), with
`ork-testtool` gaining `write PATH` and `connect HOST:PORT`:
- a write in the worktree passes, one in the repo's main checkout and one in a temp folder outside
  fail;
- reading a file in a fake home folder fails;
- with `network: false`, a connect to a local fake server fails; with `true`, it passes;
- the `sandbox` event and `ork status` say `native`;
- a repo's `mode: off` under a user's `native` is ignored with the warning;
- a repo's `write` is ignored;
- a real `cargo build` of a tiny crate passes sandboxed.
- On Windows CI the config tests run, and the Linux ones are skipped.

**Acceptance:** `cargo test --all-features --test it -- sandbox:: config::`

## T03 · The sandbox on Windows: the low integrity level · explain

**Branch** `feat/sandbox-windows` · **Depends on** T02 · **Who** frontier

**Files:** a new `src/sandbox/windows.rs`, the second reviewed `unsafe` module after
`src/process/no_inherit.rs` (`Cargo.toml`'s lint comment and docs/decisions.md say so),
`src/worktree.rs` (label the worktree), `Cargo.toml` (`windows-sys` features:
`Win32_Security`, `Win32_Security_Authorization`, `Win32_System_Threading`), tests, docs/cli.md.

**Details** (built differently, simpler: see the note below)
- **The token:** `OpenProcessToken`, `DuplicateTokenEx` (primary), then `SetTokenInformation`
  (`TokenIntegrityLevel`, `S-1-16-4096`).
- *Built so (2026-12-09):* the helper lowers **its own** token (`SetTokenInformation` on this
  process's token) and starts the command with `std::process::Command`: no `CreateProcessAsUserW`,
  no handle list, and std quotes the command line and runs `.cmd` files right (npm is
  `npm.cmd`). Tested: git, npm, `node --test`, piped children work; writes outside and the
  registry are refused. The worktree is labeled after it's made: the label reaches the files
  already in it but not through a junction (tested), so it isn't created empty first.
- **The child:** `CreateProcessAsUserW` with `STARTUPINFOEXW` and only the std handles inherited.
  A restricted copy of the caller's own token needs no privilege.
- **Labels:**
  - the write folders get a low mandatory label that their children inherit
    (`SetNamedSecurityInfoW`, `LABEL_SECURITY_INFORMATION`);
  - the worktree is created empty, labeled, then filled by `git worktree add`, so every file is
    born low;
  - labels on `sandbox.write` folders stay (documented).
- `network: false` warns `sandbox_network_open`; the event's `missing` says reads and network
  aren't limited.
- **Explain:**
  - integrity levels (a process can't write to anything labeled higher than itself; your files
    are medium);
  - why not a restricted token (the named pipe test of 2026-12-09) or AppContainer;
  - what stays open.

**Tests** (Windows CI), with `ork-testtool`'s `write PATH` and a new `pipe-child` (it starts
itself with piped output and reads it):
- a write in the worktree passes, one in the home folder fails;
- a piped child works;
- `node --test` runs, when node is on the runner;
- the event says `native` with what's missing.

**Acceptance:** `cargo test --all-features --test it -- sandbox::`

## T04 · Docker mode: a warm container per job · explain

**Branch** `feat/sandbox-docker` · **Depends on** T02 · **Who** frontier

**Files:** a new `src/sandbox/container.rs`, `src/process/runner.rs`, `src/work.rs` (start and
stop), `src/cli/commands/jobs.rs` (discard removes it), tests, docs/cli.md.

**Details**
- **The container:**
  - started before the job's first command (setup included), named `ork-<repo key>-<job>`:
    `ENGINE run -d --rm --name … [--network none] <mounts> IMAGE sleep infinity`;
  - every command: `ENGINE exec -w DIR -e VAR… NAME PROGRAM ARGS…`;
  - removed at the job's end, whatever the end (the worker's guard), and by `ork discard`;
  - an `ork-*` container whose job isn't running is removed when the next job starts.
- **Mounts:**
  - the worktree, read-write: at its own path on Linux, at `/work/<job>` on Windows, with the cwd
    translated;
  - the repo's `.git`, read-only, with `GIT_DIR` and `GIT_WORK_TREE` set inside;
  - the job's temp dir;
  - the build cache as a volume per job;
  - each `sandbox.cache` path as a named volume;
  - each `worktree.link` folder, read-only, at its place in the worktree (a link to a host path
    means nothing inside).
- **Errors** (no job): no engine on `PATH`, or Docker Desktop not running ("start Docker Desktop"),
  an image that won't pull.
- **Explain:**
  - why one warm container and `exec` (a new container per command costs about a second);
  - why `.git` is read-only;
  - what the mounts are.

**Tests** (Linux CI with Docker; skipped, and said, without an engine; Windows runners can't run
Linux images):
- a job's commands run in the image (`cat /etc/os-release` shows it);
- a write outside the mounts doesn't reach the host;
- `network: false` cuts the network;
- the container is gone after the job and after `ork discard`;
- a stale one is removed.

**Also** (moved from T05): `ork doctor`'s `sandbox` line for docker: the engine, whether it
answers, and whether the image is there.

*Built so (2026-12-09), after testing Docker Desktop on Windows:*
- the container idles on `tail -f /dev/null` (busybox has no `sleep infinity`), with `--init`;
- **a killed `docker exec` leaves its process running inside** (tested). Each command runs under
  a small `sh` that runs it, then kills every process in the container but the init, the idle
  `tail` and itself, and exits with its code (nothing outlives its command, as with the native
  process group); a command ork kills gets the same sweep from outside (`ExecGuard`). An earlier
  marker in each command's environment was replaced after the security review: a process can drop
  its environment, and one that ended by itself left its background processes;
- **setup runs in a container of its own** with the network on (it downloads), on the same
  worktree and a build cache **volume** the job's container shares; the job's container starts
  after, with `--network none` if asked. (Cutting a live container's network needs `network
  disconnect`, which rootless podman can't do.) The temp dir isn't mounted: the container's own
  `/tmp` is the job's;
- **`cache` volumes are the repo's** (`ork-cache-<repo key>-<hash>`) and read-only to the job's
  commands, writable by setup (from the security review: a shared, writable volume let one repo's
  job plant code for another's builds);
- a junction or symlink in the worktree (`worktree.link`): Docker follows it when it places the
  mount (tested on Windows, where a junction shows as a link to `/mnt/host/…`);
- Linux: the commands run as the worktree's owner (`exec -u uid:gid`, `HOME=/tmp`), the volumes
  chowned to it once; rootless podman: `--userns=keep-id` (not tested on CI); Windows: root;
- the container is removed when its last handle drops (RAII), so no early return leaves one.
- Tests: the plan (mounts, env, user, layouts) on every OS; on Linux CI with docker, a job in
  `alpine` (its checks run in the image, a write outside the mounts doesn't reach the host, `.git`
  is read-only, the network is off, the files are yours, nothing is left, a stale container is
  removed, `ork discard` removes a leftover) and a timed-out command killed inside.

**Acceptance:** `cargo test --all-features --test it -- sandbox::`

## T05 · `ork doctor` shows the sandbox; `ork init --sandbox`

**Branch** `feat/sandbox-doctor` · **Depends on** T02, T03 · **Who** any

*Changed (2026-12-09):* T05 no longer waits for T04. The check is generic (`sandbox::check`, then
the probe), so it covers Linux and Windows as soon as they're built, and says "isn't built yet" for
docker until then; the docker details below go in with T04, which owns the docker code. Built by
the local model (job w5qd, first try).

**Details**
- **`ork doctor`:** a `sandbox` line.
  - Linux: Landlock's ABI and what's missing, or "Landlock is off in this kernel (boot with
    `lsm=…,landlock`)";
  - Windows: "writes only; reads and the network stay open";
  - docker (with T04): the engine, whether it answers, and whether the image is there.
- **`ork init --sandbox native|docker|off [--image IMAGE]`:** writes `sandbox` into the repo's
  `ork.json`, keeping the rest. A rerun changes nothing.

**Tests:** the doctor line on Linux CI (whichever state the runner has) and Windows CI; `init
--sandbox docker --image rust:1.99.1` writes the keys; a rerun changes nothing.

**Acceptance:** `cargo test --all-features --test it -- doctor:: init::`

## T06 · `ork ask` is routed

**Branch** `feat/ask-routing` · **Depends on** - · **Who** any

**Details**
- `ork ask` without `--role` (and `ork_ask` without `role`), when the config has a pool, picks a
  role as an order of kind `investigate` would (`routing::decide`), but writes no claim: it's one
  request.
- The result adds `data.role` and `data.routed` (the reason); the human output adds the routed
  line on stderr.
- `--role NAME` works as today. With no pool: `grunt`, as today.
- docs/cli.md: routing's "who is routed" adds `ork ask`; `ork_ask`'s `role` says "or leave it out".

**Tests** (fake servers): the local server down → the cloud role answers, `data.routed` says why;
`--role grunt` isn't routed; no pool → grunt.

**Acceptance:** `cargo test --all-features --test it -- ask:: routing::`

## T07 · `ork update`

**Branch** `feat/update` · **Depends on** - · **Who** frontier

**Files:** a new `src/cli/commands/update.rs`, `src/cli/mod.rs`, `src/main.rs` (drop a leftover
`.old` at start), tests, docs/cli.md.

**Details**
- **Which release:** `GET https://api.github.com/repos/ivanwe2/orkestr8R/releases/latest` (or
  `/tags/vX.Y.Z` with `--version`); `ORK_RELEASES_URL` points tests at a fake server. The asset is
  `ork-x86_64-linux.tar.gz` or `ork-x86_64-windows.zip`; any other platform is an error naming
  `cargo install`.
- **Download and check:** over HTTPS into a temp folder next to the binary. Extract with the system
  `tar -xf`. Run the new binary's `--version`, which must start and print the expected version.
- **Replace** (`std::env::current_exe`):
  - Unix: rename over it (atomic; the running process keeps its file);
  - Windows: rename the running `ork.exe` to `ork.exe.old` (allowed while it runs, measured
    2026-12-08), then move the new one in. The next start deletes `ork.exe.old` when nothing holds
    it.
- **Output:** `--check` only says whether a newer release exists. The result names the old and new
  versions. Up to date: `ok`, nothing touched.
- No checksum file is published yet: the download trusts GitHub's HTTPS. A `SHA256SUMS` asset is
  an idea for the release workflow (Ivan's).
- *Built so (2026-12-09, from the security review):* the download must match the `sha256` digest
  GitHub's API gives each release asset (v0.4.0's have them; no digest, no update), come from this
  repo's release downloads on github.com, and unpack in a fresh folder.

**Tests** (a fake releases server serving a tiny archive whose `ork` is a copy of `ork-testtool`
that prints a version): `--check` says newer and touches nothing; an update replaces a copy of the
binary in a temp folder; a broken download leaves the old one; up to date is `ok`.

**Acceptance:** `cargo test --all-features --test it -- update::`

## T08 · Guide, skill, README, decisions

**Branch** `docs/v0.5` · **Depends on** T05, T06, T07 · **Who** frontier

- **The guide:** what the sandbox changes for an order. Commands that write outside the worktree
  fail, so the order shouldn't ask for it. A check that needs the network needs
  `sandbox.network` on.
- **The skill and the rules block:** one line, only if the guide's change needs one.
- **README:** a v0.5 section, the sandbox table (what each mode enforces per OS), and `ork update`.
- **decisions.md:** what the build settled. **ideas.md:** mark the shipped items.

**Acceptance:** `cargo test --all-features --test it -- guide:: skill:: agents::`

## T09 · Dogfood and release v0.5.0

**Branch** `release/v0.5.0` · **Depends on** T08 · **Who** Ivan + frontier

1. **This repo, from the native Windows ork:** `ork init --sandbox docker --image rust:1.99.1`.
   Real orders through `ork_delegate` from Claude Code, no container wrapper; their cargo checks
   pass; apply what passes.
2. **The scratch JavaScript repo on Windows:** `sandbox.mode: native`. An order passes with
   `node --test`; a command that writes to the home folder is denied, and the model's report shows
   it.
3. **Linux:** ork in a `rust:1.99.1` container on the laptop with `mode: native` and
   `network: false`; a real order passes; a write outside and a connect are denied.
4. With the box off, `ork_ask` answers from the twin.
5. `ork update --check` after the release.
6. Log it in `docs/dogfood/v0.5.md`; the version goes to 0.5.0; decisions.md; the tag `v0.5.0`
   (Ivan's go).

## Risks

- **Landlock off, or an old kernel.** Some distros don't enable Landlock at boot, and older kernels
  enforce less. Landlock 1 (5.13 to 5.18, Ubuntu 22.04's first kernel, WSL2's 5.15) breaks builds,
  so it's refused. ork refuses or warns, says what's missing, and `ork doctor` tells you how to turn
  it on. Whether GitHub's Ubuntu runners have it is unknown: T02's tests print the state and skip
  when it's off, so CI shows it.
- **Toolchains that write where they shouldn't** (cargo's package-cache lock, npm's logs).
  Measured in T02, documented with the `sandbox.write` entry to add.
- **Low-labeled folders on Windows** are writable by any low-integrity process: only the job's own
  folders by default, `sandbox.write` at your choice.
- **Native Windows doesn't limit reads or the network.** A model could read `~/.ssh` and send it
  out. The docs say so, and Docker mode is the answer when that matters.
- **Docker on Windows:** bind mounts are slow (the build cache stays in a volume), Docker Desktop
  must be running, and Windows CI can't run Linux images (the Docker tests are Linux only).
- **The `.git` file and hooks** (T01) are the known way out through ork itself. A review of every
  place ork runs a program in, or for, a job's worktree is part of T01.
- **`ork update` replaces a running binary.** On Windows that's the rename, as measured. A failed
  step leaves the old binary in place.

## What to measure

- How often sandboxed commands fail on a permission error, and on which paths: the
  `sandbox.write` entries people need.
- The cost: native per command (milliseconds), Docker's container start and each `exec`.
- Whether checks pass the same in and out of the sandbox, on the dogfood's orders.
- How long a Docker-mode Rust job on Windows takes against the v0.4 container wrapper.
