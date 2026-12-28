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
//! The download must match the SHA-256 in the `.sha256` file beside it, which every release has since v0.9.6.
//!
//! GitHub's API isn't asked: it answers 60 times an hour per network, and a shared one runs out (v0.9.7). The
//! project's feed of releases says which there are, newest first, and has no such limit. A release that has no
//! file for this computer yet (GitHub had no Mac free to build one for half an hour) is passed over for now.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult};

const SITE: &str = "https://github.com/ivanwe2/orkestr8R";
/// How many releases back it looks for one that has a file for this computer.
const LOOK_BACK: usize = 5;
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

/// A release's file for this computer: where it is, and what it has to be.
struct Asset {
    name: &'static str,
    url: String,
    /// SHA-256 in lower-case hex.
    digest: String,
}

pub async fn run(ctx: &CliContext, args: UpdateArgs) -> anyhow::Result<CommandResult> {
    // ORK_RELEASES_URL: the tests' fake GitHub.
    let site = ctx.env.get("ORK_RELEASES_URL").unwrap_or(SITE).to_string();
    let client = reqwest::Client::builder()
        .user_agent(concat!("orkestr8r/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(120))
        .build()?;
    // Newest first; the one that was asked for is the only one.
    let versions = match &args.version {
        // It becomes part of an address.
        Some(version) if !fits_an_address(version) => bail!("no such release: {version}"),
        Some(version) => vec![version.trim_start_matches('v').to_string()],
        None => releases(&client, &site).await?,
    };
    let latest = versions
        .first()
        .cloned()
        .context("GitHub's list has no release in it")?;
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
    let mut found = None;
    for version in versions {
        // Never back to an older one by itself.
        if args.version.is_none() && !is_newer(&version, VERSION) {
            break;
        }
        if let Some(asset) = asset_of(&client, &site, &version, name).await? {
            found = Some((version, asset));
            break;
        }
        ctx.say(&format!("ork {version} has no {name} yet"));
    }
    let Some((version, asset)) = found else {
        if args.version.is_some() {
            bail!(
                "release {latest} has no {name}, or no checksum beside it (they have since v0.9.6): \
                 {SITE}/releases"
            );
        }
        ctx.say(&format!(
            "you have the newest that does, ork {VERSION}: try again later"
        ));
        return Ok(CommandResult::ok_with(
            json!({ "current": VERSION, "latest": latest, "updated": false }),
        ));
    };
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
    ctx.say(&format!("downloading ork {version} ({name})"));
    let installed = install(&client, &asset, &work, &target, &version).await;
    let _ = std::fs::remove_dir_all(&work);
    installed?;

    ctx.say(&format!("ork {VERSION} → {version} ({})", target.display()));
    Ok(CommandResult::ok_with(json!({
        "current": VERSION,
        "latest": latest,
        "version": version,
        "updated": true,
        "path": target.display().to_string(),
    })))
}

/// The project's releases that this ork may become, newest first: from its feed.
async fn releases(client: &reqwest::Client, site: &str) -> anyhow::Result<Vec<String>> {
    let url = format!("{site}/releases.atom");
    let feed = client
        .get(&url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("asking GitHub for the releases ({url})"))?
        .text()
        .await
        .context("reading GitHub's list of releases")?;
    Ok(versions_in(&feed, VERSION))
}

/// The versions in a feed of releases for someone who has `current`, newest first. Test versions (`1.0.0-rc.2`) are only
/// for whoever has one: they asked for it by name, and would never hear of the next one.
///
/// Each entry links to `…/releases/tag/vX.Y.Z`. A link in a release's own words is escaped there (`href=&quot;`), so it
/// isn't taken for an entry.
pub fn versions_in(feed: &str, current: &str) -> Vec<String> {
    let links = feed.split("href=\"").skip(1);
    let links = links.filter_map(|rest| rest.split('"').next());
    let versions = links.filter_map(|link| Some(link.split_once("/releases/tag/v")?.1));
    let tester = current.contains('-');
    let wanted = |version: &&str| {
        fits_an_address(version) && parse(version).is_some() && (tester || !version.contains('-'))
    };
    let mut out: Vec<&str> = versions.filter(wanted).collect();
    // The feed goes by the day: a fix for an old version may come after a new one.
    out.sort_by_key(|version| std::cmp::Reverse(parse(version)));
    out.dedup();
    out.truncate(LOOK_BACK);
    out.into_iter().map(String::from).collect()
}

fn fits_an_address(version: &str) -> bool {
    version
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
}

/// The file `name` of release `version`, by its checksum's file; `None` when the release has none (yet).
async fn asset_of(
    client: &reqwest::Client,
    site: &str,
    version: &str,
    name: &'static str,
) -> anyhow::Result<Option<Asset>> {
    let url = format!("{site}/releases/download/v{version}/{name}");
    let response = client
        .get(format!("{url}.sha256"))
        .send()
        .await
        .with_context(|| format!("asking GitHub for release {version}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let text = response
        .error_for_status()
        .with_context(|| format!("reading the checksum of {name}"))?
        .text()
        .await
        .with_context(|| format!("reading the checksum of {name}"))?;
    let digest = text.split_whitespace().next().unwrap_or_default();
    if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("release {version}'s checksum of {name} isn't one: nothing was replaced");
    }
    Ok(Some(Asset {
        name,
        url,
        digest: digest.to_ascii_lowercase(),
    }))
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
    match (parse(latest), parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// A version, to compare. Tuples compare field by field, and `false < true`: at the same X.Y.Z, the release wins.
fn parse(version: &str) -> Option<(u64, u64, u64, bool, u64)> {
    let (number, test) = match version.split_once('-') {
        Some((number, test)) => (number, Some(test)),
        None => (version, None),
    };
    let mut parts = number.split('.').map(|p| p.parse::<u64>().ok());
    let (major, minor, patch) = (parts.next()??, parts.next()??, parts.next()??);
    let round = test
        .and_then(|t| t.rsplit('.').next()?.parse().ok())
        .unwrap_or(0);
    Some((major, minor, patch, test.is_none(), round))
}

/// Downloads and unpacks the archive into `work`, checks the new binary, and puts it in place.
async fn install(
    client: &reqwest::Client,
    asset: &Asset,
    work: &Path,
    target: &Path,
    version: &str,
) -> anyhow::Result<()> {
    let bytes = client
        .get(&asset.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("downloading {}", asset.name))?
        .bytes()
        .await
        .with_context(|| format!("downloading {}", asset.name))?;
    // Before anything is unpacked or run.
    let got = sha256_hex(&bytes);
    if got != asset.digest {
        bail!(
            "{} doesn't match its checksum (sha256 {got}, the release says {}): nothing was \
             replaced",
            asset.name,
            asset.digest
        );
    }
    let archive = work.join(asset.name);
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
