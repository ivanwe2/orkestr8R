//! `ork update` against a fake GitHub releases server: the release's archive holds ork-testtool,
//! which says `ork 99.0.0` for `--version`, so it plays the new ork.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use orkestr8r::cli::commands::update;
use orkestr8r::cli::exit;
use orkestr8r::env::Env;
use serde_json::json;
use tempfile::TempDir;

use crate::support::cli::run_cli;
use crate::support::workspace::json_lines;

const TESTTOOL: &str = env!("CARGO_BIN_EXE_ork-testtool");

#[test]
fn a_test_version_comes_before_its_release() {
    for (latest, current, newer) in [
        ("1.0.0", "0.9.0", true),
        ("1.0.0", "1.0.0", false),
        ("0.9.0", "1.0.0", false),
        ("0.10.0", "0.9.0", true),
        ("1.0.0", "1.0.0-rc.1", true),
        ("1.0.0-rc.1", "1.0.0", false),
        ("1.0.0-rc.10", "1.0.0-rc.2", true),
        ("0.9.0", "1.0.0-rc.1", false),
        ("nonsense", "1.0.0", false),
    ] {
        assert_eq!(
            update::is_newer(latest, current),
            newer,
            "{latest} after {current}"
        );
    }
}

/// The names the release workflow gives its files: one that's missing there is a download that fails.
#[test]
fn every_file_ork_update_asks_for_is_in_the_release_workflow() {
    let workflow = include_str!("../../.github/workflows/release.yml");
    for (os, arch) in [
        ("linux", "x86_64"),
        ("linux", "aarch64"),
        ("macos", "x86_64"),
        ("macos", "aarch64"),
        ("windows", "x86_64"),
    ] {
        let name = update::asset_name(os, arch).unwrap();
        assert!(workflow.contains(name), "{name} isn't in release.yml");
    }
    assert!(update::asset_name("freebsd", "x86_64").is_err());
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Good,
    Broken,
    BadDigest,
    UpToDate,
}

#[derive(Clone)]
struct Serve {
    mode: Mode,
    tag: String,
    name: &'static str,
    digest: String,
    url: String,
    bytes: Arc<Vec<u8>>,
}

/// The fake GitHub: `/latest`, `/tags/{tag}` and `/download/{name}`. The TempDir keeps the archive.
async fn start(mode: Mode) -> (String, TempDir) {
    let temp = TempDir::new().unwrap();
    let binary = if cfg!(windows) { "ork.exe" } else { "ork" };
    std::fs::copy(TESTTOOL, temp.path().join(binary)).unwrap();
    let name = update::asset_name(std::env::consts::OS, std::env::consts::ARCH).unwrap();
    let archive = temp.path().join(name);
    let out = if cfg!(windows) {
        let tar = PathBuf::from(std::env::var("SystemRoot").unwrap())
            .join("System32")
            .join("tar.exe");
        std::process::Command::new(tar)
            .arg("-a")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(temp.path())
            .arg(binary)
            .output()
            .unwrap()
    } else {
        std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(temp.path())
            .arg(binary)
            .output()
            .unwrap()
    };
    assert!(
        out.status.success(),
        "tar: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = std::fs::read(&archive).unwrap();
    let digest = if mode == Mode::BadDigest {
        update::sha256_hex(b"something else")
    } else {
        update::sha256_hex(&bytes)
    };
    let tag = if mode == Mode::UpToDate {
        format!("v{}", env!("CARGO_PKG_VERSION"))
    } else {
        "v99.0.0".to_string()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state = Serve {
        mode,
        tag,
        name,
        digest,
        url: url.clone(),
        bytes: Arc::new(bytes),
    };
    let app = Router::new()
        .route("/latest", get(latest))
        .route("/tags/{tag}", get(tags))
        .route("/download/{name}", get(download))
        .with_state(state);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, temp)
}

fn release(state: &Serve) -> Response {
    axum::Json(json!({
        "tag_name": state.tag,
        "assets": [{
            "name": state.name,
            "browser_download_url": format!("{}/download/{}", state.url, state.name),
            "digest": format!("sha256:{}", state.digest),
        }],
    }))
    .into_response()
}

async fn latest(State(state): State<Serve>) -> Response {
    release(&state)
}

async fn tags(State(state): State<Serve>, UrlPath(tag): UrlPath<String>) -> Response {
    if tag != state.tag {
        return StatusCode::NOT_FOUND.into_response();
    }
    release(&state)
}

async fn download(State(state): State<Serve>, UrlPath(name): UrlPath<String>) -> Response {
    if name != state.name {
        return StatusCode::NOT_FOUND.into_response();
    }
    if state.mode == Mode::Broken {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    state.bytes.as_ref().clone().into_response()
}

/// The binary to replace: `<temp>/bin/ork` (`ork.exe` on Windows), holding `old binary`.
fn target(temp: &TempDir) -> PathBuf {
    let dir = temp.path().join("bin");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(if cfg!(windows) { "ork.exe" } else { "ork" });
    std::fs::write(&path, "old binary").unwrap();
    path
}

fn env(url: &str, target: &Path) -> Env {
    Env::from_process()
        .with("ORK_RELEASES_URL", url)
        .with("ORK_UPDATE_TARGET", target.display().to_string())
}

#[tokio::test]
async fn update_check_says_a_newer_release_exists() {
    let (url, temp) = start(Mode::Good).await;
    let target = target(&temp);

    let out = run_cli(
        &["update", "--check", "--json"],
        temp.path(),
        env(&url, &target),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["data"]["newer"], true);
    assert_eq!(result["data"]["latest"], "99.0.0");
    assert_eq!(std::fs::read(&target).unwrap(), b"old binary");
}

#[tokio::test]
async fn update_replaces_the_binary() {
    let (url, temp) = start(Mode::Good).await;
    let target = target(&temp);

    let out = run_cli(&["update", "--json"], temp.path(), env(&url, &target)).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["data"]["updated"], true);
    assert_eq!(
        std::fs::read(&target).unwrap(),
        std::fs::read(TESTTOOL).unwrap()
    );
    if cfg!(windows) {
        let old = temp.path().join("bin").join("ork.exe.old");
        assert_eq!(std::fs::read(old).unwrap(), b"old binary");
    }
}

#[tokio::test]
async fn a_broken_download_leaves_the_binary() {
    let (url, temp) = start(Mode::Broken).await;
    let target = target(&temp);

    let out = run_cli(&["update", "--json"], temp.path(), env(&url, &target)).await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    assert_eq!(std::fs::read(&target).unwrap(), b"old binary");
    for entry in std::fs::read_dir(temp.path().join("bin")).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(
            !name.to_string_lossy().starts_with(".ork-update-"),
            "left behind: {}",
            name.to_string_lossy()
        );
    }
}

#[tokio::test]
async fn a_wrong_checksum_replaces_nothing() {
    let (url, temp) = start(Mode::BadDigest).await;
    let target = target(&temp);

    let out = run_cli(&["update", "--json"], temp.path(), env(&url, &target)).await;

    assert_eq!(out.code, exit::ERROR, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    let error = result["error"].as_str().unwrap();
    assert!(error.contains("checksum"), "{error}");
    assert_eq!(std::fs::read(&target).unwrap(), b"old binary");
}

#[tokio::test]
async fn up_to_date_changes_nothing() {
    let (url, temp) = start(Mode::UpToDate).await;
    let target = target(&temp);

    let out = run_cli(&["update", "--json"], temp.path(), env(&url, &target)).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["data"]["updated"], false);
    assert_eq!(std::fs::read(&target).unwrap(), b"old binary");
}
