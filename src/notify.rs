//! Notifications (v0.7 T09): one ntfy-style POST when a plan waits or ends, or a background job
//! ends or asks. The text carries only the plan's or job's name and id, counts and order ids —
//! never a goal, a path, a command or output: it goes through a server that may not be yours.
//! A send failure is a warning, never an error, and the URL and token appear in no event, warning
//! or log.

use std::net::IpAddr;
use std::time::Duration;

use chrono::Utc;
use reqwest::header::{AUTHORIZATION, HeaderName, HeaderValue};

use crate::config::OrkConfig;
use crate::env::Env;
use crate::events::{EventSink, OrkEvent};
use crate::orders::JobStatus;
use crate::plans::{OrderStatus, PlanState, PlanStatus};

/// What a notification says: a plan or job waits for you, is done, or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    Waiting,
    Done,
    Error,
}

impl NotifyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NotifyKind::Waiting => "waiting",
            NotifyKind::Done => "done",
            NotifyKind::Error => "error",
        }
    }

    pub fn from_plan_status(status: PlanStatus) -> Option<Self> {
        match status {
            PlanStatus::Waiting => Some(NotifyKind::Waiting),
            PlanStatus::Done => Some(NotifyKind::Done),
            PlanStatus::Error => Some(NotifyKind::Error),
            PlanStatus::Running | PlanStatus::Applied | PlanStatus::Discarded => None,
        }
    }

    pub fn from_job_status(status: JobStatus) -> Option<Self> {
        match status {
            JobStatus::Waiting => Some(NotifyKind::Waiting),
            JobStatus::Passed => Some(NotifyKind::Done),
            JobStatus::FailedChecks | JobStatus::GaveUp | JobStatus::Error => {
                Some(NotifyKind::Error)
            }
            JobStatus::Queued | JobStatus::Running | JobStatus::Applied | JobStatus::Discarded => {
                None
            }
        }
    }
}

/// Whether `config` wants a notification of `kind`: a URL is set and the kind is in `on`.
pub fn should_send(config: &OrkConfig, kind: NotifyKind) -> bool {
    !config.notify.url.is_empty() && config.notify.on.iter().any(|entry| entry == kind.as_str())
}

/// Whether `url` may be sent to: `https` with a host, or `http` whose host is a loopback, private
/// or link-local IP literal, `localhost`, or ends `.local`, `.lan`, `.home` or `.internal`.
/// A plain `http` to a public host would send the token in the clear.
pub fn url_ok(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    match url.scheme() {
        "https" => true,
        "http" => is_local_host(host),
        _ => false,
    }
}

fn is_local_host(host: &str) -> bool {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
            IpAddr::V6(ip) => {
                ip.is_loopback()
                    || (ip.segments()[0] & 0xffc0) == 0xfe80 // link-local, fe80::/10
                    || (ip.segments()[0] & 0xfe00) == 0xfc00 // unique local, fc00::/7
            }
        };
    }
    let host = host.to_ascii_lowercase();
    host == "localhost"
        || [".local", ".lan", ".home", ".internal"]
            .iter()
            .any(|suffix| host.ends_with(suffix))
}

/// The notification for a plan that ended, as `(kind, title, body)`; `None` when the plan's status
/// isn't one that notifies, or the plan was cancelled (its user stopped it).
pub fn plan_notification(state: &PlanState) -> Option<(NotifyKind, String, String)> {
    let kind = NotifyKind::from_plan_status(state.status)?;
    if state.reason.as_deref() == Some("cancelled") {
        return None;
    }
    let label = state.name.as_deref().unwrap_or(&state.id);
    let title = match kind {
        NotifyKind::Waiting => format!("{label} waits for you"),
        NotifyKind::Done => format!("{label} is done"),
        NotifyKind::Error => format!("{label} failed"),
    };
    let (merged, all) = state.merged();
    let body = format!(
        "{} · {} · {merged} of {all} merged · {}",
        state.id,
        plan_detail(state, kind),
        elapsed(state)
    );
    Some((kind, title, body))
}

/// The middle of a plan's body: for a waiting plan, what it waits on; else `done` or `error`.
fn plan_detail(state: &PlanState, kind: NotifyKind) -> String {
    if kind != NotifyKind::Waiting {
        return match kind {
            NotifyKind::Done => "done".to_string(),
            NotifyKind::Error => "error".to_string(),
            NotifyKind::Waiting => unreachable!(),
        };
    }
    let held: Vec<&str> = state
        .orders
        .iter()
        .filter(|order| order.status == OrderStatus::Held)
        .map(|order| order.id.as_str())
        .collect();
    let asking: Vec<&str> = state
        .orders
        .iter()
        .filter(|order| order.status == OrderStatus::Waiting)
        .map(|order| order.id.as_str())
        .collect();
    let mut parts = Vec::new();
    if !held.is_empty() {
        parts.push(format!("held: {}", held.join(", ")));
    }
    if !asking.is_empty() {
        parts.push(format!("asks: {}", asking.join(", ")));
    }
    if !parts.is_empty() {
        return parts.join("; ");
    }
    if state.waits_for_environment() {
        "its checks fail before any merge".to_string()
    } else {
        "waiting".to_string()
    }
}

/// How long the plan ran: `finished_at` (or now) minus `created_at`, `{s}s` under a minute, else
/// `{m} min` (floor).
fn elapsed(state: &PlanState) -> String {
    let seconds = (state.finished_at.unwrap_or_else(Utc::now) - state.created_at)
        .num_seconds()
        .max(0);
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{} min", seconds / 60)
    }
}

/// The notification for a job that ended or asks, as `(kind, title, body)`; `None` when the job's
/// status isn't one that notifies.
pub fn job_notification(id: &str, status: JobStatus, duration_s: f64) -> Option<(NotifyKind, String, String)> {
    let kind = NotifyKind::from_job_status(status)?;
    let title = match kind {
        NotifyKind::Waiting => format!("{id} waits for you"),
        NotifyKind::Done => format!("{id} is done"),
        NotifyKind::Error => format!("{id} failed"),
    };
    let mut body = format!("{id} · {}", status.as_str());
    if duration_s > 0.0 {
        body += &format!(" · {}", crate::events::minutes(duration_s));
    }
    Some((kind, title, body))
}

/// Sends one notification. Never fails: a bad URL, a refused connection or a non-2xx reply all
/// come back as `false`, with a `Notify` event and a `notify_failed` warning. Bypasses `on` (the
/// callers gate on [`should_send`]); checks [`url_ok`] first. The reqwest error is never shown,
/// since it names the URL.
pub async fn send(
    config: &OrkConfig,
    env: &Env,
    kind: NotifyKind,
    title: &str,
    body: &str,
    events: &dyn EventSink,
) -> bool {
    let ok = try_send(config, env, title, body).await;
    events.emit(&OrkEvent::Notify {
        on: kind.as_str().to_string(),
        ok,
    });
    if !ok {
        events.emit(&OrkEvent::Warning {
            code: "notify_failed".to_string(),
            message: "the notification could not be sent".to_string(),
        });
    }
    ok
}

async fn try_send(config: &OrkConfig, env: &Env, title: &str, body: &str) -> bool {
    let url = &config.notify.url;
    if !url_ok(url) {
        return false;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build();
    let Ok(client) = client else {
        return false;
    };
    let mut request = client.post(url).body(body.to_string());
    // Control characters (a newline in a name, say) would break the header; spaces keep any name
    // safe, and `HeaderValue::from_bytes` then can't fail on them.
    let safe_title: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if let Ok(value) = HeaderValue::from_bytes(safe_title.as_bytes()) {
        request = request.header(HeaderName::from_static("title"), value);
    }
    if let Some(key_env) = &config.notify.key_env
        && let Some(token) = env.get(key_env).filter(|token| !token.is_empty())
        && let Ok(value) = HeaderValue::from_bytes(format!("Bearer {token}").as_bytes())
    {
        request = request.header(AUTHORIZATION, value);
    }
    match request.send().await {
        Ok(response) => response.status().is_success(),
        Err(_) => false,
    }
}

/// Notifies about a plan that ended, when `config` wants its kind.
pub async fn notify_plan(config: &OrkConfig, env: &Env, state: &PlanState, events: &dyn EventSink) {
    let Some((kind, title, body)) = plan_notification(state) else {
        return;
    };
    if should_send(config, kind) {
        send(config, env, kind, &title, &body, events).await;
    }
}

/// Notifies about a job that ended or asks, when `config` wants its kind.
pub async fn notify_job(
    config: &OrkConfig,
    env: &Env,
    id: &str,
    status: JobStatus,
    duration_s: f64,
    events: &dyn EventSink,
) {
    let Some((kind, title, body)) = job_notification(id, status, duration_s) else {
        return;
    };
    if should_send(config, kind) {
        send(config, env, kind, &title, &body, events).await;
    }
}
