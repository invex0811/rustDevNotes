//! Daily backups: one `VACUUM INTO` copy per day, the newest seven kept.

use std::path::{Path, PathBuf};

use time::Date;
use time::macros::format_description;

use crate::{Result, Store};

pub const BACKUPS_KEPT: usize = 7;

/// Makes today's backup of `store` in `dir` unless it already exists, then
/// deletes the oldest copies of this database beyond [`BACKUPS_KEPT`].
/// Returns the path of the new backup, if one was made.
pub fn daily_backup(store: &Store, dir: &Path, today: Date) -> Result<Option<PathBuf>> {
    let stem = store
        .path()
        .file_stem()
        .map_or_else(|| "db".to_owned(), |s| s.to_string_lossy().into_owned());
    let day = today
        .format(format_description!("[year]-[month]-[day]"))
        .unwrap_or_else(|_| today.to_string());
    let target = dir.join(format!("{stem}-{day}.db"));

    let made = if target.exists() {
        None
    } else {
        store.backup_to(&target)?;
        Some(target)
    };
    prune(dir, &stem)?;
    Ok(made)
}

/// Backup names end with an ISO date, so name order is date order.
fn prune(dir: &Path, stem: &str) -> Result<()> {
    let prefix = format!("{stem}-");
    let mut backups: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "db")
                && path.file_stem().is_some_and(|s| {
                    s.to_string_lossy()
                        .strip_prefix(&prefix)
                        .is_some_and(is_iso_date)
                })
        })
        .collect();
    backups.sort();
    let excess = backups.len().saturating_sub(BACKUPS_KEPT);
    for old in backups.into_iter().take(excess) {
        std::fs::remove_file(old)?;
    }
    Ok(())
}

fn is_iso_date(text: &str) -> bool {
    text.len() == 10
        && text.chars().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        })
}
