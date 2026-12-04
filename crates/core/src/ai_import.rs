//! "Вставить от ИИ": reading cards from an AI answer in the DevNotes format.
//! The same rules as the web version and the MCP server.

use std::collections::HashMap;

use serde_json::Value;

use crate::labels::{BUILTIN_LABELS, Label, label_key};
use crate::limits::{BODY_MAX_CHARS, LABEL_NAME_MAX_CHARS, TITLE_MAX_CHARS, clamp_chars};
use crate::model::Status;

/// Format version the AI is asked to put into `devnotes`.
pub const AI_IMPORT_VERSION: u32 = 1;
/// At most this many cards come from one paste.
pub const AI_IMPORT_MAX_NOTES: usize = 100;
/// At most this many labels that do not exist yet are created by one paste.
pub const AI_IMPORT_MAX_NEW_LABELS: usize = 10;

/// A card ready to be saved for review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiImportNote {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub status: Status,
    pub solution: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiImportError {
    /// No JSON in the text at all.
    NoJson,
    /// Something looks like JSON but cannot be read.
    InvalidJson,
    /// The JSON has no `notes` list, or none of the cards has a title.
    NoNotes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiImport {
    pub notes: Vec<AiImportNote>,
    /// Labels that do not exist yet and will be created, in order of appearance.
    pub new_labels: Vec<String>,
    /// Labels over the limit of new ones; they are removed from the cards.
    pub dropped_labels: Vec<String>,
    /// Cards without a title.
    pub skipped: usize,
    /// Cards over the limit of one paste; they are not added.
    pub over_limit: usize,
}

/// The content of the first ```` ```json ```` block: the rest of the opening
/// line is ignored, the block ends at the next ```` ``` ````.
fn fenced_json(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find("```json") {
        let open = from + found;
        let after = open + "```json".len();
        if let Some(line_end) = text[after..].find('\n') {
            let start = after + line_end + 1;
            if let Some(len) = text[start..].find("```") {
                return Some(&text[start..start + len]);
            }
        }
        from = open + 1;
    }
    None
}

/// The first `{ … }` with balanced braces, skipping braces inside strings.
/// Without the closing brace, the rest of the text.
fn first_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in text[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[start..=start + offset]);
                }
            }
            _ => {}
        }
    }
    Some(&text[start..])
}

/// The JSON of an AI answer: the first ```` ```json ```` block, otherwise the
/// first JSON object.
pub fn extract_json(text: &str) -> Option<&str> {
    fenced_json(text)
        .map(str::trim)
        .or_else(|| first_json_object(text))
}

/// Turns an AI answer (any text with the JSON in it) into cards; see
/// [`normalize_ai_notes`].
pub fn parse_ai_import(text: &str, labels: &[Label]) -> Result<AiImport, AiImportError> {
    let json = extract_json(text).ok_or(AiImportError::NoJson)?;
    let data: Value = serde_json::from_str(json).map_err(|_| AiImportError::InvalidJson)?;
    normalize_ai_notes(&data, labels)
}

/// Turns `{ "notes": [...] }` from an AI into cards. Only `title` is
/// required; anything odd in the other fields is replaced with a default.
/// Existing labels are matched by name without regard to case (built-in ones
/// also by `bug`, `idea`, `fix`); unknown statuses become "new"; text is cut
/// to the usual limits.
pub fn normalize_ai_notes(data: &Value, labels: &[Label]) -> Result<AiImport, AiImportError> {
    let cards = data
        .get("notes")
        .and_then(Value::as_array)
        .ok_or(AiImportError::NoNotes)?;

    let mut known: HashMap<String, String> = labels
        .iter()
        .map(|l| (label_key(&l.name), l.name.clone()))
        .collect();
    for builtin in BUILTIN_LABELS {
        for alias in builtin.aliases {
            known.insert((*alias).to_owned(), builtin.name.to_owned());
        }
    }

    let mut new_labels: Vec<String> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    let mut resolve_label = |raw: &Value| -> Option<String> {
        let name = clamp_chars(raw.as_str()?.trim(), LABEL_NAME_MAX_CHARS);
        if name.is_empty() {
            return None;
        }
        let key = label_key(&name);
        if let Some(existing) = known.get(&key) {
            return Some(existing.clone());
        }
        if new_labels.len() < AI_IMPORT_MAX_NEW_LABELS {
            new_labels.push(name.clone());
            known.insert(key, name.clone());
            return Some(name);
        }
        if !dropped.iter().any(|other| label_key(other) == key) {
            dropped.push(name);
        }
        None
    };

    let text_field = |card: &Value, field: &str| -> String {
        let text = card.get(field).and_then(Value::as_str).unwrap_or("");
        clamp_chars(text.trim(), BODY_MAX_CHARS)
    };

    let mut skipped = 0;
    let mut notes = Vec::new();
    for card in cards.iter().take(AI_IMPORT_MAX_NOTES) {
        let title = card
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if title.is_empty() {
            skipped += 1;
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        if let Some(raw_labels) = card.get("labels").and_then(Value::as_array) {
            for raw in raw_labels {
                if let Some(name) = resolve_label(raw)
                    && !names
                        .iter()
                        .any(|other| label_key(other) == label_key(&name))
                {
                    names.push(name);
                }
            }
        }
        let status = card
            .get("status")
            .and_then(Value::as_str)
            .and_then(|s| Status::ALL.iter().copied().find(|st| st.as_str() == s))
            .unwrap_or(Status::New);
        notes.push(AiImportNote {
            title: clamp_chars(title, TITLE_MAX_CHARS),
            body: text_field(card, "body"),
            labels: names,
            status,
            solution: text_field(card, "solution"),
        });
    }

    if notes.is_empty() {
        return Err(AiImportError::NoNotes);
    }
    Ok(AiImport {
        notes,
        new_labels,
        dropped_labels: dropped,
        skipped,
        over_limit: cards.len().saturating_sub(AI_IMPORT_MAX_NOTES),
    })
}

/// The instruction the user adds to a request to any AI, so that it answers
/// in the format [`parse_ai_import`] reads. The numbers are the limits above;
/// a test checks that they agree.
pub const AI_INSTRUCTION: &str = r#"Оформи результат как карточки для приложения DevNotes.

Ответь блоком кода json в таком формате:

```json
{
  "devnotes": 1,
  "notes": [
    {
      "title": "Меню паузы не закрывается с геймпада",
      "body": "Что случилось: ...\nКак повторить: ...\nОжидалось: ...",
      "labels": ["Баг"],
      "status": "new",
      "solution": ""
    }
  ]
}
```

Правила:
- Одна карточка — одна задача: баг, идея или другое дело.
- "title" — короткий заголовок, до 200 символов. Обязателен.
- "body" — подробности обычным текстом, без разметки. Переносы строк — \n. Для бага пиши три строки: «Что случилось:», «Как повторить:», «Ожидалось:».
- "labels" — метки: «Баг», «Идея» или «Фикс». Можно свои, но не больше 10 новых.
- "status" — "new" (новое), "wip" (в разработке) или "done" (готово). Если не знаешь — "new".
- "solution" — как исправили, если баг уже исправлен. Иначе пустая строка.
- Не больше 100 карточек."#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::labels::all_labels;
    use crate::model::{CustomLabel, LabelColor};
    use crate::timestamp::Timestamp;
    use serde_json::json;

    fn labels() -> Vec<Label> {
        all_labels(&[CustomLabel {
            name: "Звук".into(),
            color: LabelColor::Teal,
            created_at: Timestamp::parse("2026-11-01T00:00:00.000Z").expect("valid"),
        }])
    }

    fn answer(notes: Value) -> String {
        json!({ "devnotes": 1, "notes": notes }).to_string()
    }

    fn ok(text: &str) -> AiImport {
        parse_ai_import(text, &labels()).expect("cards")
    }

    fn card(title: &str, labels: &[&str], status: Status) -> AiImportNote {
        AiImportNote {
            title: title.into(),
            body: String::new(),
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            status,
            solution: String::new(),
        }
    }

    #[test]
    fn takes_the_first_json_code_block() {
        let text =
            "Нашёл две проблемы:\n```json\n{\"notes\":[]}\n```\nи ещё ```json\n{\"x\":1}\n```";
        assert_eq!(extract_json(text), Some("{\"notes\":[]}"));
        let upper = "```JSON title\n{\"a\":1}\n```";
        assert_eq!(extract_json(upper), Some("{\"a\":1}"));
    }

    #[test]
    fn takes_the_first_json_object_without_a_code_block() {
        let text = "Вот карточки: {\"notes\":[{\"title\":\"a } b\"}]} — готово. {\"other\":1}";
        assert_eq!(
            extract_json(text),
            Some("{\"notes\":[{\"title\":\"a } b\"}]}")
        );
        assert_eq!(extract_json("начало {\"a\": {"), Some("{\"a\": {"));
    }

    #[test]
    fn finds_nothing_in_plain_text() {
        assert_eq!(extract_json("Никаких карточек"), None);
    }

    #[test]
    fn reads_the_format_from_the_instruction() {
        let text = format!(
            "```json\n{}\n```",
            answer(json!([{
                "title": "Меню паузы не закрывается с геймпада",
                "body": "Что случилось: ...\nКак повторить: ...",
                "labels": ["Баг"],
                "status": "wip",
                "solution": "",
            }]))
        );
        let result = ok(&text);
        assert_eq!(
            result.notes,
            [AiImportNote {
                title: "Меню паузы не закрывается с геймпада".into(),
                body: "Что случилось: ...\nКак повторить: ...".into(),
                labels: vec!["Баг".into()],
                status: Status::Wip,
                solution: String::new(),
            }]
        );
        assert!(result.new_labels.is_empty() && result.dropped_labels.is_empty());
        assert_eq!((result.skipped, result.over_limit), (0, 0));
    }

    #[test]
    fn needs_only_a_title_and_fixes_the_rest() {
        let result = ok(&answer(json!([
            { "title": "  Только заголовок  " },
            { "title": "Странный статус", "status": "later", "body": 42, "labels": "Баг" },
            { "body": "Без заголовка" },
            "не карточка",
        ])));
        assert_eq!(
            result.notes,
            [
                card("Только заголовок", &[], Status::New),
                card("Странный статус", &[], Status::New),
            ]
        );
        assert_eq!(result.skipped, 2);
    }

    #[test]
    fn matches_existing_labels_by_case_and_english_names() {
        let result = ok(&answer(
            json!([{ "title": "a", "labels": ["баг", "bug", "ЗВУК", "Idea"] }]),
        ));
        assert_eq!(result.notes[0].labels, ["Баг", "Звук", "Идея"]);
        assert!(result.new_labels.is_empty());
    }

    #[test]
    fn creates_at_most_ten_new_labels_and_drops_the_rest() {
        let names: Vec<String> = (1..=AI_IMPORT_MAX_NEW_LABELS + 2)
            .map(|i| format!("Метка {i}"))
            .collect();
        let result = ok(&answer(json!([
            { "title": "a", "labels": names },
            { "title": "b", "labels": ["метка 1", "Метка 12"] },
        ])));
        assert_eq!(result.new_labels.len(), AI_IMPORT_MAX_NEW_LABELS);
        assert_eq!(result.dropped_labels, ["Метка 11", "Метка 12"]);
        assert_eq!(result.notes[1].labels, ["Метка 1"]);
    }

    #[test]
    fn keeps_at_most_a_hundred_cards_and_cuts_long_text() {
        let mut many: Vec<Value> = (0..AI_IMPORT_MAX_NOTES + 5)
            .map(|i| json!({ "title": format!("Карточка {i}") }))
            .collect();
        many[0] = json!({ "title": "Я".repeat(300), "body": "Т".repeat(25_000) });
        let result = ok(&answer(Value::Array(many)));
        assert_eq!(result.notes.len(), AI_IMPORT_MAX_NOTES);
        assert_eq!(result.over_limit, 5);
        assert_eq!(result.notes[0].title.chars().count(), 200);
        assert_eq!(result.notes[0].body.chars().count(), 20_000);
    }

    #[test]
    fn explains_what_is_wrong() {
        let labels = labels();
        let parse = |text: &str| parse_ai_import(text, &labels).err();
        assert_eq!(parse("Ответ без JSON"), Some(AiImportError::NoJson));
        assert_eq!(
            parse("```json\n{\"notes\": [\n```"),
            Some(AiImportError::InvalidJson)
        );
        assert_eq!(parse("{\"cards\": []}"), Some(AiImportError::NoNotes));
        assert_eq!(
            parse(&answer(json!([{ "body": "без заголовка" }]))),
            Some(AiImportError::NoNotes)
        );
    }

    #[test]
    fn reads_the_example_from_its_own_instruction() {
        let result = ok(AI_INSTRUCTION);
        assert_eq!(
            result.notes[0].title,
            "Меню паузы не закрывается с геймпада"
        );
        assert_eq!(result.notes[0].labels, ["Баг"]);
        assert!(result.notes[0].body.contains("\nКак повторить:"));
    }

    #[test]
    fn instruction_names_the_real_limits() {
        assert!(AI_INSTRUCTION.contains(&format!("\"devnotes\": {AI_IMPORT_VERSION},")));
        assert!(AI_INSTRUCTION.contains(&format!("до {TITLE_MAX_CHARS} символов")));
        assert!(AI_INSTRUCTION.contains(&format!("больше {AI_IMPORT_MAX_NEW_LABELS} новых")));
        assert!(AI_INSTRUCTION.contains(&format!("Не больше {AI_IMPORT_MAX_NOTES} карточек")));
    }
}
