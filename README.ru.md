# tc_disk_dir_unicode_rs

[English](README.md) | Русский

Порт WCX-плагина [diskdir](https://www.ghisler.com/plugins.htm) для Total
Commander на Rust. Создаёт текстовые списки (каталоги) выбранных файлов и
каталогов, которые Total Commander затем открывает как архив.

Оригинальный плагин написан Christian Ghisler на Delphi; здесь повторён его
формат файла и интерфейс плагина, но добавлены полноценные Unicode-функции и
сборка под 32- и 64-битный Total Commander.

## Возможности

- Экспорт ANSI-функций (`OpenArchive`, `ReadHeaderEx`, `ProcessFile`,
  `PackFiles`, `SetChangeVolProc`, `SetProcessDataProc`, ...) и Unicode-функций
  (`OpenArchiveW`, `ReadHeaderExW`, `ProcessFileW`, `PackFilesW`,
  `SetChangeVolProcW`, `SetProcessDataProcW`, ...); Unicode используется
  Total Commander 7.5 и новее.
- Формат файла полностью совместим с diskdir: список открывается как архив,
  извлечение копирует исходные файлы по записанным путям.
- Кодировка: системная ANSI-кодовая страница; если в именах есть символы, не
  представимые в ANSI, список пишется в UTF-8 с BOM.
- Сборка под `i686-pc-windows-msvc` (`.wcx`) и `x86_64-pc-windows-msvc`
  (`.wcx64`).
- Готовые установочные архивы с `pluginst.inf` для автоустановки.

## Два варианта сборки

Плагин поставляется в двух вариантах, отличающихся способом линковки C runtime (CRT):

| Вариант | Имя архива | Линковка CRT | Размер | Зависимости | Когда использовать |
|---------|------------|--------------|--------|-------------|-------------------|
| **Static** (статический) | `tc_diskdir_unicode_<версия>_static.zip` | Статическая (`+crt-static`) | Больше (~200 KB на DLL) | **Нет** — полностью самодостаточный | Нужен готовый DLL, который работает на любом Windows без доп. установок |
| **Dynamic** (динамический) | `tc_diskdir_unicode_<версия>_dynamic.zip` | Динамическая (`-crt-static`) | Меньше (~50 KB на DLL) | Требует **Visual C++ Redistributable** | Важен минимальный размер, а на целевых машинах уже стоит VC++ runtime |

Оба архива содержат одни и те же четыре файла:
- `tc_diskdir_unicode.wcx` — 32-битный плагин
- `tc_diskdir_unicode.wcx64` — 64-битный плагин
- `readme.txt` — этот файл
- `pluginst.inf` — дескриптор автоустановки

### Visual C++ Redistributable (для динамического варианта)

Если вы используете **динамический** вариант, на целевой машине должен быть установлен Microsoft Visual C++ Redistributable. На большинстве современных Windows он уже есть, но если плагин не загружается с ошибкой вроде "VCRUNTIME140.dll not found", установите последний redistributable:

- **Официальная загрузка:** <https://aka.ms/vs/17/release/vc_redist.x64.exe> (64-bit) и <https://aka.ms/vs/17/release/vc_redist.x86.exe> (32-bit)
- Или установите **Visual C++ Redistributable 2015-2022** со страницы [Microsoft Learn](https://learn.microsoft.com/ru-ru/cpp/windows/latest-supported-vc-redist).

Статический вариант не требует никаких зависимостей.

## Установка

### Из zip-архива (Total Commander 6.5 и новее)

1. Скачайте нужный вариант (`_static.zip` или `_dynamic.zip`) из раздела Releases.
2. Откройте архив в Total Commander и нажмите Enter на `pluginst.inf`.
3. Total Commander сам поставит 32- или 64-битную версию, подходящую ему.

### Вручную

1. Скопируйте `tc_diskdir_unicode.wcx` (32 бита) или
   `tc_diskdir_unicode.wcx64` (64 бита) в любой каталог.
2. `Конфигурация` → `Настройки` → `Архиваторы` (`Packer`).
3. Нажмите `Настроить расширения WCX`.
4. Введите расширение, например `lst`.
5. Нажмите `Новый тип` и выберите файл `.wcx` / `.wcx64`.

## Использование

1. Выделите каталоги и файлы, которые нужно занести в список.
2. Откройте целевой каталог в противоположной панели.
3. Нажмите `Упаковать` (Alt+F5) и выберите расширение, например `lst`.
4. Нажмите OK.

## Формат файла

Обычный текст, переводы строк CRLF:

```
[необязательная первая строка без TAB: исходный каталог, например C:\]
имя<TAB>размер<TAB>ГГГГ.ММ.ДД<TAB>ЧЧ:ММ.СС
```

Имена каталогов заканчиваются на `\`.

Каталог — это снимок: в нём записано, где лежал оригинал и какого он был
размера, но не его содержимое. Если после создания каталога оригинал
отредактировали, извлечение всё равно работает: копируется текущий файл, даже
если его размер уже не совпадает со списком. Расхождение лишь записывается в
лог плагина (`%TEMP%\diskdir.log`, включается переменной окружения
`DISKDIR_LOG`). Чтобы размеры и даты в списке снова соответствовали диску,
пересоздайте каталог.

Файл читается как ANSI; если он начинается с UTF-8 BOM — как UTF-8. При
упаковке UTF-8 с BOM пишется только тогда, когда в именах есть символы, не
представимые в ANSI-кодовой странице.

## Примечания

- Ничего не сжимается: список — это каталог, а не копия данных.
- Поддерживаются и 32-битный, и 64-битный Total Commander в одном пакете.
- **Перенос vs Копия**: Нажатие F6 (Перенос) в Total Commander всё равно просто создаёт каталог. Плагин никогда не удаляет исходные файлы — он только записывает их имена, размеры и даты. Для каталогов это безопасно, но если вы ждали, что файлы переместятся, этого не произойдёт.

## Сборка

Требования: Rust (MSVC-тулчейн) и компоненты целей:

```powershell
rustup target add i686-pc-windows-msvc x86_64-pc-windows-msvc
```

### Обычная сборка

```powershell
# Собрать оба варианта CRT (по умолчанию)
.\build.ps1

# Или собрать только один вариант:
.\build.ps1 -StaticOnly   # только статический CRT
.\build.ps1 -DynamicOnly  # только динамический CRT
```

Результаты сборки:
```
target\static\i686-pc-windows-msvc\release\tc_diskdir_unicode.dll
target\static\x86_64-pc-windows-msvc\release\tc_diskdir_unicode.dll
target\dynamic\i686-pc-windows-msvc\release\tc_diskdir_unicode.dll
target\dynamic\x86_64-pc-windows-msvc\release\tc_diskdir_unicode.dll
```

Cargo всегда называет `cdylib` файлом `.dll`; расширение `.wcx` / `.wcx64`
появляется на этапе публикации.

### Сборка установочных архивов

```powershell
# Собрать оба архива (по умолчанию)
.\publish.ps1

# Или собрать только один вариант:
.\publish.ps1 -StaticOnly
.\publish.ps1 -DynamicOnly
```

Скрипт делает релизную сборку, проверяет разрядность PE-файлов и собирает
в `dist\`:
- `tc_diskdir_unicode_<версия>_static.zip`
- `tc_diskdir_unicode_<версия>_dynamic.zip`

Каждый архив содержит:
```
pluginst.inf
readme.txt
tc_diskdir_unicode.wcx     — 32 бита
tc_diskdir_unicode.wcx64   — 64 бита
```

Файлы `readme.txt` и `pluginst.inf` лежат в корне репозитория и правятся там;
версия для архива берётся из `Cargo.toml`, а в `pluginst.inf` её нужно
обновлять руками (иначе `publish.ps1` предупредит).

### Релиз

Релиз собирается автоматически на GitHub Actions при пуше тега вида `v1.0.0`:

```powershell
git tag v1.0.0
git push origin v1.0.0
```

GitHub Actions собирает оба варианта и прикрепляет оба zip-архива к релизу.

## Структура проекта

```
src\ffi.rs       — ABI: структуры, коды ошибок, флаги, сигнатуры колбэков
src\exports.rs   — extern-функции плагина (только маршалинг указателей)
src\archive.rs   — чтение списка, заголовки для TC, извлечение файлов
src\pack.rs      — упаковка каталога в текстовый список
src\dos_time.rs  — DOS-время <-> SYSTEMTIME/FILETIME
src\encoding.rs  — ANSI/UTF-16/UTF-8 и C-строки
build.rs         — подключение diskdir.def для 32-битной stdcall-сборки
diskdir.def      — экспорт «голых» имён вместо _Name@N (x86)
build.ps1        — сборка обеих разрядностей и обоих вариантов CRT
publish.ps1      — установочные zip в dist
.github\workflows\release.yml — релиз по тегу
```

## Благодарности

- Christian Ghisler — оригинальный плагин diskdir, формат списка и интерфейс
  плагина ([ghisler.com](https://www.ghisler.com)).
- Автор порта — Alexandr Zhuravlev, 2026.

## Лицензия

Свободное ПО, распространяется «как есть», без каких-либо гарантий — как и
оригинальный diskdir.
