//! The grunt's tools: what the model can do in its worktree.
//!
//! A tool never fails with a Rust error: whatever goes wrong comes back as a [`ToolResult`] with
//! `ok: false` and a message the model can act on ("not found; read_file the region again"). The
//! model reads it as the tool's result and tries again; an error would just end the run.
//!
//! The set of tools is closed, so it's an `enum` and dispatch is a `match`: adding a tool means
//! adding a variant, and the compiler points at every `match` that doesn't handle it yet.

pub mod args;
pub mod delete_file;
pub mod edit_file;
pub mod grep;
pub mod guard;
pub mod list_dir;
pub mod read_file;
pub mod run;
pub mod write_file;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub use guard::PathGuard;

use crate::config::OrkConfig;
use crate::env::Env;
use crate::git::Git;
use crate::model::ToolSchema;
use crate::orders::{Form, Order, OrderMode};
use crate::process::{CommandPolicy, ProcessRunner};

/// What a tool hands back: always text for the model, and whether it worked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub ok: bool,
    pub output: String,
}

impl ToolResult {
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            ok: true,
            output: output.into(),
        }
    }

    pub fn error(output: impl Into<String>) -> Self {
        Self {
            ok: false,
            output: output.into(),
        }
    }
}

/// Everything a tool may use, built once per job.
#[derive(Debug, Clone)]
pub struct ToolContext {
    /// The worktree.
    pub root: PathBuf,
    pub order: Order,
    pub guard: PathGuard,
    pub runner: ProcessRunner,
    pub policy: CommandPolicy,
    pub config: OrkConfig,
    pub cancel: CancellationToken,
    /// Git for this worktree as a job's ([`Git::in_job`]); set by the run, `None` in tests that
    /// make a context on a plain repo.
    pub job_git: Option<Git>,
    /// What the model is told about the sandbox (v0.5), when the job has one.
    pub sandbox_note: Option<String>,
    /// The commit the job started from: what's in it was there before the model came.
    pub base: String,
}

impl ToolContext {
    pub fn new(
        root: &Path,
        order: &Order,
        config: &OrkConfig,
        env: &Env,
        cancel: CancellationToken,
    ) -> anyhow::Result<Self> {
        let secrets = crate::secrets::Secrets::new(&config.secrets.deny, &config.secrets.allow)?;
        let guard = PathGuard::new(root, &order.write_scope, secrets)?;
        Ok(Self {
            root: guard.root().to_path_buf(),
            guard,
            order: order.clone(),
            // Its own build cache: a shared CARGO_TARGET_DIR can run another worktree's build (#83).
            runner: crate::worktree::job_runner(env, root, config),
            policy: CommandPolicy::new(&config.allow_commands),
            config: config.clone(),
            cancel,
            job_git: None,
            sandbox_note: None,
            base: "HEAD".into(),
        })
    }

    /// Git for commands in the worktree: the job's ([`Git::in_job`]) when the run set it.
    pub fn git(&self) -> Git {
        self.job_git
            .clone()
            .unwrap_or_else(|| Git::new(self.runner.clone()))
    }

    /// Whether the job began with the file `rel` (relative to the root, with `/`). When git can't say, it did.
    pub async fn was_there(&self, rel: &str) -> bool {
        let (git, path) = (self.git(), format!("./{rel}"));
        let args = ["ls-tree", "--name-only", &self.base, &path];
        let found = git.run(&self.root, &args).await;
        found.map_or(true, |found| !found.trim().is_empty())
    }

    pub fn tool_timeout(&self) -> Duration {
        Duration::from_secs(self.config.defaults.tool_timeout_seconds)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ReadFile,
    ListDir,
    Grep,
    WriteFile,
    EditFile,
    DeleteFile,
    Run,
    Finish,
    /// A question for whoever gave the order (v0.6): handled by the loop, which stops and waits.
    Ask,
}

impl Tool {
    pub const ALL: [Tool; 8] = [
        Tool::ReadFile,
        Tool::ListDir,
        Tool::Grep,
        Tool::WriteFile,
        Tool::EditFile,
        Tool::DeleteFile,
        Tool::Run,
        Tool::Finish,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::ReadFile => "read_file",
            Tool::ListDir => "list_dir",
            Tool::Grep => "grep",
            Tool::WriteFile => "write_file",
            Tool::EditFile => "edit_file",
            Tool::DeleteFile => "delete_file",
            Tool::Run => "run",
            Tool::Finish => "finish",
            Tool::Ask => "ask",
        }
    }

    pub fn from_name(name: &str) -> Option<Tool> {
        Tool::ALL
            .into_iter()
            .chain([Tool::Ask])
            .find(|tool| tool.name() == name)
    }

    /// Whether it can change the worktree (`readonly` orders don't get these).
    pub fn writes(self) -> bool {
        self.changes_a_file() || self == Tool::Run
    }

    /// Whether changing a file is what it's for. A command may do it too, and nobody knows from its name.
    pub fn changes_a_file(self) -> bool {
        matches!(self, Tool::WriteFile | Tool::EditFile | Tool::DeleteFile)
    }

    pub fn schema(self) -> ToolSchema {
        let (description, parameters) = match self {
            Tool::ReadFile => (read_file::DESCRIPTION, read_file::parameters()),
            Tool::ListDir => (list_dir::DESCRIPTION, list_dir::parameters()),
            Tool::Grep => (grep::DESCRIPTION, grep::parameters()),
            Tool::WriteFile => (write_file::DESCRIPTION, write_file::parameters()),
            Tool::EditFile => (edit_file::DESCRIPTION, edit_file::parameters()),
            Tool::DeleteFile => (delete_file::DESCRIPTION, delete_file::parameters()),
            Tool::Run => (run::DESCRIPTION, run::parameters()),
            Tool::Finish => (FINISH_DESCRIPTION, finish_parameters()),
            Tool::Ask => (ASK_DESCRIPTION, ask_parameters()),
        };
        ToolSchema {
            name: self.name().into(),
            description: description.into(),
            parameters,
        }
    }

    /// Runs the tool with arguments that already passed [`args::validate`].
    pub async fn run(self, args: &Value, ctx: &ToolContext) -> ToolResult {
        match self {
            Tool::ReadFile => read_file::run(args, ctx),
            Tool::ListDir => list_dir::run(args, ctx).await,
            Tool::Grep => grep::run(args, ctx).await,
            Tool::WriteFile => write_file::run(args, ctx),
            Tool::EditFile => edit_file::run(args, ctx),
            Tool::DeleteFile => delete_file::run(args, ctx).await,
            Tool::Run => run::run(args, ctx).await,
            Tool::Finish => ToolResult::error("finish is handled by the loop"),
            Tool::Ask => ToolResult::error("ask is handled by the loop"),
        }
    }
}

const FINISH_DESCRIPTION: &str = "Call when the goal is met, with a short summary of what you did. orkestr8R then \
     runs the checks; if they fail you get the output and can fix it. Also call it when something \
     blocks you, with the question in open_questions.";

fn finish_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "summary": { "type": "string", "description": "What you did, in a few lines" },
            "open_questions": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Questions for whoever gave the order, if something blocked you"
            }
        },
        "required": ["summary"]
    })
}

/// The `finish` of a job whose answer is in a set form: the answer goes in `answer`, an object in
/// the form's shape. Models fill in the fields a tool shows them, so the form is a field here and
/// not a block asked for in prose (v0.9 T06).
const ANSWER_FINISH_DESCRIPTION: &str = "Call when you have the answer: a sentence or two in `summary`, and all of it in `answer`. \
     orkestr8R checks it against the repository; what's wrong comes back, and you call finish again. \
     What you couldn't settle goes in open_questions.";

fn answer_finish_parameters(form: Form) -> Value {
    json!({
        "type": "object",
        "properties": {
            "summary": { "type": "string", "description": "A sentence or two" },
            "answer": answer_schema(form),
            "open_questions": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Questions for whoever gave the order, if something blocked you"
            }
        },
        "required": ["summary", "answer"]
    })
}

/// The JSON schema of `answer` for each form, next to the form's own judge: the judge says what's
/// missing, so the schema only says the shape.
pub fn answer_schema(form: Form) -> Value {
    match form {
        Form::Findings => crate::review::schema(),
        Form::Criticism => crate::critic::schema(),
        Form::Places => crate::places::schema(),
        Form::Plan => crate::draft::schema(),
        Form::Proof => crate::prove::schema(),
    }
}

const ASK_DESCRIPTION: &str = "Ask whoever gave the order a question, and wait for the answer. \
     Only when you can't go on without something the repository and the order don't tell you: \
     which of two designs, a requirement that's missing, a value you can't know. Not for \
     permission: you have it. Your work so far is kept; the answer comes back as this call's \
     result, and you go on from there.";

fn ask_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "question": {
                "type": "string",
                "description": "The question, with what you need to know and why"
            }
        },
        "required": ["question"]
    })
}

/// The tools an order gets.
#[derive(Debug, Clone)]
pub struct ToolRegistry {
    tools: Vec<Tool>,
    /// The form the job's answer is in, when it has one: `finish` then offers `answer`.
    answer: Option<Form>,
}

impl ToolRegistry {
    /// `write`: every tool. `readonly`: only the ones that can't change anything.
    pub fn for_mode(mode: OrderMode) -> Self {
        let tools = match mode {
            OrderMode::Write => Tool::ALL.to_vec(),
            OrderMode::Readonly => Tool::ALL
                .into_iter()
                .filter(|tool| !tool.writes())
                .collect(),
        };
        Self {
            tools,
            answer: None,
        }
    }

    /// With `ask` too, before `finish` (a write order that doesn't say `"ask": false`).
    pub fn with_ask(mut self) -> Self {
        let at = self
            .tools
            .iter()
            .position(|tool| *tool == Tool::Finish)
            .unwrap_or(self.tools.len());
        self.tools.insert(at, Tool::Ask);
        self
    }

    /// The job's answer is in `form`: `finish` offers `answer`, an object in that form.
    pub fn with_answer(mut self, form: Form) -> Self {
        self.answer = Some(form);
        self
    }

    pub fn tools(&self) -> &[Tool] {
        &self.tools
    }

    pub fn get(&self, name: &str) -> Option<Tool> {
        let named = |name: &str| self.tools.iter().copied().find(|tool| tool.name() == name);
        named(name).or_else(|| named(other_name(name)?))
    }

    /// What the model is offered.
    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.tools.iter().map(|tool| self.schema(*tool)).collect()
    }

    /// One tool's schema, with `finish` in the job's answer form when it has one.
    pub fn schema(&self, tool: Tool) -> ToolSchema {
        match (tool, self.answer) {
            (Tool::Finish, Some(form)) => ToolSchema {
                name: tool.name().into(),
                description: ANSWER_FINISH_DESCRIPTION.into(),
                parameters: answer_finish_parameters(form),
            },
            _ => tool.schema(),
        }
    }

    /// The `finish` schema the loop validates against: lenient about `answer`, since the form's
    /// judge says what's missing (a call without one isn't malformed).
    pub fn finish_schema(&self) -> ToolSchema {
        match self.answer {
            Some(form) => {
                let mut parameters = answer_finish_parameters(form);
                parameters["required"] = json!(["summary"]);
                ToolSchema {
                    name: Tool::Finish.name().into(),
                    description: ANSWER_FINISH_DESCRIPTION.into(),
                    parameters,
                }
            }
            None => Tool::Finish.schema(),
        }
    }

    /// Looks the tool up, checks the arguments, runs it. Every failure is a result for the model.
    pub async fn call(&self, name: &str, args_json: &str, ctx: &ToolContext) -> ToolResult {
        match self.prepare(name, args_json) {
            Ok((tool, args)) => tool.run(&args, ctx).await,
            Err(problem) => ToolResult::error(problem),
        }
    }

    /// The tool and its checked arguments, or why the call is malformed (an unknown tool, or
    /// arguments that don't fit its schema). The loop's guards count malformed calls apart from
    /// tools that ran and failed.
    pub fn prepare(&self, name: &str, args_json: &str) -> Result<(Tool, Value), String> {
        let Some(tool) = self.get(name) else {
            let names: Vec<&str> = self.tools.iter().map(|tool| tool.name()).collect();
            return Err(format!(
                "unknown tool `{name}`; the tools are: {}",
                names.join(", ")
            ));
        };
        let schema = match tool {
            Tool::Finish => self.finish_schema(),
            _ => self.schema(tool),
        };
        let args = args::validate(args_json, &schema.parameters)?;
        Ok((tool, args))
    }
}

/// Our tool for a name that other harnesses use, which small models keep to. Only for what works the same.
fn other_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "search" | "search_files" | "ripgrep" => "grep",
        "read" | "open_file" | "view_file" => "read_file",
        "ls" | "list_files" | "list_directory" => "list_dir",
        "write" | "create_file" => "write_file",
        "edit" | "str_replace" | "replace_in_file" => "edit_file",
        "delete" | "remove_file" => "delete_file",
        "bash" | "shell" | "run_command" => "run",
        _ => return None,
    })
}

/// A string argument (validated already), or `default`.
pub(crate) fn arg_str<'a>(args: &'a Value, name: &str, default: &'a str) -> &'a str {
    args[name].as_str().unwrap_or(default)
}

pub(crate) fn arg_usize(args: &Value, name: &str) -> Option<usize> {
    args[name].as_i64().map(|n| n.max(0) as usize)
}
