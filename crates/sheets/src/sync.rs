//! Moving changes between the database and the spreadsheet: `push` sends the
//! queue, `pull` brings the sheet's rows in, `migrate` moves notes made
//! without a spreadsheet into its database.

use std::collections::{HashMap, HashSet};

use devnotes_core::labels::{is_same_label, label_key};
use devnotes_core::project::is_shared;
use devnotes_core::sheet_rows::{
    label_to_row, note_to_row, prefer_note, project_to_row, row_to_label, row_to_note,
    row_to_project,
};
use devnotes_core::{CustomLabel, Note, Project, Timestamp};
use devnotes_store::{Change, META_LAST_PULL, NO_PROJECT, OutboxKind, Store, StoreError};
use serde_json::{Map, Value, json};

use crate::client::{Api, SyncError};

/// `pull` asks for notes edited a little before the last pull: clocks of
/// computers and of Google differ, and a slow push may land late.
pub const PULL_MARGIN_MS: i64 = 10 * 60 * 1000;
/// Changes sent in one call. Apps Script stops a call after 6 minutes.
pub const MAX_BATCH: usize = 500;
/// Meta key: JSON array of the ids of projects whose spreadsheets the script
/// could not open on the last pull (access taken away, file deleted).
pub const META_UNAVAILABLE: &str = "unavailable_projects";

/// The ids in [`META_UNAVAILABLE`].
pub fn unavailable_projects(store: &Store) -> Vec<String> {
    store
        .meta(META_UNAVAILABLE)
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}
const RETRY_FIRST_MS: i64 = 5_000;
/// The longest pause between attempts.
pub const RETRY_MAX_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The pause before attempt number `attempts + 1`: 5 s, 10 s, 20 s … 5 min.
pub fn retry_delay_ms(attempts: u32) -> i64 {
    (RETRY_FIRST_MS << attempts.min(6)).min(RETRY_MAX_MS)
}

fn project_key(project_id: Option<&str>) -> &str {
    project_id.unwrap_or(NO_PROJECT)
}

fn project_id(key: &str) -> Option<String> {
    (key != NO_PROJECT && !key.is_empty()).then(|| key.to_owned())
}

pub(crate) fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn rows(value: &Value, key: &str) -> Vec<Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

// ---------------------------------------------------------------------------
// ping

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PingInfo {
    pub spreadsheet_id: String,
    pub name: String,
}

pub async fn ping<A: Api>(api: &A) -> Result<PingInfo, SyncError> {
    let data = api.call("ping", json!({})).await?;
    let spreadsheet_id = text(&data, "spreadsheet_id");
    if spreadsheet_id.is_empty() {
        return Err(SyncError::BadResponse("нет spreadsheet_id".to_owned()));
    }
    Ok(PingInfo {
        spreadsheet_id,
        name: text(&data, "name"),
    })
}

// ---------------------------------------------------------------------------
// push

#[derive(Debug, Default, Clone, PartialEq)]
pub struct PushReport {
    /// Changes the sheet accepted (or already had in a newer form).
    pub sent: usize,
    /// Changes the script could not write, with its reason.
    pub failed: Vec<String>,
    /// Something in the database changed: a newer row came back or a new
    /// project got its spreadsheet.
    pub changed: bool,
}

/// One queued change as it goes into the request.
struct Sent {
    entry: i64,
    kind: OutboxKind,
    /// What the script reports in `failed`: note id, label name, project id.
    id: String,
    /// For notes: the project the note was written to.
    project: String,
    /// For labels: the new name, when it is not a deletion.
    renamed_to: Option<String>,
}

/// Sends up to [`MAX_BATCH`] queued changes in one call.
pub async fn push<A: Api>(api: &A, store: &mut Store) -> Result<PushReport, Error> {
    let entries = store.outbox()?;
    if entries.is_empty() {
        return Ok(PushReport::default());
    }
    let labels = store.load_labels()?;
    let projects = store.load_projects()?;

    let mut sent = Vec::new();
    let mut settled = Vec::new();
    let (mut notes_out, mut labels_out, mut projects_out) = (Vec::new(), Vec::new(), Vec::new());
    let mut max_attempts = 0;
    for entry in entries.into_iter().take(MAX_BATCH) {
        max_attempts = max_attempts.max(entry.attempts);
        match &entry.change {
            Change::Note { moved_from } => {
                let Some(note) = store.load_note(&entry.entity_id)? else {
                    settled.push(entry.id);
                    continue;
                };
                let project = project_key(note.project_id.as_deref()).to_owned();
                let mut item = json!({ "project": project, "row": note_to_row(&note) });
                if let Some(from) = moved_from {
                    item["from"] = json!(from);
                }
                notes_out.push(item);
                sent.push(Sent {
                    entry: entry.id,
                    kind: OutboxKind::Note,
                    id: entry.entity_id,
                    project,
                    renamed_to: None,
                });
            }
            Change::Label { name } => {
                let row = name
                    .as_deref()
                    .and_then(|name| labels.iter().find(|l| is_same_label(&l.name, name)));
                labels_out.push(json!({
                    "name": entry.entity_id,
                    "row": row.map(label_to_row),
                }));
                sent.push(Sent {
                    entry: entry.id,
                    kind: OutboxKind::Label,
                    id: entry.entity_id,
                    project: String::new(),
                    renamed_to: row.map(|l| l.name.clone()),
                });
            }
            Change::Project => {
                let Some(project) = projects.iter().find(|p| p.id == entry.entity_id) else {
                    settled.push(entry.id);
                    continue;
                };
                projects_out.push(json!({ "row": project_to_row(project) }));
                sent.push(Sent {
                    entry: entry.id,
                    kind: OutboxKind::Project,
                    id: entry.entity_id,
                    project: String::new(),
                    renamed_to: None,
                });
            }
        }
    }
    if !settled.is_empty() {
        store.outbox_done(&settled)?;
    }
    if sent.is_empty() {
        return Ok(PushReport::default());
    }

    let request = json!({ "notes": notes_out, "labels": labels_out, "projects": projects_out });
    let data = match api.call("push", request).await {
        Ok(data) => data,
        Err(err) => {
            let ids: Vec<i64> = sent.iter().map(|s| s.entry).collect();
            let next = Timestamp::now().add_millis(retry_delay_ms(max_attempts));
            store.outbox_retry(&ids, next)?;
            return Err(err.into());
        }
    };
    store.immediate(|s| settle_push(s, &sent, &data))
}

fn settle_push(store: &Store, sent: &[Sent], data: &Value) -> Result<PushReport, Error> {
    let mut report = PushReport::default();
    let kind_of = |text: &str| match text {
        "note" => Some(OutboxKind::Note),
        "label" => Some(OutboxKind::Label),
        "project" => Some(OutboxKind::Project),
        _ => None,
    };
    let failed: HashMap<(OutboxKind, String), String> = rows(data, "failed")
        .iter()
        .filter_map(|item| {
            let kind = kind_of(&text(item, "kind"))?;
            Some(((kind, text(item, "id")), text(item, "error")))
        })
        .collect();

    let (mut done, mut retry) = (Vec::new(), Vec::new());
    for item in sent {
        match failed.get(&(item.kind, item.id.clone())) {
            Some(error) => {
                retry.push(item.entry);
                report.failed.push(error.clone());
            }
            None => done.push(item.entry),
        }
    }
    store.outbox_done(&done)?;
    report.sent = done.len();
    if !retry.is_empty() {
        let attempts = store
            .outbox()?
            .iter()
            .filter(|e| retry.contains(&e.id))
            .map(|e| e.attempts)
            .max()
            .unwrap_or(0);
        store.outbox_retry(
            &retry,
            Timestamp::now().add_millis(retry_delay_ms(attempts)),
        )?;
    }

    // Changes queued while this push was under way start from what the
    // sheet has now.
    for item in sent.iter().filter(|item| done.contains(&item.entry)) {
        match item.kind {
            OutboxKind::Note => store.outbox_rebase_note(&item.id, &item.project)?,
            OutboxKind::Label => {
                if let Some(name) = &item.renamed_to {
                    store.outbox_rebase_label(&item.id, name)?;
                }
            }
            OutboxKind::Project => {}
        }
    }

    // New projects got their spreadsheets.
    let local: Vec<Project> = store.load_projects()?;
    for row in rows(data, "projects") {
        let Some(written) = object(&row).and_then(row_to_project) else {
            continue;
        };
        if let Some(project) = local.iter().find(|p| p.id == written.id)
            && project.spreadsheet_id != written.spreadsheet_id
        {
            let mut project = project.clone();
            project.spreadsheet_id = written.spreadsheet_id;
            store.apply_project(&project)?;
            report.changed = true;
        }
    }

    // The sheet had a newer version: it wins, unless the note was edited
    // again meanwhile (then the next push carries the newer edit).
    let queued = queued_notes(store)?;
    for item in rows(data, "newer") {
        let project = text(&item, "project");
        let Some(note) = item
            .get("row")
            .and_then(object)
            .and_then(|row| row_to_note(row, project_id(&project)))
        else {
            continue;
        };
        if !queued.contains(&note.id) {
            store.apply_note(&note)?;
            report.changed = true;
        }
    }
    Ok(report)
}

fn queued_notes(store: &Store) -> Result<HashSet<String>, StoreError> {
    Ok(store
        .outbox()?
        .into_iter()
        .filter(|e| e.kind == OutboxKind::Note)
        .map(|e| e.entity_id)
        .collect())
}

// ---------------------------------------------------------------------------
// pull

/// The sheet's rows as `pull` returned them, already read.
#[derive(Debug, Clone, PartialEq)]
pub struct Pulled {
    pub server_time: Timestamp,
    /// Every note was sent, not only the recent ones.
    pub full: bool,
    pub notes: Vec<Note>,
    pub labels: Vec<CustomLabel>,
    pub projects: Vec<Project>,
    /// Projects whose spreadsheets the script could not open.
    pub unavailable: Vec<String>,
}

pub fn parse_pull(data: &Value) -> Result<Pulled, SyncError> {
    let server_time = Timestamp::parse(&text(data, "server_time"))
        .ok_or_else(|| SyncError::BadResponse("нет server_time".to_owned()))?;
    // The same note can come from two spreadsheets after a move.
    let mut notes: Vec<Note> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for item in rows(data, "notes") {
        let project = text(&item, "project");
        let Some(note) = item
            .get("row")
            .and_then(object)
            .and_then(|row| row_to_note(row, project_id(&project)))
        else {
            continue;
        };
        match positions.get(&note.id) {
            Some(&at) => notes[at] = prefer_note(&notes[at], &note).clone(),
            None => {
                positions.insert(note.id.clone(), notes.len());
                notes.push(note);
            }
        }
    }
    let mut labels: Vec<CustomLabel> = Vec::new();
    for row in rows(data, "labels") {
        if let Some(label) = object(&row).and_then(row_to_label)
            && !labels.iter().any(|l| is_same_label(&l.name, &label.name))
        {
            labels.push(label);
        }
    }
    let projects = rows(data, "projects")
        .iter()
        .filter_map(|row| object(row).and_then(row_to_project))
        .collect();
    let unavailable = rows(data, "unavailable")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    Ok(Pulled {
        server_time,
        full: data.get("full").and_then(Value::as_bool).unwrap_or(false),
        notes,
        labels,
        projects,
        unavailable,
    })
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct PullReport {
    /// The database changed.
    pub changed: bool,
    pub full: bool,
    pub unavailable: Vec<String>,
}

/// Brings the sheet's rows in. With `full`, or before the first pull, every
/// note is asked for; otherwise those edited since the last pull.
pub async fn pull<A: Api>(api: &A, store: &mut Store, full: bool) -> Result<PullReport, Error> {
    let since = if full {
        None
    } else {
        store
            .meta(META_LAST_PULL)?
            .as_deref()
            .and_then(Timestamp::parse)
            .map(|last| last.add_millis(-PULL_MARGIN_MS))
    };
    let params = match since {
        Some(since) => json!({ "since": since.to_iso() }),
        None => json!({}),
    };
    let data = api.call("pull", params).await?;
    let pulled = parse_pull(&data)?;
    Ok(store.immediate(|s| apply_pull(s, &pulled))?)
}

/// Applies pulled rows. Anything still waiting in the queue keeps the local
/// version: it is newer than what the sheet has.
pub fn apply_pull(store: &Store, pulled: &Pulled) -> Result<PullReport, StoreError> {
    let mut queued_notes = HashSet::new();
    let mut queued_labels = HashSet::new();
    let mut queued_projects = HashSet::new();
    for entry in store.outbox()? {
        match (&entry.kind, &entry.change) {
            (OutboxKind::Note, _) => {
                queued_notes.insert(entry.entity_id);
            }
            (OutboxKind::Label, Change::Label { name }) => {
                if let Some(name) = name {
                    queued_labels.insert(label_key(name));
                }
                queued_labels.insert(entry.entity_id);
            }
            (OutboxKind::Project, _) => {
                queued_projects.insert(entry.entity_id);
            }
            _ => {}
        }
    }
    let mut changed = false;

    let local_projects = store.load_projects()?;
    for project in &pulled.projects {
        if queued_projects.contains(&project.id) {
            continue;
        }
        if local_projects.iter().find(|p| p.id == project.id) != Some(project) {
            store.apply_project(project)?;
            changed = true;
        }
    }

    // Labels always come in full.
    let local_labels = store.load_labels()?;
    for label in &pulled.labels {
        if queued_labels.contains(&label_key(&label.name)) {
            continue;
        }
        let local = local_labels
            .iter()
            .find(|l| is_same_label(&l.name, &label.name));
        if local != Some(label) {
            store.apply_label(label)?;
            changed = true;
        }
    }
    for label in &local_labels {
        let key = label_key(&label.name);
        if !queued_labels.contains(&key)
            && !pulled
                .labels
                .iter()
                .any(|l| is_same_label(&l.name, &label.name))
        {
            store.remove_label_row(&label.name)?;
            changed = true;
        }
    }

    let local_notes: HashMap<String, Note> = store
        .load_notes()?
        .into_iter()
        .map(|note| (note.id.clone(), note))
        .collect();
    for note in &pulled.notes {
        if queued_notes.contains(&note.id) {
            continue;
        }
        let apply = match local_notes.get(&note.id) {
            // A deleted row this database never had (or already purged).
            None => !note.deleted,
            Some(local) => local != note && local.updated_at <= note.updated_at,
        };
        if apply {
            store.apply_note(note)?;
            changed = true;
        }
    }

    if pulled.full {
        // A note gone from a spreadsheet that was read completely.
        let read: HashSet<&str> = pulled
            .projects
            .iter()
            .filter(|p| !p.removed && !pulled.unavailable.contains(&p.id))
            .map(|p| p.id.as_str())
            .collect();
        let shared: HashSet<&str> = pulled
            .projects
            .iter()
            .filter(|p| is_shared(p))
            .map(|p| p.id.as_str())
            .collect();
        let pulled_ids: HashSet<&str> = pulled.notes.iter().map(|n| n.id.as_str()).collect();
        for note in local_notes.values() {
            let in_read_sheet = note
                .project_id
                .as_deref()
                .is_none_or(|project| read.contains(project));
            if !in_read_sheet
                || pulled_ids.contains(note.id.as_str())
                || queued_notes.contains(&note.id)
            {
                continue;
            }
            let in_shared = note
                .project_id
                .as_deref()
                .is_some_and(|project| shared.contains(project));
            if in_shared && !note.deleted {
                // Scripts of different people cannot lock each other out, so
                // two rows added at the same moment may land on one line.
                // The sheet lost this note: send it again rather than drop it.
                store.save_note(note)?;
            } else {
                store.remove_note(&note.id)?;
                changed = true;
            }
        }
    }

    let unavailable = serde_json::to_string(&pulled.unavailable).unwrap_or_default();
    if store.meta(META_UNAVAILABLE)?.as_deref() != Some(unavailable.as_str()) {
        store.set_meta(META_UNAVAILABLE, &unavailable)?;
        changed = true;
    }
    store.set_meta(META_LAST_PULL, &pulled.server_time.to_iso())?;
    Ok(PullReport {
        changed,
        full: pulled.full,
        unavailable: pulled.unavailable.clone(),
    })
}

// ---------------------------------------------------------------------------
// migration

/// What the database made without a spreadsheet holds.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LocalData {
    pub notes: usize,
    pub projects: usize,
}

impl LocalData {
    pub fn is_empty(&self) -> bool {
        self.notes == 0 && self.projects == 0
    }
}

pub fn local_data(local: &Store) -> Result<LocalData, StoreError> {
    Ok(LocalData {
        notes: local.load_notes()?.iter().filter(|n| !n.deleted).count(),
        projects: local.load_projects()?.len(),
    })
}

/// Copies notes, labels and projects into the spreadsheet's database, where
/// they are queued for sending, then empties `local`. A label the sheet
/// already has keeps the sheet's color. Running it again after a crash does
/// not duplicate anything: rows keep their ids.
pub fn migrate(local: &mut Store, target: &mut Store) -> Result<LocalData, StoreError> {
    let notes: Vec<Note> = local
        .load_notes()?
        .into_iter()
        .filter(|n| !n.deleted)
        .collect();
    let labels = local.load_labels()?;
    let projects = local.load_projects()?;
    let moved = LocalData {
        notes: notes.len(),
        projects: projects.len(),
    };
    target.immediate(|t| {
        // Projects first: they are sent first and get their spreadsheets.
        for project in &projects {
            t.save_project(project)?;
        }
        let existing = t.load_labels()?;
        for label in &labels {
            if !existing.iter().any(|l| is_same_label(&l.name, &label.name)) {
                t.save_label(label)?;
            }
        }
        for note in &notes {
            t.save_note(note)?;
        }
        Ok::<_, StoreError>(())
    })?;
    local.clear_data()?;
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_slow_down_to_five_minutes() {
        assert_eq!(retry_delay_ms(0), 5_000);
        assert_eq!(retry_delay_ms(1), 10_000);
        assert_eq!(retry_delay_ms(5), 160_000);
        assert_eq!(retry_delay_ms(6), RETRY_MAX_MS);
        assert_eq!(retry_delay_ms(40), RETRY_MAX_MS);
    }

    #[test]
    fn pulled_copies_of_a_moved_note_keep_the_live_one() {
        let row = |deleted: bool, updated: &str| json!({ "id": "n1", "title": "x", "deleted": deleted, "updated_at": updated });
        let data = json!({
            "server_time": "2026-12-03T10:00:00.000Z",
            "full": true,
            "notes": [
                { "project": "p1", "row": row(false, "2026-12-01T00:00:00.000Z") },
                { "project": "none", "row": row(true, "2026-12-02T00:00:00.000Z") },
            ],
            "labels": [
                { "name": "UI", "color": "teal" },
                { "name": "ui", "color": "red" },
                { "name": "Баг", "color": "red" },
            ],
            "projects": [
                { "id": "p1", "name": "Сайт", "spreadsheet_id": "s1" },
                { "id": "p2", "name": "Без таблицы", "spreadsheet_id": "" },
            ],
            "unavailable": ["p3"],
        });
        let pulled = parse_pull(&data).expect("pulled");
        assert!(pulled.full);
        assert_eq!(pulled.notes.len(), 1);
        assert_eq!(pulled.notes[0].project_id.as_deref(), Some("p1"));
        assert!(!pulled.notes[0].deleted);
        assert_eq!(pulled.labels.len(), 1);
        assert_eq!(pulled.labels[0].name, "UI");
        assert_eq!(pulled.projects.len(), 1);
        assert_eq!(pulled.unavailable, vec!["p3".to_owned()]);
        assert!(parse_pull(&json!({ "notes": [] })).is_err());
    }
}
