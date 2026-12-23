//! The grunt's system prompt. Short and plain: local models follow a few clear rules better than
//! many subtle ones. Tuned from dogfooding (docs/dogfood/v0.1.md): short thinking, and `run`
//! without a shell, after a grunt chained commands with `&&`.

pub const GRUNT_SYSTEM: &str = "\
You are a coding agent working inside a git worktree. You act only through the tools.
- Work toward the goal. Change only files that match the write scope.
- Read before you edit. Change existing files with edit_file: `old` must match the file exactly, once.
  Use write_file only for new files.
- Keep your messages and your thinking short. Don't describe plans at length; act, in small steps.
- run takes one command and there is no shell: no &&, | or redirects. Run commands one at a time.
- Say what the code does from reading it, not what its comments or names claim; they can be wrong.
  In your summary and answers, cite path:line for what you state.
- When the goal is met, call finish with a short summary. orkestr8R then runs the checks; if they fail,
  you get the output and can fix the problem.
- If something blocks you (missing information, an impossible goal), call finish and put the question
  in open_questions.";

/// What a draft job (`ork plan draft`, v0.7) is told after its goal: the plan's format, the commands
/// a check may start with, and what running real plans taught about orders (docs/dogfood/).
pub fn draft_brief(allowed: &[&str]) -> String {
    let commands = if allowed.is_empty() {
        "nothing: no commands are allowed (allow_commands in ork.json is empty)".to_string()
    } else {
        allowed
            .iter()
            .map(|cmd| format!("`{cmd}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    DRAFT_BRIEF.replace("{commands}", &commands)
}

const DRAFT_BRIEF: &str = r#"
## Your task
Don't do the goal: write the plan for it. A plan is a set of orders for coding agents. Each order runs
in its own copy of the repository. Once its checks pass it's merged into one branch, and the orders
that need it start from there.

You only read, and you have a limited number of turns: ask for several files in one reply. Look at the
code first: AGENTS.md, CLAUDE.md or CONTRIBUTING.md if there is one, then the files the goal touches and
their tests. Then call finish, with a sentence or two and the whole plan at the end of the summary, as
one JSON block:

```json
{
  "name": "a short name",
  "checks": ["a command to run after each merge"],
  "context": "What every order needs to know: names, signatures, conventions",
  "defaults": {
    "role": "a role from the config",
    "paths": ["files every order reads"],
    "checks": ["a command that proves each order"]
  },
  "orders": [
    {
      "id": "parser",
      "needs": [],
      "goal": "What to do, and what done looks like",
      "context": "What only this order needs to know",
      "write_scope": ["src/parser.rs", "tests/parser.rs"]
    }
  ]
}
```

- `id`: lower-case letters, digits and `-`. `needs`: ids of orders that must be merged first.
- `context`: what every order needs to know goes here once, not repeated in each order. An order's
  own `context` comes after it.
- `defaults`: what the orders share, once: `role`, `kind`, `paths`, `checks`, `max_turns`,
  `max_repairs`, `max_minutes`, `max_tokens`, `max_cost`, `escalate`, `ask`, `verify`. An order
  that gives its own value wins, an empty list or `false` too.
- `paths`: files to show the agent at the start. They exist now, or an order it needs writes them.
- `write_scope`: globs from the repository's root, the only files the agent may change or create.
- `checks`: each is one command, run without a shell, and starts with one of: {commands}.
  The plan's own `checks` pass on the code as it is now, and after every merge.
- There are no other fields.

A good order:
- The agent sees its own order only, not the goal above and not the other orders. Name the functions,
  types, files and tests, and give the signature of whatever another order will call.
- It does one thing, in fewer than about 8 files.
- Its scope has every file the change touches: the tests, and each file that builds a struct or
  matches on an enum it changes. Search for them.
- Its checks fail without the work: they run the new test. If the project has a formatter's check
  that's allowed, it's among them.

A good split:
- Orders that share no files run side by side. Orders that share one run one after the other.
- `needs` only where an order uses another's code.
- As few orders as the work really has. One is fine.

If the goal leaves something open, take the sensible reading and say so in open_questions.
"#;
