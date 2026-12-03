//! Smart quick input: "баг: текст" sets the label and strips the prefix.

use crate::labels::{BUILTIN_LABELS, Label, label_key};
use crate::limits::clamp_title;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickInput {
    /// Title without the label prefix. Empty when there is nothing to save.
    pub title: String,
    /// The label recognised from the prefix, with its canonical name.
    pub label: Option<String>,
}

/// Text that starts with the name of an existing label and a colon gets that
/// label. Built-in labels also answer to `bug:`, `idea:` and `fix:`.
/// Letter case does not matter.
pub fn parse_quick_input(text: &str, labels: &[Label]) -> QuickInput {
    let trimmed = text.trim();
    if let Some((prefix, rest)) = trimmed.split_once(':')
        && !prefix.is_empty()
    {
        let key = label_key(prefix);
        let label = labels
            .iter()
            .find(|l| label_key(&l.name) == key)
            .map(|l| l.name.clone())
            .or_else(|| {
                BUILTIN_LABELS
                    .iter()
                    .find(|b| b.aliases.contains(&key.as_str()))
                    .map(|b| b.name.to_owned())
            });
        if label.is_some() {
            return QuickInput {
                title: clamp_title(rest.trim()),
                label,
            };
        }
    }
    QuickInput {
        title: clamp_title(trimmed),
        label: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::labels::all_labels;
    use crate::model::{CustomLabel, LabelColor};
    use crate::timestamp::Timestamp;

    fn labels() -> Vec<Label> {
        all_labels(&[CustomLabel {
            name: "Звук".into(),
            color: LabelColor::Teal,
            created_at: Timestamp::parse("2026-01-01T00:00:00Z").expect("valid"),
        }])
    }

    fn parse(text: &str) -> (String, Option<String>) {
        let parsed = parse_quick_input(text, &labels());
        (parsed.title, parsed.label)
    }

    #[test]
    fn russian_prefixes_any_case() {
        assert_eq!(
            parse("баг: Меню не закрывается"),
            ("Меню не закрывается".into(), Some("Баг".into()))
        );
        assert_eq!(
            parse("ИДЕЯ:крюк-кошка"),
            ("крюк-кошка".into(), Some("Идея".into()))
        );
        assert_eq!(
            parse("Фикс : утечка"),
            ("утечка".into(), Some("Фикс".into()))
        );
    }

    #[test]
    fn english_aliases_for_builtin() {
        assert_eq!(parse("bug: crash"), ("crash".into(), Some("Баг".into())));
        assert_eq!(parse("Idea: x"), ("x".into(), Some("Идея".into())));
        assert_eq!(parse("FIX: y"), ("y".into(), Some("Фикс".into())));
    }

    #[test]
    fn custom_labels_work_too() {
        assert_eq!(parse("звук: шаги"), ("шаги".into(), Some("Звук".into())));
    }

    #[test]
    fn unknown_prefix_stays_in_title() {
        assert_eq!(parse("TODO: что-то"), ("TODO: что-то".into(), None));
        assert_eq!(parse(":пусто"), (":пусто".into(), None));
        assert_eq!(parse("  просто текст  "), ("просто текст".into(), None));
    }

    #[test]
    fn prefix_alone_gives_empty_title() {
        assert_eq!(parse("баг:"), (String::new(), Some("Баг".into())));
    }
}
