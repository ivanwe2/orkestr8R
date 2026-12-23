//! `src/web/server.rs`.
//!
//! A bound server on port 0, with an API of one route, against reqwest.

use std::time::Duration;

use axum::Router;
use axum::routing::get;
use orkestr8r::web::server::Server;
use reqwest::StatusCode;
use tokio_util::sync::CancellationToken;

/// One test route under `/api`.
fn api() -> Router {
    Router::new().route("/x", get(|| async { "fine" }))
}

#[tokio::test]
async fn two_servers_have_different_64_character_tokens() {
    let a = Server::bind(0, api()).await.unwrap();
    let b = Server::bind(0, api()).await.unwrap();
    for token in [a.token(), b.token()] {
        assert_eq!(token.len(), 64, "{token}");
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{token}"
        );
    }
    assert_ne!(a.token(), b.token());
    assert!(!format!("{a:?}").contains(a.token()));
    // The command passes an empty router for now: it nests too.
    let empty = Server::bind(0, Router::new()).await.unwrap();
    assert_eq!(empty.addr().ip().to_string(), "127.0.0.1");
}

#[tokio::test]
async fn the_address_is_loopback_and_the_link_has_its_form() {
    let server = Server::bind(0, api()).await.unwrap();
    let addr = server.addr();
    assert!(addr.ip().is_loopback());
    assert_eq!(addr.ip().to_string(), "127.0.0.1");
    assert_eq!(
        server.link(),
        format!("http://127.0.0.1:{}/#token={}", addr.port(), server.token())
    );
    assert_eq!(
        server.link_at("https://laptop.tail1234.ts.net"),
        format!("https://laptop.tail1234.ts.net/#token={}", server.token())
    );
}

/// The pieces of a running server a test needs.
struct Running {
    base: String,
    token: String,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Running {
    async fn start() -> Self {
        let server = Server::bind(0, api()).await.unwrap();
        let addr = server.addr();
        let token = server.token().to_string();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let task = tokio::spawn(async move { server.run(stop).await });
        Self {
            base: format!("http://127.0.0.1:{}", addr.port()),
            token,
            cancel,
            task,
        }
    }

    async fn get(&self, path: &str, bearer: Option<&str>) -> reqwest::Response {
        let mut req = reqwest::Client::new().get(format!("{}{path}", self.base));
        if let Some(token) = bearer {
            req = req.bearer_auth(token);
        }
        req.send().await.unwrap()
    }

    async fn stop(self) {
        self.cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("the server stops on cancel")
            .expect("the server task doesn't panic");
        result.expect("the server ends cleanly");
    }
}

#[tokio::test]
async fn the_page_is_served_to_anyone_with_its_content_types() {
    let running = Running::start().await;
    for (path, kind) in [
        ("/", "text/html"),
        ("/index.html", "text/html"),
        ("/app.js", "text/javascript"),
        ("/app.css", "text/css"),
        ("/icon.svg", "image/svg+xml"),
    ] {
        let response = running.get(path, None).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let content_type = response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(content_type.starts_with(kind), "{path}: {content_type}");
        assert!(
            content_type.contains("charset=utf-8"),
            "{path}: {content_type}"
        );
        assert!(!response.text().await.unwrap().is_empty(), "{path}");
    }
    running.stop().await;
}

#[tokio::test]
async fn the_api_wants_the_bearer_token() {
    let running = Running::start().await;
    let token = running.token.clone();

    // No token, a wrong one, a prefix of the real one, and the token in the query string: 401.
    let prefix = &token[..token.len() - 1];
    let wrong = format!("{}{}", &token[..token.len() - 1], 'z');
    for (path, bearer) in [
        ("/api/x".to_string(), None),
        ("/api/x".to_string(), Some(wrong.as_str())),
        ("/api/x".to_string(), Some(prefix)),
        (format!("/api/x?token={token}"), None),
    ] {
        let response = running.get(&path, bearer).await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{path} {bearer:?}"
        );
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(
            body["error"],
            "open the link ork serve printed: this one has no valid token"
        );
    }

    let response = running.get("/api/x", Some(&token)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "fine");

    // An unknown route under /api: 401 without the token, 404 with it.
    let response = running.get("/api/nope", None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = running.get("/api/nope", Some(&token)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["error"], "no such route");

    // Nor is there a way around the check by writing the path another way.
    for path in [
        "/api",
        "/api/",
        "/%61pi/x",
        "//api/x",
        "/api//x",
        "/x/../api/x",
        "/API/x",
        "/api/%78",
    ] {
        let response = running.get(path, None).await;
        assert!(!response.status().is_success(), "{path}");
        assert_ne!(response.text().await.unwrap(), "fine", "{path}");
    }

    // Outside /api, anything else is a plain-text 404 that needs no token.
    let response = running.get("/nope", None).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let content_type = response
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(content_type.starts_with("text/plain"), "{content_type}");
    running.stop().await;
}

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[tokio::test]
async fn the_headers_on_a_page_and_an_api_answer() {
    let running = Running::start().await;
    let token = running.token.clone();
    for (path, bearer, cache) in [
        ("/", None, "no-cache"),
        ("/app.js", None, "no-cache"),
        ("/api/x", Some(token.as_str()), "no-store"),
    ] {
        let response = running.get(path, bearer).await;
        let headers = response.headers();
        assert!(!response.status().is_client_error(), "{path}");
        assert_eq!(
            headers.get("content-security-policy").unwrap(),
            CSP,
            "{path}"
        );
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
        assert_eq!(headers.get("cache-control").unwrap(), cache, "{path}");
        assert!(
            headers.get("access-control-allow-origin").is_none(),
            "{path}: CORS header"
        );
    }

    // With an Origin header, the answer still has no CORS headers.
    let response = reqwest::Client::new()
        .get(format!("{}/api/x", running.base))
        .header("Origin", "http://evil.example")
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    assert!(
        response
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
    running.stop().await;
}

#[tokio::test]
async fn run_ends_when_cancelled() {
    let running = Running::start().await;
    running.stop().await;
}

/// Every `src="..."`, `href="..."` and `url(...)` value in `text`.
fn references(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for attr in ["src=\"", "href=\""] {
        let mut rest = text;
        while let Some(i) = rest.find(attr) {
            rest = &rest[i + attr.len()..];
            let end = rest.find('"').unwrap_or(rest.len());
            out.push(rest[..end].to_string());
            rest = &rest[end..];
        }
    }
    let mut rest = text;
    while let Some(i) = rest.find("url(") {
        rest = &rest[i + 4..];
        let end = rest.find(')').unwrap_or(rest.len());
        let value = rest[..end].trim().trim_matches(|c| c == '"' || c == '\'');
        out.push(value.to_string());
        rest = &rest[end..];
    }
    out
}

/// The opening `<script ...>` tags in `html`.
fn script_tags(html: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("<script") {
        rest = &rest[i..];
        let end = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
        out.push(&rest[..end]);
        rest = &rest[end..];
    }
    out
}

#[tokio::test]
async fn page_is_the_built_one() {
    let running = Running::start().await;

    let index = running.get("/", None).await.text().await.unwrap();
    assert!(index.contains("src=\"/app.js\""), "{index}");
    assert!(index.contains("href=\"/app.css\""), "{index}");

    // No inline script: every <script> tag has a src and no body.
    let tags = script_tags(&index);
    assert!(!tags.is_empty(), "{index}");
    for tag in &tags {
        assert!(tag.contains("src="), "inline script: {tag}");
    }
    let mut rest = index.as_str();
    while let Some(i) = rest.find("<script") {
        rest = &rest[i..];
        let open = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
        let after = &rest[open..];
        assert!(
            after.starts_with("</script>"),
            "inline script body: {}",
            &after[..after.len().min(80)]
        );
        rest = after;
    }

    // The served files are the built ones, byte for byte, and not empty.
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/web");
    for (path, name) in [("/app.js", "app.js"), ("/app.css", "app.css")] {
        let built = std::fs::read_to_string(dir.join(name)).unwrap();
        assert!(!built.is_empty(), "{name}");
        let served = running.get(path, None).await.text().await.unwrap();
        assert_eq!(served, built, "{path}");
    }

    // The built page, not the old placeholder.
    let app_js = running.get("/app.js", None).await.text().await.unwrap();
    assert!(
        app_js.contains("Open the link that ork serve printed"),
        "app.js is the old placeholder"
    );

    // The page loads nothing from the network: no other host in a src=, href= or url(.
    let app_css = running.get("/app.css", None).await.text().await.unwrap();
    for (name, text) in [("index.html", &index), ("app.css", &app_css)] {
        for reference in references(text) {
            assert!(
                !reference.contains("://") && !reference.starts_with("//"),
                "{name} names another host: {reference}"
            );
        }
    }

    running.stop().await;
}
