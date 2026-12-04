//! Creating notes and the rules for every kind of change.

use crate::ai_import::AiImportNote;
use crate::bugs::apply_bug_rules;
use crate::checklist::toggle_checklist_line;
use crate::labels::toggle_label;
use crate::limits::{clamp_body, clamp_title};
use crate::model::{Note, NoteColor, Source, Status};
use crate::timestamp::Timestamp;

pub fn new_note_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl Note {
    /// A note as the user creates it: status "Новое", no text, default color.
    pub fn new_user(
        title: &str,
        project_id: Option<String>,
        labels: Vec<String>,
        now: Timestamp,
    ) -> Self {
        let mut note = Self {
            id: new_note_id(),
            project_id,
            title: clean_title(title),
            body: String::new(),
            status: Status::New,
            labels,
            color: NoteColor::Default,
            pinned: false,
            archived: false,
            deleted: false,
            solution: String::new(),
            source: Source::User,
            review_pending: false,
            created_at: now,
            updated_at: now,
        };
        apply_bug_rules(None, &mut note);
        note
    }

    /// A card from an AI answer. It waits in "На проверку" until accepted.
    pub fn new_ai(
        card: AiImportNote,
        project_id: Option<String>,
        source: Source,
        now: Timestamp,
    ) -> Self {
        let mut note = Self::new_user(&card.title, project_id, vec![], now);
        note.body = clamp_body(&card.body);
        note.labels = card.labels;
        note.status = card.status;
        note.solution = clamp_body(&card.solution);
        note.source = source;
        note.review_pending = true;
        apply_bug_rules(None, &mut note);
        note
    }

    /// Applies a change and the bug rules. Returns `false` when nothing
    /// changed; otherwise the limits are enforced and `updated_at` is set to
    /// `now`.
    pub fn apply(&mut self, edit: NoteEdit, now: Timestamp) -> bool {
        let before = self.clone();
        match edit {
            NoteEdit::Title(title) => self.title = clean_title(&title),
            NoteEdit::Body(body) => self.body = clamp_body(&body),
            NoteEdit::Solution(solution) => self.solution = clamp_body(&solution),
            NoteEdit::Status(status) => self.status = status,
            NoteEdit::CycleStatus => self.status = self.status.next(),
            NoteEdit::ToggleLabel(name) => self.labels = toggle_label(&self.labels, &name),
            NoteEdit::Color(color) => self.color = color,
            NoteEdit::Pinned(pinned) => self.pinned = pinned,
            NoteEdit::Archived(archived) => self.archived = archived,
            NoteEdit::Deleted(deleted) => self.deleted = deleted,
            NoteEdit::Project(project_id) => self.project_id = project_id,
            NoteEdit::ToggleChecklistLine(line) => {
                self.body = toggle_checklist_line(&self.body, line);
            }
            NoteEdit::Accept => self.review_pending = false,
        }
        apply_bug_rules(Some(&before), self);
        let changed = *self != before;
        if changed {
            self.updated_at = now;
        }
        changed
    }
}

/// One user change to a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteEdit {
    Title(String),
    Body(String),
    Solution(String),
    Status(Status),
    CycleStatus,
    ToggleLabel(String),
    Color(NoteColor),
    Pinned(bool),
    Archived(bool),
    Deleted(bool),
    Project(Option<String>),
    ToggleChecklistLine(usize),
    /// "Принять": an AI card leaves "На проверку".
    Accept,
}

/// A title is one line: line breaks become spaces, then the limit applies.
pub fn clean_title(title: &str) -> String {
    let one_line: String = title
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let keep_edges = !title.contains(['\n', '\r']);
    clamp_title(if keep_edges { title } else { &one_line })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> Timestamp {
        Timestamp::parse("2026-12-03T10:00:00.000Z").expect("valid")
    }

    fn later() -> Timestamp {
        Timestamp::parse("2026-12-03T11:00:00.000Z").expect("valid")
    }

    #[test]
    fn new_note_defaults() {
        let note = Note::new_user("Меню паузы", None, vec!["Баг".into()], now());
        assert_eq!(note.status, Status::New);
        assert_eq!(note.source, Source::User);
        assert_eq!(note.color, NoteColor::Default);
        assert!(!note.pinned && !note.archived && !note.deleted && !note.review_pending);
        assert_eq!(note.created_at, note.updated_at);
        assert_eq!(note.labels, ["Баг"]);
        assert_eq!(
            uuid::Uuid::parse_str(&note.id).map(|u| u.get_version_num()),
            Ok(4)
        );
    }

    #[test]
    fn apply_sets_updated_at_only_on_change() {
        let mut note = Note::new_user("A", None, vec![], now());
        assert!(!note.apply(NoteEdit::Title("A".into()), later()));
        assert_eq!(note.updated_at, now());
        assert!(note.apply(NoteEdit::CycleStatus, later()));
        assert_eq!(note.status, Status::Wip);
        assert_eq!(note.updated_at, later());
        assert_eq!(note.created_at, now());
    }

    #[test]
    fn apply_enforces_limits() {
        let mut note = Note::new_user("A", None, vec![], now());
        note.apply(NoteEdit::Title("я".repeat(250)), later());
        assert_eq!(note.title.chars().count(), 200);
        note.apply(NoteEdit::Body("b".repeat(20_500)), later());
        assert_eq!(note.body.chars().count(), 20_000);
    }

    #[test]
    fn title_is_one_line() {
        assert_eq!(
            clean_title("Первая\nвторая \r\n третья"),
            "Первая вторая третья"
        );
        assert_eq!(clean_title("Без переноса "), "Без переноса ");
    }

    #[test]
    fn toggles_labels_and_checklist() {
        let mut note = Note::new_user("A", None, vec![], now());
        note.apply(NoteEdit::ToggleLabel("Баг".into()), later());
        assert_eq!(note.labels, ["Баг"]);
        note.apply(NoteEdit::ToggleLabel("баг".into()), later());
        assert!(note.labels.is_empty());

        note.apply(NoteEdit::Body("[ ] пункт".into()), later());
        note.apply(NoteEdit::ToggleChecklistLine(0), later());
        assert_eq!(note.body, "[x] пункт");
    }

    #[test]
    fn bug_rules_apply_to_new_notes_and_edits() {
        let bug = Note::new_user("A", None, vec!["Баг".into()], now());
        assert_eq!(bug.body, crate::bugs::BUG_TEMPLATE);

        let mut note = Note::new_user("A", None, vec![], now());
        note.apply(NoteEdit::ToggleLabel("Баг".into()), later());
        assert_eq!(note.body, crate::bugs::BUG_TEMPLATE);
        note.apply(NoteEdit::Solution("Отписка".into()), later());
        assert_eq!(note.labels, ["Баг", "Фикс"]);
    }

    #[test]
    fn ai_cards_wait_for_review_until_accepted() {
        let card = AiImportNote {
            title: "Утечка".into(),
            body: String::new(),
            labels: vec!["Баг".into()],
            status: Status::Done,
            solution: "Отписка".into(),
        };
        let mut note = Note::new_ai(card, Some("p".into()), Source::AiPaste, now());
        assert!(note.review_pending);
        assert_eq!(note.source, Source::AiPaste);
        assert_eq!(note.status, Status::Done);
        assert_eq!(note.project_id.as_deref(), Some("p"));
        assert_eq!(note.body, crate::bugs::BUG_TEMPLATE);
        assert_eq!(note.labels, ["Баг", "Фикс"]);
        assert!(note.apply(NoteEdit::Accept, later()));
        assert!(!note.review_pending);
    }
}
