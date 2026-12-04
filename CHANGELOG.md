# Changelog

Формат основан на [Keep a Changelog](https://keepachangelog.com/ru/1.1.0/),
версии — [Semantic Versioning](https://semver.org/lang/ru/).

## [1.0.0] — 2026-12-04

### Добавлено

- Порт WCX-плагина diskdir на Rust: чтение текстового списка, заголовки для
  Total Commander, извлечение файлов по записанным путям.
- Упаковка каталога в список (`PackFiles` / `PackFilesW`) с сохранением
  размеров и DOS-времени.
- Unicode-экспорты `OpenArchiveW`, `ReadHeaderExW`, `ProcessFileW`,
  `PackFilesW`, `SetChangeVolProcW`, `SetProcessDataProcW` рядом с ANSI-версиями.
- Автоматический выбор кодировки: ANSI, UTF-8+BOM при наличии символов, не
  представимых в ANSI-кодовой странице.
- Сборка под 32 (`i686-pc-windows-msvc`) и 64 (`x86_64-pc-windows-msvc`) бита;
  для x86 подключён `diskdir.def`, чтобы экспортировать «голые» имена.
- Скрипты `build.ps1` (сборка обеих разрядностей) и `publish.ps1`
  (установочный zip с `pluginst.inf`, `readme.txt`, `.wcx` и `.wcx64`).

[1.0.0]: https://github.com/alezhu/tc_disk_dir_unicode_rs/releases/tag/v1.0.0
