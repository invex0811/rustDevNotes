//! Text length limits, counted in characters (Unicode scalar values).

pub const TITLE_MAX_CHARS: usize = 200;
pub const BODY_MAX_CHARS: usize = 20_000;
pub const PROJECT_NAME_MAX_CHARS: usize = 80;
pub const LABEL_NAME_MAX_CHARS: usize = 40;

/// Cuts `text` to at most `max` characters, never splitting a character.
pub fn clamp_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((byte_index, _)) => text[..byte_index].to_owned(),
        None => text.to_owned(),
    }
}

pub fn clamp_title(title: &str) -> String {
    clamp_chars(title, TITLE_MAX_CHARS)
}

pub fn clamp_body(body: &str) -> String {
    clamp_chars(body, BODY_MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_by_characters_not_bytes() {
        assert_eq!(clamp_chars("Баг", 2), "Ба");
        assert_eq!(clamp_chars("Баг", 3), "Баг");
        assert_eq!(clamp_chars("", 5), "");
        let long = "я".repeat(TITLE_MAX_CHARS + 10);
        assert_eq!(clamp_title(&long).chars().count(), TITLE_MAX_CHARS);
    }
}
