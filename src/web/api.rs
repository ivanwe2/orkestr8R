//! The routes under `/api` (docs/plan-v0.8.md).
//!
//! Reads (`GET`) come from [`Live`] and the commands, each in `spawn_blocking` when it touches
//! files. Moves (`POST`) are the CLI's own command functions, run in a `CliContext` that captures
//! their output: `settle` turns their result into this route's answer, a `409` when the command
//! itself refused. One `tokio::sync::Mutex` keeps two moves apart, and each move runs in its own
//! task so a page that goes away mid-apply doesn't cut it off.
//!
//! What a route takes is in its arguments, which axum fills before the function runs (*extractors*):
//! [`JobId`] and [`PlanId`] are ids that exist, [`Fields`] a JSON body that fits. One that can't be
//! filled is the answer itself (its `Rejection`), so no command ever sees a bad id or a bad body.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Path, Request, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::Utc;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::cli::commands::{drain, jobs, plan, stats};
use crate::cli::{CliContext, CliIo, CommandResult, settle};
use crate::config::OrkConfig;
use crate::env::Env;
use crate::git::Git;
use crate::jobs::{JobStore, is_job_id};
use crate::plans::{PlanStore, is_plan_id};
use crate::process::ProcessRunner;
use crate::web::view::Live;

/// A diff longer than this many characters is cut (on a char boundary), `truncated: true`.
const DIFF_LIMIT: usize = 400_000;
/// How long `GET /state` keeps the branch it last asked git for before asking again.
const BRANCH_TTL: Duration = Duration::from_secs(5);

/// The `/api` routes' state: where the repo is, the live view, and the one lock moves take.
pub struct Api {
    cwd: PathBuf,
    root: PathBuf,
    env: Env,
    config: OrkConfig,
    cancel: CancellationToken,
    live: Live,
    git: Git,
    /// Every move (a POST) holds this from start to finish: two applies at once would clash.
    moves: Mutex<()>,
    branch: Mutex<Branch>,
}

#[derive(Default)]
struct Branch {
    at: Option<Instant>,
    name: Option<String>,
}

impl Api {
    /// The repo at `cwd`: its root from `git rev-parse --show-toplevel`, and the live view of it.
    pub async fn new(
        cwd: PathBuf,
        env: Env,
        cancel: CancellationToken,
        config: &OrkConfig,
    ) -> anyhow::Result<Api> {
        let git = Git::new(ProcessRunner::new(env.clone()));
        let root = git.repo_root(&cwd).await?;
        let live = Live::new(&root, config);
        Ok(Api {
            cwd,
            root,
            env,
            config: config.clone(),
            cancel,
            live,
            git,
            moves: Mutex::new(()),
            branch: Mutex::new(Branch::default()),
        })
    }

    /// The routes, relative to `/api` (the server nests them): `/state`, `/jobs/{id}`,
    /// `/jobs/{id}/diff`, `/plans/{id}`, `/scoreboard`, and the jobs', the plans' and the servers' moves.
    pub fn routes(api: Arc<Api>) -> Router {
        Router::new()
            .route("/state", get(state))
            .route("/jobs/{id}", get(job))
            .route("/jobs/{id}/diff", get(job_diff))
            .route("/plans/{id}", get(plan))
            .route("/scoreboard", get(scoreboard))
            .route("/jobs/{id}/answer", post(job_answer))
            .route("/jobs/{id}/apply", post(job_apply))
            .route("/jobs/{id}/discard", post(job_discard))
            .route("/jobs/{id}/cancel", post(job_cancel))
            .route("/plans/{id}/retry", post(plan_retry))
            .route("/plans/{id}/drop", post(plan_drop))
            .route("/plans/{id}/apply", post(plan_apply))
            .route("/plans/{id}/discard", post(plan_discard))
            .route("/plans/{id}/cancel", post(plan_cancel))
            .route("/servers/{name}/drain", post(server_drain))
            .with_state(api)
    }

    /// The branch the checkout is on, asked of git at most every [`BRANCH_TTL`]: `None` when git
    /// fails.
    async fn branch(&self) -> Option<String> {
        {
            let cached = self.branch.lock().await;
            if cached.at.is_some_and(|at| at.elapsed() < BRANCH_TTL) {
                return cached.name.clone();
            }
        }
        let name = self.git.current_branch(&self.root).await.ok();
        let mut cached = self.branch.lock().await;
        cached.at = Some(Instant::now());
        cached.name = name.clone();
        name
    }

    /// Waits for a move that's under way: `ork serve` doesn't stop in the middle of an apply.
    pub async fn settled(&self) {
        let _done = self.moves.lock().await;
    }

    /// A context like the CLI's with `--json`, whose output goes into memory and is dropped: the
    /// command's result is all the route returns.
    fn context(&self) -> CliContext {
        let (io, _stdout, _stderr) = CliIo::capture();
        CliContext::new(
            io,
            self.cwd.clone(),
            self.env.clone(),
            self.cancel.child_token(),
            true,
        )
    }
}

// --- what a route takes -------------------------------------------------------------------------

/// The `{id}` of a job that exists, else a 404. Its form is checked first: it becomes a path.
struct JobId(String);

impl FromRequestParts<Arc<Api>> for JobId {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, api: &Arc<Api>) -> Result<Self, Response> {
        let id = path_id(parts, api).await;
        if is_job_id(&id) && JobStore::new(&api.root).load_raw(&id).is_ok() {
            Ok(JobId(id))
        } else {
            Err(no_job(&id))
        }
    }
}

/// The same for a plan.
struct PlanId(String);

impl FromRequestParts<Arc<Api>> for PlanId {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, api: &Arc<Api>) -> Result<Self, Response> {
        let id = path_id(parts, api).await;
        if is_plan_id(&id) && PlanStore::new(&api.root).load(&id).is_ok() {
            Ok(PlanId(id))
        } else {
            Err(no_plan(&id))
        }
    }
}

/// Empty when it is not even text: no id is.
async fn path_id(parts: &mut Parts, api: &Arc<Api>) -> String {
    Path::<String>::from_request_parts(parts, api)
        .await
        .map(|Path(id)| id)
        .unwrap_or_default()
}

/// A JSON body with exactly the fields of `T`: 415 without its `Content-Type`, 400 saying what didn't
/// fit.
struct Fields<T>(T);

impl<T: DeserializeOwned> FromRequest<Arc<Api>> for Fields<T> {
    type Rejection = Response;

    async fn from_request(req: Request, api: &Arc<Api>) -> Result<Self, Response> {
        let json = req
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"));
        if !json {
            return Err(error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "this route takes a JSON body: send Content-Type: application/json",
            ));
        }
        let body = Bytes::from_request(req, api)
            .await
            .map_err(|err| error(err.status(), &err.body_text()))?;
        serde_json::from_slice(&body).map(Fields).map_err(|err| {
            error(
                StatusCode::BAD_REQUEST,
                &format!("the body doesn't fit this route: {err}"),
            )
        })
    }
}

// --- reads (GET) --------------------------------------------------------------------------------

async fn state(State(api): State<Arc<Api>>) -> Response {
    let branch = api.branch().await;
    let live = api.clone();
    let result = tokio::task::spawn_blocking(move || live.live.state(Utc::now(), branch)).await;
    match result {
        Ok(Ok(mut state)) => {
            let drained = crate::drain::drained_servers(&api.config, &api.env);
            for server in &mut state.servers {
                server.drained = drained.contains(&server.name);
            }
            json_response(StatusCode::OK, to_value(&state))
        }
        Ok(Err(err)) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
        Err(err) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("reading the state failed: {err}"),
        ),
    }
}

async fn job(State(api): State<Arc<Api>>, JobId(id): JobId) -> Response {
    let live = api.clone();
    let asked = id.clone();
    let result = tokio::task::spawn_blocking(move || live.live.job(&asked, Utc::now())).await;
    match result {
        Ok(Ok(Some(detail))) => json_response(StatusCode::OK, to_value(&detail)),
        Ok(Ok(None)) => no_job(&id),
        Ok(Err(err)) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
        Err(err) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("reading the job failed: {err}"),
        ),
    }
}

async fn job_diff(State(api): State<Arc<Api>>, JobId(id): JobId) -> Response {
    let ctx = api.context();
    let result = settle(
        &ctx,
        jobs::diff(
            &ctx,
            jobs::DiffArgs {
                job: id,
                stat: false,
                part: None,
            },
        ),
    )
    .await;
    if result.status == "error" {
        return refused(result);
    }
    let text = result
        .data
        .as_ref()
        .and_then(|data| data["diff"].as_str())
        .unwrap_or_default();
    let (diff, truncated) = cut_diff(text);
    json_response(
        StatusCode::OK,
        json!({ "diff": diff, "truncated": truncated }),
    )
}

/// The diff, cut at [`DIFF_LIMIT`] characters on a char boundary; whether it was cut.
fn cut_diff(text: &str) -> (&str, bool) {
    match text.char_indices().nth(DIFF_LIMIT) {
        Some((at, _)) => (&text[..at], true),
        None => (text, false),
    }
}

async fn plan(State(api): State<Arc<Api>>, PlanId(id): PlanId) -> Response {
    let live = api.clone();
    let asked = id.clone();
    let result = tokio::task::spawn_blocking(move || live.live.plan(&asked)).await;
    match result {
        Ok(Ok(Some(detail))) => json_response(StatusCode::OK, to_value(&detail)),
        Ok(Ok(None)) => no_plan(&id),
        Ok(Err(err)) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{err:#}")),
        Err(err) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("reading the plan failed: {err}"),
        ),
    }
}

async fn scoreboard(State(api): State<Arc<Api>>) -> Response {
    let ctx = api.context();
    let result = settle(
        &ctx,
        stats::run(
            &ctx,
            stats::StatsArgs {
                by: stats::By::Model,
                kind: None,
                all: false,
            },
        ),
    )
    .await;
    if result.status == "error" {
        return refused(result);
    }
    let rows = result
        .data
        .as_ref()
        .map(|data| data["rows"].clone())
        .unwrap_or_else(|| json!([]));
    json_response(StatusCode::OK, json!({ "rows": rows }))
}

// --- moves (POST) -------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerBody {
    answer: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Merge,
    Squash,
    Patch,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyBody {
    mode: Mode,
    force: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DrainBody {
    on: bool,
    now: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryBody {
    /// None: the plan itself, when it waits because its own checks fail.
    order: Option<String>,
    context: Option<String>,
    role: Option<String>,
    #[serde(default)]
    same_job: bool,
    #[serde(default)]
    scope: Vec<String>,
    #[serde(default)]
    keep: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DropBody {
    order: String,
}

async fn job_answer(
    State(api): State<Arc<Api>>,
    JobId(job): JobId,
    Fields(body): Fields<AnswerBody>,
) -> Response {
    let args = jobs::AnswerArgs {
        job,
        answer: body.answer,
        scope: Vec::new(),
    };
    run_move(api, async move |ctx| {
        settle(&ctx, jobs::answer(&ctx, args)).await
    })
    .await
}

async fn job_apply(
    State(api): State<Arc<Api>>,
    JobId(job): JobId,
    Fields(body): Fields<ApplyBody>,
) -> Response {
    let args = jobs::ApplyArgs {
        jobs: vec![job],
        checks: Vec::new(),
        squash: body.mode == Mode::Squash,
        patch: body.mode == Mode::Patch,
        force: body.force,
    };
    run_move(api, async move |ctx| {
        settle(&ctx, jobs::apply(&ctx, args)).await
    })
    .await
}

async fn job_discard(
    State(api): State<Arc<Api>>,
    JobId(job): JobId,
    Fields(Nothing {}): Fields<Nothing>,
) -> Response {
    let args = jobs::DiscardArgs { jobs: vec![job] };
    run_move(api, async move |ctx| {
        settle(&ctx, jobs::discard(&ctx, args)).await
    })
    .await
}

async fn job_cancel(
    State(api): State<Arc<Api>>,
    JobId(job): JobId,
    Fields(Nothing {}): Fields<Nothing>,
) -> Response {
    let args = jobs::JobArg { job };
    run_move(api, async move |ctx| {
        settle(&ctx, jobs::cancel(&ctx, args)).await
    })
    .await
}

async fn plan_retry(
    State(api): State<Arc<Api>>,
    PlanId(plan): PlanId,
    Fields(body): Fields<RetryBody>,
) -> Response {
    let args = plan::RetryArgs {
        plan,
        order: body.order,
        role: body.role,
        context: body.context,
        needs: Vec::new(),
        same_job: body.same_job,
        fixed: false,
        // A scope only widens what files a job may change: it's no command, so the page may bring
        // one. The command checks it.
        scope: body.scope,
        keep: body.keep,
        // A check is a command: the page can't bring one.
        plan_checks: Vec::new(),
    };
    run_move(api, async move |ctx| {
        settle(&ctx, plan::retry(&ctx, args)).await
    })
    .await
}

async fn plan_drop(
    State(api): State<Arc<Api>>,
    PlanId(plan): PlanId,
    Fields(body): Fields<DropBody>,
) -> Response {
    let args = plan::OrderArg {
        plan,
        order: body.order,
    };
    run_move(api, async move |ctx| {
        settle(&ctx, plan::drop_order(&ctx, args)).await
    })
    .await
}

async fn plan_apply(
    State(api): State<Arc<Api>>,
    PlanId(plan): PlanId,
    Fields(body): Fields<ApplyBody>,
) -> Response {
    let args = plan::PlanApplyArgs {
        plan,
        squash: body.mode == Mode::Squash,
        patch: body.mode == Mode::Patch,
        force: body.force,
    };
    run_move(api, async move |ctx| {
        settle(&ctx, plan::apply(&ctx, args)).await
    })
    .await
}

async fn plan_discard(
    State(api): State<Arc<Api>>,
    PlanId(plan): PlanId,
    Fields(Nothing {}): Fields<Nothing>,
) -> Response {
    let args = plan::PlanIdArg { plan };
    run_move(api, async move |ctx| {
        settle(&ctx, plan::discard(&ctx, args)).await
    })
    .await
}

async fn plan_cancel(
    State(api): State<Arc<Api>>,
    PlanId(plan): PlanId,
    Fields(Nothing {}): Fields<Nothing>,
) -> Response {
    let args = plan::PlanIdArg { plan };
    run_move(api, async move |ctx| {
        settle(&ctx, plan::cancel(&ctx, args)).await
    })
    .await
}

/// `ork drain SERVER`: `on` (with `now`, what runs there moves too), or taken back.
async fn server_drain(
    State(api): State<Arc<Api>>,
    Path(name): Path<String>,
    Fields(body): Fields<DrainBody>,
) -> Response {
    if !api.config.servers.contains_key(&name) {
        return error(StatusCode::NOT_FOUND, &format!("no server {name}"));
    }
    run_move(api, async move |ctx| {
        let ran = async {
            match (body.on, body.now) {
                (true, true) => drain::drain_now(&ctx, &name).await,
                (on, _) => drain::set(&ctx, &name, on).await,
            }
        };
        settle(&ctx, ran).await
    })
    .await
}

// --- the shared bits ----------------------------------------------------------------------------

/// Runs a move in its own task, holding the moves lock, so the browser going away doesn't stop
/// it halfway.
async fn run_move<F, Fut>(api: Arc<Api>, command: F) -> Response
where
    F: FnOnce(CliContext) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = CommandResult> + Send + 'static,
{
    let handle = tokio::spawn(async move {
        let _guard = api.moves.lock().await;
        let ctx = api.context();
        command(ctx).await
    });
    match handle.await {
        Ok(result) => command_response(result),
        Err(err) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the command ended unexpectedly: {err}"),
        ),
    }
}

/// A command's `result` event as JSON; one whose status is `error` is a 409 with its message.
fn command_response(result: CommandResult) -> Response {
    if result.status == "error" {
        return refused(result);
    }
    json_response(StatusCode::OK, to_value(&result.into_event()))
}

/// The command's refusal: 409 with its own words.
fn refused(result: CommandResult) -> Response {
    let message = result
        .error
        .unwrap_or_else(|| "the command failed".to_string());
    error(StatusCode::CONFLICT, &message)
}

fn no_job(id: &str) -> Response {
    error(StatusCode::NOT_FOUND, &format!("no job {id}"))
}

fn no_plan(id: &str) -> Response {
    error(StatusCode::NOT_FOUND, &format!("no plan {id}"))
}

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn json_response(status: StatusCode, value: Value) -> Response {
    (
        status,
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        )],
        value.to_string(),
    )
        .into_response()
}

fn error(status: StatusCode, message: &str) -> Response {
    json_response(status, json!({ "error": message }))
}
