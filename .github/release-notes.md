DevNotes для Windows 10 и 11.

1. Скачайте `DevNotesSetup.exe` ниже и запустите. Права администратора не нужны: программа ставится в `%LOCALAPPDATA%\Programs\DevNotes`, появляется в меню «Пуск» и удаляется через «Параметры → Приложения».
2. Windows может показать «Система Windows защитила ваш компьютер»: установщик не подписан. Нажмите «Подробнее» → «Выполнить в любом случае». Это нужно один раз.
3. Заметки сразу работают на компьютере. Подключить Google Таблицу: [docs/SETUP_SHEETS.md](https://github.com/invex0811/rustDevNotes/blob/main/docs/SETUP_SHEETS.md). Claude Code: [docs/MCP.md](https://github.com/invex0811/rustDevNotes/blob/main/docs/MCP.md).

Если DevNotes уже установлен, ничего делать не нужно: программа скачает эту версию сама. Поставить её сразу: «Настройки» → «Проверить обновления» → «Перезапустить и обновить». Иначе она встанет, когда вы закроете программу.

Проверить, что файл скачался целиком: `Get-FileHash DevNotesSetup.exe` в PowerShell должен совпасть с содержимым `DevNotesSetup.exe.sha256`.

Интерфейс сделан на [Slint](https://slint.dev).
