//! Timing of the work behind one keystroke in search and one filter click on
//! 1000 notes: selection, card measurement and the masonry layout. Run with
//! `cargo test -p devnotes --release -- --ignored --nocapture`.

use std::time::Instant;

use devnotes_core::labels::all_labels;
use devnotes_core::selectors::{Filters, Query, Scope, search_text, select_notes};
use devnotes_core::{Note, Status, Timestamp};

use crate::grid::{self, CardInput};
use crate::text::TextMeasure;

fn sample_notes(count: usize) -> Vec<Note> {
    let titles = [
        "Персонаж проваливается сквозь платформу на краю",
        "Меню паузы не реагирует на геймпад",
        "Утечка памяти при смене сцены",
        "Добавить двойной прыжок",
    ];
    let bodies = [
        "",
        "Повторяется примерно в одном случае из десяти, чаще на слабых машинах.",
        "[ ] собрать требования\n[x] набросать интерфейс\n[ ] сделать прототип",
    ];
    let now = Timestamp::now();
    (0..count)
        .map(|i| {
            let mut note = Note::new_user(
                titles[i % titles.len()],
                None,
                vec!["Баг".into()],
                Timestamp::from_unix_millis(now.unix_millis() - i as i64 * 60_000).unwrap_or(now),
            );
            note.body = bodies[i % bodies.len()].into();
            note.status = Status::ALL[i % 3];
            note
        })
        .collect()
}

#[test]
#[ignore = "timing, run in release"]
fn search_and_layout_of_1000_notes() {
    let notes = sample_notes(1000);
    let labels = all_labels(&[]);
    let haystacks: Vec<String> = notes.iter().map(search_text).collect();
    let measure = TextMeasure::new();
    let width = 1136.0;

    let run = |text: &str, status: Option<Status>| {
        let started = Instant::now();
        let query = Query::new(text);
        let filters = Filters {
            status,
            label: None,
            query: text.into(),
        };
        let shown = select_notes(&notes, &[], &Scope::All, &filters, |i, _| {
            query.matches_lowered(&haystacks[i])
        });
        let (count, column) = grid::columns(width);
        // Worst case: nothing cached, every card is measured again.
        let heights: Vec<f32> = shown
            .iter()
            .map(|&i| {
                grid::measure_card(
                    &measure,
                    &CardInput {
                        note: &notes[i],
                        labels: &labels,
                        style: grid::CardStyle::Grid,
                        status_text: "В разработке",
                        untitled_text: "Без названия",
                        solution_text: "Как починил",
                        ai_text: "От ИИ",
                        footer: "Без проекта · сегодня".into(),
                    },
                    column,
                )
                .height
            })
            .collect();
        let _ = grid::masonry(&heights, count, column);
        (shown.len(), started.elapsed())
    };

    for (text, status) in [
        ("", None),
        ("утечка", None),
        ("п", None),
        ("", Some(Status::Wip)),
    ] {
        let (n, took) = run(text, status);
        println!("query {text:?} status {status:?}: {n} cards in {took:?}");
        assert!(took.as_millis() <= 50, "{took:?}");
    }
}
