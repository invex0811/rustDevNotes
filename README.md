# DevNotes Desktop

Десктопное приложение заметок для разработчиков под Windows 10 и 11: идеи, баги и фиксы со статусами и метками, по проектам. Написано на Rust и [Slint](https://slint.dev), без webview. Заметки хранятся в локальной базе SQLite и по желанию синхронизируются с Google Таблицей через Apps Script.

Проект в разработке. Полное техническое задание: [docs/SPEC.md](docs/SPEC.md).

## Сборка

Нужны Rust (stable, `x86_64-pc-windows-msvc`) и Visual Studio Build Tools с набором C++.

```powershell
cargo run -p devnotes
```

Проверки, которые должны проходить перед слиянием:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Лицензия

Собственный код распространяется по лицензии [MIT](LICENSE). Интерфейс построен на Slint по лицензии Royalty-free. Шрифты Inter и JetBrains Mono распространяются по SIL Open Font License 1.1, иконки Lucide по лицензии ISC; тексты лицензий лежат рядом с файлами в `crates/app/assets/`.
