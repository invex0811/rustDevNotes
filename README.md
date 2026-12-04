# DevNotes Desktop

Десктопное приложение заметок для разработчиков под Windows 10 и 11: идеи, баги и фиксы со статусами и метками, по проектам. Написано на Rust и [Slint](https://slint.dev), без webview. Заметки хранятся в локальной базе SQLite и по желанию синхронизируются с Google Таблицей через Apps Script.

Проект в разработке. Полное техническое задание: [docs/SPEC.md](docs/SPEC.md).

## Сборка

Нужны Rust (stable, `x86_64-pc-windows-msvc`) и Visual Studio Build Tools с набором C++.

```powershell
cargo run -p devnotes
```

Данные программы лежат в `%APPDATA%\DevNotes`: база `local.db` (заметки без таблицы), `sheet-<id>.db` (копия подключённой Google Таблицы), `backups\` (копия раз в день, последние 7) и `logs\`. При разработке папку переносят переменной `DEVNOTES_DATA_DIR`, например в `.devdata` (она в `.gitignore`). Чтобы попробовать программу на 1000 тестовых заметок:

```powershell
$env:DEVNOTES_DATA_DIR = "$PWD\.devdata"
cargo run -p devnotes-store --example seed -- .devdata\local.db 1000
cargo run -p devnotes
```

Проверки, которые должны проходить перед слиянием:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Google Таблица

Заметки можно синхронизировать со своей Google Таблицей через скрипт Apps Script, без проекта в Google Cloud, и делиться проектами с другими людьми. Как подключить и поделиться: [docs/SETUP_SHEETS.md](docs/SETUP_SHEETS.md). Код скрипта: [apps-script/Code.gs](apps-script/Code.gs); тесты гоняют его в движке JavaScript Boa на подделке сервисов Google.

## Claude Code

`devnotes.exe mcp` — MCP-сервер для Claude Code на той же базе, что и окно. Подключение и примеры: [docs/MCP.md](docs/MCP.md).

## Лицензия

Собственный код распространяется по лицензии [MIT](LICENSE). Интерфейс построен на Slint по лицензии Royalty-free. Шрифты Inter и JetBrains Mono распространяются по SIL Open Font License 1.1, иконки Lucide по лицензии ISC; тексты лицензий лежат рядом с файлами в `crates/app/assets/`.
