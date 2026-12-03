//! Interface text produced on the Rust side. Words fixed in the layout live
//! in the `.slint` files.

use devnotes_core::Status;
use devnotes_core::labels::LabelNameError;
use devnotes_core::project::ProjectNameError;
use devnotes_core::timestamp::NoteDay;

pub const ALL_NOTES: &str = "Все заметки";
pub const INBOX: &str = "Входящие";
pub const ARCHIVE: &str = "Архив";
pub const REVIEW: &str = "На проверку";
pub const NO_PROJECT: &str = "Без проекта";
pub const UNTITLED: &str = "Без названия";

pub const QUICK_HINT: &str = "Enter сохраняет заметку. Без метки она попадёт во «Входящие».";
pub const QUICK_WILL_LABEL: &str = "Будет поставлена метка";

pub const EMPTY_TITLE: &str = "Здесь пока нет заметок";
pub const EMPTY_HINT: &str = "Напишите что-нибудь в поле выше и нажмите Enter.";
pub const EMPTY_ARCHIVE: &str = "В архиве пусто";
pub const NOTHING_FOUND: &str = "Ничего не найдено";
pub const NOTHING_FOUND_HINT: &str = "Попробуйте изменить запрос или снять фильтр.";

pub const CHANGED: &str = "изменено";
pub const CREATED_BY_AI: &str = "создано ИИ";
pub const DELETED: &str = "Удалено";

const MONTHS: [&str; 12] = [
    "янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
];

pub fn status(status: Status) -> &'static str {
    match status {
        Status::New => "Новое",
        Status::Wip => "В разработке",
        Status::Done => "Готово",
    }
}

/// "сегодня", "вчера", "12 ноя", "3 ноя 2025".
pub fn note_day(day: NoteDay) -> String {
    let month = |m: u8| MONTHS[usize::from(m.clamp(1, 12)) - 1];
    match day {
        NoteDay::Today => "сегодня".to_owned(),
        NoteDay::Yesterday => "вчера".to_owned(),
        NoteDay::ThisYear { day, month: m } => format!("{day} {}", month(m)),
        NoteDay::OtherYear {
            day,
            month: m,
            year,
        } => format!("{day} {} {year}", month(m)),
    }
}

pub fn label_error(error: LabelNameError) -> &'static str {
    match error {
        LabelNameError::Empty => "Введите название метки.",
        LabelNameError::TooLong => "Название длиннее 40 символов.",
        LabelNameError::Duplicate => "Такая метка уже есть.",
    }
}

pub fn project_error(error: ProjectNameError) -> &'static str {
    match error {
        ProjectNameError::Empty => "Введите название проекта.",
        ProjectNameError::TooLong => "Название длиннее 80 символов.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_like_the_web_version() {
        assert_eq!(note_day(NoteDay::Today), "сегодня");
        assert_eq!(note_day(NoteDay::Yesterday), "вчера");
        assert_eq!(note_day(NoteDay::ThisYear { day: 3, month: 5 }), "3 мая");
        assert_eq!(
            note_day(NoteDay::OtherYear {
                day: 3,
                month: 11,
                year: 2025
            }),
            "3 ноя 2025"
        );
    }
}
