//! The HTTP server: the page, the token, the headers (docs/plan-v0.8.md, "Who gets in").

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use anyhow::Context;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const INDEX: &str = include_str!("../../assets/web/index.html");
const APP_JS: &str = include_str!("../../assets/web/app.js");
const APP_CSS: &str = include_str!("../../assets/web/app.css");
const ICON: &str = include_str!("../../assets/logo/icon.svg");

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The war room's HTTP server: bound on 127.0.0.1, one token per start.
pub struct Server {
    listener: TcpListener,
    addr: SocketAddr,
    token: Arc<str>,
    app: Router,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("addr", &self.addr)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl Server {
    /// Binds 127.0.0.1:`port` (0: any free port) and makes a fresh token. `api` holds the routes
    /// under `/api`.
    pub async fn bind(port: u16, api: Router) -> anyhow::Result<Server> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("couldn't listen on 127.0.0.1:{port} (try --port N)"))?;
        let addr = listener.local_addr().context("the listener's address")?;
        let token: Arc<str> = make_token()?.into();
        let app = build(api, token.clone());
        Ok(Server {
            listener,
            addr,
            token,
            app,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// `http://127.0.0.1:PORT/#token=TOKEN`: the token after `#` never leaves the browser.
    pub fn link(&self) -> String {
        self.link_at(&format!("http://127.0.0.1:{}", self.addr.port()))
    }

    /// The link with `address` in place of `http://127.0.0.1:PORT`: for the phone.
    pub fn link_at(&self, address: &str) -> String {
        format!("{address}/#token={}", self.token)
    }

    /// Serves until `cancel` is cancelled.
    pub async fn run(self, cancel: CancellationToken) -> anyhow::Result<()> {
        axum::serve(self.listener, self.app)
            .with_graceful_shutdown(async move {
                cancel.cancelled().await;
            })
            .await
            .context("the server stopped")
    }
}

/// 32 bytes from the operating system, as 64 lowercase hex characters.
fn make_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).context("the operating system's random numbers")?;
    let mut token = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}

/// The token check is a layer of the API's own router, its fallback included: whatever way a request
/// is routed there, it meets the check first. Nothing here decides by looking at the path.
fn build(api: Router, token: Arc<str>) -> Router {
    let api = api
        .fallback(no_route)
        .layer(middleware::from_fn_with_state(token, auth))
        .layer(middleware::from_fn(no_store));
    Router::new()
        .nest("/api", api)
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/app.js", get(app_js))
        .route("/app.css", get(app_css))
        .route("/icon.svg", get(icon))
        .fallback(not_found)
        .layer(middleware::from_fn(security_headers))
}

/// Lets a request through only with the token.
async fn auth(State(token): State<Arc<str>>, req: Request, next: Next) -> Response {
    let given = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if !given.is_some_and(|given| same_bytes(token.as_bytes(), given.as_bytes())) {
        return error(
            StatusCode::UNAUTHORIZED,
            "open the link ork serve printed: this one has no valid token",
        );
    }
    next.run(req).await
}

/// Compares every byte of `expected`, without an early return.
fn same_bytes(expected: &[u8], given: &[u8]) -> bool {
    let mut diff = expected.len() ^ given.len();
    for (i, &byte) in expected.iter().enumerate() {
        let other = given.get(i).copied().unwrap_or(0);
        diff |= usize::from(byte ^ other);
    }
    diff == 0
}

/// What the API answers is never kept by a browser or a proxy.
async fn no_store(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The headers on every answer: the page and the API alike.
async fn security_headers(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert("content-security-policy", HeaderValue::from_static(CSP));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    // The page itself is asked for again every time: another ork may have another one.
    headers
        .entry(CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-cache"));
    response
}

fn respond(content_type: &'static str, body: &'static str) -> Response {
    (
        [(CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response()
}

async fn index() -> Response {
    respond("text/html; charset=utf-8", INDEX)
}

async fn app_js() -> Response {
    respond("text/javascript; charset=utf-8", APP_JS)
}

async fn app_css() -> Response {
    respond("text/css; charset=utf-8", APP_CSS)
}

async fn icon() -> Response {
    respond("image/svg+xml; charset=utf-8", ICON)
}

/// An unknown route under `/api`.
async fn no_route() -> Response {
    error(StatusCode::NOT_FOUND, "no such route")
}

/// Anything unknown outside it.
async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        "not found",
    )
        .into_response()
}

fn error(status: StatusCode, message: &str) -> Response {
    let body = serde_json::json!({ "error": message }).to_string();
    (
        status,
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}
