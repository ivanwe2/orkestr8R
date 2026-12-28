//! The first user message: the order, plus enough of the repository that the grunt doesn't spend
//! its first turns finding its way (the tree, and the files the chief pointed at).

use crate::grunt::prompts;
use crate::orders::{Form, Order, OrderMode};
use crate::text;
use crate::tools::{ToolContext, list_dir};

const TREE_ENTRIES: usize = 200;
/// Chars the `## Files` section gets from a role at the default window; above it, more (see
/// [`crate::text::room`]).
const FILE_CHARS: usize = 40_000;

/// What the first message shows of the repository.
#[derive(Debug, Clone, Default)]
pub struct Seed {
    /// Every file in the worktree (`git ls-files`, tracked and new), with `/`.
    pub files: Vec<String>,
    /// `(path, content)` for each of the order's `paths`; `None` when it can't be read.
    pub contents: Vec<(String, Option<String>)>,
    /// Where its commands can write, when the job has a sandbox (v0.5).
    pub sandbox: Option<String>,
    /// What an order whose answer is in a set form is told instead of its scope and checks: it has
    /// none (v0.7, v0.9).
    pub brief: Option<String>,
}

/// Gathers the seed from the worktree. Paths go through the guard like any tool call.
pub async fn seed(order: &Order, ctx: &ToolContext) -> Seed {
    let files = ctx.git().ls_files(&ctx.root).await.unwrap_or_default();
    let contents = order
        .paths
        .iter()
        .map(|rel| {
            let content = ctx
                .guard
                .resolve(rel, false)
                .ok()
                .and_then(|path| std::fs::read(path).ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            (rel.clone(), content)
        })
        .collect();
    Seed {
        files,
        contents,
        sandbox: ctx.sandbox_note.clone(),
        brief: order.answer.map(|form| match form {
            Form::Plan => prompts::draft_brief(&ctx.policy.allowed()),
            Form::Places => prompts::PLACES_BRIEF.to_string(),
            Form::Findings => prompts::FINDINGS_BRIEF.to_string(),
            Form::Criticism => prompts::CRITICISM_BRIEF.to_string(),
            Form::Proof => prompts::PROOF_BRIEF.to_string(),
        }),
    }
}

/// The message, in Markdown sections. The `## Files` section is cut to fit the job's role's context
/// window (`context_tokens`): today's caps at the default 32,768, more in proportion above it.
pub fn render(order: &Order, seed: &Seed, context_tokens: u32) -> String {
    let mut out = format!("## Goal\n{}\n", order.goal.trim());

    if let Some(context) = order.context.as_deref().filter(|c| !c.trim().is_empty()) {
        out += &format!("\n## Context\n{}\n", context.trim());
    }

    match &seed.brief {
        Some(brief) => out += brief,
        None => out += &rules(order, seed),
    }

    out += "\n## Repository\n";
    if seed.files.is_empty() {
        out += "(no files)\n";
    } else {
        out += &format!(
            "```\n{}\n```\n",
            list_dir::render_fit(&seed.files, TREE_ENTRIES)
        );
    }

    if !seed.contents.is_empty() {
        out += "\n## Files\n";
        let (chars, lines_per_file) = text::room(context_tokens, FILE_CHARS);
        let mut room = chars;
        for (path, content) in &seed.contents {
            let Some(content) = content else {
                out += &format!("\n### {path}\n(not found)\n");
                continue;
            };
            let (numbered, cut_lines) = text::numbered(content, 1, lines_per_file);
            let (block, cut_chars) = text::cut(&numbered, room);
            room -= block.chars().count();
            let newline = if block.ends_with('\n') || block.is_empty() {
                ""
            } else {
                "\n"
            };
            out += &format!("\n### {path}\n```\n{block}{newline}```\n");
            if cut_lines || cut_chars {
                out += "(truncated; use read_file)\n";
            }
        }
    }
    out
}

/// What it may change, where its commands can write, and the checks that judge it.
fn rules(order: &Order, seed: &Seed) -> String {
    let mut out = String::from("\n## Files you may change\n");
    if order.mode == OrderMode::Readonly {
        out += "None: this is a read-only order. Find the answer and put it in finish's summary.\n";
    } else if order.write_scope.is_empty() {
        out += "None.\n";
    } else {
        for pattern in &order.write_scope {
            out += &format!("- {pattern}\n");
        }
    }

    if let Some(note) = &seed.sandbox {
        out += &format!("\n## Sandbox\n{note}\n");
    }

    out += "\n## Checks\n";
    if order.checks.is_empty() {
        out += "None.\n";
    } else {
        out += "orkestr8R runs these when you call finish:\n";
        for check in &order.checks {
            out += &format!("- `{check}`\n");
        }
    }
    if !order.covers.is_empty() {
        out += &format!(
            "Once they pass, small mistakes are put into {}, one at a time (`<=` for `<`, a number that's one off, `&&` for `||`), \
             and your tests should notice each of them. So ask for exact values, and test at the edges.\n",
            order.covers.join(", ")
        );
    }
    out
}
