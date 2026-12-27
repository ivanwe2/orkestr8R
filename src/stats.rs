//! Numbers from a job's events: tokens and time per model, the turn-by-turn track, how the
//! context grew. `ork tui` shows them, and the web UI (#31) will. Pure: it reads lines of
//! `events.jsonl`, nothing else.

use std::collections::BTreeMap;
use std::net::IpAddr;

use chrono::{DateTime, Utc};

use serde::Serialize;

use crate::events::{EventLine, OrkEvent};
use crate::jobs::{AskRecord, JobState};
use crate::orders::{JobStatus, Order, OrderMode, Report};
use crate::tools::Tool;

/// A cost in US dollars: $1.23, and four decimals under a cent ($0.0033), where a cheap cloud
/// model's jobs often are. Two decimals would show them all as $0.00.
pub fn money(dollars: f64) -> String {
    if dollars < 0.01 {
        format!("${dollars:.4}")
    } else {
        format!("${dollars:.2}")
    }
}

/// Where a server runs: on your own machines, or a provider's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Local,
    Cloud,
}

impl Place {
    /// From a server's url. Loopback, private and link-local addresses, Tailscale's `100.64/10`,
    /// and names like `box`, `box.local`, `box.lan` or `box.tail1234.ts.net` are local; anything
    /// else is a provider's. `None` for a url that doesn't parse.
    pub fn of_url(url: &str) -> Option<Place> {
        let url = reqwest::Url::parse(url).ok()?;
        let host = url.host_str()?;
        Some(if is_local_host(host) {
            Place::Local
        } else {
            Place::Cloud
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Place::Local => "local",
            Place::Cloud => "cloud",
        }
    }
}

fn is_local_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(ip) => {
                let [a, b, ..] = ip.octets();
                ip.is_loopback()
                    || ip.is_private()
                    || ip.is_link_local()
                    || ip.is_unspecified()
                    || (a == 100 && (64..128).contains(&b))
            }
            IpAddr::V6(ip) => {
                let first = ip.segments()[0];
                ip.is_loopback()
                    || ip.is_unspecified()
                    || (first & 0xfe00) == 0xfc00 // unique local, fc00::/7
                    || (first & 0xffc0) == 0xfe80 // link-local, fe80::/10
            }
        };
    }
    let host = host.to_ascii_lowercase();
    const LOCAL_SUFFIXES: [&str; 7] = [
        ".localhost",
        ".local",
        ".lan",
        ".home",
        ".internal",
        ".home.arpa",
        ".ts.net",
    ];
    host == "localhost" || !host.contains('.') || LOCAL_SUFFIXES.iter().any(|s| host.ends_with(s))
}

/// What one model did: the sum of its requests.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelStats {
    pub calls: u32,
    pub tokens_in: u64,
    pub tokens_out: u64,
    /// Wall time of the requests, prompt processing included.
    pub seconds: f64,
    /// Time spent writing the output: each request's output tokens over the server's own speed
    /// figure where it gave one (llama.cpp does), else its wall time.
    pub generating_seconds: f64,
    /// The sum over the requests that reported a cost; `None` when none did (local servers).
    pub cost: Option<f64>,
}

impl ModelStats {
    fn add_call(
        &mut self,
        tokens_in: u64,
        tokens_out: u64,
        seconds: f64,
        tokens_per_second: Option<f64>,
        cost: Option<f64>,
    ) {
        self.calls += 1;
        self.tokens_in += tokens_in;
        self.tokens_out += tokens_out;
        self.seconds += seconds;
        self.generating_seconds += match tokens_per_second {
            Some(tps) if tps > 0.0 => tokens_out as f64 / tps,
            _ => seconds,
        };
        if let Some(cost) = cost {
            *self.cost.get_or_insert(0.0) += cost;
        }
    }

    /// Adds another's numbers to these.
    pub fn merge(&mut self, other: &ModelStats) {
        self.calls += other.calls;
        self.tokens_in += other.tokens_in;
        self.tokens_out += other.tokens_out;
        self.seconds += other.seconds;
        self.generating_seconds += other.generating_seconds;
        if let Some(cost) = other.cost {
            *self.cost.get_or_insert(0.0) += cost;
        }
    }

    /// Output tokens per second of writing them, over all the requests: long replies count for
    /// more than short ones.
    pub fn tokens_per_second(&self) -> Option<f64> {
        (self.tokens_out > 0 && self.generating_seconds > 0.0)
            .then(|| self.tokens_out as f64 / self.generating_seconds)
    }
}

/// A model on a server: the ledger's key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelKey {
    pub model: String,
    pub server: String,
}

/// One step of a job, in order: the track the TUI draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// A model turn: how many tools it called, and how many of them failed. No tools at all is a
    /// text-only reply (the grunt got nudged).
    Turn { turn: u32, tools: u32, failed: u32 },
    /// The grunt called `finish`.
    Finish,
    /// A check command ran.
    Check { passed: bool },
    /// A repair turn started.
    Repair,
}

/// The latest model request: what the live speed meter shows.
#[derive(Debug, Clone, PartialEq)]
pub struct LastCall {
    pub model: String,
    pub server: String,
    pub tokens_in: u64,
    pub tokens_per_second: Option<f64>,
    pub ts: Option<DateTime<Utc>>,
}

/// Everything one job's events add up to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JobStats {
    /// The last turn seen.
    pub turns: u32,
    pub tools: u32,
    pub tool_errors: u32,
    pub tool_seconds: f64,
    pub checks_passed: u32,
    pub checks_failed: u32,
    pub check_seconds: f64,
    pub repairs: u32,
    pub warnings: u32,
    /// All the requests together.
    pub total: ModelStats,
    /// Per model and server.
    pub models: BTreeMap<ModelKey, ModelStats>,
    pub track: Vec<Mark>,
    /// The prompt size of each request: how the context grew (and shrank when stubbed).
    pub context: Vec<u64>,
    pub last_call: Option<LastCall>,
    /// The `result` status, once the job wrote one.
    pub result: Option<String>,
    /// The times of the first and the last event that had one.
    pub first_ts: Option<DateTime<Utc>>,
    pub last_ts: Option<DateTime<Utc>>,
    /// The files `read_file` read, each once, in the order first read.
    pub files_read: Vec<String>,
    /// The files that the model's tools changed or deleted, each once, in the order first changed.
    pub files_changed: Vec<String>,
    /// Waiting for a slot on a full server: its last `queued` event, until a `slot` or a request.
    pub waiting: Option<Waiting>,
}

/// A job waiting its turn on a server (`queued`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub server: String,
    /// The jobs before it.
    pub ahead: u32,
    /// The server's limit.
    pub max: u32,
}

impl JobStats {
    /// The stats of a whole `events.jsonl`. Lines that don't parse (a log cut mid-line) are
    /// skipped.
    pub fn from_log(text: &str) -> JobStats {
        let mut stats = JobStats::default();
        for line in text.lines().filter_map(EventLine::parse) {
            stats.push(&line);
        }
        stats
    }

    /// Adds one event.
    pub fn push(&mut self, line: &EventLine) {
        if let Some(ts) = line.ts {
            self.first_ts.get_or_insert(ts);
            self.last_ts = Some(ts);
        }
        match &line.event {
            OrkEvent::Call {
                turn,
                model,
                server,
                tokens_in,
                tokens_out,
                seconds,
                tokens_per_second,
                cost,
            } => {
                // A request: whatever it waited for, it has.
                self.waiting = None;
                self.turns = self.turns.max(*turn);
                let key = ModelKey {
                    model: model.clone(),
                    server: server.clone(),
                };
                for stats in [&mut self.total, self.models.entry(key).or_default()] {
                    stats.add_call(*tokens_in, *tokens_out, *seconds, *tokens_per_second, *cost);
                }
                self.track.push(Mark::Turn {
                    turn: *turn,
                    tools: 0,
                    failed: 0,
                });
                self.context.push(*tokens_in);
                self.last_call = Some(LastCall {
                    model: model.clone(),
                    server: server.clone(),
                    tokens_in: *tokens_in,
                    tokens_per_second: *tokens_per_second,
                    ts: line.ts,
                });
            }
            OrkEvent::Tool {
                ok, ms, name, args, ..
            } => {
                self.tools += 1;
                if *ok
                    && name == "read_file"
                    && let Some(path) = args.as_ref().and_then(|a| a["path"].as_str())
                    && !self.files_read.iter().any(|p| p == path)
                {
                    self.files_read.push(path.to_string());
                }
                if *ok
                    && Tool::from_name(name).is_some_and(Tool::changes_a_file)
                    && let Some(path) = args.as_ref().and_then(|a| a["path"].as_str())
                    && !self.files_changed.iter().any(|p| p == path)
                {
                    self.files_changed.push(path.to_string());
                }
                self.tool_seconds += *ms as f64 / 1000.0;
                if !ok {
                    self.tool_errors += 1;
                }
                if let Some(Mark::Turn { tools, failed, .. }) = self.track.last_mut() {
                    *tools += 1;
                    if !ok {
                        *failed += 1;
                    }
                }
            }
            OrkEvent::Finish { .. } => {
                // `finish` is a tool call too, though it comes as its own event.
                if let Some(Mark::Turn { tools, .. }) = self.track.last_mut() {
                    *tools += 1;
                }
                self.track.push(Mark::Finish);
            }
            OrkEvent::Check { exit, seconds, .. } => {
                let passed = *exit == 0;
                if passed {
                    self.checks_passed += 1;
                } else {
                    self.checks_failed += 1;
                }
                self.check_seconds += seconds;
                self.track.push(Mark::Check { passed });
            }
            OrkEvent::Repair { .. } => {
                self.repairs += 1;
                self.track.push(Mark::Repair);
            }
            OrkEvent::Warning { .. } => self.warnings += 1,
            OrkEvent::Result { status, .. } => self.result = Some(status.clone()),
            OrkEvent::Queued { server, ahead, max } => {
                self.waiting = Some(Waiting {
                    server: server.clone(),
                    ahead: *ahead,
                    max: *max,
                });
            }
            OrkEvent::Slot { .. } => self.waiting = None,
            OrkEvent::Start { .. }
            | OrkEvent::Setup { .. }
            | OrkEvent::Sandbox { .. }
            | OrkEvent::Warm { .. }
            | OrkEvent::Escalated { .. }
            | OrkEvent::Drained { .. }
            | OrkEvent::Moved { .. }
            | OrkEvent::Routed { .. }
            // A plan's own events, never in a job's log.
            | OrkEvent::Asked { .. }
            | OrkEvent::Draft { .. }
            | OrkEvent::DraftCheck { .. }
            | OrkEvent::Verify { .. }
            | OrkEvent::Review { .. }
            | OrkEvent::Proof { .. }
            | OrkEvent::Plan { .. }
            | OrkEvent::Order { .. }
            | OrkEvent::Merge { .. }
            | OrkEvent::Notify { .. } => {}
        }
    }

    /// The seconds the job was busy: model, tool and check time added up. For jobs from before
    /// events had times, it's the only measure of how long they took.
    pub fn busy_seconds(&self) -> f64 {
        self.total.seconds + self.tool_seconds + self.check_seconds
    }
}

/// The ledger of many jobs: every model's numbers, added up.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ledger {
    pub models: BTreeMap<ModelKey, ModelStats>,
}

impl Ledger {
    pub fn add(&mut self, job: &JobStats) {
        for (key, stats) in &job.models {
            self.models.entry(key.clone()).or_default().merge(stats);
        }
    }

    pub fn total(&self) -> ModelStats {
        let mut total = ModelStats::default();
        for stats in self.models.values() {
            total.merge(stats);
        }
        total
    }
}

/// One job as the scoreboard sees it.
pub struct JobRecord {
    pub state: JobState,
    pub order: Option<Order>,
    pub report: Option<Report>,
}

/// What delegating saved the chief, over the applied jobs: the tokens of work they did, against
/// the chief's own tokens on them (the orders it wrote, the reports it read), and in dollars when
/// the config gives the chief's prices. An estimate: the chief might have needed more or fewer
/// tokens itself (it may have read more, or done less), and the tokens-from-bytes is rough.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct Saved {
    /// The applied jobs with a report.
    pub jobs: u32,
    /// Their work: the reports' input tokens added up.
    pub tokens_in: u64,
    /// Their work: the reports' output tokens added up.
    pub tokens_out: u64,
    /// The chief's tokens on them: the orders and the reports, in bytes over 4.
    pub chief_tokens: u64,
    /// The work at the chief's prices minus its orders and reports (all at the input price);
    /// `None` without the chief's prices.
    pub dollars: Option<f64>,
}

/// What delegating saved the chief, over the applied jobs with a report: a job that was redone
/// saved nothing, so it doesn't count.
/// The chief's tokens on one job: the order it wrote and the report it read, in bytes over 4 (a
/// rough tokens-from-bytes; an order missing counts 0).
pub fn chief_tokens(order: Option<&Order>, report: &Report) -> u64 {
    let bytes = |text: Option<String>| text.map_or(0, |text| text.len() as u64);
    (bytes(order.and_then(|order| serde_json::to_string(order).ok()))
        + bytes(serde_json::to_string(report).ok()))
        / 4
}

pub fn saved(jobs: &[JobRecord], chief: Option<&crate::config::ChiefConfig>) -> Saved {
    let mut out = Saved::default();
    for job in jobs {
        let report = match (&job.state.status, &job.report) {
            (JobStatus::Applied, Some(report)) => report,
            _ => continue,
        };
        out.jobs += 1;
        out.tokens_in += report.tokens.input;
        out.tokens_out += report.tokens.output;
        out.chief_tokens += chief_tokens(job.order.as_ref(), report);
    }
    if let Some(chief) = chief {
        out.dollars = Some(
            (out.tokens_in as f64 * chief.price_in + out.tokens_out as f64 * chief.price_out
                - out.chief_tokens as f64 * chief.price_in)
                / 1e6,
        );
    }
    out
}

/// What the scoreboard groups jobs by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    Model,
    Role,
}

/// One row of the scoreboard: one key (a model on a server, or a role), one kind of order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScoreRow {
    /// `"model @ server"` (`GroupBy::Model`) or the role name.
    pub key: String,
    /// `None` = the row for all kinds of this key.
    pub kind: Option<String>,
    /// The finished jobs: passed, failed checks or gave up.
    pub n: u32,
    /// Passed on the first try, over `n`; `0.0..=1.0`.
    pub first_try: Option<f64>,
    /// Passed, over `n`.
    pub passed: Option<f64>,
    /// Applied, over applied + discarded (write orders only).
    pub applied: Option<f64>,
    /// Mean wall time of the jobs in `n` that recorded one (reports from before v0.1.1 have none), in
    /// minutes.
    pub avg_minutes: Option<f64>,
    /// Mean time the checks of those jobs took (the sum of their `seconds`), in minutes: the rest
    /// of `avg_minutes` is the model's.
    pub avg_check_minutes: Option<f64>,
    /// Mean tokens in + out of the jobs in `n`.
    pub avg_tokens: Option<f64>,
    /// The sum of the costs the servers reported; `None` when none did.
    pub cost: Option<f64>,
    /// The jobs that ended in an error.
    pub errors: u32,
    /// `n < 10`: the numbers are too few to trust.
    pub few: bool,
}

/// The finished jobs, added up per model (or per role) and per kind of order.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Scoreboard {
    pub rows: Vec<ScoreRow>,
}

impl Scoreboard {
    /// The rows of `jobs`, grouped by `by`, keeping only the kind `kind` when it's `Some`.
    /// For each key, the row for all kinds comes first, then one row per kind, by name.
    pub fn from_jobs(jobs: &[JobRecord], by: GroupBy, kind: Option<&str>) -> Self {
        // key → kind (None = all kinds) → the jobs that count.
        let mut groups: BTreeMap<String, BTreeMap<Option<String>, Vec<&JobRecord>>> =
            BTreeMap::new();
        // Comparisons (`ork run` with several roles) that one sibling won: the others were
        // discarded because only one can land, not because they were wrong, so they're left out of
        // `applied`. (Group ids are job ids, unique per repo; with `--all`, two repos' groups
        // could share one, rarely.)
        let won: std::collections::BTreeSet<&str> = jobs
            .iter()
            .filter(|job| job.state.status == JobStatus::Applied)
            .filter_map(|job| job.state.group.as_deref())
            .collect();
        for job in jobs {
            // Moved to another model by someone: neither passed nor failed. (Its tokens still count.)
            if crate::escalation::was_moved(&job.state) {
                continue;
            }
            let job_kind = job_kind(job);
            if let Some(kind) = kind
                && job_kind != kind
            {
                continue;
            }
            let key = group_key(job, by);
            let kinds = groups.entry(key).or_default();
            kinds.entry(None).or_default().push(job);
            kinds
                .entry(Some(job_kind.to_string()))
                .or_default()
                .push(job);
        }

        let mut rows = Vec::new();
        for (key, kinds) in groups {
            for (row_kind, group) in kinds {
                if group.is_empty() {
                    continue;
                }
                rows.push(score_row(&key, row_kind, &group, &won));
            }
        }
        Scoreboard { rows }
    }
}

/// The tokens one model (or role) has read and written.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TokenRow {
    /// `"model @ server"` (`GroupBy::Model`) or the role name; `"all"` for the total, `"local"`
    /// and `"cloud"` for the totals by place.
    pub key: String,
    /// The server the row's jobs and asks ran on; `None` when they ran on more than one, or none
    /// said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// `local` or `cloud`, from the server's url (set by [`TokenTotals::place`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<&'static str>,
    /// The jobs that got a report.
    pub jobs: u32,
    /// The `ork ask`s it answered.
    pub asks: u32,
    /// Input tokens, over the jobs' reports and the asks.
    pub input: u64,
    /// Output tokens, the same way.
    pub output: u64,
    /// The sum of the costs the servers reported; `None` when none did.
    pub cost: Option<f64>,
}

impl TokenRow {
    fn named(key: &str) -> Self {
        TokenRow {
            key: key.to_string(),
            ..Default::default()
        }
    }

    /// One job's or one ask's tokens, on `server`.
    fn add(&mut self, server: Option<&str>, input: u64, output: u64, cost: Option<f64>) {
        let first = self.jobs + self.asks == 0;
        if first {
            self.server = server.map(str::to_string);
        } else if self.server.as_deref() != server {
            self.server = None;
        }
        self.input += input;
        self.output += output;
        if let Some(c) = cost {
            *self.cost.get_or_insert(0.0) += c;
        }
    }

    fn merge(&mut self, other: &TokenRow) {
        self.jobs += other.jobs;
        self.asks += other.asks;
        self.input += other.input;
        self.output += other.output;
        if let Some(c) = other.cost {
            *self.cost.get_or_insert(0.0) += c;
        }
    }
}

/// The tokens each model (or role) has used, over every job that got a report, whatever its
/// status: errors and rechecked reports too, since their tokens were spent all the same (as with
/// the cost on the scoreboard). `ork ask`s too, with [`TokenTotals::with_asks`].
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TokenTotals {
    /// One row per key, in key order.
    pub rows: Vec<TokenRow>,
    /// All the rows added up, with the key `"all"`.
    pub total: TokenRow,
    /// The rows added up by where they ran, `"local"` then `"cloud"`, once
    /// [`TokenTotals::place`] has said; a row whose place isn't known is in neither.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<TokenRow>,
}

impl TokenTotals {
    /// The totals of `jobs`, grouped by `by`, keeping only the kind `kind` when it's `Some`.
    pub fn from_jobs(jobs: &[JobRecord], by: GroupBy, kind: Option<&str>) -> Self {
        let mut groups: BTreeMap<String, TokenRow> = BTreeMap::new();
        for job in jobs {
            let Some(report) = &job.report else { continue };
            if let Some(kind) = kind
                && job_kind(job) != kind
            {
                continue;
            }
            let key = group_key(job, by);
            let row = groups
                .entry(key.clone())
                .or_insert_with(|| TokenRow::named(&key));
            row.add(
                job.state.server.as_deref(),
                report.tokens.input,
                report.tokens.output,
                report.cost,
            );
            row.jobs += 1;
        }
        Self::from_groups(groups)
    }

    /// Adds the `ork ask`s, under the same keys: `"model @ server"` or the role.
    pub fn with_asks(self, asks: &[AskRecord], by: GroupBy) -> Self {
        let mut groups: BTreeMap<String, TokenRow> = self
            .rows
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        for ask in asks {
            let key = match by {
                GroupBy::Model => format!("{} @ {}", ask.model, ask.server),
                GroupBy::Role => ask.role.clone(),
            };
            let row = groups
                .entry(key.clone())
                .or_insert_with(|| TokenRow::named(&key));
            row.add(Some(&ask.server), ask.tokens_in, ask.tokens_out, ask.cost);
            row.asks += 1;
        }
        Self::from_groups(groups)
    }

    /// Says where each row ran, from its server (`place_of` a server's name), and adds the rows
    /// up by place.
    pub fn place(&mut self, place_of: impl Fn(&str) -> Option<Place>) {
        let mut local = TokenRow::named(Place::Local.as_str());
        let mut cloud = TokenRow::named(Place::Cloud.as_str());
        for row in &mut self.rows {
            let place = row.server.as_deref().and_then(&place_of);
            match place {
                Some(Place::Local) => local.merge(row),
                Some(Place::Cloud) => cloud.merge(row),
                None => {}
            }
            row.place = place.map(Place::as_str);
        }
        self.places = [local, cloud]
            .into_iter()
            .filter(|row| row.jobs + row.asks > 0)
            .collect();
    }

    fn from_groups(groups: BTreeMap<String, TokenRow>) -> Self {
        let mut total = TokenRow::named("all");
        let rows: Vec<TokenRow> = groups.into_values().collect();
        for row in &rows {
            total.merge(row);
        }
        TokenTotals {
            rows,
            total,
            places: Vec::new(),
        }
    }
}

/// The key a job is grouped under.
fn group_key(job: &JobRecord, by: GroupBy) -> String {
    match by {
        GroupBy::Model => {
            // Jobs from before v0.2 have no model in their state: their report has it (and a job
            // that never got a report, nothing).
            let (model, server) = match (&job.state.model, &job.state.server) {
                (Some(model), Some(server)) => (model.clone(), server.clone()),
                _ => (
                    job.report
                        .as_ref()
                        .map_or("?".to_string(), |r| r.model.clone()),
                    "?".to_string(),
                ),
            };
            format!("{model} @ {server}")
        }
        GroupBy::Role => {
            if let Some(role) = &job.state.role
                && !role.is_empty()
            {
                return role.clone();
            }
            if let Some(report) = &job.report
                && !report.role.is_empty()
            {
                return report.role.clone();
            }
            "grunt".to_string()
        }
    }
}

/// The kind of order a job is: the order's, else `investigate` for a read-only order, else `other`.
fn job_kind(job: &JobRecord) -> &str {
    if let Some(order) = &job.order {
        if let Some(kind) = &order.kind {
            return kind;
        }
        if order.mode == OrderMode::Readonly {
            return "investigate";
        }
    }
    "other"
}

/// The row for one group of jobs.
fn score_row(
    key: &str,
    kind: Option<String>,
    group: &[&JobRecord],
    won: &std::collections::BTreeSet<&str>,
) -> ScoreRow {
    let mut n = 0u32;
    let mut first_try = 0u32;
    let mut passed = 0u32;
    let mut applied = 0u32;
    let mut discarded = 0u32;
    let mut minutes = 0.0;
    let mut check_minutes = 0.0;
    let mut timed = 0u32;
    let mut tokens = 0u64;
    let mut cost = None;
    let mut errors = 0u32;

    for job in group {
        let state = &job.state;
        let report = job.report.as_ref();
        // Money spent counts whatever came of the job, errors too.
        if let Some(c) = report.and_then(|r| r.cost) {
            *cost.get_or_insert(0.0) += c;
        }
        if state.status == JobStatus::Error || report.is_some_and(|r| r.status == JobStatus::Error)
        {
            errors += 1;
            continue;
        }
        let Some(report) = report.filter(|r| {
            matches!(
                r.status,
                JobStatus::Passed | JobStatus::FailedChecks | JobStatus::GaveUp
            )
        }) else {
            continue;
        };
        // A rechecked report is the chief's verdict, not the model's first try: its cost and its
        // landing still count, but not its pass, its time or its tokens.
        if !report.rechecked {
            n += 1;
            if report.status == JobStatus::Passed {
                passed += 1;
                if report.repairs_used == 0 {
                    first_try += 1;
                }
            }
            // Old reports have no duration (0): left out, not counted as instant.
            if report.duration_s > 0.0 {
                minutes += report.duration_s / 60.0;
                check_minutes += report.checks.iter().map(|c| c.seconds).sum::<f64>() / 60.0;
                timed += 1;
            }
            tokens += report.tokens.input + report.tokens.output;
        }
        if job
            .order
            .as_ref()
            .is_none_or(|o| o.mode != OrderMode::Readonly)
        {
            match state.status {
                JobStatus::Applied => applied += 1,
                // A sibling that lost the comparison isn't a rejection.
                JobStatus::Discarded if state.group.as_deref().is_some_and(|g| won.contains(g)) => {
                }
                JobStatus::Discarded => discarded += 1,
                _ => {}
            }
        }
    }

    ScoreRow {
        key: key.to_string(),
        kind,
        n,
        first_try: (n > 0).then(|| first_try as f64 / n as f64),
        passed: (n > 0).then(|| passed as f64 / n as f64),
        applied: (applied + discarded > 0).then(|| applied as f64 / (applied + discarded) as f64),
        avg_minutes: (timed > 0).then(|| minutes / f64::from(timed)),
        avg_check_minutes: (timed > 0).then(|| check_minutes / f64::from(timed)),
        avg_tokens: (n > 0).then(|| tokens as f64 / n as f64),
        cost,
        errors,
        few: n < 10,
    }
}
