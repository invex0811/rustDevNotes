//! Card content and the masonry grid, computed in Rust: every card gets its
//! lines, badges, exact height and position, so Slint only draws the cards
//! that are on screen.

use devnotes_core::checklist::{BodyLine, parse_body};
use devnotes_core::labels::{Label, label_color};
use devnotes_core::{LabelColor, Note, Status};

use crate::text::{FontKind, TextMeasure};

pub const COLUMN_MIN: f32 = 240.0;
pub const COLUMN_MAX: f32 = 320.0;
pub const GAP: f32 = 14.0;

pub const PADDING: f32 = 16.0;
pub const TITLE_SIZE: f32 = 15.0;
pub const TITLE_STEP: f32 = 20.0;
pub const BODY_SIZE: f32 = 14.0;
pub const BODY_STEP: f32 = 20.0;
pub const ITEM_STEP: f32 = 22.0;
pub const CHECKBOX: f32 = 16.0;
pub const CHECKBOX_GAP: f32 = 8.0;
pub const BODY_MAX_LINES: usize = 4;
pub const BADGE_HEIGHT: f32 = 24.0;
pub const BADGE_GAP: f32 = 6.0;
pub const BADGE_FONT: f32 = 12.0;
pub const STATUS_PAD: f32 = 10.0;
pub const STATUS_DOT: f32 = 6.0;
pub const LABEL_PAD: f32 = 8.0;
pub const FOOTER_SIZE: f32 = 12.0;
pub const FOOTER_HEIGHT: f32 = 16.0;
pub const PIN_SPACE: f32 = 24.0;
const TITLE_BODY_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 12.0;
const TITLE_MAX_LINES: usize = 12;

#[derive(Debug, Clone, PartialEq)]
pub enum PreviewLine {
    Text(String),
    Item {
        text: String,
        checked: bool,
        line: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeKind {
    Status(Status),
    Label(LabelColor),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub kind: BadgeKind,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

/// Everything a card shows, laid out for one width.
#[derive(Debug, Clone, PartialEq)]
pub struct CardContent {
    pub title_lines: Vec<String>,
    /// The note has no title; the card shows a muted placeholder.
    pub title_placeholder: bool,
    pub body: Vec<PreviewLine>,
    /// Badge positions relative to the badges block.
    pub badges: Vec<Badge>,
    pub badges_y: f32,
    pub footer: String,
    pub footer_y: f32,
    pub height: f32,
}

impl CardContent {
    /// Top of each body line inside the card, in the order of `body`.
    pub fn body_line_tops(&self) -> Vec<f32> {
        let mut y = PADDING + self.title_lines.len() as f32 * TITLE_STEP + TITLE_BODY_GAP;
        self.body
            .iter()
            .map(|line| {
                let top = y;
                y += match line {
                    PreviewLine::Text(_) => BODY_STEP,
                    PreviewLine::Item { .. } => ITEM_STEP,
                };
                top
            })
            .collect()
    }
}

pub struct CardInput<'a> {
    pub note: &'a Note,
    pub labels: &'a [Label],
    pub status_text: &'a str,
    pub untitled_text: &'a str,
    /// "Платформер · сегодня".
    pub footer: String,
}

pub fn measure_card(m: &TextMeasure, input: &CardInput<'_>, width: f32) -> CardContent {
    let note = input.note;
    let inner = (width - 2.0 * PADDING).max(40.0);
    let title_width = if note.pinned {
        inner - PIN_SPACE
    } else {
        inner
    };

    let title_placeholder = note.title.trim().is_empty();
    let title_text = if title_placeholder {
        input.untitled_text
    } else {
        note.title.trim()
    };
    let title_lines = m.wrap(
        FontKind::TextSemiBold,
        TITLE_SIZE,
        title_text,
        title_width,
        TITLE_MAX_LINES,
    );
    let mut y = PADDING + title_lines.len() as f32 * TITLE_STEP;

    let body = preview_lines(m, &note.body, inner);
    if !body.is_empty() {
        y += TITLE_BODY_GAP;
        for line in &body {
            y += match line {
                PreviewLine::Text(_) => BODY_STEP,
                PreviewLine::Item { .. } => ITEM_STEP,
            };
        }
    }

    y += SECTION_GAP;
    let badges_y = y;
    let (badges, badges_height) = place_badges(m, input, inner);
    y += badges_height;

    y += SECTION_GAP;
    let footer_y = y;
    let footer = m.single_line(FontKind::Mono, FOOTER_SIZE, &input.footer, inner);
    y += FOOTER_HEIGHT + PADDING;

    CardContent {
        title_lines,
        title_placeholder,
        body,
        badges,
        badges_y,
        footer,
        footer_y,
        height: y.ceil(),
    }
}

/// Up to four lines of the body. Plain text wraps; with a checklist every
/// non-empty line takes one row, cut with "…".
pub fn preview_lines(m: &TextMeasure, body: &str, width: f32) -> Vec<PreviewLine> {
    let lines = parse_body(body);
    if lines.iter().all(|l| l.text().trim().is_empty()) {
        return Vec::new();
    }
    let has_items = lines.iter().any(|l| matches!(l, BodyLine::Item { .. }));
    if !has_items {
        return m
            .wrap(
                FontKind::Text,
                BODY_SIZE,
                body.trim(),
                width,
                BODY_MAX_LINES,
            )
            .into_iter()
            .map(PreviewLine::Text)
            .collect();
    }
    lines
        .iter()
        .filter(|l| !l.text().trim().is_empty())
        .take(BODY_MAX_LINES)
        .map(|l| match l {
            BodyLine::Text { text, .. } => {
                PreviewLine::Text(m.single_line(FontKind::Text, BODY_SIZE, text, width))
            }
            BodyLine::Item {
                text,
                checked,
                line,
            } => PreviewLine::Item {
                text: m.single_line(
                    FontKind::Text,
                    BODY_SIZE,
                    text,
                    width - CHECKBOX - CHECKBOX_GAP,
                ),
                checked: *checked,
                line: *line,
            },
        })
        .collect()
}

/// Status pill first, then labels, wrapping onto new rows.
fn place_badges(m: &TextMeasure, input: &CardInput<'_>, width: f32) -> (Vec<Badge>, f32) {
    let mut badges = Vec::with_capacity(1 + input.note.labels.len());
    let status_width = m.width(FontKind::Mono, BADGE_FONT, input.status_text)
        + 2.0 * STATUS_PAD
        + STATUS_DOT
        + 6.0
        + 2.0;
    let mut items = vec![(
        BadgeKind::Status(input.note.status),
        input.status_text.to_owned(),
        status_width.ceil(),
    )];
    for name in &input.note.labels {
        let w = (m.width(FontKind::Mono, BADGE_FONT, name) + 2.0 * LABEL_PAD).ceil();
        let max = width.max(40.0);
        let (text, w) = if w > max {
            let cut = m.ellipsize(FontKind::Mono, BADGE_FONT, name, max - 2.0 * LABEL_PAD);
            (cut, max)
        } else {
            (name.clone(), w)
        };
        items.push((BadgeKind::Label(label_color(input.labels, name)), text, w));
    }

    let (mut x, mut y) = (0.0_f32, 0.0_f32);
    for (kind, text, w) in items {
        if x > 0.0 && x + w > width {
            x = 0.0;
            y += BADGE_HEIGHT + BADGE_GAP;
        }
        badges.push(Badge {
            kind,
            text,
            x,
            y,
            width: w,
        });
        x += w + BADGE_GAP;
    }
    (badges, y + BADGE_HEIGHT)
}

/// Number of columns and their width for the available grid width.
pub fn columns(width: f32) -> (usize, f32) {
    if width <= COLUMN_MIN {
        return (1, width.clamp(1.0, COLUMN_MAX));
    }
    let mut count = ((width + GAP) / (COLUMN_MAX + GAP)).ceil().max(1.0) as usize;
    let column_width = |n: usize| (width - GAP * (n as f32 - 1.0)) / n as f32;
    while count > 1 && column_width(count) < COLUMN_MIN {
        count -= 1;
    }
    (count, column_width(count).min(COLUMN_MAX))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
}

/// Puts each card, in order, into the currently shortest column.
/// Returns positions and the total height.
pub fn masonry(heights: &[f32], count: usize, column_width: f32) -> (Vec<Placement>, f32) {
    let count = count.max(1);
    let mut tops = vec![0.0_f32; count];
    let placements = heights
        .iter()
        .map(|&h| {
            let (column, top) = tops
                .iter()
                .copied()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap_or((0, 0.0));
            tops[column] = top + h + GAP;
            Placement {
                x: column as f32 * (column_width + GAP),
                y: top,
            }
        })
        .collect();
    let total = tops.iter().copied().fold(0.0, f32::max);
    (placements, (total - GAP).max(0.0))
}

/// Indices of placed cards that intersect the vertical range `[top, bottom)`.
pub fn visible(placements: &[Placement], heights: &[f32], top: f32, bottom: f32) -> Vec<usize> {
    placements
        .iter()
        .zip(heights)
        .enumerate()
        .filter(|(_, (p, h))| p.y < bottom && p.y + **h > top)
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use devnotes_core::Timestamp;
    use devnotes_core::labels::all_labels;

    #[test]
    fn column_count_keeps_width_in_range() {
        for width in [250.0, 500.0, 760.0, 1000.0, 1200.0, 1400.0, 2600.0] {
            let (n, w) = columns(width);
            assert!((COLUMN_MIN..=COLUMN_MAX).contains(&w), "{width}: {n} x {w}");
            assert!(n as f32 * w + (n as f32 - 1.0) * GAP <= width + 0.01);
        }
        assert_eq!(columns(1136.0).0, 4, "mockup width gives four columns");
        assert_eq!(columns(100.0), (1, 100.0));
    }

    #[test]
    fn masonry_fills_shortest_column_first() {
        let (p, total) = masonry(&[100.0, 50.0, 30.0, 10.0], 2, 200.0);
        assert_eq!(p[0], Placement { x: 0.0, y: 0.0 });
        assert_eq!(p[1], Placement { x: 214.0, y: 0.0 });
        assert_eq!(p[2], Placement { x: 214.0, y: 64.0 });
        assert_eq!(p[3], Placement { x: 214.0, y: 108.0 });
        assert_eq!(total, 118.0_f32.max(100.0));
    }

    #[test]
    fn visible_range() {
        let heights = [100.0, 100.0, 100.0];
        let (p, _) = masonry(&heights, 1, 200.0);
        assert_eq!(visible(&p, &heights, 0.0, 50.0), [0]);
        assert_eq!(visible(&p, &heights, 150.0, 250.0), [1, 2]);
        assert!(visible(&p, &heights, 1000.0, 2000.0).is_empty());
    }

    fn note(title: &str, body: &str) -> Note {
        let mut n = Note::new_user(
            title,
            None,
            vec!["Баг".into(), "Идея".into()],
            Timestamp::now(),
        );
        n.body = body.into();
        n
    }

    fn measure(note: &Note, width: f32) -> CardContent {
        let m = TextMeasure::new();
        let labels = all_labels(&[]);
        measure_card(
            &m,
            &CardInput {
                note,
                labels: &labels,
                status_text: "Новое",
                untitled_text: "Без названия",
                footer: "Без проекта · сегодня".into(),
            },
            width,
        )
    }

    #[test]
    fn card_height_grows_with_content_and_caps_body() {
        let short = measure(&note("Короткий", ""), 272.0);
        let with_body = measure(&note("Короткий", "Одна строка текста"), 272.0);
        let long_body = measure(&note("Короткий", &"длинный текст ".repeat(200)), 272.0);
        assert!(short.body.is_empty());
        assert_eq!(with_body.body.len(), 1);
        assert_eq!(long_body.body.len(), BODY_MAX_LINES);
        assert!(short.height < with_body.height && with_body.height < long_body.height);
        assert_eq!(
            long_body.height - short.height,
            TITLE_BODY_GAP + BODY_STEP * BODY_MAX_LINES as f32
        );
    }

    #[test]
    fn checklist_preview_keeps_line_numbers() {
        let card = measure(&note("Список", "Купить:\n\n[ ] молоко\n[x] хлеб"), 272.0);
        assert_eq!(
            card.body,
            vec![
                PreviewLine::Text("Купить:".into()),
                PreviewLine::Item {
                    text: "молоко".into(),
                    checked: false,
                    line: 2
                },
                PreviewLine::Item {
                    text: "хлеб".into(),
                    checked: true,
                    line: 3
                },
            ]
        );
    }

    #[test]
    fn badges_wrap_to_new_rows_on_narrow_cards() {
        let mut n = note("Метки", "");
        n.labels = (0..8).map(|i| format!("Метка номер {i}")).collect();
        let card = measure(&n, 260.0);
        assert!(card.badges.iter().any(|b| b.y > 0.0));
        for badge in &card.badges {
            assert!(badge.x + badge.width <= 260.0 - 2.0 * PADDING + 0.5);
        }
        assert!(matches!(
            card.badges[0].kind,
            BadgeKind::Status(Status::New)
        ));
    }

    #[test]
    fn untitled_note_uses_placeholder() {
        let card = measure(&note("  ", ""), 272.0);
        assert!(card.title_placeholder);
        assert_eq!(card.title_lines, ["Без названия"]);
    }
}
