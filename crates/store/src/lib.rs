//! DevNotes local storage: one SQLite database per data source (`local.db`
//! without a spreadsheet), schema migrations, daily backups and the outbox of
//! changes for Google Sheets.
//!
//! The window and the `mcp` mode may open the same file at once, so the
//! database runs in WAL mode with a 5 second busy timeout and short
//! transactions.

mod backup;
mod outbox;
mod schema;

use std::path::{Path, PathBuf};
use std::time::Duration;

use devnotes_core::labels::{is_same_label, label_key, remove_label, rename_label};
use devnotes_core::{
    CustomLabel, LabelColor, Note, NoteColor, Project, Role, Source, Status, Timestamp,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

pub use backup::{BACKUPS_KEPT, daily_backup};
pub use outbox::{Change, NO_PROJECT, OutboxEntry, OutboxKind};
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

/// `meta` key: id of the personal spreadsheet this database belongs to. Its
/// presence turns on the outbox.
pub const META_SHEET_ID: &str = "sheet_id";
/// `meta` key: the script's time of the last successful `pull`.
pub const META_LAST_PULL: &str = "last_pull";

/// File name of the database of a connected personal spreadsheet.
pub fn sheet_db_file(spreadsheet_id: &str) -> String {
    let safe: String = spreadsheet_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    format!("sheet-{safe}.db")
}

pub struct Store {
    conn: Connection,
    path: PathBuf,
    /// The database belongs to a spreadsheet: user changes are queued.
    tracked: bool,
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
        let mut store = Self {
            conn,
            path: path.to_owned(),
            tracked: false,
        };
        store.tracked = store.meta(META_SHEET_ID)?.is_some();
        Ok(store)
    }

    /// Ties the database to a personal spreadsheet: from now on every change
    /// made through the `save_*` methods is queued for it.
    pub fn track_sheet(&mut self, spreadsheet_id: &str) -> Result<()> {
        self.set_meta(META_SHEET_ID, spreadsheet_id)?;
        self.tracked = true;
        Ok(())
    }

    pub fn is_tracked(&self) -> bool {
        self.tracked
    }

    /// Runs `f` in a write transaction taken up front, unless one is already
    /// open (inside [`Store::immediate`]).
    fn write<R>(&self, f: impl FnOnce(&Connection) -> Result<R>) -> Result<R> {
        if !self.conn.is_autocommit() {
            return f(&self.conn);
        }
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f(&self.conn) {
            Ok(value) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(value)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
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

    /// Saves a change made by the user (or the AI); queued for the sheet.
    pub fn save_note(&self, note: &Note) -> Result<()> {
        self.write(|conn| save_tracked_note(conn, note, self.tracked))
    }

    pub fn save_notes(&mut self, notes: &[Note]) -> Result<()> {
        self.write(|conn| {
            for note in notes {
                save_tracked_note(conn, note, self.tracked)?;
            }
            Ok(())
        })
    }

    /// Saves a note as the sheet has it; nothing is queued.
    pub fn apply_note(&self, note: &Note) -> Result<()> {
        upsert_note(&self.conn, note)
    }

    /// Removes a note the sheet no longer has; nothing is queued.
    pub fn remove_note(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM notes WHERE id = ?1", [id])?;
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

    /// Creates a label or changes its color; queued for the sheet.
    pub fn save_label(&self, label: &CustomLabel) -> Result<()> {
        self.write(|conn| {
            upsert_label(conn, label)?;
            if self.tracked {
                outbox::enqueue_label(conn, &label.name, Some(&label.name))?;
            }
            Ok(())
        })
    }

    /// Saves a label as the sheet has it; nothing is queued.
    pub fn apply_label(&self, label: &CustomLabel) -> Result<()> {
        upsert_label(&self.conn, label)
    }

    /// Removes a label the sheet no longer has; notes are left alone and
    /// nothing is queued.
    pub fn remove_label_row(&self, name: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM labels WHERE key = ?1", [label_key(name)])?;
        Ok(())
    }

    /// Renames a label everywhere in one transaction. Notes keep their
    /// `updated_at`: renaming a label is not an edit of the note.
    pub fn rename_label(&mut self, from: &str, renamed: &CustomLabel) -> Result<()> {
        self.write(|conn| {
            conn.execute("DELETE FROM labels WHERE key = ?1", [label_key(from)])?;
            conn.execute(
                "INSERT OR REPLACE INTO labels(key, name, color, created_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    label_key(&renamed.name),
                    renamed.name,
                    renamed.color.as_str(),
                    renamed.created_at.to_iso()
                ],
            )?;
            let changed = rewrite_note_labels(conn, from, |labels| {
                rename_label(labels, from, &renamed.name)
            })?;
            if self.tracked {
                outbox::enqueue_label(conn, from, Some(&renamed.name))?;
                enqueue_rewritten(conn, &changed)?;
            }
            Ok(())
        })
    }

    /// Deletes a label and takes it off every note, keeping `updated_at`.
    pub fn delete_label(&mut self, name: &str) -> Result<()> {
        self.write(|conn| {
            conn.execute("DELETE FROM labels WHERE key = ?1", [label_key(name)])?;
            let changed = rewrite_note_labels(conn, name, |labels| remove_label(labels, name))?;
            if self.tracked {
                outbox::enqueue_label(conn, name, None)?;
                enqueue_rewritten(conn, &changed)?;
            }
            Ok(())
        })
    }

    // ---- projects ----

    pub fn load_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, spreadsheet_id, role, sort_order, added_at, removed, shared FROM projects",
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
                    shared: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(projects)
    }

    /// Creates or changes a project; queued for the sheet.
    pub fn save_project(&self, project: &Project) -> Result<()> {
        self.write(|conn| {
            upsert_project(conn, project)?;
            if self.tracked {
                outbox::enqueue_project(conn, &project.id)?;
            }
            Ok(())
        })
    }

    /// Saves a project as the sheet has it; nothing is queued.
    pub fn apply_project(&self, project: &Project) -> Result<()> {
        upsert_project(&self.conn, project)
    }

    /// Removes a project the sheet no longer lists; nothing is queued.
    pub fn remove_project(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM projects WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- outbox ----

    /// Every queued change, oldest first.
    pub fn outbox(&self) -> Result<Vec<OutboxEntry>> {
        outbox::load(&self.conn)
    }

    pub fn outbox_len(&self) -> Result<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM outbox", [], |row| row.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// The changes were sent (or are settled otherwise).
    pub fn outbox_done(&self, ids: &[i64]) -> Result<()> {
        self.write(|conn| {
            let mut stmt = conn.prepare("DELETE FROM outbox WHERE id = ?1")?;
            for id in ids {
                stmt.execute([id])?;
            }
            Ok(())
        })
    }

    /// After sent changes are done: the sheet now has note `id` in
    /// `sheet_project` (`"none"` for no project). A change queued while the
    /// send was under way moves it from there.
    pub fn outbox_rebase_note(&self, id: &str, sheet_project: &str) -> Result<()> {
        outbox::rebase_note(&self.conn, id, sheet_project)
    }

    /// After sent changes are done: the sheet's label row named `old` is now
    /// named `new`.
    pub fn outbox_rebase_label(&self, old: &str, new: &str) -> Result<()> {
        outbox::rebase_label(&self.conn, &label_key(old), &label_key(new))
    }

    /// Sending failed: one more attempt, not before `next`.
    pub fn outbox_retry(&self, ids: &[i64], next: Timestamp) -> Result<()> {
        self.write(|conn| {
            let mut stmt = conn.prepare(
                "UPDATE outbox SET attempts = attempts + 1, next_attempt_at = ?2 WHERE id = ?1",
            )?;
            for id in ids {
                stmt.execute(params![id, next.to_iso()])?;
            }
            Ok(())
        })
    }

    /// When the earliest queued change may be sent.
    pub fn outbox_next_attempt(&self) -> Result<Option<Timestamp>> {
        let next: Option<String> =
            self.conn
                .query_row("SELECT MIN(next_attempt_at) FROM outbox", [], |row| {
                    row.get(0)
                })?;
        Ok(next.as_deref().and_then(Timestamp::parse))
    }

    /// Removes every note, label and project (after they were moved to a
    /// spreadsheet's database).
    pub fn clear_data(&mut self) -> Result<()> {
        self.write(|conn| {
            conn.execute_batch(
                "DELETE FROM notes; DELETE FROM labels; DELETE FROM projects; DELETE FROM outbox;",
            )?;
            Ok(())
        })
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

/// Saves a user change and queues it when the database is tracked.
fn save_tracked_note(conn: &Connection, note: &Note, tracked: bool) -> Result<()> {
    if !tracked {
        return upsert_note(conn, note);
    }
    let before: Option<Option<String>> = conn
        .query_row(
            "SELECT project_id FROM notes WHERE id = ?1",
            [&note.id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    upsert_note(conn, note)?;
    outbox::enqueue_note(
        conn,
        &note.id,
        before
            .as_ref()
            .map(|p| p.as_deref().filter(|id| !id.is_empty())),
        note.project_id.as_deref(),
    )
}

/// Queues notes whose labels were rewritten by a label rename or delete.
fn enqueue_rewritten(conn: &Connection, notes: &[(String, Option<String>)]) -> Result<()> {
    for (id, project) in notes {
        let project = project.as_deref();
        outbox::enqueue_note(conn, id, Some(project), project)?;
    }
    Ok(())
}

fn upsert_label(conn: &Connection, label: &CustomLabel) -> Result<()> {
    conn.execute(
        "INSERT INTO labels(key, name, color, created_at) VALUES (?1, ?2, ?3, ?4) \n         ON CONFLICT(key) DO UPDATE SET name = excluded.name, color = excluded.color",
        params![
            label_key(&label.name),
            label.name,
            label.color.as_str(),
            label.created_at.to_iso()
        ],
    )?;
    Ok(())
}

fn upsert_project(conn: &Connection, project: &Project) -> Result<()> {
    conn.execute(
        "INSERT INTO projects(id, name, spreadsheet_id, role, sort_order, added_at, removed, shared) \n         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \n         ON CONFLICT(id) DO UPDATE SET name = excluded.name, \n         spreadsheet_id = excluded.spreadsheet_id, role = excluded.role, \n         sort_order = excluded.sort_order, removed = excluded.removed, \n         shared = excluded.shared",
        params![
            project.id,
            project.name,
            project.spreadsheet_id,
            project.role.as_str(),
            project.order,
            project.added_at.to_iso(),
            project.removed,
            project.shared
        ],
    )?;
    Ok(())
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
/// Returns the ids and projects of the notes it changed.
fn rewrite_note_labels(
    conn: &Connection,
    name: &str,
    change: impl Fn(&[String]) -> Vec<String>,
) -> Result<Vec<(String, Option<String>)>> {
    let rows: Vec<(String, Option<String>, String)> = {
        let mut stmt = conn.prepare("SELECT id, project_id, labels FROM notes")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut update = conn.prepare("UPDATE notes SET labels = ?2 WHERE id = ?1")?;
    let mut changed = Vec::new();
    for (id, project, json) in rows {
        let labels = parse_labels(&json);
        if labels.iter().any(|l| is_same_label(l, name)) {
            let next = serde_json::to_string(&change(&labels)).unwrap_or_else(|_| "[]".to_owned());
            update.execute(params![id, next])?;
            changed.push((id, project.filter(|p| !p.is_empty())));
        }
    }
    Ok(changed)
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
