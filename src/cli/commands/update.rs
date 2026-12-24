//! `ork update`: replace ork with the latest release from GitHub (or the one you name).
//!
//! The release's archive for this platform is downloaded next to the binary, unpacked with the
//! system `tar` (Windows 10 and later ship one that reads zip, so no archive crates), and the new
//! binary must start and say its version before it replaces the running one:
//! - Unix: a rename over it, atomic; the running process keeps its file;
//! - Windows: a running `.exe` can't be overwritten but can be renamed, so it moves aside to
//!   `ork.exe.old` (removed at the next start, once nothing holds it) and the new one moves in.
//!   That's how the update works while an agent's `ork mcp` holds the file.
//!
//! The download must match the SHA-256 digest GitHub's API gives each release asset, and come
//! from this repo's release downloads on github.com: a release without a digest isn't installed.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;
use serde::Deserialize;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};

const RELEASES: &str = "https://api.github.com/repos/ivanwe2/orkestr8R/releases";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// Only say whether a newer release exists; change nothing
    #[arg(long)]
    pub check: bool,
    /// This release instead of the latest (vX.Y.Z)
    #[arg(long)]
    pub version: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// `sha256:<hex>`, which GitHub computes when the asset is uploaded.
    #[serde(default)]
    digest: Option<String>,
}

/// Where a real release's assets come from (the download then redirects to GitHub's storage).
const DOWNLOADS: &str = "https://github.com/ivanwe2/orkestr8R/releases/download/";

pub async fn run(ctx: &CliContext, args: UpdateArgs) -> anyhow::Result<CommandResult> {
    // ORK_RELEASES_URL: the tests' fake GitHub.
    let fake = ctx.env.get("ORK_RELEASES_URL");
    let base = fake.unwrap_or(RELEASES).to_string();
    let url = match &args.version {
        Some(version) => format!("{base}/tags/v{}", version.trim_start_matches('v')),
        None => format!("{base}/latest"),
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!("orkestr8r/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(120))
        .build()?;
    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("asking GitHub for the release ({url})"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        bail!(
            "no such release: {}",
            args.version.as_deref().unwrap_or("latest")
        );
    }
    let release: Release = response
        .error_for_status()
        .with_context(|| format!("asking GitHub for the release ({url})"))?
        .json()
        .await
        .context("reading the release")?;
    let latest = release.tag_name.trim_start_matches('v').to_string();
    let newer = is_newer(&latest, VERSION);

    if args.check {
        ctx.say(&if newer {
            format!("ork {latest} is out (you have {VERSION}): ork update")
        } else {
            format!("ork {VERSION} is the latest")
        });
        return Ok(CommandResult::ok_with(
            json!({ "current": VERSION, "latest": latest, "newer": newer }),
        ));
    }
    // The latest that isn't newer, or the version asked for that you have: nothing to do.
    if (args.version.is_none() && !newer) || latest == VERSION {
        ctx.say(&format!("ork {VERSION} is up to date"));
        return Ok(CommandResult::ok_with(
            json!({ "current": VERSION, "latest": latest, "updated": false }),
        ));
    }

    let name = asset_name(std::env::consts::OS, std::env::consts::ARCH)?;
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .with_context(|| format!("release {latest} has no {name}"))?;
    if fake.is_none() && !asset.browser_download_url.starts_with(DOWNLOADS) {
        bail!(
            "release {latest}'s {name} isn't one of this repo's downloads on github.com: {}",
            asset.browser_download_url
        );
    }
    let digest = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .with_context(|| {
            format!(
                "release {latest} gives no checksum for {name}, so ork update can't check it; \
                 download it from https://github.com/ivanwe2/orkestr8R/releases"
            )
        })?
        .to_ascii_lowercase();
    // ORK_UPDATE_TARGET: the binary to replace, for the tests; else this one.
    let target = match ctx.env.get("ORK_UPDATE_TARGET") {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().context("finding the ork binary to replace")?,
    };
    let dir = target
        .parent()
        .with_context(|| format!("{} has no folder", target.display()))?;
    // A fresh folder: one left by a crashed update (the same process id) goes first.
    let work = dir.join(format!(".ork-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir(&work).with_context(|| {
        format!(
            "can't write to {}: is ork installed where you can?",
            dir.display()
        )
    })?;
    ctx.say(&format!("downloading ork {latest} ({name})"));
    let installed = install(&client, asset, &digest, &work, &target, &latest).await;
    let _ = std::fs::remove_dir_all(&work);
    installed?;

    ctx.say(&format!("ork {VERSION} → {latest} ({})", target.display()));
    Ok(CommandResult::ok_with(json!({
        "current": VERSION,
        "latest": latest,
        "updated": true,
        "path": target.display().to_string(),
    })))
}

/// The release archive for an OS and architecture, as the release workflow names them.
pub fn asset_name(os: &str, arch: &str) -> anyhow::Result<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("ork-x86_64-linux.tar.gz"),
        ("linux", "aarch64") => Ok("ork-aarch64-linux.tar.gz"),
        ("macos", "aarch64") => Ok("ork-aarch64-macos.tar.gz"),
        ("macos", "x86_64") => Ok("ork-x86_64-macos.tar.gz"),
        ("windows", "x86_64") => Ok("ork-x86_64-windows.zip"),
        _ => bail!(
            "there's no release binary for {os} on {arch}: cargo install --git \
             https://github.com/ivanwe2/orkestr8R --locked"
        ),
    }
}

/// Whether `latest` (`X.Y.Z`, or a test version `X.Y.Z-rc.N`) comes after `current`. A test version comes
/// before its release: whoever tries `1.0.0-rc.1` is offered `1.0.0`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    // Tuples compare field by field, and `false < true`: at the same X.Y.Z, the release wins.
    let parse = |v: &str| -> Option<(u64, u64, u64, bool, u64)> {
        let (number, test) = match v.split_once('-') {
            Some((number, test)) => (number, Some(test)),
            None => (v, None),
        };
        let mut parts = number.split('.').map(|p| p.parse::<u64>().ok());
        let (major, minor, patch) = (parts.next()??, parts.next()??, parts.next()??);
        let round = test
            .and_then(|t| t.rsplit('.').next()?.parse().ok())
            .unwrap_or(0);
        Some((major, minor, patch, test.is_none(), round))
    };
    match (parse(latest), parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Downloads and unpacks the archive into `work`, checks the new binary, and puts it in place.
async fn install(
    client: &reqwest::Client,
    asset: &Asset,
    digest: &str,
    work: &Path,
    target: &Path,
    version: &str,
) -> anyhow::Result<()> {
    let bytes = client
        .get(&asset.browser_download_url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("downloading {}", asset.name))?
        .bytes()
        .await
        .with_context(|| format!("downloading {}", asset.name))?;
    // Before anything is unpacked or run.
    let got = sha256_hex(&bytes);
    if got != digest {
        bail!(
            "{} doesn't match its checksum (sha256 {got}, the release says {digest}): nothing was \
             replaced",
            asset.name
        );
    }
    let archive = work.join(&asset.name);
    std::fs::write(&archive, &bytes).with_context(|| format!("writing {}", archive.display()))?;

    let tar = tar_program();
    let out = std::process::Command::new(&tar)
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(work)
        .output()
        .with_context(|| format!("running {}", tar.display()))?;
    if !out.status.success() {
        bail!(
            "unpacking {}: {}",
            asset.name,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let new = work.join(if cfg!(windows) { "ork.exe" } else { "ork" });
    if !new.is_file() {
        bail!("{} has no {}", asset.name, new.display());
    }
    // It must start, and be the version the release says.
    let said = std::process::Command::new(&new)
        .arg("--version")
        .output()
        .with_context(|| format!("starting the new {}", new.display()))?;
    let said = String::from_utf8_lossy(&said.stdout);
    if !said.contains(version) {
        bail!(
            "the new binary says {:?}, not {version}: nothing was replaced",
            said.trim()
        );
    }
    replace(&new, target)
}

/// The SHA-256 of `bytes`, as lower-case hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The system `tar`: on Windows the one in System32 (bsdtar, which reads zip), not a GNU tar a
/// Git Bash PATH may put first.
fn tar_program() -> PathBuf {
    if cfg!(windows)
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        let tar = PathBuf::from(root).join("System32").join("tar.exe");
        if tar.is_file() {
            return tar;
        }
    }
    PathBuf::from("tar")
}

#[cfg(not(windows))]
fn replace(new: &Path, target: &Path) -> anyhow::Result<()> {
    std::fs::rename(new, target).with_context(|| format!("replacing {}", target.display()))
}

#[cfg(windows)]
fn replace(new: &Path, target: &Path) -> anyhow::Result<()> {
    let old = old_path(target);
    // An old one from the last update may still be there, and still held: then pick another name.
    let _ = std::fs::remove_file(&old);
    let old = if old.exists() {
        target.with_file_name(format!(
            "{}.old-{}",
            target.file_name().unwrap_or_default().to_string_lossy(),
            std::process::id()
        ))
    } else {
        old
    };
    std::fs::rename(target, &old).with_context(|| format!("moving {} aside", target.display()))?;
    if let Err(err) = std::fs::rename(new, target) {
        let _ = std::fs::rename(&old, target);
        return Err(err).with_context(|| format!("putting the new {} in place", target.display()));
    }
    Ok(())
}

#[cfg(windows)]
fn old_path(target: &Path) -> PathBuf {
    target.with_file_name(format!(
        "{}.old",
        target.file_name().unwrap_or_default().to_string_lossy()
    ))
}

/// At start, on Windows: removes the `ork.exe.old` an update left, once nothing holds it.
pub fn clean_old() {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&exe));
    }
}
