//! Checklist lines inside a plain-text body: `[ ]` and `[x]` at line start.

/// One line of a note body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyLine<'a> {
    Text {
        line: usize,
        text: &'a str,
    },
    Item {
        line: usize,
        text: &'a str,
        checked: bool,
    },
}

impl BodyLine<'_> {
    pub fn text(&self) -> &str {
        match self {
            BodyLine::Text { text, .. } | BodyLine::Item { text, .. } => text,
        }
    }
}

/// Recognises `[ ] text`, `[x] text` and `[X] text`; returns (checked, text).
fn parse_item(raw: &str) -> Option<(bool, &str)> {
    let rest = raw.strip_prefix('[')?;
    let mut chars = rest.chars();
    let mark = chars.next()?;
    let checked = match mark {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let after = chars.as_str().strip_prefix(']')?;
    Some((checked, after.strip_prefix(' ').unwrap_or(after)))
}

/// Splits a body into lines, recognising checklist items. Accepts `\r\n`.
pub fn parse_body(body: &str) -> Vec<BodyLine<'_>> {
    if body.is_empty() {
        return Vec::new();
    }
    body.split('\n')
        .map(|raw| raw.strip_suffix('\r').unwrap_or(raw))
        .enumerate()
        .map(|(line, raw)| match parse_item(raw) {
            Some((checked, text)) => BodyLine::Item {
                line,
                text,
                checked,
            },
            None => BodyLine::Text { line, text: raw },
        })
        .collect()
}

pub fn has_checklist(body: &str) -> bool {
    parse_body(body)
        .iter()
        .any(|l| matches!(l, BodyLine::Item { .. }))
}

/// Flips `[ ]` and `[x]` on the given line; other lines stay as they are.
pub fn toggle_checklist_line(body: &str, line: usize) -> String {
    let mut lines: Vec<String> = body.split('\n').map(str::to_owned).collect();
    let Some(raw) = lines.get(line) else {
        return body.to_owned();
    };
    let Some((checked, _)) = parse_item(raw.strip_suffix('\r').unwrap_or(raw)) else {
        return body.to_owned();
    };
    let mark = if checked { ' ' } else { 'x' };
    // The first three bytes are '[', an ASCII mark and ']'.
    let rewritten = format!("[{mark}]{}", &raw[3..]);
    lines[line] = rewritten;
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_items_and_text() {
        let lines = parse_body("Купить:\n[ ] молоко\n[x] хлеб\n[X]сыр\n[-] нет");
        assert_eq!(
            lines,
            vec![
                BodyLine::Text {
                    line: 0,
                    text: "Купить:"
                },
                BodyLine::Item {
                    line: 1,
                    text: "молоко",
                    checked: false
                },
                BodyLine::Item {
                    line: 2,
                    text: "хлеб",
                    checked: true
                },
                BodyLine::Item {
                    line: 3,
                    text: "сыр",
                    checked: true
                },
                BodyLine::Text {
                    line: 4,
                    text: "[-] нет"
                },
            ]
        );
        assert!(parse_body("").is_empty());
        assert!(has_checklist("a\n[ ] b"));
        assert!(!has_checklist("a\nb"));
    }

    #[test]
    fn toggles_only_checklist_lines() {
        let body = "Купить:\n[ ] молоко\r\n[x] хлеб";
        assert_eq!(
            toggle_checklist_line(body, 1),
            "Купить:\n[x] молоко\r\n[x] хлеб"
        );
        assert_eq!(
            toggle_checklist_line(body, 2),
            "Купить:\n[ ] молоко\r\n[ ] хлеб"
        );
        assert_eq!(toggle_checklist_line(body, 0), body);
        assert_eq!(toggle_checklist_line(body, 9), body);
    }
}
