//! The five commands over the local database, without the protocol: the
//! server only turns their answers into MCP results. Same behaviour as the
//! MCP server of the web version, with the local database in place of
//! Google Sheets.

use std::fmt;

use devnotes_core::ai_import::{AiImport, normalize_ai_notes};
use devnotes_core::bugs::apply_bug_rules;
use devnotes_core::labels::{all_labels, has_label};
use devnotes_core::limits::clamp_body;
use devnotes_core::selectors::{Query, Scope, active_project_ids, is_listed, sort_indices};
use devnotes_core::{CustomLabel, LabelColor, Note, Project, Source, Status, Timestamp};
use devnotes_store::{Store, StoreError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The id `list_projects` gives to notes outside projects.
pub const NO_PROJECT_ID: &str = "none";
pub const NO_PROJECT_NAME: &str = "Без проекта";
/// At most this many cards per `create_notes` call.
pub const MAX_CREATE: usize = 50;
pub const DEFAULT_LIST_LIMIT: usize = 50;
pub const MAX_LIST_LIMIT: usize = 200;
/// Length of the text excerpt in `list_notes`, in characters.
const EXCERPT_CHARS: usize = 280;

const REVIEW_NOTE: &str = "The cards are waiting in \"На проверку\" (review) in the DevNotes app \
     until the user accepts them.";
const DROPPED_REASON: &str = "At most 10 new labels per call.";

#[derive(Debug)]
pub enum ToolError {
    /// Something the AI client can fix by changing its request.
    User(String),
    Store(StoreError),
}

impl From<StoreError> for ToolError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::User(message) => f.write_str(message),
            Self::Store(err) => write!(f, "DevNotes database error: {err}"),
        }
    }
}

fn user_error(message: impl Into<String>) -> ToolError {
    ToolError::User(message.into())
}

pub type ToolResult = Result<Value, ToolError>;

/// A note status as the tools take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StatusArg {
    New,
    Wip,
    Done,
}

impl From<StatusArg> for Status {
    fn from(status: StatusArg) -> Self {
        match status {
            StatusArg::New => Status::New,
            StatusArg::Wip => Status::Wip,
            StatusArg::Done => Status::Done,
        }
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListNotesParams {
    /// Project id from list_projects. Use "none" for notes outside any project.
    pub project_id: String,
    /// Only notes with this status: new, wip (in progress) or done.
    #[serde(default)]
    pub status: Option<StatusArg>,
    /// Only notes with this label, e.g. "Баг" (case-insensitive).
    #[serde(default)]
    pub label: Option<String>,
    /// Text to look for in title, text and solution, case-insensitive.
    #[serde(default)]
    pub query: Option<String>,
    /// How many notes to return; default 50, at most 200.
    #[serde(default)]
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetNoteParams {
    /// Note id from list_notes.
    pub note_id: String,
    /// Project id from list_projects ("none" for notes outside any project).
    /// Optional: without it every project is searched.
    #[serde(default)]
    pub project_id: Option<String>,
}

/// One card for `create_notes`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NewCard {
    /// Short title, up to 200 characters. Required.
    #[schemars(length(min = 1))]
    pub title: String,
    /// Details as plain text without Markdown. For a bug, three lines:
    /// "Что случилось: …", "Как повторить: …", "Ожидалось: …".
    #[serde(default)]
    pub body: Option<String>,
    /// Label names, e.g. ["Баг"].
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    /// new (default), wip or done.
    #[serde(default)]
    pub status: Option<StatusArg>,
    /// How the bug was fixed, if it was.
    #[serde(default)]
    pub solution: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateNotesParams {
    /// Project id from list_projects. Use "none" for notes outside any project.
    pub project_id: String,
    /// The cards to create, 1 to 50.
    #[schemars(length(min = 1, max = 50))]
    pub notes: Vec<NewCard>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateNoteParams {
    /// Note id from list_notes.
    pub note_id: String,
    /// Project id from list_projects ("none" for notes outside any project).
    /// Optional: without it every project is searched.
    #[serde(default)]
    pub project_id: Option<String>,
    /// new, wip (in progress) or done.
    #[serde(default)]
    pub status: Option<StatusArg>,
    /// The new full list of label names; replaces the old list.
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    /// How the bug was fixed. A non-empty solution also adds the "Фикс" label.
    #[serde(default)]
    pub solution: Option<String>,
}

/// The commands, each a short read or one write transaction on the store.
pub struct Tools {
    store: Store,
}

impl Tools {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    pub fn list_projects(&self) -> ToolResult {
        let mut projects =
            vec![json!({ "id": NO_PROJECT_ID, "name": NO_PROJECT_NAME, "role": null })];
        projects.extend(
            active_projects(&self.store)?
                .iter()
                .map(|p| json!({ "id": p.id, "name": p.name, "role": p.role.as_str() })),
        );
        Ok(json!({ "projects": projects }))
    }

    pub fn list_notes(&self, params: ListNotesParams) -> ToolResult {
        let project = resolve_project(&self.store, &params.project_id)?;
        let notes = self.store.load_notes()?;
        let query = Query::new(params.query.as_deref().unwrap_or(""));
        let label = params
            .label
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty());
        let status = params.status.map(Status::from);
        let mut indices: Vec<usize> = notes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                !n.deleted
                    && !n.archived
                    && n.project_id == project
                    && status.is_none_or(|s| n.status == s)
                    && label.is_none_or(|l| has_label(&n.labels, l))
                    && query.matches(n)
            })
            .map(|(i, _)| i)
            .collect();
        sort_indices(&notes, &mut indices, &Scope::All);
        let total = indices.len();
        let limit = params.limit.map_or(DEFAULT_LIST_LIMIT, |l| {
            usize::try_from(l)
                .unwrap_or(MAX_LIST_LIMIT)
                .clamp(1, MAX_LIST_LIMIT)
        });
        indices.truncate(limit);
        let listed: Vec<Value> = indices.iter().map(|&i| compact(&notes[i])).collect();
        Ok(json!({ "count": listed.len(), "total": total, "notes": listed }))
    }

    pub fn get_note(&self, params: GetNoteParams) -> ToolResult {
        let note = locate(&self.store, &params.note_id, params.project_id.as_deref())?;
        Ok(json!({ "note": full(&note) }))
    }

    pub fn create_notes(&mut self, params: CreateNotesParams) -> ToolResult {
        if params.notes.is_empty() {
            return Err(user_error("Pass at least one card in \"notes\"."));
        }
        if params.notes.len() > MAX_CREATE {
            return Err(user_error(format!(
                "At most {MAX_CREATE} cards per call; split the request."
            )));
        }
        let cards = json!({ "notes": params.notes });
        self.store.immediate(|store| {
            let project = resolve_project(store, &params.project_id)?;
            let import = resolve_cards(store, &cards)?;
            let now = Timestamp::now();
            let mut created = Vec::with_capacity(import.notes.len());
            for card in import.notes {
                let note = Note::new_ai(card, project.clone(), Source::AiMcp, now);
                store.save_note(&note)?;
                created.push(json!({ "id": note.id, "title": note.title }));
            }
            tracing::info!(count = created.len(), "cards created for review");
            let mut answer = json!({ "created": created, "note": REVIEW_NOTE });
            if !import.new_labels.is_empty() {
                answer["newLabels"] = json!(import.new_labels);
            }
            add_dropped(&mut answer, &import.dropped_labels);
            if import.skipped > 0 {
                answer["skippedWithoutTitle"] = json!(import.skipped);
            }
            Ok(answer)
        })
    }

    pub fn update_note(&mut self, params: UpdateNoteParams) -> ToolResult {
        if params.status.is_none() && params.labels.is_none() && params.solution.is_none() {
            return Err(user_error(
                "Pass at least one of \"status\", \"labels\" or \"solution\".",
            ));
        }
        self.store.immediate(|store| {
            let before = locate(store, &params.note_id, params.project_id.as_deref())?;
            let mut note = before.clone();
            let mut dropped = Vec::new();
            if let Some(labels) = &params.labels {
                // The normalizer needs a title; only the labels are used.
                let import = resolve_cards(
                    store,
                    &json!({ "notes": [{ "title": "-", "labels": labels }] }),
                )?;
                dropped = import.dropped_labels;
                note.labels = import
                    .notes
                    .into_iter()
                    .next()
                    .map(|card| card.labels)
                    .unwrap_or_default();
            }
            if let Some(status) = params.status {
                note.status = status.into();
            }
            if let Some(solution) = &params.solution {
                note.solution = clamp_body(solution);
            }
            apply_bug_rules(Some(&before), &mut note);
            if note != before {
                note.updated_at = Timestamp::now();
                store.save_note(&note)?;
                tracing::info!(id = %note.id, "note updated");
            }
            let mut answer = json!({ "note": full(&note) });
            add_dropped(&mut answer, &dropped);
            Ok(answer)
        })
    }
}

fn add_dropped(answer: &mut Value, dropped: &[String]) {
    if !dropped.is_empty() {
        answer["droppedLabels"] = json!(dropped);
        answer["droppedReason"] = json!(DROPPED_REASON);
    }
}

/// Projects in the list (not removed), in the user's order.
fn active_projects(store: &Store) -> Result<Vec<Project>, ToolError> {
    let mut projects: Vec<Project> = store
        .load_projects()?
        .into_iter()
        .filter(|p| !p.removed)
        .collect();
    projects.sort_by_key(|p| p.order);
    Ok(projects)
}

/// The project of a `list_projects` id: `None` for "Без проекта".
fn resolve_project(store: &Store, id: &str) -> Result<Option<String>, ToolError> {
    let id = id.trim();
    if id == NO_PROJECT_ID {
        return Ok(None);
    }
    active_projects(store)?
        .into_iter()
        .find(|p| p.id == id)
        .map(|p| Some(p.id))
        .ok_or_else(|| {
            user_error(format!(
                "Unknown project \"{id}\". Call list_projects to get valid project ids."
            ))
        })
}

/// A note the app shows (not deleted, not in a removed project), optionally
/// only in the given project.
fn locate(store: &Store, note_id: &str, project_id: Option<&str>) -> Result<Note, ToolError> {
    let wanted = project_id
        .map(|id| resolve_project(store, id))
        .transpose()?;
    let projects = store.load_projects()?;
    let active = active_project_ids(&projects);
    let note_id = note_id.trim();
    store
        .load_note(note_id)?
        .filter(|note| is_listed(note, &active))
        .filter(|note| wanted.as_ref().is_none_or(|w| &note.project_id == w))
        .ok_or_else(|| {
            user_error(format!(
                "No note with id \"{note_id}\". Use list_notes to find note ids."
            ))
        })
}

/// Reads cards the way "Вставить от ИИ" does and creates the labels that do
/// not exist yet (at most 10 per call), with the colors the app would give.
fn resolve_cards(store: &Store, cards: &Value) -> Result<AiImport, ToolError> {
    let custom = store.load_labels()?;
    let import = normalize_ai_notes(cards, &all_labels(&custom))
        .map_err(|_| user_error("Every card needs a non-empty \"title\"."))?;
    let now = Timestamp::now();
    for (position, name) in import.new_labels.iter().enumerate() {
        let color = LabelColor::ALL[(custom.len() + position) % LabelColor::ALL.len()];
        store.save_label(&CustomLabel {
            name: name.clone(),
            color,
            created_at: now,
        })?;
    }
    Ok(import)
}

fn project_id_of(note: &Note) -> &str {
    note.project_id.as_deref().unwrap_or(NO_PROJECT_ID)
}

fn excerpt(body: &str) -> String {
    let body = body.trim();
    match body.char_indices().nth(EXCERPT_CHARS) {
        Some((cut, _)) => format!("{}…", &body[..cut]),
        None => body.to_owned(),
    }
}

fn compact(note: &Note) -> Value {
    json!({
        "id": note.id,
        "title": note.title,
        "status": note.status.as_str(),
        "labels": note.labels,
        "excerpt": excerpt(&note.body),
        "hasSolution": !note.solution.trim().is_empty(),
        "pendingReview": note.review_pending,
        "updatedAt": note.updated_at.to_iso(),
    })
}

fn full(note: &Note) -> Value {
    json!({
        "id": note.id,
        "projectId": project_id_of(note),
        "title": note.title,
        "body": note.body,
        "status": note.status.as_str(),
        "labels": note.labels,
        "solution": note.solution,
        "color": note.color.as_str(),
        "pinned": note.pinned,
        "archived": note.archived,
        "source": note.source.as_str(),
        "pendingReview": note.review_pending,
        "createdAt": note.created_at.to_iso(),
        "updatedAt": note.updated_at.to_iso(),
    })
}

#[cfg(test)]
mod tests;
