//! DevNotes local storage: one SQLite database per data source (`local.db`
//! without a spreadsheet), schema migrations, daily backups and the outbox of
//! changes for Google Sheets.
//!
//! The window and the `mcp` mode may open the same file at once, so the
//! database runs in WAL mode with a 5 second busy timeout and short
//! transactions.

mod backup;
mod schema;

use std::path::{Path, PathBuf};
use std::time::Duration;

use devnotes_core::labels::{is_same_label, label_key, remove_label, rename_label};
use devnotes_core::{
    CustomLabel, LabelColor, Note, NoteColor, Project, Role, Source, Status, Timestamp,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

pub use backup::{BACKUPS_KEPT, daily_backup};
pub use schema::MIGRATIONS;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database schema version {found} is newer than this program supports ({supported})")]
    TooNew { found: u32, supported: u32 },
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Name of the database used while no Google Sheet is connected.
pub const LOCAL_DB_FILE: &str = "local.db";

pub struct Store {
    conn: Connection,
    path: PathBuf,
}

const NOTE_COLUMNS: &str = "id, project_id, title, body, status, labels, color, pinned, \
     archived, deleted, solution, source, review, created_at, updated_at";

impl Store {
    /// Opens (creating if needed) the database and brings its schema up to date.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        schema::migrate(&mut conn)?;
        Ok(Self {
            conn,
            path: path.to_owned(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn schema_version(&self) -> Result<u32> {
        schema::current_version(&self.conn)
    }

    /// Changes whenever another connection commits; used to notice writes
    /// from the other process.
    pub fn data_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "data_version", |row| row.get(0))?)
    }

    /// Runs `f` in one write transaction taken up front (`BEGIN IMMEDIATE`),
    /// so a read and the write that depends on it cannot interleave with a
    /// write from the other process. Rolls back when `f` fails. Only the
    /// `&self` methods are available inside: they do not open transactions
    /// of their own.
    pub fn immediate<R, E: From<StoreError>>(
        &mut self,
        f: impl FnOnce(&Store) -> std::result::Result<R, E>,
    ) -> std::result::Result<R, E> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(StoreError::from)?;
        match f(self) {
            Ok(value) => {
                self.conn
                    .execute_batch("COMMIT")
                    .map_err(StoreError::from)?;
                Ok(value)
            }
            Err(err) => {
                if let Err(rollback) = self.conn.execute_batch("ROLLBACK") {
                    return Err(StoreError::from(rollback).into());
                }
                Err(err)
            }
        }
    }

    // ---- notes ----

    /// All notes, including deleted ones that are not purged yet.
    pub fn load_notes(&self) -> Result<Vec<Note>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {NOTE_COLUMNS} FROM notes"))?;
        let notes = stmt
            .query_map([], note_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(notes)
    }

    pub fn load_note(&self, id: &str) -> Result<Option<Note>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {NOTE_COLUMNS} FROM notes WHERE id = ?1"),
                [id],
                note_from_row,
            )
            .optional()?)
    }

    pub fn save_note(&self, note: &Note) -> Result<()> {
        upsert_note(&self.conn, note)
    }

    pub fn save_notes(&mut self, notes: &[Note]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for note in notes {
            upsert_note(&tx, note)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Physically removes notes that were deleted before `cutoff` and have
    /// nothing left to send to Google. Returns how many were removed.
    pub fn purge_deleted(&self, cutoff: Timestamp) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM notes WHERE deleted = 1 AND updated_at < ?1 \
             AND id NOT IN (SELECT entity_id FROM outbox WHERE entity = 'note')",
            [cutoff.to_iso()],
        )?)
    }

    // ---- labels ----

    pub fn load_labels(&self) -> Result<Vec<CustomLabel>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, color, created_at FROM labels")?;
        let labels = stmt
            .query_map([], |row| {
                Ok(CustomLabel {
                    name: row.get(0)?,
                    color: LabelColor::parse(&row.get::<_, String>(1)?).unwrap_or(LabelColor::Gray),
                    created_at: timestamp(&row.get::<_, String>(2)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(labels)
    }

    pub fn save_label(&self, label: &CustomLabel) -> Result<()> {
        self.conn.execute(
            "INSERT INTO labels(key, name, color, created_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(key) DO UPDATE SET name = excluded.name, color = excluded.color",
            params![
                label_key(&label.name),
                label.name,
                label.color.as_str(),
                label.created_at.to_iso()
            ],
        )?;
        Ok(())
    }

    /// Renames a label everywhere in one transaction. Notes keep their
    /// `updated_at`: renaming a label is not an edit of the note.
    pub fn rename_label(&mut self, from: &str, renamed: &CustomLabel) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM labels WHERE key = ?1", [label_key(from)])?;
        tx.execute(
            "INSERT OR REPLACE INTO labels(key, name, color, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                label_key(&renamed.name),
                renamed.name,
                renamed.color.as_str(),
                renamed.created_at.to_iso()
            ],
        )?;
        rewrite_note_labels(&tx, from, |labels| {
            rename_label(labels, from, &renamed.name)
        })?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a label and takes it off every note, keeping `updated_at`.
    pub fn delete_label(&mut self, name: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM labels WHERE key = ?1", [label_key(name)])?;
        rewrite_note_labels(&tx, name, |labels| remove_label(labels, name))?;
        tx.commit()?;
        Ok(())
    }

    // ---- projects ----

    pub fn load_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, spreadsheet_id, role, sort_order, added_at, removed FROM projects",
        )?;
        let projects = stmt
            .query_map([], |row| {
                Ok(Project {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    spreadsheet_id: row.get(2)?,
                    role: Role::parse(&row.get::<_, String>(3)?).unwrap_or(Role::Owner),
                    order: row.get(4)?,
                    added_at: timestamp(&row.get::<_, String>(5)?),
                    removed: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(projects)
    }

    pub fn save_project(&self, project: &Project) -> Result<()> {
        self.conn.execute(
            "INSERT INTO projects(id, name, spreadsheet_id, role, sort_order, added_at, removed) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, \
             spreadsheet_id = excluded.spreadsheet_id, role = excluded.role, \
             sort_order = excluded.sort_order, removed = excluded.removed",
            params![
                project.id,
                project.name,
                project.spreadsheet_id,
                project.role.as_str(),
                project.order,
                project.added_at.to_iso(),
                project.removed
            ],
        )?;
        Ok(())
    }

    // ---- meta ----

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Writes a compact copy of the database to `target` (`VACUUM INTO`).
    pub fn backup_to(&self, target: &Path) -> Result<()> {
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        self.conn
            .execute("VACUUM INTO ?1", [target.to_string_lossy()])?;
        Ok(())
    }
}

fn upsert_note(conn: &Connection, note: &Note) -> Result<()> {
    let labels = serde_json::to_string(&note.labels).unwrap_or_else(|_| "[]".to_owned());
    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO notes({NOTE_COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"
        ),
        params![
            note.id,
            note.project_id,
            note.title,
            note.body,
            note.status.as_str(),
            labels,
            note.color.as_str(),
            note.pinned,
            note.archived,
            note.deleted,
            note.solution,
            note.source.as_str(),
            if note.review_pending { "pending" } else { "" },
            note.created_at.to_iso(),
            note.updated_at.to_iso(),
        ],
    )?;
    Ok(())
}

/// Rewrites the `labels` column of every note that carries `name`.
fn rewrite_note_labels(
    conn: &Connection,
    name: &str,
    change: impl Fn(&[String]) -> Vec<String>,
) -> Result<()> {
    let rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare("SELECT id, labels FROM notes")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut update = conn.prepare("UPDATE notes SET labels = ?2 WHERE id = ?1")?;
    for (id, json) in rows {
        let labels = parse_labels(&json);
        if labels.iter().any(|l| is_same_label(l, name)) {
            let next = serde_json::to_string(&change(&labels)).unwrap_or_else(|_| "[]".to_owned());
            update.execute(params![id, next])?;
        }
    }
    Ok(())
}

fn parse_labels(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .collect()
}

/// Unreadable dates fall back to the Unix epoch instead of failing the load.
fn timestamp(text: &str) -> Timestamp {
    Timestamp::parse(text)
        .or_else(|| Timestamp::from_unix_millis(0))
        .unwrap_or_else(Timestamp::now)
}

/// Reads a row tolerantly: unknown values become the defaults the sheet format
/// prescribes (an unknown status is "new").
fn note_from_row(row: &Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get(0)?,
        project_id: row.get::<_, Option<String>>(1)?.filter(|id| !id.is_empty()),
        title: row.get(2)?,
        body: row.get(3)?,
        status: Status::parse(&row.get::<_, String>(4)?).unwrap_or(Status::New),
        labels: parse_labels(&row.get::<_, String>(5)?),
        color: NoteColor::parse(&row.get::<_, String>(6)?).unwrap_or(NoteColor::Default),
        pinned: row.get(7)?,
        archived: row.get(8)?,
        deleted: row.get(9)?,
        solution: row.get(10)?,
        source: Source::parse(&row.get::<_, String>(11)?).unwrap_or(Source::User),
        review_pending: row.get::<_, String>(12)? == "pending",
        created_at: timestamp(&row.get::<_, String>(13)?),
        updated_at: timestamp(&row.get::<_, String>(14)?),
    })
}

#[cfg(test)]
mod tests;
