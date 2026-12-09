//! Card content and the card layouts, computed in Rust: every card gets its
//! lines, badges, exact height and position, so Slint only draws the cards
//! that are on screen. Three layouts: the masonry grid, the board with one
//! column per status, and the review cards.

use devnotes_core::checklist::{BodyLine, parse_body};
use devnotes_core::labels::{Label, label_color};
use devnotes_core::{LabelColor, Note, Status};

use crate::text::{FontKind, TextMeasure};

/// Grid: at most three columns, each at least this wide.
pub const COLUMN_MIN: f32 = 260.0;
pub const MAX_COLUMNS: usize = 3;
pub const GAP: f32 = 16.0;

pub const PADDING: f32 = 16.0;
/// The top row: status, number and time (grid), number and the AI mark
/// (board), the AI mark and "в проект" (review).
pub const META_HEIGHT: f32 = 20.0;
const META_GAP: f32 = 10.0;
pub const TITLE_SIZE: f32 = 15.0;
pub const TITLE_STEP: f32 = 20.0;
pub const BODY_SIZE: f32 = 14.0;
pub const BODY_STEP: f32 = 20.0;
pub const ITEM_STEP: f32 = 22.0;
pub const CHECKBOX: f32 = 16.0;
pub const CHECKBOX_GAP: f32 = 8.0;
pub const BODY_MAX_LINES: usize = 4;
/// The checklist progress row: a bar and "2/4".
pub const PROGRESS_HEIGHT: f32 = 14.0;
pub const BADGE_HEIGHT: f32 = 22.0;
pub const BADGE_GAP: f32 = 6.0;
pub const BADGE_FONT: f32 = 12.0;
const LABEL_PAD: f32 = 8.0;
/// "ИИ · Claude Code (MCP)": icon, gap and mono text.
pub const AI_FONT: f32 = 11.0;
const AI_PAD: f32 = 7.0;
const AI_ICON: f32 = 12.0 + 5.0;
/// "Как починил" in the grid: a caption over the text on a green tint.
pub const SOLUTION_PAD: f32 = 10.0;
pub const SOLUTION_CAPTION: f32 = 16.0;
const SOLUTION_CAPTION_GAP: f32 = 2.0;
pub const SOLUTION_SIZE: f32 = 13.0;
pub const SOLUTION_STEP: f32 = 18.0;
const SOLUTION_MAX_LINES: usize = 3;
/// "↳ как починил" on the board: monospace, without a box.
pub const BOARD_SOLUTION_SIZE: f32 = 12.0;
const BOARD_SOLUTION_LINES: usize = 2;
pub const BUTTONS_HEIGHT: f32 = 32.0;
const TITLE_BODY_GAP: f32 = 6.0;
const SECTION_GAP: f32 = 12.0;
const BUTTONS_GAP: f32 = 14.0;
const TITLE_MAX_LINES: usize = 12;
const COMPACT_TITLE_LINES: usize = 4;

/// Board: gap between columns, padding inside a column, the status header
/// above the cards, the gap between cards and the "Перетащите сюда" zone.
pub const BOARD_GAP: f32 = 16.0;
pub const BOARD_PAD: f32 = 10.0;
pub const BOARD_HEADER: f32 = 48.0;
pub const BOARD_CARD_GAP: f32 = 10.0;
pub const BOARD_DROP: f32 = 88.0;

/// Review cards: up to two columns beside the "Вставить ответ ИИ" panel.
pub const REVIEW_COLUMN_MIN: f32 = 300.0;
const REVIEW_MAX_COLUMNS: usize = 2;

/// Which kind of card is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardStyle {
    /// Status, number and time; title, text, checklist progress, "Как
    /// починил", labels and the AI mark.
    Grid,
    /// Compact: number and AI mark, title, "↳ как починил" when done,
    /// labels. The column tells the status.
    Board,
    /// The AI mark and "в проект", title, text, labels and "Отклонить",
    /// "Изменить", "Принять".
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
    Label(LabelColor),
    /// "ИИ · Claude Code (MCP)" among the labels of a grid card.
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
    /// "RK-41" (grid and board).
    pub number: String,
    /// "14:32", "вчера", "5 дек" (grid).
    pub time: String,
    /// The AI mark in the top row (board and review); empty otherwise.
    pub meta_mark: String,
    pub title_lines: Vec<String>,
    /// The note has no title; the card shows a muted placeholder.
    pub title_placeholder: bool,
    pub title_y: f32,
    pub body: Vec<PreviewLine>,
    pub body_y: f32,
    /// Ticked and all checklist items, for the progress row; (0, 0) hides it.
    pub progress: (usize, usize),
    pub progress_y: f32,
    /// The solution, wrapped; empty when there is none to show.
    pub solution_lines: Vec<String>,
    pub solution_y: f32,
    pub solution_height: f32,
    /// Badge positions relative to the badges block.
    pub badges: Vec<Badge>,
    pub badges_y: f32,
    /// Top of the "Отклонить" / "Изменить" / "Принять" row (review only).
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
    pub untitled_text: &'a str,
    /// "RK-41".
    pub number: String,
    /// "14:32", "вчера".
    pub time: String,
    /// "ИИ · Claude Code (MCP)"; empty for the user's own notes.
    pub ai_mark: &'a str,
}

pub fn measure_card(m: &TextMeasure, input: &CardInput<'_>, width: f32) -> CardContent {
    let note = input.note;
    let style = input.style;
    let inner = (width - 2.0 * PADDING).max(40.0);
    let mut y = PADDING;

    // Top row.
    y += META_HEIGHT + META_GAP;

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
        inner,
        if style == CardStyle::Grid {
            TITLE_MAX_LINES
        } else {
            COMPACT_TITLE_LINES
        },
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

    let progress = if style == CardStyle::Grid {
        checklist_progress(&note.body)
    } else {
        (0, 0)
    };
    let mut progress_y = y;
    if progress.1 > 0 {
        y += 10.0;
        progress_y = y;
        y += PROGRESS_HEIGHT;
    }

    let solution = note.solution.trim();
    let mut solution_lines = Vec::new();
    let mut solution_y = y;
    let mut solution_height = 0.0;
    match style {
        CardStyle::Grid if !solution.is_empty() => {
            solution_lines = m.wrap(
                FontKind::Text,
                SOLUTION_SIZE,
                solution,
                inner - 2.0 * SOLUTION_PAD,
                SOLUTION_MAX_LINES,
            );
            solution_height = 2.0 * SOLUTION_PAD
                + SOLUTION_CAPTION
                + SOLUTION_CAPTION_GAP
                + solution_lines.len() as f32 * SOLUTION_STEP;
        }
        CardStyle::Board if !solution.is_empty() && note.status == Status::Done => {
            solution_lines = m.wrap(
                FontKind::Mono,
                BOARD_SOLUTION_SIZE,
                &format!("↳ {solution}"),
                inner,
                BOARD_SOLUTION_LINES,
            );
            solution_height = solution_lines.len() as f32 * SOLUTION_STEP;
        }
        _ => {}
    }
    if solution_height > 0.0 {
        y += if style == CardStyle::Board {
            6.0
        } else {
            SECTION_GAP
        };
        solution_y = y;
        y += solution_height;
    }

    let mut items: Vec<(BadgeKind, &str)> = note
        .labels
        .iter()
        .map(|name| {
            (
                BadgeKind::Label(label_color(input.labels, name)),
                name.as_str(),
            )
        })
        .collect();
    if style == CardStyle::Grid && !input.ai_mark.is_empty() {
        items.push((BadgeKind::Ai, input.ai_mark));
    }
    let (badges, badges_height) = place_badges(m, &items, inner);
    let mut badges_y = y;
    if !badges.is_empty() {
        y += SECTION_GAP;
        badges_y = y;
        y += badges_height;
    }

    let mut buttons_y = 0.0;
    if style == CardStyle::Review {
        y += BUTTONS_GAP;
        buttons_y = y;
        y += BUTTONS_HEIGHT;
    }
    y += PADDING;

    CardContent {
        number: input.number.clone(),
        time: input.time.clone(),
        meta_mark: if style == CardStyle::Grid {
            String::new()
        } else {
            input.ai_mark.to_owned()
        },
        title_lines,
        title_placeholder,
        title_y,
        body,
        body_y,
        progress,
        progress_y,
        solution_lines,
        solution_y,
        solution_height,
        badges,
        badges_y,
        buttons_y,
        height: y.ceil(),
    }
}

/// Ticked and all checklist items of a body.
pub fn checklist_progress(body: &str) -> (usize, usize) {
    parse_body(body)
        .iter()
        .fold((0, 0), |(done, all), line| match line {
            BodyLine::Item { checked, .. } => (done + usize::from(*checked), all + 1),
            BodyLine::Text { .. } => (done, all),
        })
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

/// Width of a label badge and its text, cut to `max`.
fn label_badge(m: &TextMeasure, text: &str, max: f32) -> (String, f32) {
    // Labels are drawn in Inter Medium; Regular plus a little slack.
    let w = (m.width(FontKind::Text, BADGE_FONT, text) * 1.04 + 2.0 * LABEL_PAD).ceil();
    if w > max {
        let cut = m.ellipsize(
            FontKind::Text,
            BADGE_FONT,
            text,
            max - 2.0 * LABEL_PAD - 4.0,
        );
        (cut, max)
    } else {
        (text.to_owned(), w)
    }
}

/// Width of an AI mark ("ИИ · вставка ответа").
pub fn ai_mark_width(m: &TextMeasure, text: &str) -> f32 {
    (m.width(FontKind::Mono, AI_FONT, text) + AI_ICON + 2.0 * AI_PAD).ceil()
}

/// Badges in order, wrapping onto new rows. Returns them and the height of
/// the block.
fn place_badges(m: &TextMeasure, items: &[(BadgeKind, &str)], width: f32) -> (Vec<Badge>, f32) {
    if items.is_empty() {
        return (Vec::new(), 0.0);
    }
    let max = width.max(40.0);
    let mut badges = Vec::with_capacity(items.len());
    let (mut x, mut y) = (0.0_f32, 0.0_f32);
    for &(kind, text) in items {
        let (text, w) = match kind {
            BadgeKind::Ai => (text.to_owned(), ai_mark_width(m, text).min(max)),
            BadgeKind::Label(_) => label_badge(m, text, max),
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

/// Columns of `min` width or more, at most `max` of them, filling `width`.
fn fill_columns(width: f32, min: f32, max: usize) -> (usize, f32) {
    let count = (((width + GAP) / (min + GAP)).floor() as usize).clamp(1, max);
    let column_width = (width - GAP * (count as f32 - 1.0)) / count as f32;
    (count, column_width.max(1.0))
}

/// Number of grid columns and their width: three on a wide window, fewer
/// on a narrow one.
pub fn columns(width: f32) -> (usize, f32) {
    fill_columns(width, COLUMN_MIN, MAX_COLUMNS)
}

/// Review cards: up to two columns that fill the width.
pub fn review_columns(width: f32) -> (usize, f32) {
    fill_columns(width, REVIEW_COLUMN_MIN, REVIEW_MAX_COLUMNS)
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
    fn grid_has_at_most_three_columns_that_fill_the_width() {
        for width in [250.0, 500.0, 760.0, 1000.0, 1200.0, 1400.0, 2600.0] {
            let (n, w) = columns(width);
            assert!(n <= MAX_COLUMNS);
            assert!(n == 1 || w >= COLUMN_MIN, "{width}: {n} x {w}");
            assert!((n as f32 * w + (n as f32 - 1.0) * GAP - width).abs() < 0.01);
        }
        assert_eq!(columns(980.0).0, 3, "1280 px window gives three columns");
        assert_eq!(columns(2200.0).0, 3);
        assert_eq!(columns(600.0).0, 2);
        assert_eq!(columns(100.0), (1, 100.0));
    }

    #[test]
    fn review_uses_up_to_two_columns() {
        assert_eq!(review_columns(1136.0).0, 2);
        assert_eq!(review_columns(500.0).0, 1);
        assert_eq!(review_columns(200.0), (1, 200.0));
    }

    #[test]
    fn masonry_fills_shortest_column_first() {
        let (p, total) = masonry(&[100.0, 50.0, 30.0, 10.0], 2, 200.0);
        assert_eq!(p[0], Placement { x: 0.0, y: 0.0 });
        assert_eq!(p[1], Placement { x: 216.0, y: 0.0 });
        assert_eq!(p[2], Placement { x: 216.0, y: 66.0 });
        assert_eq!(p[3], Placement { x: 216.0, y: 112.0 });
        assert_eq!(total, 122.0);
    }

    #[test]
    fn board_stacks_cards_per_status_column() {
        let (placements, columns, total) = board([&[100.0, 50.0], &[], &[80.0]], 932.0);
        let (column_width, card_width) = board_widths(932.0);
        assert_eq!(column_width, 300.0);
        assert_eq!(card_width, 280.0);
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

    fn measure_as(note: &Note, style: CardStyle, width: f32, ai_mark: &str) -> CardContent {
        let m = TextMeasure::new();
        let labels = all_labels(&[]);
        measure_card(
            &m,
            &CardInput {
                note,
                labels: &labels,
                style,
                untitled_text: "Без названия",
                number: "RK-41".into(),
                time: "14:32".into(),
                ai_mark,
            },
            width,
        )
    }

    fn measure(note: &Note, width: f32) -> CardContent {
        measure_as(note, CardStyle::Grid, width, "")
    }

    #[test]
    fn card_height_grows_with_content_and_caps_body() {
        let short = measure(&note("Короткий", ""), 300.0);
        let with_body = measure(&note("Короткий", "Одна строка текста"), 300.0);
        let long_body = measure(&note("Короткий", &"длинный текст ".repeat(200)), 300.0);
        assert!(short.body.is_empty());
        assert_eq!(with_body.body.len(), 1);
        assert_eq!(long_body.body.len(), BODY_MAX_LINES);
        assert!(short.height < with_body.height && with_body.height < long_body.height);
        assert_eq!(
            long_body.height - short.height,
            TITLE_BODY_GAP + BODY_STEP * BODY_MAX_LINES as f32
        );
        assert_eq!(short.title_y, PADDING + META_HEIGHT + META_GAP);
    }

    #[test]
    fn checklist_preview_keeps_line_numbers_and_counts_progress() {
        let card = measure(
            &note(
                "Список",
                "Купить:\n\n[ ] молоко\n[x] хлеб\n[ ] сыр\n[ ] чай",
            ),
            300.0,
        );
        assert_eq!(
            card.body[..3],
            [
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
        // Progress counts every item, also those cut from the preview.
        assert_eq!(card.progress, (1, 4));
        assert!(card.progress_y > card.body_y);
        assert_eq!(
            measure(&note("Без списка", "текст"), 300.0).progress,
            (0, 0)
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
    }

    #[test]
    fn grid_card_puts_the_ai_mark_after_the_labels() {
        let card = measure_as(
            &note("Меню", ""),
            CardStyle::Grid,
            300.0,
            "ИИ · вставка ответа",
        );
        assert_eq!(card.badges.last().map(|b| b.kind), Some(BadgeKind::Ai));
        assert!(card.meta_mark.is_empty());
        let no_labels = {
            let mut n = note("Меню", "");
            n.labels.clear();
            measure(&n, 300.0)
        };
        assert!(no_labels.badges.is_empty());
        assert_eq!(
            no_labels.height,
            no_labels.title_y + TITLE_STEP + PADDING,
            "no empty badge row"
        );
    }

    #[test]
    fn untitled_note_uses_placeholder() {
        let card = measure(&note("  ", ""), 300.0);
        assert!(card.title_placeholder);
        assert_eq!(card.title_lines, ["Без названия"]);
    }

    #[test]
    fn solution_shows_under_the_text_with_its_caption() {
        let mut n = note("Утечка", "Текст");
        let without = measure(&n, 300.0);
        n.solution = "Отписка от событий при уничтожении объекта".into();
        let with = measure(&n, 300.0);
        assert!(!with.solution_lines.is_empty());
        assert!(with.solution_y > with.body_y);
        assert!(with.badges_y > with.solution_y + with.solution_height);
        assert_eq!(
            with.height - without.height,
            SECTION_GAP + with.solution_height
        );
        n.solution = "длинное решение ".repeat(100);
        assert_eq!(measure(&n, 300.0).solution_lines.len(), SOLUTION_MAX_LINES);
    }

    #[test]
    fn board_card_is_compact_and_shows_the_solution_only_when_done() {
        let mut n = note("Меню", "Текст заметки");
        n.solution = "Поправил отступ".into();
        let card = measure_as(&n, CardStyle::Board, 280.0, "ИИ · вставка ответа");
        assert!(card.body.is_empty());
        assert!(card.solution_lines.is_empty());
        assert_eq!(card.meta_mark, "ИИ · вставка ответа");
        assert!(
            card.badges
                .iter()
                .all(|b| matches!(b.kind, BadgeKind::Label(_)))
        );
        assert_eq!(card.height, card.badges_y + BADGE_HEIGHT + PADDING);
        n.status = Status::Done;
        let done = measure_as(&n, CardStyle::Board, 280.0, "");
        assert!(done.solution_lines[0].starts_with("↳ Поправил"));
    }

    #[test]
    fn review_card_ends_with_buttons() {
        let card = measure_as(
            &note("Меню", "Текст заметки"),
            CardStyle::Review,
            360.0,
            "ИИ · Claude Code (MCP)",
        );
        assert_eq!(card.meta_mark, "ИИ · Claude Code (MCP)");
        assert!(card.buttons_y > card.badges_y);
        assert_eq!(card.height, card.buttons_y + BUTTONS_HEIGHT + PADDING);
    }
}
