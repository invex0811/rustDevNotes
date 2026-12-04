DevNotes для Windows 10 и 11: один файл `DevNotes.exe`, установка не нужна.

1. Скачайте `DevNotes.exe` ниже и запустите.
2. Windows может показать «Система Windows защитила ваш компьютер»: программа не подписана. Нажмите «Подробнее» → «Выполнить в любом случае». Это нужно один раз.
3. Заметки сразу работают на компьютере. Подключить Google Таблицу: [docs/SETUP_SHEETS.md](https://github.com/invex0811/rustDevNotes/blob/main/docs/SETUP_SHEETS.md). Claude Code: [docs/MCP.md](https://github.com/invex0811/rustDevNotes/blob/main/docs/MCP.md).

Если DevNotes уже установлен, ничего делать не нужно: программа скачает эту версию сама и поставит, когда вы её закроете.

Проверить, что файл скачался целиком: `Get-FileHash DevNotes.exe` в PowerShell должен совпасть с содержимым `DevNotes.exe.sha256`.

Интерфейс сделан на [Slint](https://slint.dev).
