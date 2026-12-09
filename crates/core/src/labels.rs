//! Built-in and custom labels. Labels are matched by name, case-insensitively.

use crate::limits::LABEL_NAME_MAX_CHARS;
use crate::model::{CustomLabel, LabelColor};

/// A label as the interface shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub color: LabelColor,
    pub builtin: bool,
}

pub struct BuiltinLabel {
    pub name: &'static str,
    pub color: LabelColor,
    /// English prefixes that also work in quick input, e.g. `bug:`.
    pub aliases: &'static [&'static str],
}

pub const IDEA: &str = "Идея";
pub const BUG: &str = "Баг";
pub const FIX: &str = "Фикс";

pub const BUILTIN_LABELS: &[BuiltinLabel] = &[
    BuiltinLabel {
        name: IDEA,
        color: LabelColor::Violet,
        aliases: &["idea"],
    },
    BuiltinLabel {
        name: BUG,
        color: LabelColor::Red,
        aliases: &["bug"],
    },
    BuiltinLabel {
        name: FIX,
        color: LabelColor::Green,
        aliases: &["fix"],
    },
];

/// Comparison key: trimmed and lowercased.
pub fn label_key(name: &str) -> String {
    name.trim().to_lowercase()
}

pub fn is_same_label(a: &str, b: &str) -> bool {
    label_key(a) == label_key(b)
}

pub fn is_builtin(name: &str) -> bool {
    BUILTIN_LABELS.iter().any(|b| is_same_label(b.name, name))
}

/// Built-in labels first, then the user's own in creation order. A custom
/// label that repeats a built-in name is ignored.
pub fn all_labels(custom: &[CustomLabel]) -> Vec<Label> {
    let mut own: Vec<&CustomLabel> = custom.iter().filter(|l| !is_builtin(&l.name)).collect();
    own.sort_by_key(|l| l.created_at);
    BUILTIN_LABELS
        .iter()
        .map(|b| Label {
            name: b.name.to_owned(),
            color: b.color,
            builtin: true,
        })
        .chain(own.into_iter().map(|l| Label {
            name: l.name.clone(),
            color: l.color,
            builtin: false,
        }))
        .collect()
}

pub fn find_label<'a>(labels: &'a [Label], name: &str) -> Option<&'a Label> {
    labels.iter().find(|l| is_same_label(&l.name, name))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelNameError {
    Empty,
    TooLong,
    Duplicate,
}

/// Checks a name for a new or renamed label. `current` is the label being
/// renamed, so keeping its own name (or changing only letter case) is fine.
pub fn validate_label_name(
    name: &str,
    labels: &[Label],
    current: Option<&str>,
) -> Result<String, LabelNameError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(LabelNameError::Empty);
    }
    if trimmed.chars().count() > LABEL_NAME_MAX_CHARS {
        return Err(LabelNameError::TooLong);
    }
    if current.is_some_and(|c| is_same_label(c, trimmed)) {
        return Ok(trimmed.to_owned());
    }
    let key = label_key(trimmed);
    let taken_by_label = labels.iter().any(|l| label_key(&l.name) == key);
    let taken_by_alias = BUILTIN_LABELS
        .iter()
        .any(|b| b.aliases.contains(&key.as_str()));
    if taken_by_label || taken_by_alias {
        return Err(LabelNameError::Duplicate);
    }
    Ok(trimmed.to_owned())
}

pub fn has_label(note_labels: &[String], name: &str) -> bool {
    note_labels.iter().any(|l| is_same_label(l, name))
}

/// Adds the label if the note does not have it, otherwise removes it.
pub fn toggle_label(note_labels: &[String], name: &str) -> Vec<String> {
    if has_label(note_labels, name) {
        remove_label(note_labels, name)
    } else {
        let mut next = note_labels.to_vec();
        next.push(name.to_owned());
        next
    }
}

pub fn rename_label(note_labels: &[String], from: &str, to: &str) -> Vec<String> {
    note_labels
        .iter()
        .map(|l| {
            if is_same_label(l, from) {
                to.to_owned()
            } else {
                l.clone()
            }
        })
        .collect()
}

pub fn remove_label(note_labels: &[String], name: &str) -> Vec<String> {
    note_labels
        .iter()
        .filter(|l| !is_same_label(l, name))
        .cloned()
        .collect()
}

/// Color of a label by name; unknown names (a label deleted elsewhere) are gray.
pub fn label_color(labels: &[Label], name: &str) -> LabelColor {
    find_label(labels, name).map_or(LabelColor::Gray, |l| l.color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timestamp::Timestamp;

    fn custom(name: &str, color: LabelColor, iso: &str) -> CustomLabel {
        CustomLabel {
            name: name.to_owned(),
            color,
            created_at: Timestamp::parse(iso).expect("valid"),
        }
    }

    fn names(labels: &[Label]) -> Vec<&str> {
        labels.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn builtin_first_then_custom_by_creation() {
        let labels = all_labels(&[
            custom("Звук", LabelColor::Teal, "2026-02-01T00:00:00Z"),
            custom("UI", LabelColor::Pink, "2026-01-01T00:00:00Z"),
            custom("баг", LabelColor::Gray, "2026-01-01T00:00:00Z"),
        ]);
        assert_eq!(names(&labels), ["Идея", "Баг", "Фикс", "UI", "Звук"]);
        assert!(labels[1].builtin && !labels[3].builtin);
    }

    #[test]
    fn matching_ignores_case_and_spaces() {
        assert!(is_same_label("Баг", " баг "));
        assert!(has_label(&["БАГ".to_owned()], "баг"));
        assert!(!has_label(&["Баги".to_owned()], "баг"));
    }

    #[test]
    fn validates_label_names() {
        let labels = all_labels(&[custom("Звук", LabelColor::Teal, "2026-02-01T00:00:00Z")]);
        assert_eq!(
            validate_label_name("  ", &labels, None),
            Err(LabelNameError::Empty)
        );
        assert_eq!(
            validate_label_name(&"x".repeat(41), &labels, None),
            Err(LabelNameError::TooLong)
        );
        assert_eq!(
            validate_label_name("звук", &labels, None),
            Err(LabelNameError::Duplicate)
        );
        assert_eq!(
            validate_label_name("bug", &labels, None),
            Err(LabelNameError::Duplicate)
        );
        assert_eq!(
            validate_label_name("ЗВУК", &labels, Some("Звук")),
            Ok("ЗВУК".to_owned())
        );
        assert_eq!(
            validate_label_name(" Графика ", &labels, None),
            Ok("Графика".to_owned())
        );
    }

    #[test]
    fn toggles_renames_and_removes() {
        let list = vec!["Баг".to_owned(), "Звук".to_owned()];
        assert_eq!(toggle_label(&list, "баг"), ["Звук"]);
        assert_eq!(toggle_label(&list, "Идея"), ["Баг", "Звук", "Идея"]);
        assert_eq!(rename_label(&list, "звук", "Аудио"), ["Баг", "Аудио"]);
        assert_eq!(remove_label(&list, "ЗВУК"), ["Баг"]);
    }

    #[test]
    fn unknown_label_is_gray() {
        let labels = all_labels(&[]);
        assert_eq!(label_color(&labels, "баг"), LabelColor::Red);
        assert_eq!(label_color(&labels, "Нет такой"), LabelColor::Gray);
    }
}
