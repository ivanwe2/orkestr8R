//! One progress view of a running job, from its events and its limits: how far it has
//! got, how long it has run, how full its context is, how fast it is writing, what it
//! changed, and its last five steps in words. Pure: it reads the folded stats and the
//! event lines, nothing else.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::events::{EventLine, step_words};
use crate::stats::JobStats;

/// The limits a job runs under, and when it started.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressLimits {
    pub max_turns: u32,
    pub max_minutes: u32,
    pub context_tokens: Option<u32>,
    pub started_at: DateTime<Utc>,
}

/// A running job's progress, ready to print or to put in JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    pub turn: u32,
    pub max_turns: u32,
    pub elapsed_s: f64,
    pub max_minutes: u32,
    pub context_pct: Option<u32>,
    pub tokens_per_second: Option<f64>,
    pub files_changed: Vec<String>,
    pub steps: Vec<String>,
}

/// The progress of a job from its event lines, its folded stats, and its limits, at `now`.
pub fn progress(
    lines: &[EventLine],
    stats: &JobStats,
    limits: &ProgressLimits,
    now: DateTime<Utc>,
) -> Progress {
    let elapsed_s = (now - limits.started_at).num_milliseconds().max(0) as f64 / 1000.0;
    let context_pct = match limits.context_tokens {
        Some(window) if window > 0 => stats
            .context
            .last()
            .map(|last| (u128::from(*last) * 100 / u128::from(window)) as u32),
        _ => None,
    };
    let tokens_per_second = stats
        .last_call
        .as_ref()
        .and_then(|call| call.tokens_per_second)
        .or_else(|| stats.total.tokens_per_second());
    let all: Vec<String> = lines
        .iter()
        .filter_map(|line| step_words(&line.event))
        .collect();
    let steps = all[all.len().saturating_sub(5)..].to_vec();
    Progress {
        turn: stats.turns,
        max_turns: limits.max_turns,
        elapsed_s,
        max_minutes: limits.max_minutes,
        context_pct,
        tokens_per_second,
        files_changed: stats.files_changed.clone(),
        steps,
    }
}

impl Progress {
    /// One line: `turn 12 of 60 · 4 min of 40 · context 31% · 78 t/s`. The context and
    /// t/s parts drop out when they are not known; minutes are whole minutes.
    pub fn line(&self) -> String {
        let mut line = format!(
            "turn {} of {} · {} min of {}",
            self.turn,
            self.max_turns,
            (self.elapsed_s / 60.0).floor() as u32,
            self.max_minutes
        );
        if let Some(pct) = self.context_pct {
            line += &format!(" · context {pct}%");
        }
        if let Some(tps) = self.tokens_per_second {
            line += &format!(" · {tps:.0} t/s");
        }
        line
    }
}
