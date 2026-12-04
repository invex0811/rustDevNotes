//! Fills a database with sample notes for trying the app and measuring it.
//!
//! ```text
//! cargo run -p devnotes-store --example seed -- <path to local.db> [count]
//! ```
//!
//! The data is the same on every run (fixed pseudo-random sequence).

use std::path::PathBuf;

use devnotes_core::project::new_local_project;
use devnotes_core::{CustomLabel, LabelColor, Note, NoteColor, Status, Timestamp};
use devnotes_store::Store;

const TITLES: &[&str] = &[
    "Персонаж проваливается сквозь платформу на краю",
    "Меню паузы не реагирует на геймпад",
    "Сохранение прогресса между уровнями",
    "Добавить двойной прыжок",
    "Утечка памяти при смене сцены",
    "Звук шагов не совпадает с анимацией",
    "Камера дёргается при быстром повороте",
    "Перевести интерфейс на английский",
    "Счётчик монет сбрасывается после смерти",
    "Экран настроек графики",
    "Подсказки для новичков на первом уровне",
    "Оптимизировать загрузку текстур",
    "Враг застревает в углу комнаты",
    "Логи падения отправлять на сервер",
    "Таблица рекордов",
    "Плавная смена дня и ночи",
];

const BODIES: &[&str] = &[
    "",
    "Повторяется примерно в одном случае из десяти, чаще на слабых машинах.",
    "Что случилось: игра зависает на загрузке.\nКак повторить: открыть второй уровень после паузы.\nОжидалось: уровень загружается за пару секунд.",
    "Нужно продумать, как это будет выглядеть на маленьком экране и не сломает ли старые сохранения. Обсудить с художником до пятницы.",
    "[ ] собрать требования\n[x] набросать интерфейс\n[ ] сделать прототип\n[ ] показать команде",
    "Список дел:\n[x] проверить на Windows 10\n[ ] проверить на Windows 11",
    "Короткая заметка.",
];

/// A small linear congruential generator: enough for sample data.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(
        args.next()
            .ok_or("usage: seed <path to local.db> [count]")?,
    );
    let count: usize = args.next().map(|c| c.parse()).transpose()?.unwrap_or(1000);

    let mut store = Store::open(&path)?;
    let now = Timestamp::now();
    let mut rng = Lcg(42);

    let mut projects = Vec::new();
    for name in ["Платформер", "Сайт студии", "Утилиты"] {
        let project = new_local_project(name.to_owned(), &projects, now);
        store.save_project(&project)?;
        projects.push(project);
    }
    for (name, color) in [("Звук", LabelColor::Teal), ("Интерфейс", LabelColor::Amber)]
    {
        store.save_label(&CustomLabel {
            name: name.to_owned(),
            color,
            created_at: now,
        })?;
    }

    let label_names = ["Баг", "Идея", "Фикс", "Звук", "Интерфейс"];
    let mut notes = Vec::with_capacity(count);
    for i in 0..count {
        let created = Timestamp::from_unix_millis(
            now.unix_millis() - (i as i64) * 3_600_000 - rng.below(3_600_000) as i64,
        )
        .unwrap_or(now);
        let project = match rng.below(4) {
            3 => None,
            p => Some(projects[p].id.clone()),
        };
        let mut labels = Vec::new();
        for _ in 0..rng.below(3) {
            let name = label_names[rng.below(label_names.len())];
            if !labels.iter().any(|l: &String| l == name) {
                labels.push(name.to_owned());
            }
        }
        let mut note = Note::new_user(TITLES[rng.below(TITLES.len())], project, labels, created);
        note.body = BODIES[rng.below(BODIES.len())].to_owned();
        note.status = Status::ALL[rng.below(3)];
        note.color = if rng.chance(20) {
            NoteColor::ALL[1 + rng.below(NoteColor::ALL.len() - 1)]
        } else {
            NoteColor::Default
        };
        note.pinned = rng.chance(2);
        note.archived = rng.chance(8);
        notes.push(note);
    }
    store.save_notes(&notes)?;
    println!("{} notes written to {}", notes.len(), path.display());
    Ok(())
}
