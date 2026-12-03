//! Where the program keeps its files.

use std::path::PathBuf;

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
