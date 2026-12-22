//! A fake ntfy server: records every request, answers with a fixed status (and an optional
//! `Location` for redirect tests).

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use tokio::task::JoinHandle;

/// One request the server received.
#[derive(Debug, Clone)]
pub struct RecordedNotify {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl RecordedNotify {
    /// The header's value, whatever its case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

struct Shared {
    status: u16,
    location: Option<String>,
    recorded: Mutex<Vec<RecordedNotify>>,
}

pub struct FakeNotifyServer {
    base_url: String,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl FakeNotifyServer {
    /// Starts on 127.0.0.1 on a free port, answering 200.
    pub async fn start() -> Self {
        Self::start_with(200, None).await
    }

    pub async fn start_with(status: u16, location: Option<&str>) -> Self {
        let shared = Arc::new(Shared {
            status,
            location: location.map(str::to_string),
            recorded: Mutex::new(Vec::new()),
        });
        let app = Router::new()
            .route("/notify", post(notify))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            base_url: format!("http://127.0.0.1:{port}/notify"),
            shared,
            task,
        }
    }

    /// `http://127.0.0.1:{port}/notify`
    pub fn url(&self) -> String {
        self.base_url.clone()
    }

    /// Every request, in order.
    pub fn requests(&self) -> Vec<RecordedNotify> {
        self.shared.recorded.lock().unwrap().clone()
    }
}

impl Drop for FakeNotifyServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn notify(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes) -> Response {
    let recorded = RecordedNotify {
        method: "POST".to_string(),
        path: "/notify".to_string(),
        headers: headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or("").to_string(),
                )
            })
            .collect(),
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    shared.recorded.lock().unwrap().push(recorded);
    let status = StatusCode::from_u16(shared.status).unwrap();
    match &shared.location {
        Some(location) => {
            ([(axum::http::header::LOCATION, location.as_str())], status).into_response()
        }
        None => status.into_response(),
    }
}
