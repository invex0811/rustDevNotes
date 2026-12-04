//! Updates from GitHub Releases. Only builds made by `release.yml` update
//! themselves (`DEVNOTES_UPDATES=1` at build time); a build from source
//! never does.
//!
//! While the program runs, a background thread asks GitHub for the latest
//! release soon after start and then once a day. A newer `DevNotes.exe` is
//! downloaded into `<data>\update\`, checked against the release's SHA-256
//! file and kept there. When the window closes, the running exe is renamed
//! to `*.old` (Windows allows renaming a running exe) and the new one is put
//! in its place. The next start removes the old file and says that the
//! program was updated.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const REPO: &str = "invex0811/rustDevNotes";
const ASSET: &str = "DevNotes.exe";
const SHA_ASSET: &str = "DevNotes.exe.sha256";

/// The first check waits for the window to settle.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// No release of this program is near this size; more is not a release.
const MAX_EXE_BYTES: u64 = 128 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);

/// Replaces the GitHub API address of the latest release, for testing the
/// updater against a local server.
pub const FEED_VAR: &str = "DEVNOTES_UPDATE_FEED";
/// Set to anything to keep an updating build from updating.
pub const OFF_VAR: &str = "DEVNOTES_NO_UPDATES";

/// This build updates itself.
pub fn enabled() -> bool {
    option_env!("DEVNOTES_UPDATES") == Some("1")
        && std::env::var_os(OFF_VAR).is_none_or(|v| v.is_empty())
}

fn feed_url() -> String {
    std::env::var(FEED_VAR)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| format!("https://api.github.com/repos/{REPO}/releases/latest"))
}

/// `v1.2.3` or `1.2.3`; anything with a suffix (`-beta`) is not a release.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

/// What the program needs from GitHub's answer about the latest release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// `1.2.3`, without the `v`.
    pub version: String,
    pub exe_url: String,
    pub sha_url: String,
}

pub fn release_from_json(text: &str) -> Option<Release> {
    let root: Value = serde_json::from_str(text).ok()?;
    if root.get("draft").and_then(Value::as_bool) == Some(true)
        || root.get("prerelease").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let tag = root.get("tag_name")?.as_str()?;
    let (major, minor, patch) = parse_version(tag)?;
    let asset = |name: &str| {
        root.get("assets")?
            .as_array()?
            .iter()
            .find(|a| a.get("name").and_then(Value::as_str) == Some(name))?
            .get("browser_download_url")?
            .as_str()
            .map(str::to_owned)
    };
    Some(Release {
        version: format!("{major}.{minor}.{patch}"),
        exe_url: asset(ASSET)?,
        sha_url: asset(SHA_ASSET)?,
    })
}

/// The hash in `DevNotes.exe.sha256`: `<64 hex digits>  DevNotes.exe`.
pub fn parse_sha256_file(text: &str) -> Option<String> {
    let hash = text.split_whitespace().next()?.to_ascii_lowercase();
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn file_sha256(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

/// `<data>\update`: the downloaded exe and what it is.
fn update_dir(data: &Path) -> PathBuf {
    data.join("update")
}

/// The downloaded exe, waiting for the window to close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    pub sha256: String,
    pub exe: PathBuf,
}

const STAGED_EXE: &str = "DevNotes.exe";
/// `<version> <sha256>` of the staged exe.
const STAGED_INFO: &str = "staged.txt";
/// The version just installed, for the message on the next start.
const INSTALLED_INFO: &str = "installed.txt";

pub fn staged(data: &Path) -> Option<Staged> {
    let dir = update_dir(data);
    let info = std::fs::read_to_string(dir.join(STAGED_INFO)).ok()?;
    let (version, sha256) = info.trim().split_once(' ')?;
    let exe = dir.join(STAGED_EXE);
    exe.is_file().then(|| Staged {
        version: version.to_owned(),
        sha256: sha256.to_owned(),
        exe,
    })
}

fn clear_staged(data: &Path) {
    let dir = update_dir(data);
    for name in [STAGED_INFO, STAGED_EXE] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

/// The old exe next to the running one, left by the last update.
fn old_path(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// Puts `new` in place of `exe`. The running exe can be renamed but not
/// overwritten, so it moves aside to `*.old` first and comes back if the
/// copy fails.
pub fn replace_exe(exe: &Path, new: &Path) -> std::io::Result<()> {
    let old = old_path(exe);
    // A leftover from an update whose exe was still running somewhere
    // (Claude Code's `mcp`); it is free by now or this fails.
    if old.exists() {
        std::fs::remove_file(&old)?;
    }
    std::fs::rename(exe, &old)?;
    if let Err(err) = std::fs::copy(new, exe) {
        let _ = std::fs::remove_file(exe);
        std::fs::rename(&old, exe)?;
        return Err(err);
    }
    Ok(())
}

/// Called when the window has closed: installs a staged update that is
/// newer than this build and still matches its hash.
pub fn install_staged(data: &Path) {
    let Some(staged) = staged(data) else { return };
    let current = env!("CARGO_PKG_VERSION");
    if !is_newer(&staged.version, current) {
        clear_staged(data);
        return;
    }
    match file_sha256(&staged.exe) {
        Ok(hash) if hash == staged.sha256 => {}
        Ok(_) => {
            tracing::warn!("the downloaded update changed on disk, dropping it");
            clear_staged(data);
            return;
        }
        Err(err) => {
            tracing::warn!("could not read the downloaded update: {err}");
            return;
        }
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            tracing::warn!("no path to the running exe: {err}");
            return;
        }
    };
    match replace_exe(&exe, &staged.exe) {
        Ok(()) => {
            tracing::info!(version = %staged.version, exe = %exe.display(), "update installed");
            let _ = std::fs::write(update_dir(data).join(INSTALLED_INFO), &staged.version);
            clear_staged(data);
        }
        // E.g. the exe lies in a folder the user may not write to. The
        // download stays; the next close tries again.
        Err(err) => tracing::warn!(exe = %exe.display(), "update not installed: {err}"),
    }
}

/// Called on start: removes the old exe and tells which version the last
/// close installed, if it is this one.
pub fn just_installed(data: &Path) -> Option<String> {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_path(&exe);
        if old.exists()
            && let Err(err) = std::fs::remove_file(&old)
        {
            // Still running as `mcp` for Claude Code; next start then.
            tracing::info!(path = %old.display(), "old exe not removed yet: {err}");
        }
    }
    let path = update_dir(data).join(INSTALLED_INFO);
    let version = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let version = version.trim().to_owned();
    (version == env!("CARGO_PKG_VERSION")).then_some(version)
}

/// Checks for updates in the background while the program runs.
/// `ready` gets the version once it is downloaded and checked.
pub fn start(data: PathBuf, ready: impl Fn(String) + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("update".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    tracing::warn!("updates off, no runtime: {err}");
                    return;
                }
            };
            std::thread::sleep(FIRST_CHECK_AFTER);
            loop {
                match runtime.block_on(check(&data)) {
                    Ok(Some(version)) => ready(version),
                    Ok(None) => {}
                    Err(err) => tracing::info!("update check failed: {err}"),
                }
                std::thread::sleep(CHECK_EVERY);
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("updates off, no thread: {err}");
    }
}

/// One check: the version that is downloaded and waiting, if any.
async fn check(data: &Path) -> Result<Option<String>, String> {
    devnotes_sheets::install_crypto();
    let http = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("DevNotes/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| err.to_string())?;
    let answer = get_text(&http, &feed_url()).await?;
    let Some(release) = release_from_json(&answer) else {
        return Err("no DevNotes.exe in the latest release".into());
    };
    if !is_newer(&release.version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    if let Some(staged) = staged(data)
        && staged.version == release.version
    {
        return Ok(Some(release.version));
    }
    let sha = parse_sha256_file(&get_text(&http, &release.sha_url).await?)
        .ok_or("the release's SHA-256 file is not a hash")?;
    let dir = update_dir(data);
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    clear_staged(data);
    let part = dir.join("DevNotes.exe.part");
    let got = download(&http, &release.exe_url, &part).await;
    let got = match got {
        Ok(hash) => hash,
        Err(err) => {
            let _ = std::fs::remove_file(&part);
            return Err(err);
        }
    };
    if got != sha {
        let _ = std::fs::remove_file(&part);
        return Err(format!("downloaded exe does not match its SHA-256 ({got})"));
    }
    std::fs::rename(&part, dir.join(STAGED_EXE)).map_err(|err| err.to_string())?;
    std::fs::write(dir.join(STAGED_INFO), format!("{} {sha}", release.version))
        .map_err(|err| err.to_string())?;
    tracing::info!(version = %release.version, "update downloaded, installs when the window closes");
    Ok(Some(release.version))
}

async fn get_text(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = http.get(url).send().await.map_err(|err| err.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status().as_u16()));
    }
    response.text().await.map_err(|err| err.to_string())
}

/// Streams the file to `to` and returns its SHA-256.
async fn download(http: &reqwest::Client, url: &str, to: &Path) -> Result<String, String> {
    let mut response = http.get(url).send().await.map_err(|err| err.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status().as_u16()));
    }
    let mut file = std::fs::File::create(to).map_err(|err| err.to_string())?;
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    while let Some(chunk) = response.chunk().await.map_err(|err| err.to_string())? {
        size += chunk.len() as u64;
        if size > MAX_EXE_BYTES {
            return Err("the download is too large for DevNotes.exe".into());
        }
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(|err| err.to_string())?;
    }
    file.sync_all().map_err(|err| err.to_string())?;
    Ok(hex(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("10.0.1"), Some((10, 0, 1)));
        for text in ["", "v1.2", "1.2.3.4", "1.2.3-beta", "v1.x.3"] {
            assert_eq!(parse_version(text), None, "{text}");
        }
        assert!(is_newer("v1.10.0", "1.9.9"));
        assert!(is_newer("v2.0.0", "1.99.99"));
        assert!(!is_newer("v1.0.0", "1.0.0"));
        assert!(!is_newer("v0.9.0", "1.0.0"));
        assert!(!is_newer("nightly", "1.0.0"));
    }

    fn release_json(tag: &str, prerelease: bool, assets: &[&str]) -> String {
        let assets: Vec<Value> = assets
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "browser_download_url": format!("https://github.com/{REPO}/releases/download/{tag}/{name}"),
                })
            })
            .collect();
        serde_json::json!({
            "tag_name": tag,
            "draft": false,
            "prerelease": prerelease,
            "assets": assets,
        })
        .to_string()
    }

    #[test]
    fn the_release_names_both_files() {
        let release = release_from_json(&release_json("v1.1.0", false, &[SHA_ASSET, ASSET]));
        assert_eq!(
            release,
            Some(Release {
                version: "1.1.0".into(),
                exe_url: format!("https://github.com/{REPO}/releases/download/v1.1.0/DevNotes.exe"),
                sha_url: format!(
                    "https://github.com/{REPO}/releases/download/v1.1.0/DevNotes.exe.sha256"
                ),
            })
        );
        assert_eq!(
            release_from_json(&release_json("v1.1.0", true, &[SHA_ASSET, ASSET])),
            None
        );
        assert_eq!(
            release_from_json(&release_json("v1.1.0", false, &[ASSET])),
            None
        );
        assert_eq!(release_from_json("{\"message\": \"Not Found\"}"), None);
        assert_eq!(release_from_json("<html>"), None);
    }

    #[test]
    fn the_hash_file_is_read_as_release_yml_writes_it() {
        let hash = "a".repeat(64);
        assert_eq!(
            parse_sha256_file(&format!("{hash}  DevNotes.exe\r\n")),
            Some(hash.clone())
        );
        assert_eq!(parse_sha256_file(&"B".repeat(64)), Some("b".repeat(64)));
        assert_eq!(parse_sha256_file("abc  DevNotes.exe"), None);
        assert_eq!(parse_sha256_file(&"g".repeat(64)), None);
        assert_eq!(parse_sha256_file(""), None);
    }

    #[test]
    fn the_exe_is_replaced_and_the_old_one_kept_aside() {
        let dir = tempfile::TempDir::new().unwrap();
        let exe = dir.path().join("DevNotes.exe");
        let new = dir.path().join("new.exe");
        std::fs::write(&exe, "old build").unwrap();
        std::fs::write(&new, "new build").unwrap();
        replace_exe(&exe, &new).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new build");
        assert_eq!(
            std::fs::read_to_string(old_path(&exe)).unwrap(),
            "old build"
        );

        // The next update replaces the leftover too.
        std::fs::write(&new, "newer build").unwrap();
        replace_exe(&exe, &new).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "newer build");
        assert_eq!(
            std::fs::read_to_string(old_path(&exe)).unwrap(),
            "new build"
        );
    }

    #[test]
    fn a_failed_copy_puts_the_old_exe_back() {
        let dir = tempfile::TempDir::new().unwrap();
        let exe = dir.path().join("DevNotes.exe");
        std::fs::write(&exe, "old build").unwrap();
        let missing = dir.path().join("missing.exe");
        assert!(replace_exe(&exe, &missing).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old build");
        assert!(!old_path(&exe).exists());
    }

    #[test]
    fn a_staged_update_is_found_and_its_hash_checked() {
        let dir = tempfile::TempDir::new().unwrap();
        let data = dir.path();
        assert_eq!(staged(data), None);
        let update = update_dir(data);
        std::fs::create_dir_all(&update).unwrap();
        std::fs::write(update.join(STAGED_EXE), "new build").unwrap();
        let hash = file_sha256(&update.join(STAGED_EXE)).unwrap();
        // SHA-256 of "new build".
        assert_eq!(hash.len(), 64);
        std::fs::write(update.join(STAGED_INFO), format!("9.9.9 {hash}\n")).unwrap();
        assert_eq!(
            staged(data),
            Some(Staged {
                version: "9.9.9".into(),
                sha256: hash,
                exe: update.join(STAGED_EXE),
            })
        );
        clear_staged(data);
        assert_eq!(staged(data), None);
    }

    #[test]
    fn the_sha256_is_the_standard_one() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("abc");
        std::fs::write(&path, "abc").unwrap();
        assert_eq!(
            file_sha256(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
