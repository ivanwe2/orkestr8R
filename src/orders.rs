//! Orders (what the chief asks for) and reports (what comes back). Contracts: docs/cli.md.

use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::process::CommandPolicy;

/// `write` (the default) gets every tool; `readonly` gets only the reading ones, for
/// investigations whose answer comes back in the summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderMode {
    #[default]
    Write,
    Readonly,
}

/// What a job hands in through `finish`, in a set form ork checks (v0.9): a plan (`ork plan
/// draft`), places in the code (`ork ask`) or findings about a change (`ork review`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// A plan for other orders (`ork plan draft`).
    Plan,
    /// Where the answer is in the code: a file and the lines to read there, and why.
    Places,
    /// What's wrong with a change: a place, what's wrong, and the case in which it shows.
    Findings,
    /// What's wrong with a plan: an order (or `plan`), what's wrong, and what to change.
    Criticism,
    /// A test that proves one finding: the test, its message, and the sentence it asks for.
    Proof,
}

impl Form {
    /// Whether an order in this form runs checks: only a proof, whose failing check is the
    /// proof. The other forms are checked by their form alone.
    pub fn has_checks(self) -> bool {
        matches!(self, Form::Proof)
    }
}

/// Reads `answer` from an order: a form's name, or `true`/`false`/`null` from before forms had
/// names (`"draft": true` was a plan).
fn read_answer<'de, D>(deserializer: D) -> Result<Option<Form>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Given {
        Flag(bool),
        Name(Form),
    }
    Ok(match Option::<Given>::deserialize(deserializer)? {
        None => None,
        Some(Given::Flag(true)) => Some(Form::Plan),
        Some(Given::Flag(false)) => None,
        Some(Given::Name(form)) => Some(form),
    })
}

/// One task for the grunt: what to do, what it may touch, and the commands that prove it's done.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Order {
    /// Required (the validator checks it isn't empty).
    pub goal: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Files to put into the first message, relative to the repo root.
    pub paths: Vec<String>,
    /// Globs, relative to the repo root: the only files the grunt may write.
    pub write_scope: Vec<String>,
    /// Command lines; each must pass the command policy.
    pub checks: Vec<String>,
    /// The code that the order's tests are for, files relative to the repo root (v1.0): once the checks pass, ork puts small
    /// mistakes into it, one at a time, and the tests should notice (src/mistakes.rs).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub covers: Vec<String>,
    pub mode: OrderMode,
    /// `None` → the config's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_repairs: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u32>,
    /// The role (a name in the config's `roles`) that runs it; `None` → ork picks one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// What kind of work it is, one of [`KINDS`], for the scoreboard; never sent to the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The job's token budget, tokens in + out over all its requests; `None` → the config's. `max_tokens` until v0.9.10,
    /// which means one reply everywhere else.
    #[serde(alias = "max_tokens", skip_serializing_if = "Option::is_none")]
    pub max_total_tokens: Option<u64>,
    /// The job's budget in US dollars, from the cost the server reports per reply; `None` → the
    /// role's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cost: Option<f64>,
    /// When the job fails its checks or gives up, start it again on its role's escalate_to.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub escalate: bool,
    /// Where it starts: `head`, `worktree` (a snapshot of the uncommitted work), or a job id to
    /// build on; `None` → `worktree` when the checkout has uncommitted changes, else `head`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Whether the grunt may stop and ask a question (the `ask` tool, v0.6); `None` is yes.
    /// `false` for an order nobody will be there to answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<bool>,
    /// A draft (v0.9 T06): whether a second model checks it. `Some(false)`: no check; `None`: check
    /// when another model is in the pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub critic: Option<bool>,
    /// A draft: the role that checks it; `None`: another model from the pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub critic_role: Option<String>,
    /// A read-only order whose answer is in a set form (v0.9): `finish` is accepted when the form
    /// checks out. `"draft": true` in an old order.json reads as `plan`.
    #[serde(
        default,
        alias = "draft",
        deserialize_with = "read_answer",
        skip_serializing_if = "Option::is_none"
    )]
    pub answer: Option<Form>,
    /// A draft that goes on in another draft's conversation (`ork plan draft --revise`): the job
    /// whose transcript it takes over. Only a draft order may set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
}

/// The kinds of order the chief can name (`--kind`): the scoreboard compares models per kind.
pub const KINDS: [&str; 7] = [
    "test",
    "fix",
    "feature",
    "refactor",
    "docs",
    "chore",
    "investigate",
];

/// The role an order runs on when it names none and there's one of this name: until v0.9.10 every config had to have
/// it. What holds is [`crate::config::OrkConfig::default_role`].
pub const DEFAULT_ROLE: &str = "grunt";

impl Order {
    /// A draft of a plan, or a reader of one (v0.9.7): it only looks at the code, so its worktree needs no setup
    /// and no sandbox. Any other read-only order may want what the setup puts there (a library's source).
    pub fn only_reads_code(&self) -> bool {
        matches!(self.answer, Some(Form::Plan | Form::Criticism))
    }

    /// It may change these files (or globs) too from here on.
    pub fn widen(&mut self, scope: &[String]) {
        for glob in scope {
            if !self.write_scope.contains(glob) {
                self.write_scope.push(glob.clone());
            }
        }
    }

    /// The role it runs on: its own. Only a job from before v0.10 may have none: it ran on [`DEFAULT_ROLE`].
    pub fn role_name(&self) -> &str {
        self.role.as_deref().unwrap_or(DEFAULT_ROLE)
    }
}

/// Where a job is: `queued` until it starts, `running` until the run ends, then its outcome;
/// `applied` / `discarded` after the chief decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    /// The grunt asked a question (`ask`, v0.6): the job waits for `ork answer`, its worktree and
    /// conversation kept.
    Waiting,
    Passed,
    FailedChecks,
    GaveUp,
    Error,
    Applied,
    Discarded,
}

impl JobStatus {
    /// The name on the wire: `passed`, `failed_checks`, …
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Waiting => "waiting",
            JobStatus::Passed => "passed",
            JobStatus::FailedChecks => "failed_checks",
            JobStatus::GaveUp => "gave_up",
            JobStatus::Error => "error",
            JobStatus::Applied => "applied",
            JobStatus::Discarded => "discarded",
        }
    }

    /// Not over yet: waiting to start, or running.
    pub fn is_live(self) -> bool {
        matches!(self, JobStatus::Queued | JobStatus::Running)
    }
}

/// Every problem with `order`, at once (the chief fixes them all in one go). `root` is the repo
/// root its paths are relative to; `policy` is the command allow-list its checks must pass.
pub fn validate(order: &Order, root: &Path, policy: &CommandPolicy) -> Vec<String> {
    validate_but(order, root, policy, |_| false)
}

/// [`validate`], where a file in `paths` that isn't there yet is fine when `comes_later` says so (in a
/// plan: an order it needs may write it).
pub fn validate_but(
    order: &Order,
    root: &Path,
    policy: &CommandPolicy,
    comes_later: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut problems = Vec::new();
    if order.goal.trim().is_empty() {
        problems.push("goal: required".to_string());
    }
    if order.mode == OrderMode::Write {
        if order.checks.is_empty() {
            problems.push(
                "checks: at least one is required (or use --readonly for an investigation)"
                    .to_string(),
            );
        }
        if order.write_scope.is_empty() {
            problems.push(
                "write_scope: required: the files the model may change (--scope 'src/**')"
                    .to_string(),
            );
        }
    }
    if let Some(form) = order.answer
        && !form.has_checks()
        && (order.mode != OrderMode::Readonly || !order.checks.is_empty())
    {
        let name = match form {
            Form::Plan => "plan",
            Form::Places => "places",
            Form::Findings => "findings",
            Form::Criticism => "criticism",
            Form::Proof => "proof",
        };
        problems.push(format!(
            "answer: {name}: an answer in a set form only reads, and its form is its check (mode: \
             readonly, no checks)"
        ));
    }
    if order.answer == Some(Form::Proof) && order.mode != OrderMode::Write {
        problems.push(
            "answer: proof: it writes a test, and a failing check is the proof (mode: write)"
                .into(),
        );
    }
    if let Some(continues) = &order.continues {
        if order.answer != Some(Form::Plan) {
            problems.push(format!(
                "continues: {continues}: only a draft order goes on in another draft's conversation"
            ));
        }
        // It becomes a path under `.ork/jobs`.
        if !crate::jobs::is_job_id(continues) {
            problems.push(format!("continues: {continues:?} is not a job id"));
        }
    }
    if order.max_total_tokens == Some(0) {
        problems.push("max_total_tokens: must be more than 0".to_string());
    }
    if let Some(max_cost) = order.max_cost
        && (max_cost.is_nan() || max_cost <= 0.0)
    {
        problems.push("max_cost: must be more than 0".to_string());
    }
    if let Some(kind) = &order.kind
        && !KINDS.contains(&kind.as_str())
    {
        problems.push(format!(
            "kind: \"{kind}\" isn't one of {}",
            KINDS.join(", ")
        ));
    }
    for pattern in &order.write_scope {
        if globset::Glob::new(pattern).is_err() {
            problems.push(format!("write_scope: {pattern} is not a valid glob"));
        }
    }
    for path in &order.paths {
        if !stays_inside(path) {
            problems.push(format!(
                "paths: {path} leads outside the repository (paths are relative to its root)"
            ));
        } else if !root.join(path).is_file() && !comes_later(path) {
            problems.push(format!(
                "paths: {path} not found (paths are relative to the repo root)"
            ));
        }
    }
    for path in &order.covers {
        let scope = crate::tools::guard::scope_set(&order.write_scope);
        let written = scope.is_ok_and(|scope| scope.is_match(path));
        if !stays_inside(path) {
            problems.push(format!(
                "covers: {path} leads outside the repository (files, relative to its root)"
            ));
        } else if !root.join(path).is_file() && !written && !comes_later(path) {
            problems.push(format!(
                "covers: {path} not found (the files that the tests are for, relative to the repo root)"
            ));
        }
    }
    if !order.covers.is_empty() && crate::mistakes::tests_among(&order.checks).is_empty() {
        problems.push("covers: no check runs tests, so nothing could notice a mistake".to_string());
    }
    for check in &order.checks {
        if let Err(refused) = policy.check(check) {
            // A person fixing the order needs the next step; the model-facing refusal
            // alone doesn't say how to allow it.
            let refused = if policy.unlisted(check) {
                format!("{refused}; {}", crate::process::policy::how_to_allow(check))
            } else {
                refused
            };
            problems.push(format!("checks: {check}: {refused}"));
        } else if let Some((file, how)) = no_project_here(check, root)
            && !comes_later(file)
            && !order.write_scope.iter().any(|scope| scope == file)
        {
            problems.push(format!("checks: {check}: {how}"));
        }
    }
    problems
}

/// Programs that look for their project's file where they run, and how to say where it is.
const PROJECT_FILES: [(&str, &str, &str); 5] = [
    ("cargo", "Cargo.toml", "--manifest-path"),
    ("npm", "package.json", "--prefix"),
    ("pnpm", "package.json", "--dir"),
    ("yarn", "package.json", "--cwd"),
    ("go", "go.mod", "-C"),
];

/// A check whose project isn't in the repository's root, where checks run, but in a folder below it: the file it
/// won't find, and what to do. A plan with `npm test` for `web/` was valid, four readers missed it, and every
/// job of it would have failed (v0.9.7).
pub fn no_project_here(check: &str, root: &Path) -> Option<(&'static str, String)> {
    let mut words = check.split_whitespace();
    let program = words.next()?;
    let (_, file, option) = PROJECT_FILES
        .into_iter()
        .find(|(name, ..)| *name == program)?;
    let short = |word: &str| option == "--dir" && word == "-C";
    let says_where = |word: &str| word.split('=').next() == Some(option) || short(word);
    if root.join(file).is_file() || words.any(says_where) {
        return None;
    }
    let folders = crate::config::project_folders(root);
    let (folder, _) = folders
        .iter()
        .skip(1)
        .find(|(_, dir)| dir.join(file).is_file())?;
    let there = match option {
        "--manifest-path" => format!("{option} {folder}/{file}"),
        _ => format!("{option} {folder}"),
    };
    let how = format!(
        "checks run in the repository's root, and its {file} is in {folder}/: say so with `{there}`"
    );
    Some((file, how))
}

/// Whether `path` is relative and never goes up, judged by its text alone. A model writes paths too (a
/// draft's), and on Windows only asking whether `\\server\share\x` exists already connects to that server.
pub fn stays_inside(path: &str) -> bool {
    Path::new(path)
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub cmd: String,
    pub exit: i32,
    pub seconds: f64,
    pub tail: String,
}

/// `in` and `out` are keywords-ish in most languages, so the Rust fields are spelled out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCount {
    #[serde(rename = "in")]
    pub input: u64,
    #[serde(rename = "out")]
    pub output: u64,
}

/// What the chief reads instead of the work. Aim for under ~400 tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub job: String,
    pub status: JobStatus,
    pub summary: String,
    pub files_changed: Vec<FileChange>,
    pub checks: Vec<CheckResult>,
    pub repairs_used: u32,
    pub turns: u32,
    /// Wall time, from the job's start to its report, in seconds.
    #[serde(default)]
    pub duration_s: f64,
    /// Tool calls, `finish` not counted, and how many of them failed.
    #[serde(default)]
    pub tool_calls: u32,
    #[serde(default)]
    pub failed_tool_calls: u32,
    /// Read-only orders: the files the grunt read, so the chief can judge how far it looked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files_read: Vec<String>,
    /// Failed checks that fail on the base commit too: the grunt didn't break them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failing_before: Vec<String>,
    /// The failing check fails on the base commit the same way (the exit code and the last lines),
    /// though the job changed files: its change made no difference to it, so it's the environment
    /// or the check, and a stronger model wouldn't fix it either (no climb, #161).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failing_alike: bool,
    /// The files it tried to change outside its `write_scope`, each once, in the order it first tried:
    /// what the order may have needed (#203).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_writes: Vec<String>,
    /// Files of its change that are outside its `write_scope`: a command it ran made or changed them (#298). They're in the
    /// commit, since a check may have passed because of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside_scope: Vec<String>,
    /// Whether the tests notice small mistakes in the code they're for (v1.0): when the order has `covers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covers: Option<crate::mistakes::Covers>,
    /// The scoped plain files the summary names that did not change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summary_unbacked: Vec<String>,
    pub tokens: TokenCount,
    pub model: String,
    /// The role that ran it (`""` in reports from before roles: `grunt`).
    #[serde(default)]
    pub role: String,
    /// US dollars, when the server reported a cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    pub branch: String,
    pub open_questions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Its checks were run again by `ork recheck` (maybe corrected): not the model's own verdict.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rechecked: bool,
    /// The job gave up at a limit with changes, and the checks were run once on what it left
    /// behind: every one passed. `false` in every other case, including a run that failed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checks_pass: bool,
    /// What a verifier made of it (`ork verify`, or a plan's `verify`; v0.6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<crate::verify::Verification>,
    /// A draft job (`ork plan draft`, v0.7): the plan it handed in, and what's wrong with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<crate::draft::Draft>,
    /// A places job (`ork ask`, v0.9): where the answer is in the code, checked against the disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<crate::places::Place>,
    /// A review job (`ork review`, v0.9): what's wrong with the change, checked against the disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<crate::review::Finding>,
    /// A criticism job (v0.9 T06): what's wrong with a plan, checked against its orders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criticism: Vec<crate::critic::DraftFinding>,
    /// What a reviewer made of it (`ork review`, v0.9): its findings, or why it gave no answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::review::Review>,
    /// A proof job (`ork prove`, v0.9 T09): the test that proves one finding, or why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<crate::prove::Proof>,
}

impl Report {
    /// What a review found: this job's own findings when it was the review, else those about it.
    pub fn found(&self) -> &[crate::review::Finding] {
        match &self.review {
            Some(review) if self.findings.is_empty() => &review.findings,
            _ => &self.findings,
        }
    }
}
