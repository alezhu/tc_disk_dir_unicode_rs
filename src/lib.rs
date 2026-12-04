//! Rust port of "diskdir" WCX plugin (Christian Ghisler) for Total Commander.
//! Has ANSI exports (like original) and Unicode exports (*W, interface 2.20+).
//!
//! Archive format — text file (CRLF):
//!   [optional first line without TAB: source directory, e.g. "C:\"]
//!   name<TAB>size<TAB>year.month.day<TAB>hours:minutes.seconds
//! Directory names end with '\'.
//! Encoding: ANSI (system code page). If file starts with UTF-8 BOM,
//! reads as UTF-8; PackFiles(W) writes UTF-8+BOM only if names contain
//! characters not representable in ANSI.
//!
//! Structure:
//! - `ffi`      — ABI declarations (structs, constants, callbacks);
//! - `exports`  — extern function implementations, pointer marshaling only;
//! - `archive`  — archive reading, headers, file extraction;
//! - `pack`     — packing directory into archive;
//! - `dos_time` — DOS time <-> SYSTEMTIME/FILETIME;
//! - `encoding` — ANSI/UTF-16/UTF-8 and C-strings.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

mod archive;
mod dos_time;
mod encoding;
mod exports;
mod ffi;
mod pack;
