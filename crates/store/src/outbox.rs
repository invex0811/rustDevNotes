//! The queue of changes for the connected Google Sheet.
//!
//! The queue says *what* changed, not how: the current note, label or
//! project is read from its table when the queue is sent. There is at most
//! one row per thing; a new change replaces the row (with a new `id`), so a
//! send that was already under way never removes a change made after it
//! read the queue.

use devnotes_core::Timestamp;
use devnotes_core::labels::label_key;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::Result;

/// The project id the sheet uses for notes outside projects.
pub const NO_PROJECT: &str = "none";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutboxKind {
    Note,
    Label,
    Project,
}

impl OutboxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Note => "note",
            Self::Label => "label",
            Self::Project => "project",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "note" => Some(Self::Note),
            "label" => Some(Self::Label),
            "project" => Some(Self::Project),
            _ => None,
        }
    }
}

/// One change waiting to be sent.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboxEntry {
    /// Row id; changes every time the entry is replaced.
    pub id: i64,
    pub kind: OutboxKind,
    /// Note id, project id, or the label's lowercased name as it is in the
    /// sheet (the name before any rename).
    pub entity_id: String,
    pub change: Change,
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The note as it is now. `moved_from` is the project (`"none"` for no
    /// project) the sheet still has it in, when it has moved since.
    Note { moved_from: Option<String> },
    /// The label row named `entity_id` in the sheet becomes `name` (a rename
    /// or a new color), or is deleted (`None`).
    Label { name: Option<String> },
    /// The project as it is now.
    Project,
}

pub(crate) fn project_key(project_id: Option<&str>) -> &str {
    project_id.unwrap_or(NO_PROJECT)
}

fn replace(
    conn: &Connection,
    old_id: Option<i64>,
    kind: OutboxKind,
    entity_id: &str,
    payload: &Value,
) -> Result<()> {
    if let Some(id) = old_id {
        conn.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
    }
    let now = Timestamp::now().to_iso();
    conn.execute(
        "INSERT INTO outbox(entity, entity_id, payload, attempts, next_attempt_at, created_at) \
         VALUES (?1, ?2, ?3, 0, ?4, ?4)",
        params![kind.as_str(), entity_id, payload.to_string(), now],
    )?;
    Ok(())
}

/// Queues a note. `before` is the project the note had in the database
/// before this write (`None` for a new note).
pub(crate) fn enqueue_note(
    conn: &Connection,
    id: &str,
    before: Option<Option<&str>>,
    now_in: Option<&str>,
) -> Result<()> {
    let existing: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, payload FROM outbox WHERE entity = 'note' AND entity_id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let queued_from = existing.as_ref().and_then(|(_, payload)| {
        serde_json::from_str::<Value>(payload)
            .ok()?
            .get("from")?
            .as_str()
            .map(str::to_owned)
    });
    let target = project_key(now_in);
    let from = match queued_from {
        // The sheet still has it where it was when first queued.
        Some(from) => Some(from),
        // Not moved before: a move now leaves a copy in `before`. If the
        // note never reached the sheet, the soft delete there finds nothing.
        None => before
            .map(project_key)
            .filter(|old| *old != target)
            .map(str::to_owned),
    }
    .filter(|from| from != target);
    let payload = match from {
        Some(from) => json!({ "from": from }),
        None => json!({}),
    };
    replace(
        conn,
        existing.map(|(row, _)| row),
        OutboxKind::Note,
        id,
        &payload,
    )
}

pub(crate) fn enqueue_project(conn: &Connection, id: &str) -> Result<()> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM outbox WHERE entity = 'project' AND entity_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    replace(conn, existing, OutboxKind::Project, id, &json!({}))
}

/// Queues a label change: the label now called `current` (as far as the
/// queue knows) becomes `name`, or is deleted when `name` is `None`.
pub(crate) fn enqueue_label(conn: &Connection, current: &str, name: Option<&str>) -> Result<()> {
    let current_key = label_key(current);
    let entries: Vec<(i64, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, entity_id, payload FROM outbox WHERE entity = 'label' ORDER BY id",
        )?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    let queued_name = |payload: &str| -> Option<String> {
        serde_json::from_str::<Value>(payload)
            .ok()?
            .get("name")?
            .as_str()
            .map(str::to_owned)
    };
    // The entry whose label is now called `current`; failing that, a queued
    // deletion of a sheet row with that name, which this change undoes.
    let found = entries
        .iter()
        .find(|(_, _, payload)| queued_name(payload).is_some_and(|n| label_key(&n) == current_key))
        .or_else(|| {
            entries.iter().find(|(_, entity_id, payload)| {
                *entity_id == current_key && queued_name(payload).is_none()
            })
        });
    let (old_row, entity_id) = match found {
        Some((row, entity_id, _)) => (Some(*row), entity_id.clone()),
        None => (None, current_key),
    };
    replace(
        conn,
        old_row,
        OutboxKind::Label,
        &entity_id,
        &json!({ "name": name }),
    )
}

/// The sheet now has note `id` in `sheet_project`: a change queued after the
/// sent one moves it from there.
pub(crate) fn rebase_note(conn: &Connection, id: &str, sheet_project: &str) -> Result<()> {
    let current: Option<Option<String>> = conn
        .query_row("SELECT project_id FROM notes WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    let Some(current) = current else {
        return Ok(());
    };
    let payload = if project_key(current.as_deref()) == sheet_project {
        json!({})
    } else {
        json!({ "from": sheet_project })
    };
    conn.execute(
        "UPDATE outbox SET payload = ?2 WHERE entity = 'note' AND entity_id = ?1",
        params![id, payload.to_string()],
    )?;
    Ok(())
}

/// The sheet's label row `old_key` is now called `new_key`: a change queued
/// after the sent one finds it under the new name.
pub(crate) fn rebase_label(conn: &Connection, old_key: &str, new_key: &str) -> Result<()> {
    conn.execute(
        "UPDATE outbox SET entity_id = ?2 WHERE entity = 'label' AND entity_id = ?1",
        params![old_key, new_key],
    )?;
    Ok(())
}

pub(crate) fn load(conn: &Connection) -> Result<Vec<OutboxEntry>> {
    let mut stmt =
        conn.prepare("SELECT id, entity, entity_id, payload, attempts FROM outbox ORDER BY id")?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, u32>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, kind, entity_id, payload, attempts)| {
            let kind = OutboxKind::parse(&kind)?;
            let payload: Value = serde_json::from_str(&payload).unwrap_or(Value::Null);
            let text = |key: &str| payload.get(key).and_then(Value::as_str).map(str::to_owned);
            let change = match kind {
                OutboxKind::Note => Change::Note {
                    moved_from: text("from"),
                },
                OutboxKind::Label => Change::Label { name: text("name") },
                OutboxKind::Project => Change::Project,
            };
            Some(OutboxEntry {
                id,
                kind,
                entity_id,
                change,
                attempts,
            })
        })
        .collect())
}
