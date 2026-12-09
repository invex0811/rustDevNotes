//! Interface text produced on the Rust side. Words fixed in the layout live
//! in the `.slint` files.

use devnotes_core::ai_import::{AiImport, AiImportError};
use devnotes_core::ai_text::plural_ru;
use devnotes_core::labels::LabelNameError;
use devnotes_core::project::ProjectNameError;
use devnotes_core::timestamp::{NoteDay, note_day as note_day_of};
use devnotes_core::{Source, Status, Timestamp};
use time::UtcOffset;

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

pub const EMPTY_REVIEW: &str = "Карточек на проверке нет";
pub const EMPTY_REVIEW_HINT: &str = "Сюда попадают карточки из «Вставить от ИИ» и от Claude Code.";

pub const DELETED: &str = "Удалено";

pub const COPIED: &str = "Текст скопирован";
pub const COPY_FAILED: &str =
    "Не получилось скопировать. Выделите текст в поле и скопируйте вручную.";
pub const COPY_NOTHING_CHECKED: &str = "Отметьте хотя бы одну заметку.";
pub const COPY_NO_NOTES: &str = "Здесь нет заметок.";
pub const INSTRUCTION_FAILED: &str = "Не получилось скопировать инструкцию. Попробуйте ещё раз.";

/// Where a note came from, for the note screen: "Вручную",
/// "Вставка ответа ИИ", "Claude Code (MCP)".
pub fn source(source: Source) -> &'static str {
    match source {
        Source::User => "Вручную",
        Source::AiPaste => "Вставка ответа ИИ",
        Source::AiMcp => "Claude Code (MCP)",
    }
}

/// The AI mark on cards; empty for the user's own notes.
pub fn ai_mark(source: Source) -> &'static str {
    match source {
        Source::User => "",
        Source::AiPaste => "ИИ · вставка ответа",
        Source::AiMcp => "ИИ · Claude Code (MCP)",
    }
}

/// The caption over the screen title: "ПРОЕКТ · RK", "ОБЗОР · ВСЕ ПРОЕКТЫ".
pub fn screen_caption(kind: i32, prefix: &str, shared: bool) -> String {
    match kind {
        1 => "ВХОДЯЩИЕ · БЕЗ МЕТОК".to_owned(),
        2 => "АРХИВ · СКРЫТЫЕ ЗАМЕТКИ".to_owned(),
        3 => "ПРОВЕРКА · КАРТОЧКИ ОТ ИИ".to_owned(),
        4 if shared => format!("ПРОЕКТ · {prefix} · ОБЩИЙ"),
        4 => format!("ПРОЕКТ · {prefix}"),
        5 => "ПРОЕКТ · НЕ ВЫБРАН".to_owned(),
        _ => "ОБЗОР · ВСЕ ПРОЕКТЫ".to_owned(),
    }
}

/// "235 заметок · 41 новое · 120 в работе · 74 готово".
pub fn screen_summary(statuses: [usize; 3]) -> String {
    let [new, wip, done] = statuses;
    let total = new + wip + done;
    let word = plural_ru(total, "заметка", "заметки", "заметок");
    let new_word = plural_ru(new, "новая", "новые", "новых");
    format!("{total} {word} · {new} {new_word} · {wip} в работе · {done} готово")
}

/// The strip above the grid: "Claude Code подготовил 3 карточки на
/// проверку"; "ИИ подготовил…" when some came from a pasted answer.
pub fn review_strip(count: usize, all_from_mcp: bool) -> String {
    let who = if all_from_mcp { "Claude Code" } else { "ИИ" };
    let word = plural_ru(count, "карточку", "карточки", "карточек");
    format!(
        "{who} подготовил {count} {word} на проверку. Пока вы их не примете, в проекте их не видно."
    )
}

/// "3 карточки · 2 от Claude Code · 1 из вставки".
pub fn review_summary(mcp: usize, paste: usize) -> String {
    let total = mcp + paste;
    let word = plural_ru(total, "карточка", "карточки", "карточек");
    format!("{total} {word} · {mcp} от Claude Code · {paste} из вставки")
}

/// "Последняя карточка: 14:32", or that Claude Code has sent none yet.
pub fn mcp_last_call(last: Option<Timestamp>, now: Timestamp, offset: UtcOffset) -> String {
    match last {
        Some(at) => format!("Последняя карточка: {}", card_time(at, now, offset)),
        None => "Claude Code ещё не присылал карточек".to_owned(),
    }
}

/// "RK-41", or "#41" for a note without a project.
pub fn note_number(prefix: &str, number: usize) -> String {
    if prefix.is_empty() {
        format!("#{number}")
    } else {
        format!("{prefix}-{number}")
    }
}

/// The time on a card: "14:32" today, otherwise "вчера", "12 ноя".
pub fn card_time(moment: Timestamp, now: Timestamp, offset: UtcOffset) -> String {
    match note_day_of(moment, now, offset) {
        NoteDay::Today => {
            let local = moment.datetime().to_offset(offset);
            format!("{:02}:{:02}", local.hour(), local.minute())
        }
        day => note_day(day),
    }
}

/// "12 ноя 2026, 14:32" for the note screen.
pub fn full_time(moment: Timestamp, offset: UtcOffset) -> String {
    let local = moment.datetime().to_offset(offset);
    let month = MONTHS[usize::from(u8::from(local.month())) - 1];
    format!(
        "{} {month} {}, {:02}:{:02}",
        local.day(),
        local.year(),
        local.hour(),
        local.minute()
    )
}

/// "ВЫБРАНО: 3 ЗАМЕТКИ".
pub fn copy_count(count: usize) -> String {
    let word = plural_ru(count, "заметка", "заметки", "заметок");
    format!("Выбрано: {count} {word}").to_uppercase()
}

/// "Распознано: 2 карточки".
pub fn recognised(count: usize) -> String {
    let word = plural_ru(count, "карточка", "карточки", "карточек");
    format!("Распознано: {count} {word}")
}

/// Warnings under the recognised cards; empty parts are left out.
pub fn paste_notices(import: &AiImport) -> Vec<String> {
    let mut notices = Vec::new();
    if !import.new_labels.is_empty() {
        notices.push(format!(
            "Будут созданы метки: {}",
            import.new_labels.join(", ")
        ));
    }
    if !import.dropped_labels.is_empty() {
        notices.push(format!(
            "За одну вставку создаётся не больше 10 новых меток. Без этих меток карточки останутся: {}",
            import.dropped_labels.join(", ")
        ));
    }
    if import.skipped > 0 {
        notices.push(format!(
            "Карточки без заголовка пропущены: {}",
            import.skipped
        ));
    }
    if import.over_limit > 0 {
        notices.push(format!(
            "За одну вставку добавляется не больше 100 карточек. Лишние не войдут: {}",
            import.over_limit
        ));
    }
    notices
}

pub fn import_error(error: AiImportError) -> &'static str {
    match error {
        AiImportError::NoJson => {
            "В ответе не нашлось JSON с карточками. ИИ, похоже, ответил своими словами."
        }
        AiImportError::InvalidJson => {
            "JSON в ответе повреждён: его не получается прочитать. Возможно, ответ скопирован не целиком."
        }
        AiImportError::NoNotes => {
            "В JSON нет карточек: нужен список \"notes\", и у каждой карточки должен быть заголовок \"title\"."
        }
    }
}

const MONTHS: [&str; 12] = [
    "янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
];

// ---- the command palette ----

pub const PALETTE_PLACEHOLDER: &str = "Найти заметку или команду…";
pub const PALETTE_SCOPE: &str = "везде · все проекты";
pub const PALETTE_HINT: &str = "↑↓ выбрать · Enter открыть · Tab действия с заметкой · Esc закрыть";
pub const PALETTE_NESTED_HINT: &str = "↑↓ выбрать · Enter выбрать · Esc назад";
pub const PALETTE_PROJECT_PLACEHOLDER: &str = "Название проекта…";
pub const PALETTE_PROJECT_SCOPE: &str = "перейти к проекту";
pub const PALETTE_ACTION_PLACEHOLDER: &str = "Что сделать с заметкой…";
pub const PALETTE_STATUS_PLACEHOLDER: &str = "Статус…";
pub const PALETTE_LABEL_PLACEHOLDER: &str = "Метка…";
pub const PALETTE_COMMANDS: &str = "КОМАНДЫ";
pub const PALETTE_PROJECTS: &str = "ПРОЕКТЫ";
pub const PALETTE_ACTIONS: &str = "ДЕЙСТВИЯ С ЗАМЕТКОЙ";
pub const PALETTE_STATUSES: &str = "СМЕНИТЬ СТАТУС";
pub const PALETTE_LABELS: &str = "МЕТКИ";
pub const PALETTE_CURRENT: &str = "сейчас";
pub const PALETTE_LABEL_SET: &str = "уже есть · Enter уберёт";
pub const PALETTE_ARCHIVED: &str = "в архиве";
pub const ACTION_OPEN: &str = "Открыть";
pub const ACTION_STATUS: &str = "Сменить статус…";
pub const ACTION_LABEL: &str = "Добавить метку…";
pub const ACTION_COPY_AI: &str = "Скопировать для ИИ";
pub const ACTION_ARCHIVE: &str = "В архив";
pub const ACTION_UNARCHIVE: &str = "Вернуть из архива";

/// "НЕДАВНИЕ · 5".
pub fn palette_recent(count: usize) -> String {
    format!("НЕДАВНИЕ · {count}")
}

/// "ЗАМЕТКИ · 7", or "ЗАМЕТКИ · 20 ИЗ 34" when the list is cut.
pub fn palette_found(shown: usize, total: usize) -> String {
    if shown < total {
        format!("ЗАМЕТКИ · {shown} ИЗ {total}")
    } else {
        format!("ЗАМЕТКИ · {total}")
    }
}

/// "12 заметок".
pub fn palette_count(count: usize) -> String {
    let word = plural_ru(count, "заметка", "заметки", "заметок");
    format!("{count} {word}")
}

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

// ---- Google Sheet sync ----

pub const SYNC_LOCAL: &str = "Только на этом компьютере";
pub const SYNC_DONE: &str = "Синхронизировано";
pub const SYNC_SAVING: &str = "Сохраняю…";
pub const SYNC_OFFLINE: &str = "Нет сети, изменения сохранятся позже";
pub const SYNC_ERROR: &str = "Ошибка скрипта";
/// The sync card's first line.
pub const SYNC_TITLE_SHEET: &str = "Google Таблица";
pub const SYNC_TITLE_LOCAL: &str = "Локально";

/// "Синхронизировано · 2 мин": how long ago the last sync finished.
pub fn synced_ago(minutes: u64) -> String {
    match minutes {
        0 => format!("{SYNC_DONE} · только что"),
        1..=59 => format!("{SYNC_DONE} · {minutes} мин"),
        _ => format!("{SYNC_DONE} · {} ч", minutes / 60),
    }
}

pub const MCP_COMMAND_COPIED: &str =
    "Команда скопирована. Выполните её в терминале, где работает Claude Code.";
pub const FOLDER_OPEN_FAILED: &str = "Не получилось открыть папку. Путь указан в настройках.";

pub const SCRIPT_COPIED: &str =
    "Код скрипта скопирован, секретный ключ уже вписан. Вставьте код в Apps Script.";
pub const SCRIPT_COPIED_NO_KEY: &str =
    "Код скрипта скопирован. Впишите свой секретный ключ в строку SECRET.";
pub const KEY_MISSING: &str = "Впишите секретный ключ: тот же, что в строке SECRET скрипта.";
pub const CONNECT_CHECKING: &str = "Проверяю скрипт и читаю таблицу…";
pub const CONNECTED: &str = "Таблица подключена";
pub const DISCONNECT_SENDING: &str = "Отправляю изменения в таблицу…";
pub const DISCONNECTED: &str = "Таблица отключена. Заметки в Google остались.";

pub const OLD_SCRIPT: &str = "Скрипт в таблице устарел. Скопируйте новый код скрипта, вставьте его в Apps Script и разверните новую версию.";

// ---- shared projects ----

pub const BAD_EMAIL: &str = "Это не похоже на адрес почты. Пример: name@gmail.com";
pub const BAD_LINK: &str = "Это не похоже на ссылку на Google Таблицу. Ссылка начинается с https://docs.google.com/spreadsheets/";
pub const SHARING: &str = "Отправляю проект в таблицу и открываю доступ…";
pub const JOINING: &str = "Открываю таблицу проекта и читаю заметки…";
pub const LINK_COPIED: &str = "Ссылка скопирована";

/// "Доступ открыт: friend@gmail.com"
pub fn shared_with(email: &str) -> String {
    format!("Доступ открыт: {email}")
}

/// "Проект «Игра» подключён"
pub fn joined(name: &str) -> String {
    format!("Проект «{name}» подключён")
}

/// "Перенести 12 заметок и 2 проекта в таблицу?"
pub fn migrate_question(notes: usize, projects: usize) -> String {
    let notes_word = plural_ru(notes, "заметку", "заметки", "заметок");
    if projects == 0 {
        return format!("Перенести {notes} {notes_word} в таблицу?");
    }
    let projects_word = plural_ru(projects, "проект", "проекта", "проектов");
    format!("Перенести {notes} {notes_word} и {projects} {projects_word} в таблицу?")
}

/// "Перенесено: 12 заметок. Отправляю в таблицу."
pub fn migrated(notes: usize) -> String {
    let word = plural_ru(notes, "заметка", "заметки", "заметок");
    format!("Перенесено: {notes} {word}. Отправляю в таблицу.")
}

/// The warning when changes could not be sent before disconnecting.
pub fn unsent_changes(waiting: usize, reason: &str) -> String {
    let word = plural_ru(waiting, "изменение", "изменения", "изменений");
    format!(
        "Не получилось отправить {waiting} {word}: {reason} Если отключить сейчас, они не попадут в таблицу."
    )
}

pub const UPDATES_AUTO: &str =
    "Новые версии скачиваются сами и ставятся, когда вы закрываете программу.";
pub const UPDATES_OFF: &str =
    "Эта сборка собрана из исходников и сама не обновляется. Новые версии: GitHub Releases.";
pub const UPDATE_CHECKING: &str = "Проверяю обновления…";
pub const UPDATE_LATEST: &str = "У вас последняя версия.";
pub const UPDATE_FAILED: &str =
    "Не получилось проверить обновления. Проверьте интернет и попробуйте ещё раз.";
pub const UPDATE_BROKEN: &str = "Скачанное обновление повреждено. Скачиваю его заново…";

/// "DevNotes обновлён до версии 1.1.0"
pub fn updated(version: &str) -> String {
    format!("DevNotes обновлён до версии {version}")
}

/// "Скачиваю версию 1.1.0…"
pub fn update_downloading(version: &str) -> String {
    format!("Скачиваю версию {version}…")
}

/// Shown in the settings once the update is downloaded.
pub fn update_ready(version: &str) -> String {
    format!(
        "Версия {version} скачана. Перезапустите программу сейчас, или она обновится, когда вы её закроете."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_question_agrees_in_number() {
        assert_eq!(migrate_question(1, 0), "Перенести 1 заметку в таблицу?");
        assert_eq!(
            migrate_question(12, 2),
            "Перенести 12 заметок и 2 проекта в таблицу?"
        );
        assert_eq!(
            migrate_question(3, 5),
            "Перенести 3 заметки и 5 проектов в таблицу?"
        );
        assert_eq!(migrated(21), "Перенесено: 21 заметка. Отправляю в таблицу.");
    }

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

    #[test]
    fn counts_read_in_russian() {
        assert_eq!(copy_count(3), "ВЫБРАНО: 3 ЗАМЕТКИ");
        assert_eq!(copy_count(1), "ВЫБРАНО: 1 ЗАМЕТКА");
        assert_eq!(recognised(2), "Распознано: 2 карточки");
        assert_eq!(recognised(5), "Распознано: 5 карточек");
    }

    #[test]
    fn paste_notices_list_only_what_happened() {
        let import = AiImport {
            notes: Vec::new(),
            new_labels: vec!["Звук".into(), "UI".into()],
            dropped_labels: Vec::new(),
            skipped: 1,
            over_limit: 0,
        };
        assert_eq!(
            paste_notices(&import),
            [
                "Будут созданы метки: Звук, UI",
                "Карточки без заголовка пропущены: 1"
            ]
        );
    }
}
