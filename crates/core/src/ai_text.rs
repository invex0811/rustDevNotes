//! The "Скопировать для ИИ" text: selected notes as one task for any AI.

use crate::labels::{BUG, IDEA, has_label};
use crate::model::Note;

/// A note for the text, with the name of its project.
#[derive(Debug, Clone, Copy)]
pub struct AiTextItem<'a> {
    pub note: &'a Note,
    pub project_name: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bug,
    Idea,
    Other,
}

const KINDS: [(Kind, &str); 3] = [
    (Kind::Bug, "БАГ"),
    (Kind::Idea, "ИДЕЯ"),
    (Kind::Other, "ЗАМЕТКА"),
];

/// Russian plural: 1 баг, 2 бага, 5 багов.
pub fn plural_ru<'a>(count: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let tens = count % 100;
    let units = count % 10;
    if (11..=14).contains(&tens) {
        many
    } else if units == 1 {
        one
    } else if (2..=4).contains(&units) {
        few
    } else {
        many
    }
}

fn kind_of(note: &Note) -> Kind {
    if has_label(&note.labels, BUG) {
        Kind::Bug
    } else if has_label(&note.labels, IDEA) {
        Kind::Idea
    } else {
        Kind::Other
    }
}

/// "a", "a и b", "a, b и c".
fn join_ru(parts: &[String]) -> String {
    match parts.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} и {last}", rest.join(", ")),
    }
}

/// A project line, a summary ("Нужно исправить 2 бага и оценить 1 идею."),
/// then the notes: bugs first, then ideas, then the rest. Each has a heading
/// such as "БАГ 1. …" (no number when it is the only one of its kind), its
/// text and, if there is one, the line "Как починил: …".
pub fn build_ai_text(items: &[AiTextItem<'_>]) -> String {
    if items.is_empty() {
        return String::new();
    }

    let mut projects: Vec<&str> = Vec::new();
    for item in items {
        if !projects.contains(&item.project_name) {
            projects.push(item.project_name);
        }
    }
    let project_word = if projects.len() > 1 {
        "Проекты"
    } else {
        "Проект"
    };

    let group = |kind: Kind| -> Vec<&Note> {
        items
            .iter()
            .filter(|i| kind_of(i.note) == kind)
            .map(|i| i.note)
            .collect()
    };
    let groups: Vec<(Vec<&Note>, &str)> = KINDS
        .iter()
        .map(|(kind, heading)| (group(*kind), *heading))
        .collect();

    let counts = [
        ("исправить", ["баг", "бага", "багов"]),
        ("оценить", ["идею", "идеи", "идей"]),
        ("разобрать", ["заметку", "заметки", "заметок"]),
    ];
    let tasks: Vec<String> = groups
        .iter()
        .zip(counts)
        .filter(|((notes, _), _)| !notes.is_empty())
        .map(|((notes, _), (verb, [one, few, many]))| {
            let n = notes.len();
            format!("{verb} {n} {}", plural_ru(n, one, few, many))
        })
        .collect();

    let mut sections = vec![format!(
        "{project_word}: {}\nНужно {}.",
        projects.join(", "),
        join_ru(&tasks)
    )];
    for (notes, heading) in &groups {
        for (index, note) in notes.iter().enumerate() {
            let number = if notes.len() > 1 {
                format!(" {}", index + 1)
            } else {
                String::new()
            };
            let title = match note.title.trim() {
                "" => "Без названия",
                title => title,
            };
            let mut lines = vec![format!("{heading}{number}. {title}")];
            if !note.body.trim().is_empty() {
                lines.push(note.body.trim().to_owned());
            }
            if !note.solution.trim().is_empty() {
                lines.push(format!("Как починил: {}", note.solution.trim()));
            }
            sections.push(lines.join("\n"));
        }
    }
    sections.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timestamp::Timestamp;

    fn note(title: &str, body: &str, labels: &[&str], solution: &str) -> Note {
        let now = Timestamp::parse("2026-12-03T10:00:00.000Z").expect("valid");
        let mut note = Note::new_user(title, None, vec![], now);
        note.body = body.to_owned();
        note.labels = labels.iter().map(|l| (*l).to_owned()).collect();
        note.solution = solution.to_owned();
        note
    }

    fn items<'a>(notes: &'a [(Note, &'a str)]) -> Vec<AiTextItem<'a>> {
        notes
            .iter()
            .map(|(note, project_name)| AiTextItem { note, project_name })
            .collect()
    }

    #[test]
    fn bugs_first_then_ideas_with_project_line_and_summary() {
        let notes = [
            (
                note(
                    "Крюк-кошка как второй способ передвижения",
                    "Цепляться за потолок и раскачиваться.",
                    &["Идея"],
                    "",
                ),
                "Платформер",
            ),
            (
                note(
                    "Персонаж проваливается под пол",
                    "Что случилось: проходит сквозь пол.",
                    &["Баг"],
                    "",
                ),
                "Платформер",
            ),
            (
                note(
                    "Меню паузы не закрывается с геймпада",
                    "Что случилось: кнопка «назад» срабатывает только с клавиатуры.",
                    &["Баг"],
                    "",
                ),
                "Платформер",
            ),
        ];
        assert_eq!(
            build_ai_text(&items(&notes)),
            [
                "Проект: Платформер",
                "Нужно исправить 2 бага и оценить 1 идею.",
                "",
                "БАГ 1. Персонаж проваливается под пол",
                "Что случилось: проходит сквозь пол.",
                "",
                "БАГ 2. Меню паузы не закрывается с геймпада",
                "Что случилось: кнопка «назад» срабатывает только с клавиатуры.",
                "",
                "ИДЕЯ. Крюк-кошка как второй способ передвижения",
                "Цепляться за потолок и раскачиваться.",
            ]
            .join("\n")
        );
    }

    #[test]
    fn adds_the_solution_and_lists_other_notes_last() {
        let notes = [
            (note("Спросить про спрайты", "", &[], ""), "Без проекта"),
            (
                note("Утечка памяти", "", &["Баг", "Фикс"], "Отписка"),
                "Сайт студии",
            ),
        ];
        assert_eq!(
            build_ai_text(&items(&notes)),
            [
                "Проекты: Без проекта, Сайт студии",
                "Нужно исправить 1 баг и разобрать 1 заметку.",
                "",
                "БАГ. Утечка памяти",
                "Как починил: Отписка",
                "",
                "ЗАМЕТКА. Спросить про спрайты",
            ]
            .join("\n")
        );
    }

    #[test]
    fn names_all_three_kinds_in_the_summary() {
        let notes = [
            (note("", "", &["Баг"], ""), "P"),
            (note("", "", &["Идея"], ""), "P"),
            (note("", "", &["Идея"], ""), "P"),
            (note("", "", &[], ""), "P"),
        ];
        let text = build_ai_text(&items(&notes));
        assert_eq!(
            text.lines().nth(1),
            Some("Нужно исправить 1 баг, оценить 2 идеи и разобрать 1 заметку.")
        );
        assert!(text.contains("ЗАМЕТКА. Без названия"));
    }

    #[test]
    fn empty_without_notes() {
        assert_eq!(build_ai_text(&[]), "");
    }

    #[test]
    fn russian_plural() {
        for (count, word) in [
            (1, "баг"),
            (2, "бага"),
            (5, "багов"),
            (11, "багов"),
            (21, "баг"),
            (104, "бага"),
        ] {
            assert_eq!(plural_ru(count, "баг", "бага", "багов"), word, "{count}");
        }
    }
}
