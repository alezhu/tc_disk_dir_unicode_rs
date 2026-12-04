//! Порт WCX-плагина "diskdir" (Christian Ghisler) для Total Commander на Rust.
//! Есть ANSI-экспорты (как в оригинале) и Unicode-экспорты (*W, интерфейс 2.20+).
//!
//! Формат архива — текстовый файл (CRLF):
//!   [необязательная первая строка без TAB: исходный каталог, напр. "C:\"]
//!   имя<TAB>размер<TAB>год.месяц.день<TAB>часы:минуты.секунды
//! Имена каталогов заканчиваются на '\'.
//! Кодировка: ANSI (кодовая страница системы). Если файл начинается с UTF-8 BOM,
//! читается как UTF-8; PackFiles(W) пишет UTF-8+BOM только если в именах есть
//! символы, не представимые в ANSI.
//!
//! Структура:
//! - `ffi`      — объявления ABI (структуры, константы, колбэки);
//! - `exports`  — реализация extern-функций, только маршалинг указателей;
//! - `archive`  — чтение архива, заголовки, извлечение файлов;
//! - `pack`     — упаковка каталога в архив;
//! - `dos_time` — DOS-время <-> SYSTEMTIME/FILETIME;
//! - `encoding` — ANSI/UTF-16/UTF-8 и C-строки.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

mod archive;
mod dos_time;
mod encoding;
mod exports;
mod ffi;
mod pack;
