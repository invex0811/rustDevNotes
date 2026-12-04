//! Text measurement with the embedded fonts, so card heights are known in
//! Rust before Slint draws anything.

use std::cell::RefCell;
use std::collections::HashMap;

use unicode_linebreak::{BreakOpportunity, linebreaks};

static INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
static MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontKind {
    Text,
    TextSemiBold,
    Mono,
}

/// Advance widths of one font, in font units, cached per character.
struct FontMetrics {
    face: ttf_parser::Face<'static>,
    units_per_em: f32,
    advances: RefCell<HashMap<char, u16>>,
}

impl FontMetrics {
    fn new(data: &'static [u8]) -> Self {
        let face = ttf_parser::Face::parse(data, 0).expect("embedded font must parse");
        Self {
            units_per_em: f32::from(face.units_per_em()),
            face,
            advances: RefCell::new(HashMap::new()),
        }
    }

    fn advance(&self, c: char) -> u16 {
        if let Some(&a) = self.advances.borrow().get(&c) {
            return a;
        }
        let glyph = self
            .face
            .glyph_index(c)
            .or_else(|| self.face.glyph_index('?'))
            .unwrap_or_default();
        let a = self.face.glyph_hor_advance(glyph).unwrap_or(0);
        self.advances.borrow_mut().insert(c, a);
        a
    }

    fn width(&self, text: &str, size: f32) -> f32 {
        let units: u32 = text
            .chars()
            .filter(|c| !c.is_control())
            .map(|c| u32::from(self.advance(c)))
            .sum();
        units as f32 * size / self.units_per_em
    }
}

pub struct TextMeasure {
    text: FontMetrics,
    semibold: FontMetrics,
    mono: FontMetrics,
}

impl Default for TextMeasure {
    fn default() -> Self {
        Self::new()
    }
}

impl TextMeasure {
    pub fn new() -> Self {
        Self {
            text: FontMetrics::new(INTER_REGULAR),
            semibold: FontMetrics::new(INTER_SEMIBOLD),
            mono: FontMetrics::new(MONO_REGULAR),
        }
    }

    fn font(&self, kind: FontKind) -> &FontMetrics {
        match kind {
            FontKind::Text => &self.text,
            FontKind::TextSemiBold => &self.semibold,
            FontKind::Mono => &self.mono,
        }
    }

    pub fn width(&self, kind: FontKind, size: f32, text: &str) -> f32 {
        self.font(kind).width(text, size)
    }

    /// Breaks `text` into lines no wider than `max_width`, following Unicode
    /// line breaking like Slint does. Explicit line breaks are kept. A word
    /// longer than a line is split by characters. Returns at most `max_lines`
    /// lines; when text is cut, the last line ends with "…".
    pub fn wrap(
        &self,
        kind: FontKind,
        size: f32,
        text: &str,
        max_width: f32,
        max_lines: usize,
    ) -> Vec<String> {
        let font = self.font(kind);
        let mut lines: Vec<String> = Vec::new();
        let mut truncated = false;

        'paragraphs: for paragraph in text.split('\n') {
            let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
            let mut line = String::new();
            let mut start = 0;
            for (end, opportunity) in linebreaks(paragraph) {
                let segment = &paragraph[start..end];
                start = end;
                let segment = if opportunity == BreakOpportunity::Mandatory {
                    segment.trim_end_matches(['\n', '\r'])
                } else {
                    segment
                };
                let candidate = format!("{line}{segment}");
                if font.width(candidate.trim_end(), size) <= max_width || line.is_empty() {
                    line = candidate;
                } else {
                    lines.push(line.trim_end().to_owned());
                    if lines.len() == max_lines {
                        truncated = true;
                        break 'paragraphs;
                    }
                    line = segment.to_owned();
                }
                // A single segment wider than the line: split by characters.
                while font.width(line.trim_end(), size) > max_width && line.chars().count() > 1 {
                    let (head, tail) = split_to_width(font, &line, size, max_width);
                    lines.push(head);
                    if lines.len() == max_lines {
                        truncated = true;
                        break 'paragraphs;
                    }
                    line = tail;
                }
            }
            lines.push(line.trim_end().to_owned());
            if lines.len() == max_lines {
                // Anything left after this paragraph is cut.
                truncated = true;
                break;
            }
        }

        // The loop above marks a cut even when the last allowed line was the
        // end of the text; check the remaining text to be sure.
        if truncated && joined_len(&lines) >= visible_len(text) {
            truncated = false;
        }
        if truncated && let Some(last) = lines.last_mut() {
            *last = self.ellipsize(kind, size, last, max_width);
        }
        lines
    }

    /// Fits one line into `max_width`, ending it with "…".
    pub fn ellipsize(&self, kind: FontKind, size: f32, line: &str, max_width: f32) -> String {
        let font = self.font(kind);
        let ellipsis = font.width("…", size);
        let mut out = String::new();
        let mut width = 0.0;
        for c in line.chars() {
            let w = font.width(c.encode_utf8(&mut [0; 4]), size);
            if width + w + ellipsis > max_width {
                break;
            }
            out.push(c);
            width += w;
        }
        let mut out = out.trim_end().to_owned();
        out.push('…');
        out
    }

    /// One line cut to `max_width` with "…" if it does not fit.
    pub fn single_line(&self, kind: FontKind, size: f32, text: &str, max_width: f32) -> String {
        let line = text.lines().next().unwrap_or("");
        if self.width(kind, size, line) <= max_width {
            line.to_owned()
        } else {
            self.ellipsize(kind, size, line, max_width)
        }
    }
}

/// Visible characters of the text; spaces at line ends are dropped when
/// wrapping, so they are not counted.
fn visible_len(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

fn joined_len(lines: &[String]) -> usize {
    lines.iter().map(|l| visible_len(l)).sum()
}

fn split_to_width(font: &FontMetrics, line: &str, size: f32, max_width: f32) -> (String, String) {
    let mut head = String::new();
    let mut width = 0.0;
    let mut split_at = line.len();
    for (i, c) in line.char_indices() {
        let w = font.width(c.encode_utf8(&mut [0; 4]), size);
        if width + w > max_width && !head.is_empty() {
            split_at = i;
            break;
        }
        head.push(c);
        width += w;
    }
    (head, line[split_at..].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_is_monospaced() {
        let m = TextMeasure::new();
        let a = m.width(FontKind::Mono, 12.0, "iiii");
        let b = m.width(FontKind::Mono, 12.0, "ЖЖЖЖ");
        assert!((a - b).abs() < 0.01);
        assert!(
            (a - 4.0 * 7.2).abs() < 0.5,
            "JetBrains Mono is 600/1000 em wide: {a}"
        );
    }

    #[test]
    fn wraps_at_spaces_and_keeps_explicit_breaks() {
        let m = TextMeasure::new();
        let width = m.width(FontKind::Text, 14.0, "Персонаж проваливается");
        let lines = m.wrap(
            FontKind::Text,
            14.0,
            "Персонаж проваливается под пол\nвторая строка",
            width + 1.0,
            10,
        );
        assert_eq!(
            lines,
            ["Персонаж проваливается", "под пол", "вторая строка"]
        );
    }

    #[test]
    fn cuts_to_max_lines_with_ellipsis() {
        let m = TextMeasure::new();
        let text = "слово ".repeat(100);
        let lines = m.wrap(FontKind::Text, 14.0, &text, 200.0, 4);
        assert_eq!(lines.len(), 4);
        assert!(lines[3].ends_with('…'));
        for line in &lines {
            assert!(m.width(FontKind::Text, 14.0, line) <= 200.5, "{line}");
        }
    }

    #[test]
    fn exact_fit_is_not_marked_as_cut() {
        let m = TextMeasure::new();
        let lines = m.wrap(FontKind::Text, 14.0, "одна\nдве", 300.0, 2);
        assert_eq!(lines, ["одна", "две"]);
    }

    #[test]
    fn long_word_is_split() {
        let m = TextMeasure::new();
        let word = "Ж".repeat(60);
        let lines = m.wrap(FontKind::Text, 14.0, &word, 100.0, 50);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), word);
        for line in &lines {
            assert!(m.width(FontKind::Text, 14.0, line) <= 100.5);
        }
    }

    #[test]
    fn empty_text_is_one_empty_line() {
        let m = TextMeasure::new();
        assert_eq!(m.wrap(FontKind::Text, 14.0, "", 100.0, 4), [""]);
    }
}
