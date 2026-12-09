//! The command palette's logic that needs no window: the one list of
//! commands with their shortcuts (used by the palette, the window-wide keys
//! and the hints in the interface), and the note search with the matched
//! part of the text marked.

use devnotes_core::Note;
use devnotes_core::selectors::Query;

/// Everything the palette and the shortcuts can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandId {
    Palette,
    NewNote,
    NewBug,
    Grid,
    Board,
    GoToProject,
    OpenReview,
    CopyForAi,
    PasteAnswer,
    Sync,
    Archive,
    Share,
    Settings,
}

/// A shortcut: Ctrl and Shift as written, and the texts the key produces in
/// the English and the Russian layout (Slint reports the character).
#[derive(Debug, Clone, Copy)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub keys: &'static [&'static str],
    /// How the interface writes it: "Ctrl Shift B".
    pub label: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct Command {
    pub id: CommandId,
    pub title: &'static str,
    pub shortcut: Option<Shortcut>,
    /// The palette lists it (the palette's own key is not a command there).
    pub listed: bool,
    /// The icon in the palette, an index the palette maps to an image.
    pub icon: i32,
    /// Opens a nested list instead of running at once ("Перейти к проекту…").
    pub nested: bool,
}

const fn key(
    ctrl: bool,
    shift: bool,
    keys: &'static [&'static str],
    label: &'static str,
) -> Option<Shortcut> {
    Some(Shortcut {
        ctrl,
        shift,
        keys,
        label,
    })
}

/// Icons, as numbered in `palette.slint`.
pub mod icon {
    pub const PLUS: i32 = 0;
    pub const BUG: i32 = 1;
    pub const GRID: i32 = 2;
    pub const BOARD: i32 = 3;
    pub const FOLDER: i32 = 4;
    pub const REVIEW: i32 = 5;
    pub const COPY: i32 = 6;
    pub const PASTE: i32 = 7;
    pub const SYNC: i32 = 8;
    pub const ARCHIVE: i32 = 9;
    pub const SHARE: i32 = 10;
    pub const SETTINGS: i32 = 11;
    pub const SEARCH: i32 = 12;
    pub const OPEN: i32 = 13;
    pub const TAG: i32 = 14;
    pub const INBOX: i32 = 15;
}

/// The one list of commands, in the palette's order.
pub const COMMANDS: &[Command] = &[
    Command {
        id: CommandId::Palette,
        title: "Поиск и команды",
        shortcut: key(true, false, &["k", "л", "f", "а"], "Ctrl K"),
        listed: false,
        icon: icon::SEARCH,
        nested: false,
    },
    Command {
        id: CommandId::NewNote,
        title: "Новая заметка",
        shortcut: key(true, false, &["n", "т"], "Ctrl N"),
        listed: true,
        icon: icon::PLUS,
        nested: false,
    },
    Command {
        id: CommandId::NewBug,
        title: "Новый баг по шаблону",
        shortcut: key(true, true, &["b", "и"], "Ctrl Shift B"),
        listed: true,
        icon: icon::BUG,
        nested: false,
    },
    Command {
        id: CommandId::Grid,
        title: "Сетка",
        shortcut: key(true, false, &["1"], "Ctrl 1"),
        listed: true,
        icon: icon::GRID,
        nested: false,
    },
    Command {
        id: CommandId::Board,
        title: "Доска",
        shortcut: key(true, false, &["2"], "Ctrl 2"),
        listed: true,
        icon: icon::BOARD,
        nested: false,
    },
    Command {
        id: CommandId::GoToProject,
        title: "Перейти к проекту…",
        shortcut: None,
        listed: true,
        icon: icon::FOLDER,
        nested: true,
    },
    Command {
        id: CommandId::OpenReview,
        title: "Открыть «На проверку»",
        shortcut: None,
        listed: true,
        icon: icon::REVIEW,
        nested: false,
    },
    Command {
        id: CommandId::CopyForAi,
        title: "Скопировать проект для ИИ",
        shortcut: key(true, true, &["c", "с"], "Ctrl Shift C"),
        listed: true,
        icon: icon::COPY,
        nested: false,
    },
    Command {
        id: CommandId::PasteAnswer,
        title: "Вставить ответ ИИ",
        shortcut: key(true, true, &["v", "м"], "Ctrl Shift V"),
        listed: true,
        icon: icon::PASTE,
        nested: false,
    },
    Command {
        id: CommandId::Sync,
        title: "Синхронизировать",
        shortcut: key(false, false, &["f5"], "F5"),
        listed: true,
        icon: icon::SYNC,
        nested: false,
    },
    Command {
        id: CommandId::Archive,
        title: "Архив",
        shortcut: None,
        listed: true,
        icon: icon::ARCHIVE,
        nested: false,
    },
    Command {
        id: CommandId::Share,
        title: "Поделиться проектом",
        shortcut: None,
        listed: true,
        icon: icon::SHARE,
        nested: false,
    },
    Command {
        id: CommandId::Settings,
        title: "Настройки",
        shortcut: key(true, false, &[",", "б"], "Ctrl ,"),
        listed: true,
        icon: icon::SETTINGS,
        nested: false,
    },
];

pub fn command(id: CommandId) -> &'static Command {
    COMMANDS
        .iter()
        .find(|c| c.id == id)
        .expect("every command is in COMMANDS")
}

/// "Ctrl N" for the hints in the interface; "" when there is no shortcut.
pub fn shortcut_label(id: CommandId) -> &'static str {
    command(id).shortcut.map_or("", |s| s.label)
}

/// The command a key press runs. `text` is what Slint reports for the key
/// ("n", "Т", "1", or "F5" for the function key). Alt never matches, so
/// AltGr characters stay text.
pub fn command_for_key(text: &str, ctrl: bool, shift: bool, alt: bool) -> Option<CommandId> {
    if alt || text.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    COMMANDS.iter().find_map(|c| {
        let s = c.shortcut?;
        (s.ctrl == ctrl && s.shift == shift && s.keys.contains(&lower.as_str())).then_some(c.id)
    })
}

/// A text split around the first match: before, matched part, after.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marked {
    pub before: String,
    pub matched: String,
    pub after: String,
}

impl Marked {
    pub fn plain(text: &str) -> Self {
        Marked {
            before: text.to_owned(),
            ..Default::default()
        }
    }
}

/// Finds `query` (already lowercased) in `text` without regard to case and
/// splits the text around it. Compares character by character, so the
/// split falls on the same characters as in the original text.
pub fn mark(text: &str, query: &str) -> Option<Marked> {
    if query.is_empty() {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let needle: Vec<char> = query.chars().collect();
    if needle.len() > lower.len() {
        return None;
    }
    let start =
        (0..=lower.len() - needle.len()).find(|&i| lower[i..i + needle.len()] == needle[..])?;
    let end = start + needle.len();
    Some(Marked {
        before: chars[..start].iter().collect(),
        matched: chars[start..end].iter().collect(),
        after: chars[end..].iter().collect(),
    })
}

/// Keeps the match in sight on one line: long text before it is cut to
/// "…" and the last `keep` characters.
pub fn shorten_before(marked: &mut Marked, keep: usize) {
    let count = marked.before.chars().count();
    if count > keep {
        let tail: String = marked.before.chars().skip(count - keep).collect();
        marked.before = format!("…{}", tail.trim_start());
    }
}

/// Where a note matched the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Title(Marked),
    Body,
    /// In "Как починил": the line of the solution with the match.
    Solution(Marked),
}

/// How a note matches `query` (lowercased, trimmed), or `None`.
pub fn hit(note: &Note, haystack: &str, query: &Query, lowered: &str) -> Option<Hit> {
    if !query.matches_lowered(haystack) {
        return None;
    }
    if let Some(m) = mark(&note.title, lowered) {
        return Some(Hit::Title(m));
    }
    let solution_line = note
        .solution
        .lines()
        .find_map(|line| mark(line.trim(), lowered));
    match solution_line {
        Some(mut m) => {
            shorten_before(&mut m, 24);
            Some(Hit::Solution(m))
        }
        None => Some(Hit::Body),
    }
}

/// Order of found notes: title matches first, then the newest change.
pub fn rank(found: &mut [(usize, Hit)], notes: &[Note]) {
    found.sort_by(|(a, hit_a), (b, hit_b)| {
        let title = |hit: &Hit| !matches!(hit, Hit::Title(_));
        title(hit_a)
            .cmp(&title(hit_b))
            .then(notes[*b].updated_at.cmp(&notes[*a].updated_at))
    });
}

/// The recently opened notes, newest first, without repeats, at most `max`.
pub fn remember(recent: &mut Vec<String>, id: &str, max: usize) {
    recent.retain(|r| r != id);
    recent.insert(0, id.to_owned());
    recent.truncate(max);
}

#[cfg(test)]
mod tests {
    use super::*;
    use devnotes_core::Timestamp;
    use devnotes_core::selectors::search_text;

    #[test]
    fn shortcuts_work_in_both_layouts_and_need_the_right_modifiers() {
        assert_eq!(
            command_for_key("n", true, false, false),
            Some(CommandId::NewNote)
        );
        assert_eq!(
            command_for_key("Т", true, false, false),
            Some(CommandId::NewNote)
        );
        assert_eq!(
            command_for_key("B", true, true, false),
            Some(CommandId::NewBug)
        );
        assert_eq!(
            command_for_key("И", true, true, false),
            Some(CommandId::NewBug)
        );
        assert_eq!(command_for_key("b", true, false, false), None);
        assert_eq!(command_for_key("n", true, false, true), None, "AltGr");
        assert_eq!(
            command_for_key("F5", false, false, false),
            Some(CommandId::Sync)
        );
        assert_eq!(
            command_for_key("б", true, false, false),
            Some(CommandId::Settings)
        );
        assert_eq!(
            command_for_key("2", true, false, false),
            Some(CommandId::Board)
        );
        assert_eq!(
            command_for_key("f", true, false, false),
            Some(CommandId::Palette)
        );
        assert_eq!(
            command_for_key("м", true, true, false),
            Some(CommandId::PasteAnswer)
        );
        assert_eq!(command_for_key("x", false, false, false), None);
    }

    #[test]
    fn every_command_is_registered_once_with_a_distinct_shortcut() {
        for (i, a) in COMMANDS.iter().enumerate() {
            for b in &COMMANDS[i + 1..] {
                assert_ne!(a.id, b.id);
                if let (Some(x), Some(y)) = (a.shortcut, b.shortcut) {
                    let clash = x.ctrl == y.ctrl
                        && x.shift == y.shift
                        && x.keys.iter().any(|k| y.keys.contains(k));
                    assert!(!clash, "{} and {}", a.title, b.title);
                }
            }
        }
        assert_eq!(shortcut_label(CommandId::Settings), "Ctrl ,");
        assert_eq!(shortcut_label(CommandId::Archive), "");
    }

    #[test]
    fn mark_splits_around_the_match_keeping_the_original_case() {
        assert_eq!(
            mark("Камера дрожит на Лестнице", "лестн"),
            Some(Marked {
                before: "Камера дрожит на ".into(),
                matched: "Лестн".into(),
                after: "ице".into(),
            })
        );
        assert_eq!(mark("abc", "x"), None);
        assert_eq!(mark("ab", "abc"), None);
        assert_eq!(mark("abc", ""), None);
        let mut long = mark(&format!("{}найти", "слово ".repeat(20)), "найти").unwrap();
        shorten_before(&mut long, 10);
        assert!(long.before.starts_with('…'));
        assert!(long.before.chars().count() <= 11);
    }

    fn note(title: &str, solution: &str, updated: &str) -> Note {
        let mut n = Note::new_user(title, None, Vec::new(), Timestamp::parse(updated).unwrap());
        n.solution = solution.into();
        n
    }

    #[test]
    fn notes_found_by_title_come_first_and_solutions_are_marked() {
        let notes = [
            note("Падает сборка", "", "2026-12-01T00:00:00Z"),
            note(
                "Утечка памяти",
                "Отписка от события сборка мусора",
                "2026-12-05T00:00:00Z",
            ),
            note("Сборка под Linux", "", "2026-11-01T00:00:00Z"),
            note("Другое", "", "2026-12-06T00:00:00Z"),
        ];
        let query = Query::new("СБОРКА");
        let mut found: Vec<(usize, Hit)> = notes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| hit(n, &search_text(n), &query, "сборка").map(|h| (i, h)))
            .collect();
        rank(&mut found, &notes);
        let order: Vec<usize> = found.iter().map(|(i, _)| *i).collect();
        assert_eq!(order, [0, 2, 1]);
        assert!(matches!(&found[2].1, Hit::Solution(m) if m.matched == "сборка"));
    }

    #[test]
    fn recent_notes_move_to_the_front_without_repeats() {
        let mut recent = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        remember(&mut recent, "c", 3);
        assert_eq!(recent, ["c", "a", "b"]);
        remember(&mut recent, "d", 3);
        assert_eq!(recent, ["d", "c", "a"]);
    }
}
