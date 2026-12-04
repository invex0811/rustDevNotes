//! Rows of the Google Sheet as the Apps Script sends and receives them: one
//! JSON object per row, `{ column: value }`, with the columns of the web
//! version's `sheets.ts`.
//!
//! Reading is forgiving, because people edit the sheet by hand: a row without
//! an id is skipped, odd values fall back to defaults.

use serde_json::{Map, Value, json};

use crate::labels::is_builtin;
use crate::limits::{
    BODY_MAX_CHARS, LABEL_NAME_MAX_CHARS, PROJECT_NAME_MAX_CHARS, clamp_body, clamp_chars,
    clamp_title,
};
use crate::model::{CustomLabel, LabelColor, Note, NoteColor, Project, Role, Source, Status};
use crate::timestamp::Timestamp;

pub const NOTE_COLUMNS: &[&str] = &[
    "id",
    "title",
    "body",
    "status",
    "labels",
    "color",
    "pinned",
    "archived",
    "solution",
    "source",
    "review",
    "created_at",
    "updated_at",
    "deleted",
];
pub const LABEL_COLUMNS: &[&str] = &["name", "color", "created_at"];
pub const PROJECT_COLUMNS: &[&str] = &[
    "id",
    "name",
    "spreadsheet_id",
    "role",
    "order",
    "added_at",
    "removed",
];

const REVIEW_PENDING: &str = "pending";

/// The cell as text, the way the web version reads it.
fn text(cell: Option<&Value>) -> String {
    match cell {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "TRUE".to_owned(),
        Some(Value::Bool(false)) => "FALSE".to_owned(),
        Some(other) => other.to_string(),
    }
}

fn flag(cell: Option<&Value>) -> bool {
    match cell {
        Some(Value::Bool(value)) => *value,
        other => text(other).trim().eq_ignore_ascii_case("TRUE"),
    }
}

fn timestamp(cell: Option<&Value>) -> Option<Timestamp> {
    match cell {
        Some(Value::Number(millis)) => millis.as_i64().and_then(Timestamp::from_unix_millis),
        other => Timestamp::parse(&text(other)),
    }
}

fn label_list(cell: Option<&Value>) -> Vec<String> {
    let raw = text(cell);
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw.trim()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `ai`, written by early web versions, means an AI answer pasted on the site.
fn source(cell: Option<&Value>) -> Source {
    let value = text(cell);
    match value.trim() {
        "ai" => Source::AiPaste,
        other => Source::parse(other).unwrap_or(Source::User),
    }
}

pub fn note_to_row(note: &Note) -> Value {
    let labels = Value::from(note.labels.clone()).to_string();
    json!({
        "id": note.id,
        "title": note.title,
        "body": note.body,
        "status": note.status.as_str(),
        "labels": labels,
        "color": note.color.as_str(),
        "pinned": note.pinned,
        "archived": note.archived,
        "solution": note.solution,
        "source": note.source.as_str(),
        "review": if note.review_pending { REVIEW_PENDING } else { "" },
        "created_at": note.created_at.to_iso(),
        "updated_at": note.updated_at.to_iso(),
        "deleted": note.deleted,
    })
}

/// Reads a note row. The project is not a column: it is the spreadsheet the
/// row lives in.
pub fn row_to_note(row: &Map<String, Value>, project_id: Option<String>) -> Option<Note> {
    let get = |column: &str| row.get(column);
    let id = text(get("id")).trim().to_owned();
    if id.is_empty() {
        return None;
    }
    let updated_at = timestamp(get("updated_at"))
        .or_else(|| timestamp(get("created_at")))
        .unwrap_or_else(epoch);
    Some(Note {
        id,
        project_id,
        title: clamp_title(&text(get("title"))),
        body: clamp_body(&text(get("body"))),
        status: Status::parse(&text(get("status"))).unwrap_or(Status::New),
        labels: label_list(get("labels")),
        color: NoteColor::parse(&text(get("color"))).unwrap_or(NoteColor::Default),
        pinned: flag(get("pinned")),
        archived: flag(get("archived")),
        deleted: flag(get("deleted")),
        solution: clamp_chars(&text(get("solution")), BODY_MAX_CHARS),
        source: source(get("source")),
        review_pending: text(get("review")).trim() == REVIEW_PENDING,
        created_at: timestamp(get("created_at")).unwrap_or(updated_at),
        updated_at,
    })
}

pub fn label_to_row(label: &CustomLabel) -> Value {
    json!({
        "name": label.name,
        "color": label.color.as_str(),
        "created_at": label.created_at.to_iso(),
    })
}

/// Reads a label row. Rows named like a built-in label are skipped: built-in
/// labels are never stored.
pub fn row_to_label(row: &Map<String, Value>) -> Option<CustomLabel> {
    let name = text(row.get("name")).trim().to_owned();
    if name.is_empty() || name.chars().count() > LABEL_NAME_MAX_CHARS || is_builtin(&name) {
        return None;
    }
    Some(CustomLabel {
        name,
        color: LabelColor::parse(&text(row.get("color"))).unwrap_or(LabelColor::Gray),
        created_at: timestamp(row.get("created_at")).unwrap_or_else(epoch),
    })
}

pub fn project_to_row(project: &Project) -> Value {
    json!({
        "id": project.id,
        "name": project.name,
        "spreadsheet_id": project.spreadsheet_id,
        "role": project.role.as_str(),
        "order": project.order,
        "added_at": project.added_at.to_iso(),
        "removed": project.removed,
    })
}

/// Reads a project row. A row without a spreadsheet is skipped, like on the
/// web.
pub fn row_to_project(row: &Map<String, Value>) -> Option<Project> {
    let get = |column: &str| row.get(column);
    let id = text(get("id")).trim().to_owned();
    let name = text(get("name")).trim().to_owned();
    let spreadsheet_id = text(get("spreadsheet_id")).trim().to_owned();
    if id.is_empty()
        || name.is_empty()
        || name.chars().count() > PROJECT_NAME_MAX_CHARS
        || spreadsheet_id.is_empty()
    {
        return None;
    }
    let order = match get("order") {
        Some(Value::Number(number)) => number.as_i64(),
        other => text(other).trim().parse().ok(),
    };
    Some(Project {
        id,
        name,
        spreadsheet_id,
        role: if text(get("role")).trim() == "member" {
            Role::Member
        } else {
            Role::Owner
        },
        order: order.unwrap_or(0),
        added_at: timestamp(get("added_at")).unwrap_or_else(epoch),
        removed: flag(get("removed")),
        shared: flag(get("shared")),
    })
}

/// Picks the copy to keep when the same note comes from two places: a live
/// copy beats a deleted one (a note moved between projects leaves a deleted
/// copy behind), then the newer edit wins.
pub fn prefer_note<'a>(a: &'a Note, b: &'a Note) -> &'a Note {
    match (a.deleted, b.deleted) {
        (false, true) => a,
        (true, false) => b,
        _ if b.updated_at > a.updated_at => b,
        _ => a,
    }
}

fn epoch() -> Timestamp {
    Timestamp::from_unix_millis(0).expect("the epoch is a valid moment")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => panic!("not an object"),
        }
    }

    fn note() -> Note {
        Note {
            id: "n1".into(),
            project_id: Some("p1".into()),
            title: "=SUM(A1)".into(),
            body: "Строка 1\nСтрока 2".into(),
            status: Status::Wip,
            labels: vec!["Баг".into(), "UI".into()],
            color: NoteColor::Red,
            pinned: true,
            archived: false,
            deleted: false,
            solution: "Поменял порядок".into(),
            source: Source::AiMcp,
            review_pending: true,
            created_at: Timestamp::parse("2026-12-01T10:00:00.000Z").unwrap(),
            updated_at: Timestamp::parse("2026-12-02T11:30:00.250Z").unwrap(),
        }
    }

    #[test]
    fn note_round_trips_through_a_row() {
        let note = note();
        let row = object(note_to_row(&note));
        assert_eq!(row["labels"], json!("[\"Баг\",\"UI\"]"));
        assert_eq!(row["review"], json!("pending"));
        assert_eq!(row["pinned"], json!(true));
        assert_eq!(row["updated_at"], json!("2026-12-02T11:30:00.250Z"));
        let columns: Vec<&str> = row.keys().map(String::as_str).collect();
        for column in NOTE_COLUMNS {
            assert!(columns.contains(column), "{column}");
        }
        assert_eq!(row_to_note(&row, Some("p1".into())), Some(note));
    }

    #[test]
    fn hand_edited_note_rows_get_defaults() {
        let row = object(json!({
            "id": " n2 ",
            "title": "x".repeat(250),
            "status": "closed",
            "labels": "Баг, Фикс",
            "color": "blue",
            "pinned": "true",
            "archived": "нет",
            "deleted": false,
            "source": "ai",
            "review": "",
            "created_at": "2026-12-01T10:00:00Z",
            "updated_at": "вчера",
        }));
        let note = row_to_note(&row, None).expect("note");
        assert_eq!(note.id, "n2");
        assert_eq!(note.title.chars().count(), 200);
        assert_eq!(note.body, "");
        assert_eq!(note.status, Status::New);
        assert!(note.labels.is_empty());
        assert_eq!(note.color, NoteColor::Default);
        assert!(note.pinned);
        assert!(!note.archived);
        assert_eq!(note.source, Source::AiPaste);
        assert!(!note.review_pending);
        // A broken updated_at falls back to created_at.
        assert_eq!(note.updated_at, note.created_at);
        assert_eq!(note.project_id, None);
    }

    #[test]
    fn rows_without_an_id_are_skipped() {
        assert_eq!(row_to_note(&object(json!({ "title": "x" })), None), None);
        assert_eq!(row_to_note(&object(json!({ "id": "  " })), None), None);
    }

    #[test]
    fn numbers_from_cells_are_read_as_text() {
        let row = object(json!({ "id": 42, "title": 3.5, "labels": "[\"a\", 1, \" \"]" }));
        let note = row_to_note(&row, None).expect("note");
        assert_eq!(note.id, "42");
        assert_eq!(note.title, "3.5");
        assert_eq!(note.labels, vec!["a".to_owned()]);
        assert_eq!(note.updated_at, epoch());
    }

    #[test]
    fn labels_round_trip_and_builtin_rows_are_skipped() {
        let label = CustomLabel {
            name: "UI".into(),
            color: LabelColor::Teal,
            created_at: Timestamp::parse("2026-12-01T10:00:00.000Z").unwrap(),
        };
        assert_eq!(row_to_label(&object(label_to_row(&label))), Some(label));
        assert_eq!(
            row_to_label(&object(json!({ "name": "баг", "color": "red" }))),
            None
        );
        assert_eq!(row_to_label(&object(json!({ "name": " " }))), None);
        let odd = row_to_label(&object(json!({ "name": " Сеть ", "color": "black" }))).unwrap();
        assert_eq!(odd.name, "Сеть");
        assert_eq!(odd.color, LabelColor::Gray);
    }

    #[test]
    fn projects_round_trip_and_rows_without_a_spreadsheet_are_skipped() {
        let project = Project {
            id: "p1".into(),
            name: "Платформер".into(),
            spreadsheet_id: "sheet-1".into(),
            role: Role::Member,
            order: 3,
            added_at: Timestamp::parse("2026-12-01T10:00:00.000Z").unwrap(),
            removed: true,
            shared: false,
        };
        assert_eq!(
            row_to_project(&object(project_to_row(&project))),
            Some(project)
        );
        let text_order = object(json!({
            "id": "p2", "name": "Сайт", "spreadsheet_id": "s", "order": "7", "role": "boss"
        }));
        let parsed = row_to_project(&text_order).unwrap();
        assert_eq!(parsed.order, 7);
        assert_eq!(parsed.role, Role::Owner);
        assert!(!parsed.shared);
        let shared = object(json!({
            "id": "p4", "name": "Общий", "spreadsheet_id": "s", "shared": "TRUE"
        }));
        assert!(row_to_project(&shared).unwrap().shared);
        let no_sheet = object(json!({ "id": "p3", "name": "Локальный", "spreadsheet_id": "" }));
        assert_eq!(row_to_project(&no_sheet), None);
    }

    #[test]
    fn live_copy_beats_deleted_then_newer_wins() {
        let older = note();
        let mut newer = note();
        newer.updated_at = Timestamp::parse("2026-12-03T00:00:00.000Z").unwrap();
        assert_eq!(prefer_note(&older, &newer), &newer);
        assert_eq!(prefer_note(&newer, &older), &newer);
        newer.deleted = true;
        assert_eq!(prefer_note(&older, &newer), &older);
        assert_eq!(prefer_note(&newer, &older), &older);
    }
}
