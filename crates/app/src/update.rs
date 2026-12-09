//! Updates from GitHub Releases. Only builds made by `release.yml` update
//! themselves (`DEVNOTES_UPDATES=1` at build time); a build from source
//! never does.
//!
//! A background thread asks GitHub for the latest release soon after start,
//! then once a day, and at once when "Проверить обновления" is pressed. A
//! newer `DevNotesSetup.exe` is downloaded into `<data>\update\`, checked
//! against the release's SHA-256 file and kept there. It runs silently when
//! the window closes, or right away with "Перезапустить и обновить", which
//! also starts the new version (see `installer/devnotes.iss`). The next
//! start sees that the downloaded version is its own, says the program was
//! updated and removes the setup.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const REPO: &str = "invex0811/rustDevNotes";
const ASSET: &str = "DevNotesSetup.exe";
const SHA_ASSET: &str = "DevNotesSetup.exe.sha256";

/// The first check waits for the window to settle.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// No setup of this program is near this size; more is not a release.
const MAX_SETUP_BYTES: u64 = 128 * 1024 * 1024;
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
    pub setup_url: String,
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
        setup_url: asset(ASSET)?,
        sha_url: asset(SHA_ASSET)?,
    })
}

/// The hash in `DevNotesSetup.exe.sha256`: `<64 hex digits>  DevNotesSetup.exe`.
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

/// `<data>\update`: the downloaded setup and what it is.
fn update_dir(data: &Path) -> PathBuf {
    data.join("update")
}

/// The downloaded setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    pub sha256: String,
    pub setup: PathBuf,
}

const STAGED_SETUP: &str = "DevNotesSetup.exe";
/// `<version> <sha256>` of the staged setup.
const STAGED_INFO: &str = "staged.txt";

pub fn staged(data: &Path) -> Option<Staged> {
    let dir = update_dir(data);
    let info = std::fs::read_to_string(dir.join(STAGED_INFO)).ok()?;
    let (version, sha256) = info.trim().split_once(' ')?;
    let setup = dir.join(STAGED_SETUP);
    setup.is_file().then(|| Staged {
        version: version.to_owned(),
        sha256: sha256.to_owned(),
        setup,
    })
}

fn clear_staged(data: &Path) {
    let dir = update_dir(data);
    for name in [STAGED_INFO, STAGED_SETUP] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

/// The staged setup, if it is newer than `current` and still matches its
/// hash. One that is not newer is removed.
fn ready_for(data: &Path, current: &str) -> Option<Staged> {
    let staged = staged(data)?;
    if !is_newer(&staged.version, current) {
        clear_staged(data);
        return None;
    }
    match file_sha256(&staged.setup) {
        Ok(hash) if hash == staged.sha256 => Some(staged),
        Ok(_) => {
            tracing::warn!("the downloaded setup changed on disk, dropping it");
            clear_staged(data);
            None
        }
        Err(err) => {
            tracing::warn!("could not read the downloaded setup: {err}");
            None
        }
    }
}

/// The downloaded update, ready to install.
pub fn ready(data: &Path) -> Option<Staged> {
    ready_for(data, env!("CARGO_PKG_VERSION"))
}

/// The arguments for a silent update. The setup waits for `pid` to end, so
/// the new version never meets the old window's instance lock.
pub fn setup_args(pid: u32, relaunch: bool, log: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]
        .into_iter()
        .map(OsString::from)
        .collect();
    args.push(format!("/WAITPID={pid}").into());
    if relaunch {
        args.push("/RELAUNCH".into());
    }
    let mut log_arg = OsString::from("/LOG=");
    log_arg.push(log);
    args.push(log_arg);
    args
}

/// Starts the staged setup silently; call it as the last thing before the
/// process ends. `relaunch` starts the new version once it is installed.
pub fn install(staged: &Staged, data: &Path, relaunch: bool) -> bool {
    let log = crate::paths::logs_dir(data).join("setup.log");
    let args = setup_args(std::process::id(), relaunch, &log);
    match std::process::Command::new(&staged.setup).args(args).spawn() {
        Ok(_) => {
            tracing::info!(version = %staged.version, relaunch, "update setup started");
            true
        }
        Err(err) => {
            tracing::warn!("could not start the update setup: {err}");
            false
        }
    }
}

/// Removes the exes the setup moved aside (`DevNotes.exe.old`,
/// `DevNotes.exe.1.old`) while they were still running.
fn remove_old_exes(dir: &Path, exe_name: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = exe_name.to_lowercase();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.starts_with(&prefix)
            && name.ends_with(".old")
            && let Err(err) = std::fs::remove_file(entry.path())
        {
            // Still running as `mcp` for Claude Code; next start then.
            tracing::info!(path = %entry.path().display(), "old exe not removed yet: {err}");
        }
    }
}

/// What the start learns about the last update: the version it installed,
/// if it is `current`. A staged setup that is not newer is done with.
fn installed_now(data: &Path, current: &str) -> Option<String> {
    let staged = staged(data)?;
    if is_newer(&staged.version, current) {
        return None;
    }
    clear_staged(data);
    (staged.version == current).then_some(staged.version)
}

/// Called on start: cleans up after the last update and tells which
/// version it installed, if it is this one.
pub fn just_installed(data: &Path) -> Option<String> {
    if let Ok(exe) = std::env::current_exe()
        && let (Some(dir), Some(name)) = (exe.parent(), exe.file_name())
    {
        remove_old_exes(dir, &name.to_string_lossy());
    }
    installed_now(data, env!("CARGO_PKG_VERSION"))
}

/// Where a check stands, for the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Checking,
    Downloading(String),
    /// Nothing newer than this build.
    Latest,
    /// This version is downloaded, checked and ready to install.
    Ready(String),
    Failed,
}

/// Asks the background thread for a check now.
pub struct Checker {
    now: mpsc::Sender<()>,
}

impl Checker {
    pub fn check_now(&self) {
        let _ = self.now.send(());
    }
}

/// Checks for updates in the background while the program runs. `report`
/// gets each step and whether the user asked for this check.
pub fn start(data: PathBuf, report: impl Fn(Progress, bool) + Send + 'static) -> Option<Checker> {
    let (now, asked) = mpsc::channel();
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
            let mut wait = FIRST_CHECK_AFTER;
            loop {
                let by_user = match asked.recv_timeout(wait) {
                    Ok(()) => true,
                    Err(mpsc::RecvTimeoutError::Timeout) => false,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                };
                // Presses during the last check ask for nothing more.
                while asked.try_recv().is_ok() {}
                report(Progress::Checking, by_user);
                let downloading =
                    |version: &str| report(Progress::Downloading(version.to_owned()), by_user);
                match runtime.block_on(check(&data, &downloading)) {
                    Ok(Some(version)) => report(Progress::Ready(version), by_user),
                    Ok(None) => report(Progress::Latest, by_user),
                    Err(err) => {
                        tracing::info!("update check failed: {err}");
                        report(Progress::Failed, by_user);
                    }
                }
                wait = CHECK_EVERY;
            }
        });
    match spawned {
        Ok(_) => Some(Checker { now }),
        Err(err) => {
            tracing::warn!("updates off, no thread: {err}");
            None
        }
    }
}

/// One check: the version that is downloaded and waiting, if any.
async fn check(data: &Path, downloading: &dyn Fn(&str)) -> Result<Option<String>, String> {
    devnotes_sheets::install_crypto();
    let http = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("DevNotes/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| err.to_string())?;
    let answer = get_text(&http, &feed_url()).await?;
    let Some(release) = release_from_json(&answer) else {
        return Err(format!("no {ASSET} in the latest release"));
    };
    if !is_newer(&release.version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    if let Some(staged) = ready(data)
        && staged.version == release.version
    {
        return Ok(Some(release.version));
    }
    let sha = parse_sha256_file(&get_text(&http, &release.sha_url).await?)
        .ok_or("the release's SHA-256 file is not a hash")?;
    downloading(&release.version);
    let dir = update_dir(data);
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    clear_staged(data);
    let part = dir.join("DevNotesSetup.exe.part");
    let got = match download(&http, &release.setup_url, &part).await {
        Ok(hash) => hash,
        Err(err) => {
            let _ = std::fs::remove_file(&part);
            return Err(err);
        }
    };
    if got != sha {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "downloaded setup does not match its SHA-256 ({got})"
        ));
    }
    std::fs::rename(&part, dir.join(STAGED_SETUP)).map_err(|err| err.to_string())?;
    std::fs::write(dir.join(STAGED_INFO), format!("{} {sha}", release.version))
        .map_err(|err| err.to_string())?;
    tracing::info!(version = %release.version, "update downloaded");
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
        if size > MAX_SETUP_BYTES {
            return Err(format!("the download is too large for {ASSET}"));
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
    fn the_release_names_the_setup_and_its_hash() {
        let release = release_from_json(&release_json("v1.1.0", false, &[SHA_ASSET, ASSET]));
        assert_eq!(
            release,
            Some(Release {
                version: "1.1.0".into(),
                setup_url: format!(
                    "https://github.com/{REPO}/releases/download/v1.1.0/DevNotesSetup.exe"
                ),
                sha_url: format!(
                    "https://github.com/{REPO}/releases/download/v1.1.0/DevNotesSetup.exe.sha256"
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
        // A release with only the bare exe, as v1.0.0 had, is not one.
        assert_eq!(
            release_from_json(&release_json(
                "v1.1.0",
                false,
                &["DevNotes.exe", "DevNotes.exe.sha256"]
            )),
            None
        );
        assert_eq!(release_from_json("{\"message\": \"Not Found\"}"), None);
        assert_eq!(release_from_json("<html>"), None);
    }

    #[test]
    fn the_hash_file_is_read_as_release_yml_writes_it() {
        let hash = "a".repeat(64);
        assert_eq!(
            parse_sha256_file(&format!("{hash}  DevNotesSetup.exe\r\n")),
            Some(hash.clone())
        );
        assert_eq!(parse_sha256_file(&"B".repeat(64)), Some("b".repeat(64)));
        assert_eq!(parse_sha256_file("abc  DevNotesSetup.exe"), None);
        assert_eq!(parse_sha256_file(&"g".repeat(64)), None);
        assert_eq!(parse_sha256_file(""), None);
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

    /// Stages `content` as `version`, recorded with the hash of `hashed`.
    fn stage(data: &Path, version: &str, content: &str, hashed: &str) {
        let dir = update_dir(data);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(STAGED_SETUP), hashed).unwrap();
        let hash = file_sha256(&dir.join(STAGED_SETUP)).unwrap();
        std::fs::write(dir.join(STAGED_SETUP), content).unwrap();
        std::fs::write(dir.join(STAGED_INFO), format!("{version} {hash}\n")).unwrap();
    }

    fn staged_now(data: &Path) -> Option<String> {
        staged(data).map(|s| s.version)
    }

    #[test]
    fn only_a_newer_intact_setup_is_ready() {
        let dir = tempfile::TempDir::new().unwrap();
        let data = dir.path();
        assert_eq!(ready_for(data, "1.0.0"), None);

        stage(data, "1.1.0", "setup", "setup");
        let staged = ready_for(data, "1.0.0").unwrap();
        assert_eq!(staged.version, "1.1.0");
        assert_eq!(staged.setup, update_dir(data).join(STAGED_SETUP));

        // Not newer: removed.
        assert_eq!(ready_for(data, "1.1.0"), None);
        assert_eq!(staged_now(data), None);

        // Changed on disk since it was checked: removed.
        stage(data, "1.1.0", "tampered", "setup");
        assert_eq!(ready_for(data, "1.0.0"), None);
        assert_eq!(staged_now(data), None);
    }

    #[test]
    fn the_start_after_an_update_reports_it_once() {
        let dir = tempfile::TempDir::new().unwrap();
        let data = dir.path();
        assert_eq!(installed_now(data, "1.1.0"), None);

        // The setup has not run yet (or failed): keep it for the next try.
        stage(data, "1.1.0", "setup", "setup");
        assert_eq!(installed_now(data, "1.0.0"), None);
        assert_eq!(staged_now(data), Some("1.1.0".into()));

        // It ran: this is the version it installed.
        assert_eq!(installed_now(data, "1.1.0"), Some("1.1.0".into()));
        assert_eq!(staged_now(data), None);
        assert_eq!(installed_now(data, "1.1.0"), None);

        // An older leftover is dropped without a word.
        stage(data, "1.0.5", "setup", "setup");
        assert_eq!(installed_now(data, "1.1.0"), None);
        assert_eq!(staged_now(data), None);
    }

    #[test]
    fn the_setup_runs_silently_and_waits_for_the_window() {
        let log = Path::new(r"C:\Users\A B\AppData\Roaming\DevNotes\logs\setup.log");
        let args = |relaunch| -> Vec<String> {
            setup_args(42, relaunch, log)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(
            args(true),
            [
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/WAITPID=42",
                "/RELAUNCH",
                r"/LOG=C:\Users\A B\AppData\Roaming\DevNotes\logs\setup.log",
            ]
        );
        assert!(!args(false).iter().any(|a| a == "/RELAUNCH"));
    }

    #[test]
    fn old_exes_moved_aside_are_removed() {
        let dir = tempfile::TempDir::new().unwrap();
        for name in [
            "DevNotes.exe",
            "DevNotes.exe.old",
            "DevNotes.exe.1.old",
            "notes.old",
            "LICENSE.txt",
        ] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        remove_old_exes(dir.path(), "devnotes.exe");
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["DevNotes.exe", "LICENSE.txt", "notes.old"]);
    }
}
