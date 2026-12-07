//! Logic for packing a directory into a text archive (PackFiles / PackFilesW).

use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;

use crate::constants::UTF8_BOM;
use crate::dos_time::local_systemtime_from_filetime;
use crate::encoding::{ansi_representable, ansi_to_string, string_to_ansi, wide};
use crate::wcxhead::{
    ProcessDataProc, ProcessDataProcW, E_EABORTED, E_ECREATE, E_EWRITE, E_NO_FILES,
};

use crate::{log_debug, log_err, log_warn};
use windows_sys::Win32::Foundation::SYSTEMTIME;

/// Internal state for streaming write with optional encoding switch.
struct PackWriter {
    /// Current temp file path.
    tmp_path: std::path::PathBuf,
    /// Writer for the current file.
    writer: Option<BufWriter<fs::File>>,
    /// Current encoding mode: false = ANSI, true = UTF-8.
    utf8: bool,
    /// Whether we have already switched (to avoid double-switch).
    switched: bool,
}

impl PackWriter {
    /// Create a new writer in the specified encoding mode.
    fn new(target_dir: &Path, utf8: bool) -> io::Result<Self> {
        let (tmp_path_str, file) = crate::temp_file::create_unique_temp(target_dir, "pk")?;
        let tmp_path = std::path::PathBuf::from(tmp_path_str);
        let mut writer = BufWriter::new(file);
        if utf8 {
            writer.write_all(&UTF8_BOM)?;
        }
        Ok(Self {
            tmp_path,
            writer: Some(writer),
            utf8,
            switched: utf8, // if starting in UTF-8, consider it already "switched"
        })
    }

    /// Write a line, switching to UTF-8 with BOM if the line contains non-ANSI chars.
    /// Returns true on success, false on I/O error.
    fn write_line(&mut self, line: &str) -> bool {
        // Check if we need to switch encoding.
        if !self.utf8 && !ansi_representable(line) {
            if !self.switch_to_utf8() {
                return false;
            }
        }

        // Write the line in current encoding.
        if let Some(w) = self.writer.as_mut() {
            let res = if self.utf8 {
                w.write_all(line.as_bytes())
            } else {
                w.write_all(&string_to_ansi(line))
            };
            if res.is_err() {
                return false;
            }
            if w.write_all(b"\r\n").is_err() {
                return false;
            }
        }
        true
    }

    /// Switch from ANSI to UTF-8:
    /// - Close current ANSI file
    /// - Create new temp file with UTF-8 BOM
    /// - Re-read ANSI file line by line and rewrite in UTF-8
    /// - Continue writing new lines directly to UTF-8 file
    fn switch_to_utf8(&mut self) -> bool {
        if self.switched {
            return true; // already switched
        }
        self.switched = true;

        // Take the writer to close the ANSI file.
        let mut writer = match self.writer.take() {
            Some(w) => w,
            None => return false,
        };
        if writer.flush().is_err() {
            return false;
        }
        drop(writer); // close the ANSI file

        // ANSI file is now at self.tmp_path. We'll read it back.
        let ansi_path = self.tmp_path.clone();

        // Create new temp file for UTF-8 output.
        let target_dir = self.tmp_path.parent().unwrap_or(Path::new("."));
        let (new_tmp_path_str, file) = match crate::temp_file::create_unique_temp(target_dir, "pk") {
            Ok(p) => p,
            Err(_) => return false,
        };
        let new_tmp_path = std::path::PathBuf::from(new_tmp_path_str);

        // Write UTF-8 BOM.
        let mut new_writer = BufWriter::new(file);
        if new_writer.write_all(&UTF8_BOM).is_err() {
            let _ = fs::remove_file(&new_tmp_path);
            return false;
        }

        // Re-read ANSI file and rewrite in UTF-8.
        let ansi_file = match fs::File::open(&ansi_path) {
            Ok(f) => f,
            Err(_) => {
                let _ = fs::remove_file(&new_tmp_path);
                return false;
            }
        };
        let mut reader = BufReader::new(ansi_file);
        if rewrite_ansi_as_utf8(&mut reader, &mut new_writer).is_err() {
            let _ = fs::remove_file(&new_tmp_path);
            return false;
        }

        // Clean up ANSI temp file.
        let _ = fs::remove_file(&ansi_path);

        // Replace state.
        self.tmp_path = new_tmp_path;
        self.writer = Some(new_writer);
        self.utf8 = true;
        true
    }

    /// Finalize: flush and return the final temp path.
    /// Returns None on error.
    fn finalize(mut self) -> Option<std::path::PathBuf> {
        if let Some(mut w) = self.writer.take() {
            if w.flush().is_err() {
                return None;
            }
        }
        Some(self.tmp_path)
    }

    /// Get the current temp path (for cleanup on error).
    fn tmp_path(&self) -> &Path {
        &self.tmp_path
    }

    /// Whether we're in UTF-8 mode (for logging).
    fn is_utf8(&self) -> bool {
        self.utf8
    }
}

/// Copy CRLF-terminated ANSI lines from `reader` to `writer` as UTF-8.
///
/// The lines were written through `string_to_ansi`, so they are byte sequences
/// of the system code page, not UTF-8. Some of them (e.g. Cyrillic cp1251
/// bytes) are invalid UTF-8, so the bytes must be read raw and decoded as ANSI
/// before being written back in UTF-8.
fn rewrite_ansi_as_utf8<R: BufRead, W: Write>(reader: &mut R, writer: &mut W) -> io::Result<()> {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            return Ok(());
        }
        while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
            buf.pop();
        }
        let line = ansi_to_string(&buf);
        writer.write_all(line.as_bytes())?;
        writer.write_all(b"\r\n")?;
    }
}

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

    // Determine initial encoding: check SrcPath and first item's formatted line.
    // This avoids the write-then-rewrite cycle when the very first line needs UTF-8.
    let mut start_utf8 = false;
    if !src.is_empty() && !ansi_representable(src) {
        start_utf8 = true;
    } else if !items.is_empty() {
        // Peek at the first item to see if its formatted line would need UTF-8.
        // We need to format it similarly to the main loop.
        let first = &items[0];
        let mut rel = first.clone();
        if rel.ends_with('\\') {
            rel.pop();
        }
        let _is_dir = false; // we don't have metadata yet, but directories get trailing \\
        // The formatted line includes: escaped_name\tsize\tdate\ttime
        // Since we don't have metadata yet, just check the name part (most likely source of non-ANSI).
        let rel_escaped = escape_filename(&rel);
        // Construct a sample line with placeholder metadata to check encoding.
        let sample_line = format!("{}\t0\t1980.1.1\t0:0.0", rel_escaped);
        if !ansi_representable(&sample_line) {
            start_utf8 = true;
        }
    }

    // Streaming writer: starts in ANSI (default) or UTF-8, switches to UTF-8 with BOM on first non-ANSI line.
    let mut writer = match PackWriter::new(target_dir, start_utf8) {
        Ok(w) => w,
        Err(e) => {
            log_err!("pack_files: failed to create temporary archive for {}: {}", packed, e);
            return E_ECREATE;
        }
    };

    // Normalize SrcPath to ensure it ends with a backslash.
    // TC always provides it with one, but this guards against malformed input.
    let src = if !src.is_empty() && !src.ends_with('\\') {
        let mut s = src.to_owned();
        s.push('\\');
        s
    } else {
        src.to_owned()
    };

    // Write SrcPath as first line if provided.
    if !src.is_empty() {
        if !writer.write_line(&src) {
            let _ = fs::remove_file(writer.tmp_path());
            log_err!("pack_files: write error (src line)");
            return E_EWRITE;
        }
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

        let line = format!(
            "{}\t{}\t{}.{}.{}\t{}:{}.{}",
            rel_escaped, size, st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        );

        if !writer.write_line(&line) {
            let _ = fs::remove_file(writer.tmp_path());
            log_err!("pack_files: write error");
            return E_EWRITE;
        }
        added += 1;

        if !progress(&progress_name, size) {
            run_ok = false;
            log_debug!("pack_files: user cancelled via progress callback");
        }
    }
    log_debug!(
        "pack_files: written {} entries, run_ok={}, encoding={}",
        added,
        run_ok,
        if writer.is_utf8() { "UTF-8" } else { "ANSI" }
    );

    // Finalize: flush and get the final temp path.
    let final_tmp_path = match writer.finalize() {
        Some(p) => p,
        None => {
            log_err!("pack_files: flush error");
            return E_EWRITE;
        }
    };

    // On error, user abort, or when every item was skipped, delete the temporary
    // file: the existing catalog, if any, must stay as it was. A catalog with no
    // entries cannot be opened, so never replace a working one with it.
    if !run_ok || added == 0 {
        if let Err(e) = fs::remove_file(&final_tmp_path) {
            log_warn!("pack_files: failed to delete temporary archive on error/abort: {}", e);
        }
        if !run_ok {
            log_debug!("pack_files: aborted by user");
            E_EABORTED
        } else {
            log_warn!("pack_files: no entries could be added; keeping existing catalog");
            E_NO_FILES
        }
    } else {
        match fs::rename(&final_tmp_path, packed) {
            Ok(()) => {
                log_debug!("pack_files: success");
                0
            }
            Err(e) => {
                log_err!("pack_files: failed to replace archive {}: {}", packed, e);
                let _ = fs::remove_file(&final_tmp_path);
                E_ECREATE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{escape_filename, rewrite_ansi_as_utf8};
    use crate::encoding::ansi_to_string;

    /// The ANSI file written before the switch is not UTF-8: its bytes must be
    /// decoded through the system code page, otherwise re-reading a name like
    /// "Привет.txt" in cp1251 fails with an invalid UTF-8 error.
    #[test]
    fn test_rewrite_ansi_as_utf8_decodes_ansi_bytes() {
        // 0x80..0x82 are invalid UTF-8 lead bytes on every code page.
        let ansi_entry: &[u8] = b"\x80\x81\x82.txt\t0\t2024.1.1\t0:0.0";
        let mut input = Vec::new();
        input.extend_from_slice(b"C:\\src\\\r\n");
        input.extend_from_slice(ansi_entry);
        input.extend_from_slice(b"\r\n");

        let mut output = Vec::new();
        rewrite_ansi_as_utf8(&mut &input[..], &mut output).unwrap();

        let expected = format!("C:\\src\\\r\n{}\r\n", ansi_to_string(ansi_entry));
        assert_eq!(String::from_utf8(output).unwrap(), expected);
    }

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
