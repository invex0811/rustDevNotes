//! Where the program keeps its files.

use std::path::{Path, PathBuf};

use devnotes_sheets::Credentials;
use devnotes_sheets::credentials::DEFAULT_ACCOUNT;
use devnotes_store::{LOCAL_DB_FILE, sheet_db_file};

/// Overrides the data folder; used during development (`.devdata`).
pub const DATA_DIR_VAR: &str = "DEVNOTES_DATA_DIR";

/// `DEVNOTES_DATA_DIR` if set, otherwise `%APPDATA%\DevNotes`.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(DATA_DIR_VAR).filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    match std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        Some(appdata) => PathBuf::from(appdata).join("DevNotes"),
        None => PathBuf::from("DevNotes"),
    }
}

pub fn logs_dir(data: &std::path::Path) -> PathBuf {
    data.join("logs")
}

pub fn backups_dir(data: &std::path::Path) -> PathBuf {
    data.join("backups")
}

/// The Credential Manager account of this data folder: the usual one, or
/// one per `DEVNOTES_DATA_DIR`, so a development copy keeps its own
/// connection.
pub fn credential_account(data: &Path) -> String {
    if std::env::var_os(DATA_DIR_VAR).is_some_and(|v| !v.is_empty()) {
        format!("{}:{}", DEFAULT_ACCOUNT, data.display())
    } else {
        DEFAULT_ACCOUNT.to_owned()
    }
}

/// The database the window and `mcp` work with: the connected spreadsheet's
/// own database, or `local.db` when no spreadsheet is connected.
pub fn database(data: &std::path::Path, credentials: Option<&Credentials>) -> PathBuf {
    match credentials {
        Some(credentials) => data.join(sheet_db_file(&credentials.sheet_id)),
        None => data.join(LOCAL_DB_FILE),
    }
}

/// Databases of spreadsheets that are no longer connected. Disconnecting
/// removes them, unless a file was still open; then they go on next start.
pub fn stale_sheet_files(data: &std::path::Path, current: Option<&Path>) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(data) else {
        return Vec::new();
    };
    let current = current
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                return false;
            };
            let is_sheet_db = name.starts_with("sheet-")
                && [".db", ".db-wal", ".db-shm"]
                    .iter()
                    .any(|end| name.ends_with(end));
            let is_current = current
                .as_deref()
                .is_some_and(|current| name.starts_with(current));
            is_sheet_db && !is_current
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_other_sheet_databases_are_stale() {
        let dir = tempfile::TempDir::new().unwrap();
        for name in [
            "local.db",
            "sheet-a.db",
            "sheet-a.db-wal",
            "sheet-b.db",
            "sheet-b.db-wal",
            "sheet-b.db-shm",
            "settings.json",
        ] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let current = dir.path().join("sheet-a.db");
        let mut stale: Vec<String> = stale_sheet_files(dir.path(), Some(&current))
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        stale.sort();
        assert_eq!(stale, ["sheet-b.db", "sheet-b.db-shm", "sheet-b.db-wal"]);
        assert_eq!(stale_sheet_files(dir.path(), None).len(), 5);
    }
}
