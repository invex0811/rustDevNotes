//! Rules for bugs: the bug template and the "Фикс" label.

use crate::labels::{BUG, FIX, has_label};
use crate::model::{Note, Status};

/// Put into the empty text of a note that gets the "Баг" label. Ordinary
/// lines of the same text field, nothing special.
pub const BUG_TEMPLATE: &str = "Что случилось:\nКак повторить:\nОжидалось:";

/// The rules for bugs, applied to every change of a note (`before` is `None`
/// for a new note):
/// - the "Баг" label added to a note with empty text fills in the template;
/// - a changed, non-empty "Как починил" text adds the "Фикс" label.
pub fn apply_bug_rules(before: Option<&Note>, after: &mut Note) {
    let became_bug =
        has_label(&after.labels, BUG) && !before.is_some_and(|b| has_label(&b.labels, BUG));
    if became_bug && after.body.trim().is_empty() {
        after.body = BUG_TEMPLATE.to_owned();
    }

    let old_solution = before.map_or("", |b| b.solution.as_str());
    let solution_changed = after.solution != old_solution;
    if solution_changed && !after.solution.trim().is_empty() && !has_label(&after.labels, FIX) {
        after.labels.push(FIX.to_owned());
    }
}

/// The "Как починил" field shows for a finished bug, or once it has text.
pub fn shows_solution(note: &Note) -> bool {
    (has_label(&note.labels, BUG) && note.status == Status::Done)
        || !note.solution.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timestamp::Timestamp;

    fn note(labels: &[&str]) -> Note {
        let now = Timestamp::parse("2026-12-03T10:00:00.000Z").expect("valid");
        let mut note = Note::new_user("A", None, vec![], now);
        note.labels = labels.iter().map(|l| (*l).to_owned()).collect();
        note
    }

    fn after(before: &Note, change: impl FnOnce(&mut Note)) -> Note {
        let mut next = before.clone();
        change(&mut next);
        apply_bug_rules(Some(before), &mut next);
        next
    }

    #[test]
    fn template_fills_empty_text_when_bug_label_is_added() {
        let next = after(&note(&[]), |n| n.labels = vec!["Баг".into()]);
        assert_eq!(next.body, BUG_TEMPLATE);
        assert_eq!(
            next.body.split('\n').collect::<Vec<_>>(),
            ["Что случилось:", "Как повторить:", "Ожидалось:"]
        );
    }

    #[test]
    fn template_fills_a_new_note_created_with_the_label() {
        let mut new = note(&["баг"]);
        apply_bug_rules(None, &mut new);
        assert_eq!(new.body, BUG_TEMPLATE);
    }

    #[test]
    fn template_keeps_existing_text() {
        let mut before = note(&[]);
        before.body = "Падает при старте".into();
        let next = after(&before, |n| n.labels = vec!["Баг".into()]);
        assert_eq!(next.body, "Падает при старте");
    }

    #[test]
    fn template_does_not_come_back_when_text_is_cleared() {
        let mut before = note(&["Баг"]);
        before.body = BUG_TEMPLATE.into();
        assert_eq!(after(&before, |n| n.body.clear()).body, "");
    }

    #[test]
    fn fix_label_is_added_when_a_solution_is_saved() {
        let next = after(&note(&["Баг"]), |n| {
            n.solution = "Отписка от событий".into()
        });
        assert_eq!(next.labels, ["Баг", "Фикс"]);
    }

    #[test]
    fn fix_label_is_not_added_twice_or_for_empty_solution() {
        let mut fixed = note(&["Баг", "фикс"]);
        fixed.solution = "a".into();
        assert_eq!(
            after(&fixed, |n| n.solution = "ab".into()).labels,
            ["Баг", "фикс"]
        );
        assert_eq!(
            after(&note(&["Баг"]), |n| n.solution = "  ".into()).labels,
            ["Баг"]
        );
    }

    #[test]
    fn fix_label_stays_removed_when_something_else_is_edited() {
        let mut before = note(&["Баг"]);
        before.solution = "Решение".into();
        assert_eq!(after(&before, |n| n.title = "Новый".into()).labels, ["Баг"]);
    }

    #[test]
    fn solution_shows_for_a_finished_bug_or_existing_text() {
        let mut done_bug = note(&["Баг"]);
        done_bug.status = Status::Done;
        assert!(shows_solution(&done_bug));
        let mut wip_bug = note(&["Баг"]);
        wip_bug.status = Status::Wip;
        assert!(!shows_solution(&wip_bug));
        let mut done = note(&[]);
        done.status = Status::Done;
        assert!(!shows_solution(&done));
        let mut with_text = note(&[]);
        with_text.solution = "Есть решение".into();
        assert!(shows_solution(&with_text));
    }
}
