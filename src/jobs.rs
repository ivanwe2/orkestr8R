//! Jobs: one per `ork run`, kept as files under `.ork/jobs/<id>/` (no database until a daemon
//! needs one). The worktree is `.ork/worktrees/<id>`, on branch `ork/<id>`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::orders::{JobStatus, Order, Report};

/// How often `ork run` rewrites a job's heartbeat.
pub const BEAT: std::time::Duration = std::time::Duration::from_secs(10);
/// A running job whose heartbeat is older than this is reported as stopped: nine missed beats.
pub const STALE_AFTER_SECONDS: i64 = 90;

/// Characters for job ids: lower case and digits, without the ones that look alike (i l o 0 1).
const ID_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const ID_LENGTH: usize = 4;

/// Whether `id` looks like a job id: 1–32 lower-case letters and digits.
pub fn is_job_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// A new 4-character job id; drawn again while `taken(id)` says it's in use.
pub fn new_job_id(taken: impl Fn(&str) -> bool) -> String {
    loop {
        let id: String = (0..ID_LENGTH)
            .map(|_| ID_ALPHABET[fastrand::usize(..ID_ALPHABET.len())] as char)
            .collect();
        // `head` is a word `--base` takes: never a job id.
        if id != "head" && !taken(&id) {
            return id;
        }
    }
}

/// `.ork/jobs/<id>/state.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobState {
    pub id: String,
    pub status: JobStatus,
    pub goal: String,
    pub base_sha: String,
    pub branch: String,
    /// Relative to the repo root, with `/`: `.ork/worktrees/<id>`.
    pub worktree: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// When the run ended (passed, failed_checks, gave_up or error). `updated_at` moves again on
    /// apply or discard; this doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The role that runs it, and its model and server, as resolved when the job was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// When it left the queue and began to run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    /// What it started from; `None` (jobs from before v0.2) is `Head`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Base>,
    /// The job it builds on, when `base` is `Job`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_job: Option<String>,
    /// Jobs made by one `ork run` with several roles (the same order, the same base) share a
    /// group: the first job's id. Siblings are compared, not combined: one is applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The job this one was started again from, after it failed (the escalation ladder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalated_from: Option<String>,
    /// The job started again from this one, on the next role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalated_to: Option<String>,
    /// Why routing picked its role (v0.4); `None` when the order named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed: Option<String>,
    /// The sandbox its commands ran in (v0.5): `native` or `docker`; `None` without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// The `ORK_CONFIG` its worker started with (v0.9.5), empty without one; `None`: no worker has said yet.
    /// Only ever compared, never loaded: a file in a repo's folder doesn't get to say which config is
    /// trusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ork_config: Option<String>,
    /// The plan it runs an order of (v0.6), and that order's id: it lands with the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_order: Option<String>,
}

/// What a job started from, which decides how it lands (`ork apply`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Base {
    /// A commit: HEAD when it was made. Lands as a commit (merge or squash).
    Head,
    /// A snapshot of the uncommitted working tree. Lands as uncommitted changes (a patch).
    Worktree,
    /// Another job's branch (`--base JOB`): lands once that job has.
    Job,
}

/// The files of one job.
#[derive(Debug, Clone)]
pub struct JobPaths {
    pub dir: PathBuf,
    pub order: PathBuf,
    pub state: PathBuf,
    pub events: PathBuf,
    pub transcript: PathBuf,
    pub report: PathBuf,
    /// The time, rewritten every few seconds while `ork run` runs the job.
    pub heartbeat: PathBuf,
    /// Present when someone asked the job to stop (`ork cancel`); the job watches for it.
    pub cancel: PathBuf,
    /// The links and copies made in its worktree (`worktree.link`), for whoever removes it.
    pub links: PathBuf,
    /// Your `CARGO_TARGET_DIR` when the job started: its build cache is under it (#83).
    pub cache: PathBuf,
    /// The answer to the grunt's question (`ork answer`, v0.6), until the resumed run takes it.
    pub answer: PathBuf,
}

/// The jobs of one repository.
#[derive(Debug, Clone)]
pub struct JobStore {
    root: PathBuf,
}

impl JobStore {
    /// `root` is the repository's top directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn jobs_dir(&self) -> PathBuf {
        self.root.join(".ork").join("jobs")
    }

    pub fn paths(&self, id: &str) -> JobPaths {
        let dir = self.jobs_dir().join(id);
        JobPaths {
            order: dir.join("order.json"),
            state: dir.join("state.json"),
            events: dir.join("events.jsonl"),
            transcript: dir.join("transcript.jsonl"),
            report: dir.join("report.json"),
            heartbeat: dir.join("heartbeat"),
            cancel: dir.join("cancel"),
            links: dir.join("links.json"),
            cache: dir.join("cache"),
            answer: dir.join("answer"),
            dir,
        }
    }

    /// The job's worktree, as a full path.
    pub fn worktree_path(&self, id: &str) -> PathBuf {
        self.root.join(".ork").join("worktrees").join(id)
    }

    /// A new job: picks an id, writes `order.json` and `state.json` (status `queued`: it starts
    /// with [`JobStore::start`]).
    pub fn create(&self, order: &Order, base_sha: &str) -> anyhow::Result<JobState> {
        self.create_on(order, base_sha, Base::Head, None, None)
    }

    /// The same, recording the model and server (`(model, server)`) the order's role resolved to.
    pub fn create_on(
        &self,
        order: &Order,
        base_sha: &str,
        base: Base,
        base_job: Option<&str>,
        model: Option<(&str, &str)>,
    ) -> anyhow::Result<JobState> {
        // Several processes may make jobs at once (background runs): an id is only ours once its
        // directory is, and `create_dir` fails if another process got there first.
        let jobs = self.jobs_dir();
        std::fs::create_dir_all(&jobs).with_context(|| format!("creating {}", jobs.display()))?;
        let id = loop {
            let id = new_job_id(|id| jobs.join(id).exists());
            match std::fs::create_dir(jobs.join(&id)) {
                Ok(()) => break id,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("creating {}", jobs.join(&id).display()));
                }
            }
        };
        let paths = self.paths(&id);
        write_atomic(&paths.order, &serde_json::to_vec_pretty(order)?)?;

        let now = Utc::now();
        let state = JobState {
            status: JobStatus::Queued,
            goal: order.goal.clone(),
            base_sha: base_sha.to_string(),
            branch: format!("ork/{id}"),
            worktree: format!(".ork/worktrees/{id}"),
            created_at: now,
            updated_at: now,
            finished_at: None,
            reason: None,
            role: Some(order.role_name().to_string()),
            model: model.map(|(model, _)| model.to_string()),
            server: model.map(|(_, server)| server.to_string()),
            started_at: None,
            base: Some(base),
            base_job: base_job.map(str::to_string),
            group: None,
            escalated_from: None,
            escalated_to: None,
            routed: None,
            sandbox: None,
            ork_config: None,
            plan: None,
            plan_order: None,
            id,
        };
        write_atomic(&paths.state, &serde_json::to_vec_pretty(&state)?)?;
        self.beat(&state.id)?;
        Ok(state)
    }

    /// The job leaves the queue: `running`, from now.
    pub fn start(&self, id: &str) -> anyhow::Result<JobState> {
        let mut state = self.load_raw(id)?;
        let now = Utc::now();
        state.status = JobStatus::Running;
        state.started_at = Some(now);
        state.updated_at = now;
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)?;
        Ok(state)
    }

    /// Asks the job to stop: it checks every second (see `work::run_job`).
    pub fn request_cancel(&self, id: &str) -> anyhow::Result<()> {
        write_atomic(&self.paths(id).cancel, Utc::now().to_rfc3339().as_bytes())
    }

    pub fn cancel_requested(&self, id: &str) -> bool {
        self.paths(id).cancel.exists()
    }

    pub fn clear_cancel(&self, id: &str) {
        let _ = std::fs::remove_file(self.paths(id).cancel);
    }

    /// Writes the time into the job's heartbeat: `ork run` does it every [`BEAT`] while it runs.
    pub fn beat(&self, id: &str) -> anyhow::Result<()> {
        write_atomic(
            &self.paths(id).heartbeat,
            Utc::now().to_rfc3339().as_bytes(),
        )
    }

    fn last_beat(&self, id: &str) -> Option<DateTime<Utc>> {
        let text = std::fs::read_to_string(self.paths(id).heartbeat).ok()?;
        DateTime::parse_from_rfc3339(text.trim())
            .ok()
            .map(|t| t.with_timezone(&Utc))
    }

    /// A `running` job whose `ork run` stopped (killed, crashed, the machine went down) never says
    /// so itself: it's known by its heartbeat going quiet. Reported as `error`, never written:
    /// if the run is alive after all (a laptop waking up), its own final status still lands.
    fn effective(&self, mut state: JobState, now: DateTime<Utc>) -> JobState {
        if !state.status.is_live() {
            return state;
        }
        let quiet_since = match self.last_beat(&state.id) {
            Some(beat) if now - beat > Duration::seconds(STALE_AFTER_SECONDS) => Some(beat),
            Some(_) => None,
            // No heartbeat: a job from before heartbeats, or a run that died at once.
            None if now - state.created_at > Duration::seconds(STALE_AFTER_SECONDS) => {
                Some(state.created_at)
            }
            None => None,
        };
        if let Some(since) = quiet_since {
            state.status = JobStatus::Error;
            state.reason = Some(format!(
                "ork stopped: the process running this job is gone (no heartbeat since {}); ork discard {} cleans it up",
                since.format("%Y-%m-%d %H:%M:%S UTC"),
                state.id
            ));
        }
        state
    }

    /// The job's state. Checked on the way in, because the id comes from the command line and the
    /// file from disk (a cloned repo could even carry its own `.ork/`): the id must look like an
    /// id (no `../`), and the file must describe that job, its branch `ork/<id>`, its worktree
    /// `.ork/worktrees/<id>` and a hex base sha (no `--option` slipped in for git).
    pub fn load(&self, id: &str) -> anyhow::Result<JobState> {
        Ok(self.effective(self.load_raw(id)?, Utc::now()))
    }

    /// The state as the file says: a stopped run still `running`.
    pub fn load_raw(&self, id: &str) -> anyhow::Result<JobState> {
        if !is_job_id(id) {
            bail!("{id:?} is not a job id (ork jobs lists them)");
        }
        let paths = self.paths(id);
        let path = paths.state;
        if !paths.dir.exists() {
            bail!("no job {id} (ork jobs lists them)");
        }
        // #111: `write_atomic` replaces `state.json` with a rename, and on Docker Desktop's mounts of
        // a Windows folder that rename leaves a moment with no file, or one a reader catches
        // half-written. A reader in that window must not be told `no job <id>`, so the read is tried
        // a few times before it gives up.
        let mut last = read_state(&path);
        for _ in 1..10 {
            if last.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            last = read_state(&path);
        }
        let state = match last {
            Ok(state) => state,
            Err(StateRead::Missing) => bail!("no job {id} (ork jobs lists them)"),
            Err(StateRead::Unreadable(error)) => {
                return Err(
                    anyhow::Error::new(error).context(format!("reading {}", path.display()))
                );
            }
            Err(StateRead::Damaged(error)) => {
                return Err(
                    anyhow::Error::new(error).context(format!("{} is damaged", path.display()))
                );
            }
        };
        let consistent = state.id == id
            && state.branch == format!("ork/{id}")
            && state.worktree == format!(".ork/worktrees/{id}")
            && (1..=64).contains(&state.base_sha.len())
            && state.base_sha.chars().all(|c| c.is_ascii_hexdigit());
        if !consistent {
            bail!(
                "{} is damaged: it doesn't describe job {id}",
                path.display()
            );
        }
        Ok(state)
    }

    pub fn load_order(&self, id: &str) -> anyhow::Result<Order> {
        let path = self.paths(id).order;
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(serde_json::from_str(&text)?)
    }

    /// The job's stored order, as it will run next: `ork answer --scope` widens it before the
    /// worker starts again.
    pub fn save_order(&self, id: &str, order: &Order) -> anyhow::Result<()> {
        write_atomic(&self.paths(id).order, &serde_json::to_vec_pretty(order)?)
    }

    /// Every job, newest first. Directories without a readable `state.json` are skipped.
    pub fn list(&self) -> anyhow::Result<Vec<JobState>> {
        let Ok(entries) = std::fs::read_dir(self.jobs_dir()) else {
            return Ok(Vec::new());
        };
        let mut jobs: Vec<JobState> = entries
            .flatten()
            .filter_map(|entry| self.load(&entry.file_name().to_string_lossy()).ok())
            .collect();
        jobs.sort_by_key(|job| std::cmp::Reverse(job.created_at));
        Ok(jobs)
    }

    /// The last rung of `id`'s escalation ladder (`id` itself when it never climbed), and the jobs
    /// it climbed through after `id`, in order.
    pub fn last_rung(&self, id: &str) -> anyhow::Result<(String, Vec<String>)> {
        let mut climbed: Vec<String> = Vec::new();
        let mut current = id.to_string();
        while let Some(next) = self.load_raw(&current)?.escalated_to {
            // Each link points at a newer job, but a hand-edited file could loop.
            if next == id || climbed.contains(&next) || climbed.len() >= 100 {
                break;
            }
            climbed.push(next.clone());
            current = next;
        }
        Ok((current, climbed))
    }

    /// The job `id` was started as: the first rung of its escalation ladder (`id` itself when it
    /// isn't a rung of one).
    pub fn first_rung(&self, id: &str) -> anyhow::Result<String> {
        let mut current = id.to_string();
        for _ in 0..100 {
            match self.load_raw(&current)?.escalated_from {
                Some(from) => current = from,
                None => break,
            }
        }
        Ok(current)
    }

    /// `id` and every job it climbed through, first to last: each rung of its escalation ladder. Empty
    /// when there's no such job, or `id` isn't a job's id at all (it becomes part of a path).
    pub fn ladder(&self, id: &str) -> Vec<String> {
        match self.last_rung(id) {
            Ok((_, climbed)) => std::iter::once(id.to_string()).chain(climbed).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Puts the job in `group` (see [`JobState::group`]).
    pub fn set_group(&self, id: &str, group: &str) -> anyhow::Result<JobState> {
        let mut state = self.load_raw(id)?;
        state.group = Some(group.to_string());
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)?;
        Ok(state)
    }

    /// Points the job's base at `sha` (after `ork refresh` merged newer work into its branch), so
    /// `ork diff` shows only the job's own changes on top of what it was merged with.
    /// Records why routing picked the job's role.
    pub fn set_sandbox(&self, id: &str, mode: &str) -> anyhow::Result<()> {
        let mut state = self.load_raw(id)?;
        state.sandbox = Some(mode.to_string());
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)
    }

    /// Marks the job as a plan's order (v0.6): it lands with the plan.
    pub fn set_plan(&self, id: &str, plan: &str, order: &str) -> anyhow::Result<()> {
        let mut state = self.load_raw(id)?;
        state.plan = Some(plan.to_string());
        state.plan_order = Some(order.to_string());
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)
    }

    pub fn set_routed(&self, id: &str, reason: &str) -> anyhow::Result<()> {
        let mut state = self.load_raw(id)?;
        state.routed = Some(reason.to_string());
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)
    }

    pub fn set_ork_config(&self, id: &str, path: &str) -> anyhow::Result<()> {
        let mut state = self.load_raw(id)?;
        state.ork_config = Some(path.to_string());
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)
    }

    pub fn set_base_sha(&self, id: &str, sha: &str) -> anyhow::Result<JobState> {
        let mut state = self.load_raw(id)?;
        state.base_sha = sha.to_string();
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)?;
        Ok(state)
    }

    /// Links two jobs on the escalation ladder: `from`'s `escalated_to` becomes `to`, and `to`'s
    /// `escalated_from` becomes `from` (see [`JobState::escalated_from`]).
    pub fn link_escalation(&self, from: &str, to: &str) -> anyhow::Result<()> {
        let mut old = self.load_raw(from)?;
        old.escalated_to = Some(to.to_string());
        write_atomic(&self.paths(from).state, &serde_json::to_vec_pretty(&old)?)?;
        let mut new = self.load_raw(to)?;
        new.escalated_from = Some(from.to_string());
        write_atomic(&self.paths(to).state, &serde_json::to_vec_pretty(&new)?)?;
        Ok(())
    }

    /// Takes the link back: `from`'s `escalated_to` and `to`'s `escalated_from` are cleared.
    pub fn unlink_escalation(&self, from: &str, to: &str) -> anyhow::Result<()> {
        let mut old = self.load_raw(from)?;
        old.escalated_to = None;
        write_atomic(&self.paths(from).state, &serde_json::to_vec_pretty(&old)?)?;
        let mut new = self.load_raw(to)?;
        new.escalated_from = None;
        write_atomic(&self.paths(to).state, &serde_json::to_vec_pretty(&new)?)?;
        Ok(())
    }

    /// Writes the job's role, model and server, and its order's role.
    pub fn reassign(
        &self,
        id: &str,
        role: &str,
        model: &str,
        server: &str,
    ) -> anyhow::Result<JobState> {
        let mut state = self.load_raw(id)?;
        state.role = Some(role.to_string());
        state.model = Some(model.to_string());
        state.server = Some(server.to_string());
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)?;
        let mut order = self.load_order(id)?;
        order.role = Some(role.to_string());
        self.save_order(id, &order)?;
        Ok(state)
    }

    pub fn set_status(
        &self,
        id: &str,
        status: JobStatus,
        reason: Option<String>,
    ) -> anyhow::Result<JobState> {
        // The file's own state: a live run that looked stopped still gets to finish.
        let mut state = self.load_raw(id)?;
        let now = Utc::now();
        let finishes = matches!(
            status,
            JobStatus::Passed | JobStatus::FailedChecks | JobStatus::GaveUp | JobStatus::Error
        );
        if finishes && state.finished_at.is_none() {
            state.finished_at = Some(now);
        }
        state.status = status;
        state.reason = reason;
        state.updated_at = now;
        write_atomic(&self.paths(id).state, &serde_json::to_vec_pretty(&state)?)?;
        Ok(state)
    }

    pub fn write_report(&self, id: &str, report: &Report) -> anyhow::Result<()> {
        write_atomic(&self.paths(id).report, &serde_json::to_vec_pretty(report)?)
    }

    pub fn load_report(&self, id: &str) -> anyhow::Result<Option<Report>> {
        let path = self.paths(id).report;
        if !path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(Some(serde_json::from_str(&text)?))
    }

    /// `.ork/asks.jsonl`: one line per `ork ask`, for the token totals of `ork stats`.
    pub fn asks_path(&self) -> PathBuf {
        self.root.join(".ork").join("asks.jsonl")
    }

    /// Adds an `ork ask` to `.ork/asks.jsonl`: an append, so two asks at once keep both lines.
    pub fn record_ask(&self, ask: &AskRecord) -> anyhow::Result<()> {
        let path = self.asks_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let mut line = serde_json::to_string(ask)?;
        line.push('\n');
        use std::io::{Read, Seek, SeekFrom, Write};
        let mut append = || -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .read(true)
                .append(true)
                .open(&path)?;
            // A line cut short (a crash mid-write) stays alone on its line, not glued to this one.
            if file.metadata()?.len() > 0 {
                let mut last = [0u8; 1];
                file.seek(SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
                if last[0] != b'\n' {
                    line.insert(0, '\n');
                }
            }
            file.write_all(line.as_bytes())
        };
        append().with_context(|| format!("writing {}", path.display()))
    }

    /// The asks `.ork/asks.jsonl` has kept; none without the file. A line that doesn't parse (cut
    /// short by a crash) is skipped.
    pub fn asks(&self) -> Vec<AskRecord> {
        std::fs::read_to_string(self.asks_path())
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
}

/// One `ork ask`, as `.ork/asks.jsonl` keeps it: who answered and the tokens it took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AskRecord {
    pub at: DateTime<Utc>,
    pub role: String,
    pub model: String,
    pub server: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
    /// In US dollars, when the server reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

/// The repos that have run a job on this machine, one per line in `state_dir/repos.txt`: what
/// `ork stats --all` reads.
pub fn remember_repo(state_dir: &Path, root: &Path) -> anyhow::Result<()> {
    let line = root.display().to_string();
    let path = state_dir.join("repos.txt");
    std::fs::create_dir_all(state_dir)
        .with_context(|| format!("creating {}", state_dir.display()))?;
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if existing.lines().any(|l| l == line) {
        return Ok(());
    }
    // An append, not a rewrite: two repos starting jobs at once can't lose each other's line (at
    // worst both add theirs, and `ork stats --all` skips repeats).
    let mut text = String::new();
    if !existing.is_empty() && !existing.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&line);
    text.push('\n');
    use std::io::Write;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .with_context(|| format!("writing {}", path.display()))
}

/// The repos in `state_dir/repos.txt`, one per line (empty lines skipped); empty when the file is
/// missing.
pub fn known_repos(state_dir: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(state_dir.join("repos.txt")) else {
        return Vec::new();
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Renames `new` over `path`. Windows refuses that while anyone has the old file open, if only to read it: another `ork`,
/// a virus scanner. That's over in a moment, so it's tried again for two seconds: a job was lost for one bad moment, with
/// eleven others reading its state.
pub(crate) fn replace(new: &Path, path: &Path) -> std::io::Result<()> {
    let refused = |done: &std::io::Result<()>| {
        let refused = |err: &std::io::Error| err.kind() == std::io::ErrorKind::PermissionDenied;
        cfg!(windows) && done.as_ref().is_err_and(refused)
    };
    let mut done = std::fs::rename(new, path);
    for _ in 0..100 {
        if !refused(&done) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        done = std::fs::rename(new, path);
    }
    done
}

/// Writes the whole file or nothing: into `<file>.tmp`, then a rename over the old one (atomic on
/// one filesystem). A crash mid-write leaves the old file whole and a stray `.tmp` behind.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    replace(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// Why reading a `state.json` didn't give a state.
enum StateRead {
    /// No such file: either the job is unknown or [`write_atomic`] is mid-rename.
    Missing,
    /// The file is there but couldn't be read.
    Unreadable(std::io::Error),
    /// The file is there and readable, but not a `JobState`.
    Damaged(serde_json::Error),
}

/// Reads and parses `path` as a [`JobState`], telling apart a missing file from an unreadable one and
/// a damaged one.
///
/// The caller retries it (#111): [`write_atomic`] replaces the file with a rename, and on Docker
/// Desktop's mounts of a Windows folder that rename leaves a moment with no file at all, or one a
/// reader catches half-written. A reader in that window would otherwise be told the job is gone.
fn read_state(path: &Path) -> Result<JobState, StateRead> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(StateRead::Missing);
        }
        Err(error) => return Err(StateRead::Unreadable(error)),
    };
    serde_json::from_slice(&bytes).map_err(StateRead::Damaged)
}

/// Takes `file`'s lock, waiting up to half a second for it. On Unix a lock lasts while any process
/// has the file open, and a process forked at that moment by another thread (before its `exec`
/// closes the file) has it for an instant after its owner let go: without the wait, a lock just
/// released can read as held.
pub(crate) fn lock_briefly(file: &std::fs::File) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    loop {
        if file.try_lock().is_ok() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
