//! Card content and the card layouts, computed in Rust: every card gets its
//! lines, badges, exact height and position, so Slint only draws the cards
//! that are on screen. Three layouts: the masonry grid, the board with one
//! column per status, and the review grid.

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
pub const SOLUTION_PAD_X: f32 = 12.0;
pub const SOLUTION_PAD_Y: f32 = 8.0;
pub const SOLUTION_MAX_LINES: usize = 3;
pub const BUTTONS_HEIGHT: f32 = 40.0;
const TITLE_BODY_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 12.0;
const BUTTONS_GAP: f32 = 16.0;
const TITLE_MAX_LINES: usize = 12;

/// Board: gap between columns, padding inside a column, the status header
/// above the cards, the gap between cards and the "Перетащите сюда" zone.
pub const BOARD_GAP: f32 = 16.0;
pub const BOARD_PAD: f32 = 12.0;
pub const BOARD_HEADER: f32 = 48.0;
pub const BOARD_CARD_GAP: f32 = 10.0;
pub const BOARD_DROP: f32 = 88.0;

/// Review cards are wider: up to three columns of at least this width.
pub const REVIEW_COLUMN_MIN: f32 = 280.0;

/// Which kind of card is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardStyle {
    /// Title, text, solution, status and labels, "Проект · дата".
    Grid,
    /// Compact: title, solution, labels with the date on the right. The
    /// column tells the status.
    Board,
    /// "От ИИ" and labels on top, title, text, source line, "Принять" and
    /// "Удалить".
    Review,
}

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
    /// "От ИИ" on review cards.
    Ai,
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
    pub title_y: f32,
    pub body: Vec<PreviewLine>,
    pub body_y: f32,
    /// "Как починил: …", wrapped; empty when there is no solution.
    pub solution_lines: Vec<String>,
    pub solution_y: f32,
    pub solution_height: f32,
    /// Badge positions relative to the badges block.
    pub badges: Vec<Badge>,
    pub badges_y: f32,
    pub footer: String,
    pub footer_y: f32,
    /// The footer is the date at the right end of the labels row (board).
    pub footer_right: bool,
    /// Top of the "Принять" / "Удалить" row (review only).
    pub buttons_y: f32,
    pub height: f32,
}

impl CardContent {
    /// Top of each body line inside the card, in the order of `body`.
    pub fn body_line_tops(&self) -> Vec<f32> {
        let mut y = self.body_y;
        self.body
            .iter()
            .map(|line| {
                let top = y;
                y += line_step(line);
                top
            })
            .collect()
    }
}

fn line_step(line: &PreviewLine) -> f32 {
    match line {
        PreviewLine::Text(_) => BODY_STEP,
        PreviewLine::Item { .. } => ITEM_STEP,
    }
}

pub struct CardInput<'a> {
    pub note: &'a Note,
    pub labels: &'a [Label],
    pub style: CardStyle,
    pub status_text: &'a str,
    pub untitled_text: &'a str,
    /// "Как починил".
    pub solution_text: &'a str,
    /// "От ИИ".
    pub ai_text: &'a str,
    /// "Платформер · сегодня" in the grid, the date alone on the board,
    /// "Платформер · вставка от ИИ · сегодня" on review cards.
    pub footer: String,
}

pub fn measure_card(m: &TextMeasure, input: &CardInput<'_>, width: f32) -> CardContent {
    let note = input.note;
    let style = input.style;
    let inner = (width - 2.0 * PADDING).max(40.0);
    let mut y = PADDING;

    let mut items = Vec::with_capacity(2 + note.labels.len());
    match style {
        CardStyle::Grid => items.push((BadgeKind::Status(note.status), input.status_text)),
        CardStyle::Review => items.push((BadgeKind::Ai, input.ai_text)),
        CardStyle::Board => {}
    }
    for name in &note.labels {
        items.push((BadgeKind::Label(label_color(input.labels, name)), name));
    }

    let footer_width = |text: &str| m.width(FontKind::Mono, FOOTER_SIZE, text).ceil();
    let date_width = if style == CardStyle::Board {
        footer_width(&input.footer).min(inner / 2.0)
    } else {
        0.0
    };
    let badges_width = if style == CardStyle::Board {
        (inner - date_width - 2.0 * BADGE_GAP).max(40.0)
    } else {
        inner
    };
    let (badges, badges_height) = place_badges(m, &items, badges_width);

    // Review cards start with their badges.
    let mut badges_y = 0.0;
    if style == CardStyle::Review {
        badges_y = y;
        y += badges_height + SECTION_GAP;
    }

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
    let title_y = y;
    y += title_lines.len() as f32 * TITLE_STEP;

    let body = if style == CardStyle::Board {
        Vec::new()
    } else {
        preview_lines(m, &note.body, inner)
    };
    let mut body_y = y;
    if !body.is_empty() {
        y += TITLE_BODY_GAP;
        body_y = y;
        y += body.iter().map(line_step).sum::<f32>();
    }

    let solution = note.solution.trim();
    let (solution_lines, solution_y, solution_height) =
        if solution.is_empty() || style == CardStyle::Review {
            (Vec::new(), y, 0.0)
        } else {
            y += SECTION_GAP;
            let lines = m.wrap(
                FontKind::Text,
                BODY_SIZE,
                &format!("{}: {solution}", input.solution_text),
                inner - 2.0 * SOLUTION_PAD_X,
                SOLUTION_MAX_LINES,
            );
            let height = lines.len() as f32 * BODY_STEP + 2.0 * SOLUTION_PAD_Y;
            let top = y;
            y += height;
            (lines, top, height)
        };

    let footer_text = if style == CardStyle::Board {
        input.footer.clone()
    } else {
        m.single_line(FontKind::Mono, FOOTER_SIZE, &input.footer, inner)
    };
    let (footer_y, buttons_y) = match style {
        CardStyle::Grid => {
            y += SECTION_GAP;
            badges_y = y;
            y += badges_height + SECTION_GAP;
            let footer_y = y;
            y += FOOTER_HEIGHT;
            (footer_y, 0.0)
        }
        CardStyle::Board => {
            y += SECTION_GAP;
            badges_y = y;
            y += badges_height;
            (badges_y + (BADGE_HEIGHT - FOOTER_HEIGHT) / 2.0, 0.0)
        }
        CardStyle::Review => {
            y += SECTION_GAP;
            let footer_y = y;
            y += FOOTER_HEIGHT + BUTTONS_GAP;
            let buttons_y = y;
            y += BUTTONS_HEIGHT;
            (footer_y, buttons_y)
        }
    };
    y += PADDING;

    CardContent {
        title_lines,
        title_placeholder,
        title_y,
        body,
        body_y,
        solution_lines,
        solution_y,
        solution_height,
        badges,
        badges_y,
        footer: footer_text,
        footer_y,
        footer_right: style == CardStyle::Board,
        buttons_y,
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

/// Badges in order, wrapping onto new rows. Returns them and the height of
/// the block.
fn place_badges(m: &TextMeasure, items: &[(BadgeKind, &str)], width: f32) -> (Vec<Badge>, f32) {
    let max = width.max(40.0);
    let mut badges = Vec::with_capacity(items.len());
    let (mut x, mut y) = (0.0_f32, 0.0_f32);
    for &(kind, text) in items {
        let text_width = m.width(FontKind::Mono, BADGE_FONT, text);
        let (text, w) = match kind {
            BadgeKind::Status(_) => (
                text.to_owned(),
                (text_width + 2.0 * STATUS_PAD + STATUS_DOT + 6.0 + 2.0).ceil(),
            ),
            BadgeKind::Ai => (text.to_owned(), (text_width + 2.0 * LABEL_PAD + 2.0).ceil()),
            BadgeKind::Label(_) => {
                let w = (text_width + 2.0 * LABEL_PAD).ceil();
                if w > max {
                    let cut = m.ellipsize(FontKind::Mono, BADGE_FONT, text, max - 2.0 * LABEL_PAD);
                    (cut, max)
                } else {
                    (text.to_owned(), w)
                }
            }
        };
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

/// Review cards: up to three columns that fill the width.
pub fn review_columns(width: f32) -> (usize, f32) {
    let count = (((width + GAP) / (REVIEW_COLUMN_MIN + GAP)).floor() as usize).clamp(1, 3);
    let column_width = (width - GAP * (count as f32 - 1.0)) / count as f32;
    (count, column_width.max(1.0))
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

/// One status column of the board, in grid coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BoardColumn {
    pub x: f32,
    pub width: f32,
    pub count: usize,
    /// Top of the "Перетащите сюда" zone.
    pub drop_y: f32,
    /// Height without and with the drop zone.
    pub height: f32,
    pub height_with_drop: f32,
}

/// Width of a board column and of the cards inside it.
pub fn board_widths(width: f32) -> (f32, f32) {
    let column = ((width - 2.0 * BOARD_GAP) / 3.0).max(1.0);
    (column, (column - 2.0 * BOARD_PAD).max(1.0))
}

/// Stacks the cards of each status column. `heights` holds three groups in
/// status order; placements come back in the same order, followed by the
/// columns and the height of the tallest one with its drop zone.
pub fn board(heights: [&[f32]; 3], width: f32) -> (Vec<Placement>, [BoardColumn; 3], f32) {
    let (column_width, _) = board_widths(width);
    let mut placements = Vec::with_capacity(heights.iter().map(|h| h.len()).sum());
    let mut columns = [BoardColumn::default(); 3];
    for (index, group) in heights.iter().enumerate() {
        let x = index as f32 * (column_width + BOARD_GAP);
        let mut y = BOARD_HEADER;
        for &h in *group {
            placements.push(Placement {
                x: x + BOARD_PAD,
                y,
            });
            y += h + BOARD_CARD_GAP;
        }
        let drop_y = y;
        let cards_bottom = if group.is_empty() {
            BOARD_HEADER
        } else {
            y - BOARD_CARD_GAP
        };
        let height_with_drop = drop_y + BOARD_DROP + BOARD_PAD;
        columns[index] = BoardColumn {
            x,
            width: column_width,
            count: group.len(),
            drop_y,
            // An empty column always shows the drop zone.
            height: if group.is_empty() {
                height_with_drop
            } else {
                cards_bottom + BOARD_PAD
            },
            height_with_drop,
        };
    }
    let total = columns
        .iter()
        .map(|c| c.height_with_drop)
        .fold(0.0, f32::max);
    (placements, columns, total)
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
    fn review_uses_up_to_three_wide_columns() {
        assert_eq!(review_columns(1136.0).0, 3);
        assert_eq!(review_columns(600.0).0, 2);
        assert_eq!(review_columns(200.0), (1, 200.0));
        let (n, w) = review_columns(1136.0);
        assert!((n as f32 * w + (n as f32 - 1.0) * GAP - 1136.0).abs() < 0.01);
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
    fn board_stacks_cards_per_status_column() {
        let (placements, columns, total) = board([&[100.0, 50.0], &[], &[80.0]], 932.0);
        let (column_width, card_width) = board_widths(932.0);
        assert_eq!(column_width, 300.0);
        assert_eq!(card_width, 276.0);
        assert_eq!(
            placements,
            [
                Placement {
                    x: BOARD_PAD,
                    y: BOARD_HEADER
                },
                Placement {
                    x: BOARD_PAD,
                    y: BOARD_HEADER + 110.0
                },
                Placement {
                    x: 2.0 * (300.0 + BOARD_GAP) + BOARD_PAD,
                    y: BOARD_HEADER
                },
            ]
        );
        assert_eq!(columns[0].count, 2);
        assert_eq!(columns[0].height, BOARD_HEADER + 160.0 + BOARD_PAD);
        assert_eq!(columns[0].drop_y, BOARD_HEADER + 160.0 + BOARD_CARD_GAP);
        // The empty column always shows its drop zone.
        assert_eq!(columns[1].height, columns[1].height_with_drop);
        assert_eq!(columns[1].drop_y, BOARD_HEADER);
        assert_eq!(total, columns[0].height_with_drop);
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

    fn measure_as(note: &Note, style: CardStyle, width: f32) -> CardContent {
        let m = TextMeasure::new();
        let labels = all_labels(&[]);
        measure_card(
            &m,
            &CardInput {
                note,
                labels: &labels,
                style,
                status_text: "Новое",
                untitled_text: "Без названия",
                solution_text: "Как починил",
                ai_text: "От ИИ",
                footer: "Без проекта · сегодня".into(),
            },
            width,
        )
    }

    fn measure(note: &Note, width: f32) -> CardContent {
        measure_as(note, CardStyle::Grid, width)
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
        assert_eq!(card.body_line_tops()[0], card.body_y);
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

    #[test]
    fn solution_shows_under_the_text_with_its_caption() {
        let mut n = note("Утечка", "Текст");
        let without = measure(&n, 272.0);
        n.solution = "Отписка от событий при уничтожении объекта".into();
        let with = measure(&n, 272.0);
        assert!(with.solution_lines[0].starts_with("Как починил: "));
        assert!(with.solution_y > with.body_y);
        assert!(with.badges_y > with.solution_y + with.solution_height);
        assert_eq!(
            with.height - without.height,
            SECTION_GAP + with.solution_height
        );
        n.solution = "длинное решение ".repeat(100);
        assert_eq!(measure(&n, 272.0).solution_lines.len(), SOLUTION_MAX_LINES);
    }

    #[test]
    fn board_card_has_no_text_or_status_and_puts_the_date_beside_labels() {
        let card = measure_as(&note("Меню", "Текст заметки"), CardStyle::Board, 276.0);
        assert!(card.body.is_empty());
        assert!(
            card.badges
                .iter()
                .all(|b| matches!(b.kind, BadgeKind::Label(_)))
        );
        assert!(card.footer_right);
        assert!(card.footer_y > card.badges_y && card.footer_y < card.badges_y + BADGE_HEIGHT);
        assert_eq!(card.height, card.badges_y + BADGE_HEIGHT + PADDING);
    }

    #[test]
    fn review_card_starts_with_ai_badge_and_ends_with_buttons() {
        let card = measure_as(&note("Меню", "Текст заметки"), CardStyle::Review, 360.0);
        assert_eq!(card.badges[0].kind, BadgeKind::Ai);
        assert_eq!(card.badges_y, PADDING);
        assert!(card.title_y > card.badges_y);
        assert!(card.buttons_y > card.footer_y);
        assert_eq!(card.height, card.buttons_y + BUTTONS_HEIGHT + PADDING);
    }
}
