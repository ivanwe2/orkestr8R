# Contributing

Thanks for helping. orkestr8R is built by people and by agents working from the same notes, so the
rules are written down:

- **[AGENTS.md](AGENTS.md)** has the conventions, and they apply to people too: what to work on, the
  merge policy, the CLI contract, tests.
- **The plan being built** is named there under "Status": tasks, what each has to do, and the command that proves it.
  **[docs/decisions.md](docs/decisions.md)** says what was decided and why, **[docs/ideas.md](docs/ideas.md)** has what
  isn't built yet.

## Build and test

You need Rust (the toolchain in `rust-toolchain.toml` installs itself through rustup) and git.

```
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

`--all-features` builds `ork-testtool`, the helper the process tests run. Tests never need a GPU or
a network: the grunt loop runs against a fake OpenAI-compatible server that replies from a script.

**On Windows without the MSVC build tools**, Rust can't link natively. Run cargo in Docker instead,
with the same arguments: `scripts/dcargo.sh test --all-features`. To get a native `ork.exe` anyway,
`scripts/build-windows.sh` cross-compiles one into `target-win/`.

**The war room's page** is in `web/` (Node 24): `npm ci`, then `npm run check` (types and tests) and
`npm run build`, which writes `assets/web/`. Commit that too: `ork` is built from it. The tests have no
layout, so look at the page as well, at a phone's width too.

**A new package** has to be in `assets/licences.txt`, which `ork license` prints: a test says so, and `scripts/licences.mjs` writes
the file (how to run it is at its top).

## Changes

- One branch per change (`feat/…`, `fix/…`, `docs/…`, `chore/…`), conventional commits, a PR into
  `main`. PRs are squash-merged, so the PR title is the commit.
- A test comes with each fix.
- **The CLI is a contract** ([docs/cli.md](docs/cli.md)): with `--json`, stdout carries JSON Lines
  and the last line is always `result`. If a command, an event, the order or the report changes,
  docs/cli.md and `ork guide` change in the same PR; a test checks they name the same commands. Another one
  (`tests/it/contract.rs`) fails when a command, an option or a field goes away; its first lines say how to record a new one.
- Never commit keys, `.env` files, or transcripts of private code.

## Issues

Bugs and ideas go in [GitHub issues](https://github.com/ivanwe2/orkestr8R/issues). Security problems
don't: see [SECURITY.md](SECURITY.md).
