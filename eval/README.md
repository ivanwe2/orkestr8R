# The eval suite

`ork eval --role A --role B` runs every task here on each role, in throwaway repos, and judges them
by hidden checks the models never see (docs/cli.md, "The eval").

| Task | Kind | Needs |
|---|---|---|
| `rust-fix-off-by-one` | fix: a dropped last chunk, a hidden regression test | cargo |
| `rust-tests-for-module` | test: tests for an untested parser; hidden: they exist and call it | cargo |
| `rust-refactor-shapes` | refactor: free functions into an enum, old API kept | cargo |
| `python-feature-slugify` | feature behind hidden edge cases | python |
| `python-fix-split-bill` | fix: lost cents | python |
| `js-feature-stack-peek` | feature: `peek` and a `size` getter | node |
| `js-rename-get-user` | refactor: a rename across three files | node |
| `docs-usage-section` | docs: a Usage section matching the CLI | git |

Each task is a directory:

```
<task>/
  task.json   { "name", "kind", "requires", "order": { … }, "verify": [ … ] }
  repo/       the fixture project, one commit in its throwaway repo
  hidden/     copied into each job's worktree after the job, before `verify`
  solution/   a reference solution: never shown to a model
```

A test (`tests/it/eval.rs`, `every_suite_task_passes_with_its_solution_and_not_without`) keeps every
task honest: with `solution/` and `hidden/` copied over `repo/`, the order's checks and `verify`
pass; with only `hidden/`, at least one fails. Tasks whose programs aren't on PATH are skipped
there; CI has them all. Results of `ork eval` go to `results/` (git-ignored).
