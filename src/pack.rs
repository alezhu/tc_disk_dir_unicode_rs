//! Logic for packing a directory into a text archive (PackFiles / PackFilesW).

use std::fs;
use std::io::{self, BufWriter, Write};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;

use crate::constants::UTF8_BOM;
use crate::dos_time::local_systemtime_from_filetime;
use crate::encoding::{ansi_representable, string_to_ansi, wide};
use crate::ffi::{
    ProcessDataProc, ProcessDataProcW, E_EABORTED, E_ECREATE, E_EWRITE, E_NO_FILES,
};
use crate::temp_file::create_unique_temp;
use crate::{log_debug, log_err, log_warn};
use windows_sys::Win32::Foundation::SYSTEMTIME;

/// Escape characters that would break the TAB/CRLF record format.
/// TAB is the field separator, CR/LF end a line, so a name containing them is
/// stored as TAB -> |t, LF -> |n, CR -> |r. A vertical bar cannot occur in a
/// Windows file name, so it is an unambiguous escape introducer. Backslash is
/// NOT escaped: it is the path separator, and UNC (`\\server\share`) or
/// extended (`\\?\`, `\\.\`) paths must pass through unchanged.
pub(crate) fn escape_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for ch in name.chars() {
        match ch {
            '\t' => out.push_str("|t"),
            '\n' => out.push_str("|n"),
            '\r' => out.push_str("|r"),
            _ => out.push(ch),
        }
    }
    out
}

/// Packer progress callbacks: TC passes them with handle -1.
static PACKER_PROCESS_DATA: Mutex<Option<ProcessDataProc>> = Mutex::new(None);
static PACKER_PROCESS_DATA_W: Mutex<Option<ProcessDataProcW>> = Mutex::new(None);

pub(crate) fn set_process_data(proc_: Option<ProcessDataProc>) {
    if let Ok(mut guard) = PACKER_PROCESS_DATA.lock() {
        *guard = proc_;
    }
}

pub(crate) fn set_process_data_w(proc_: Option<ProcessDataProcW>) {
    if let Ok(mut guard) = PACKER_PROCESS_DATA_W.lock() {
        *guard = proc_;
    }
}

/// Packer progress: Unicode callback first, then ANSI. false = abort.
///
/// WCX `tProcessDataProc` expects the number of bytes processed since the
/// previous call. Packing does not stream file contents, so each item is
/// reported once with its own size (0 for directories), matching the original
/// DiskDir plugin.
fn progress(name: &str, size: u64) -> bool {
    let sz = size.min(i32::MAX as u64) as i32;
    let w = PACKER_PROCESS_DATA_W.lock().ok().map(|g| *g).unwrap_or(None);
    if let Some(cb) = w {
        let mut n = wide(name);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    let a = PACKER_PROCESS_DATA.lock().ok().map(|g| *g).unwrap_or(None);
    if let Some(cb) = a {
        let mut n = string_to_ansi(name);
        n.push(0);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    true
}

/// Write item list to text archive. Returns WCX error code.
pub(crate) fn pack_files(packed: &str, src: &str, items: &[String]) -> i32 {
    log_debug!("pack_files: packed={}, src={}, items_count={}", packed, src, items.len());
    if items.is_empty() {
        log_warn!("pack_files: no items to pack");
        return E_NO_FILES;
    }
    // PackedFile may name an existing catalog that the user agreed to replace.
    // Build the new catalog next to it and swap it in only when it is complete,
    // so a failed or cancelled run leaves the previous catalog untouched.
    let target_dir = Path::new(packed)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let (tmp_path, file) = match create_unique_temp(target_dir, "pk") {
        Ok(created) => created,
        Err(e) => {
            log_err!("pack_files: failed to create temporary archive for {}: {}", packed, e);
            return E_ECREATE;
        }
    };

    let mut lines: Vec<String> = Vec::new();
    if !src.is_empty() {
        lines.push(src.to_owned());
    }

    let mut run_ok = true;
    let mut added = 0usize;
    for item in items {
        if !run_ok {
            break;
        }
        let mut rel = item.clone();
        if rel.ends_with('\\') {
            rel.pop();
        }
        // Keep the full relative path for the progress callback: TC displays it
        // in the progress dialog, so it must not be truncated to a basename.
        let progress_name = item.clone();
        let full = format!("{src}{rel}");

        let md = match fs::metadata(&full) {
            Ok(md) => md,
            Err(e) => {
                log_warn!("pack_files: failed to get metadata for {}: {}", full, e);
                continue;
            }
        };

        let is_dir = md.is_dir();
        let size = if is_dir { 0 } else { md.len() };
        if is_dir {
            rel.push('\\');
        } else if !src.is_empty() {
            // In the DiskDir format, the most recent directory record supplies
            // the relative path for the file basenames that follow it.
            if let Some(i) = rel.rfind('\\') {
                rel = rel[i + 1..].to_owned();
            }
        }

        // Escape TAB and backslash in filename for diskdir format
        let rel_escaped = escape_filename(&rel);

        // время модификации -> локальное
        let st = match local_systemtime_from_filetime(md.last_write_time()) {
            Ok(st) => st,
            Err(e) => {
                log_warn!(
                    "pack_files: failed to convert modification time for {}: {}; using 1980-01-01",
                    full,
                    e
                );
                // Fallback to the earliest date representable in DOS time.
                SYSTEMTIME {
                    wYear: 1980,
                    wMonth: 1,
                    wDayOfWeek: 0,
                    wDay: 1,
                    wHour: 0,
                    wMinute: 0,
                    wSecond: 0,
                    wMilliseconds: 0,
                }
            }
        };

        lines.push(format!(
            "{}\t{}\t{}.{}.{}\t{}:{}.{}",
            rel_escaped, size, st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        ));
        added += 1;

        if !progress(&progress_name, size) {
            run_ok = false;
            log_debug!("pack_files: user cancelled via progress callback");
        }
    }
    log_debug!(
        "pack_files: collected {} lines for {} added entries, run_ok={}",
        lines.len(),
        added,
        run_ok
    );

    // Write: ANSI, but if non-ANSI chars exist — UTF-8 with BOM
    let utf8 = lines.iter().any(|l| !ansi_representable(l));
    log_debug!("pack_files: encoding={}", if utf8 { "UTF-8" } else { "ANSI" });
    let mut w = BufWriter::new(file);
    let res: io::Result<()> = (|| {
        if utf8 {
            w.write_all(&UTF8_BOM)?;
        }
        for l in &lines {
            if utf8 {
                w.write_all(l.as_bytes())?;
            } else {
                w.write_all(&string_to_ansi(l))?;
            }
            w.write_all(b"\r\n")?;
        }
        w.flush()
    })();

    // On error, user abort, or when every item was skipped, delete the temporary
    // file: the existing catalog, if any, must stay as it was. A catalog with no
    // entries cannot be opened, so never replace a working one with it.
    if res.is_err() || !run_ok || added == 0 {
        if let Err(e) = fs::remove_file(&tmp_path) {
            log_warn!("pack_files: failed to delete temporary archive on error/abort: {}", e);
        }
        if let Err(e) = &res {
            log_err!("pack_files: write error: {}", e);
            E_EWRITE
        } else if !run_ok {
            log_debug!("pack_files: aborted by user");
            E_EABORTED
        } else {
            log_warn!("pack_files: no entries could be added; keeping existing catalog");
            E_NO_FILES
        }
    } else {
        match fs::rename(&tmp_path, packed) {
            Ok(()) => {
                log_debug!("pack_files: success");
                0
            }
            Err(e) => {
                log_err!("pack_files: failed to replace archive {}: {}", packed, e);
                let _ = fs::remove_file(&tmp_path);
                E_ECREATE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::escape_filename;

    #[test]
    fn test_escape_filename_tab() {
        // TAB -> |t
        assert_eq!(escape_filename("name\twith\ttabs"), "name|twith|ttabs");
    }

    #[test]
    fn test_escape_filename_backslash_not_escaped() {
        // Backslash is NOT escaped (Windows path separator)
        assert_eq!(escape_filename(r"name\with\backslashes"), r"name\with\backslashes");
    }

    #[test]
    fn test_escape_filename_literal_backslash_t_preserved() {
        // Literal \t (backslash + t) stays as \t since \ is not escaped
        assert_eq!(escape_filename(r"name\twith\t"), r"name\twith\t");
    }

    #[test]
    fn test_escape_filename_leading_tab() {
        // A name that starts with TAB must not be confused with a UNC path.
        assert_eq!(escape_filename("\tfile"), "|tfile");
    }

    #[test]
    fn test_escape_filename_newline() {
        // LF -> |n
        assert_eq!(escape_filename("name\nwith\nnewlines"), "name|nwith|nnewlines");
    }

    #[test]
    fn test_escape_filename_carriage_return() {
        // CR -> |r
        assert_eq!(escape_filename("name\rwith\rcarriage"), "name|rwith|rcarriage");
    }

    #[test]
    fn test_escape_filename_mixed() {
        // TAB, LF, CR -> |t, |n, |r. Backslash preserved.
        assert_eq!(escape_filename("a\t\n\r\\b"), r"a|t|n|r\b");
    }

    #[test]
    fn test_escape_filename_empty() {
        assert_eq!(escape_filename(""), "");
    }

    #[test]
    fn test_escape_filename_no_special_chars() {
        assert_eq!(escape_filename("normal_filename.txt"), "normal_filename.txt");
    }
}
