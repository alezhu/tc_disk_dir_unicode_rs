//! Logic for packing a directory into a text archive (PackFiles / PackFilesW).

use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::constants::UTF8_BOM;
use crate::dos_time::local_systemtime_from_filetime;
use crate::encoding::{ansi_representable, ansi_to_string, string_to_ansi, wide};
use crate::fs::Fs;
use crate::wcxhead::{
    ProcessDataProc, ProcessDataProcW, E_EABORTED, E_ECREATE, E_EWRITE, E_NO_FILES,
};

use crate::{log_debug, log_err, log_warn};
use windows_sys::Win32::Foundation::SYSTEMTIME;

/// Size of the write buffer in front of the archive file. Lines are written
/// through it, so a single line longer than this is handed to the file
/// directly.
const WRITE_BUFFER_BYTES: usize = 8 * 1024;

/// Internal state for streaming write with optional encoding switch.
struct PackWriter<F: Fs> {
    /// Current temp file path.
    tmp_path: PathBuf,
    /// Writer for the current file; `None` once the writer was consumed by a
    /// failed encoding switch.
    writer: Option<BufWriter<F::Writer>>,
    /// Current encoding mode: false = ANSI, true = UTF-8.
    utf8: bool,
}

impl<F: Fs> PackWriter<F> {
    /// Create a new writer in the specified encoding mode.
    fn new(fs: &F, target_dir: &Path, utf8: bool) -> io::Result<Self> {
        let (tmp_path, file) = fs.create_temp(target_dir, "pk")?;
        let mut writer = BufWriter::with_capacity(WRITE_BUFFER_BYTES, file);
        if utf8 {
            writer.write_all(&UTF8_BOM)?;
        }
        Ok(Self {
            tmp_path,
            writer: Some(writer),
            utf8,
        })
    }

    /// Write a line, switching to UTF-8 with BOM if the line contains non-ANSI chars.
    /// Returns true on success, false on I/O error.
    fn write_line(&mut self, fs: &F, line: &str) -> bool {
        // Check if we need to switch encoding.
        if !self.utf8 && !ansi_representable(line) && !self.switch_to_utf8(fs) {
            return false;
        }

        // Write the line in current encoding.
        let Some(w) = self.writer.as_mut() else {
            return false;
        };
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
        true
    }

    /// Switch from ANSI to UTF-8:
    /// - Close current ANSI file
    /// - Create new temp file with UTF-8 BOM
    /// - Re-read ANSI file line by line and rewrite in UTF-8
    /// - Continue writing new lines directly to UTF-8 file
    fn switch_to_utf8(&mut self, fs: &F) -> bool {
        // Take the writer to close the ANSI file.
        let Some(mut writer) = self.writer.take() else {
            return false;
        };
        if writer.flush().is_err() {
            drop(writer);
            let _ = fs.remove_file(&self.tmp_path);
            return false;
        }
        drop(writer); // close the ANSI file

        // ANSI file is now at self.tmp_path. We'll read it back.
        let ansi_path = self.tmp_path.clone();

        // Create new temp file for UTF-8 output.
        let target_dir = self.tmp_path.parent().unwrap_or(Path::new("."));
        let (new_tmp_path, mut file) = match fs.create_temp(target_dir, "pk") {
            Ok(p) => p,
            Err(_) => {
                let _ = fs.remove_file(&ansi_path);
                return false;
            }
        };

        // Write UTF-8 BOM. The BOM is written through the unbuffered writer so
        // that a failure is reported here instead of surfacing later as a
        // missing BOM in an otherwise complete file.
        if file.write_all(&UTF8_BOM).is_err() {
            let _ = fs.remove_file(&new_tmp_path);
            let _ = fs.remove_file(&ansi_path);
            return false;
        }
        let mut new_writer = BufWriter::with_capacity(WRITE_BUFFER_BYTES, file);

        // Re-read ANSI file and rewrite in UTF-8.
        let mut reader = match fs.open_read(&ansi_path) {
            Ok(r) => r,
            Err(_) => {
                let _ = fs.remove_file(&new_tmp_path);
                let _ = fs.remove_file(&ansi_path);
                return false;
            }
        };
        if rewrite_ansi_as_utf8(&mut reader, &mut new_writer).is_err() {
            let _ = fs.remove_file(&new_tmp_path);
            let _ = fs.remove_file(&ansi_path);
            return false;
        }

        // Clean up ANSI temp file.
        let _ = fs.remove_file(&ansi_path);

        // Replace state.
        self.tmp_path = new_tmp_path;
        self.writer = Some(new_writer);
        self.utf8 = true;
        true
    }

    /// Finalize: flush and return the final temp path.
    /// Returns None on error.
    fn finalize(mut self) -> Option<PathBuf> {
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
    let mut guard = PACKER_PROCESS_DATA
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = proc_;
}

pub(crate) fn set_process_data_w(proc_: Option<ProcessDataProcW>) {
    let mut guard = PACKER_PROCESS_DATA_W
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = proc_;
}

/// Packer progress: Unicode callback first, then ANSI. false = abort.
///
/// WCX `tProcessDataProc` expects the number of bytes processed since the
/// previous call. Packing does not stream file contents, so each item is
/// reported once with its own size (0 for directories), matching the original
/// DiskDir plugin.
fn progress(name: &str, size: u64) -> bool {
    let sz = size.min(i32::MAX as u64) as i32;
    let w = PACKER_PROCESS_DATA_W
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(cb) = *w {
        let mut n = wide(name);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    let a = PACKER_PROCESS_DATA
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(cb) = *a {
        let mut n = string_to_ansi(name);
        n.push(0);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    true
}

/// Write item list to text archive. Returns WCX error code.
pub(crate) fn pack_files<F: Fs>(fs: &F, packed: &str, src: &str, items: &[String]) -> i32 {
    log_debug!(
        "pack_files: packed={}, src={}, items_count={}",
        packed,
        src,
        items.len()
    );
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
    let mut start_utf8 = !src.is_empty() && !ansi_representable(src);
    if !start_utf8 {
        // Peek at the first item to see if its formatted line would need
        // UTF-8. The metadata is not known yet, so only the name part is
        // checked - it is the likely source of non-ANSI characters.
        let mut rel = items[0].clone();
        if rel.ends_with('\\') {
            rel.pop();
        }
        let sample_line = format!("{}\t0\t1980.1.1\t0:0.0", escape_filename(&rel));
        start_utf8 = !ansi_representable(&sample_line);
    }

    // Streaming writer: starts in ANSI (default) or UTF-8, switches to UTF-8 with BOM on first non-ANSI line.
    let mut writer = match PackWriter::new(fs, target_dir, start_utf8) {
        Ok(w) => w,
        Err(e) => {
            log_err!(
                "pack_files: failed to create temporary archive for {}: {}",
                packed,
                e
            );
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
    if !src.is_empty() && !writer.write_line(fs, &src) {
        let _ = fs.remove_file(writer.tmp_path());
        log_err!("pack_files: write error (src line)");
        return E_EWRITE;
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

        let md = match fs.metadata(Path::new(&full)) {
            Ok(md) => md,
            Err(e) => {
                log_warn!("pack_files: failed to get metadata for {}: {}", full, e);
                continue;
            }
        };

        let is_dir = md.is_dir;
        let size = if is_dir { 0 } else { md.len };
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
        let st = match local_systemtime_from_filetime(md.last_write_time) {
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

        if !writer.write_line(fs, &line) {
            let _ = fs.remove_file(writer.tmp_path());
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
    // Get the temp path before finalize() so we can clean up if flush fails.
    let tmp_path = writer.tmp_path().to_path_buf();
    let final_tmp_path = match writer.finalize() {
        Some(p) => p,
        None => {
            log_err!("pack_files: flush error");
            let _ = fs.remove_file(&tmp_path);
            return E_EWRITE;
        }
    };

    // On error, user abort, or when every item was skipped, delete the temporary
    // file: the existing catalog, if any, must stay as it was. A catalog with no
    // entries cannot be opened, so never replace a working one with it.
    if !run_ok || added == 0 {
        if let Err(e) = fs.remove_file(&final_tmp_path) {
            log_warn!(
                "pack_files: failed to delete temporary archive on error/abort: {}",
                e
            );
        }
        if !run_ok {
            log_debug!("pack_files: aborted by user");
            E_EABORTED
        } else {
            log_warn!("pack_files: no entries could be added; keeping existing catalog");
            E_NO_FILES
        }
    } else {
        match fs.rename(&final_tmp_path, Path::new(packed)) {
            Ok(()) => {
                log_debug!("pack_files: success");
                0
            }
            Err(e) => {
                log_err!("pack_files: failed to replace archive {}: {}", packed, e);
                let _ = fs.remove_file(&final_tmp_path);
                E_ECREATE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        escape_filename, pack_files, rewrite_ansi_as_utf8, set_process_data, set_process_data_w,
    };
    use crate::encoding::ansi_to_string;
    use crate::fs::{assert_no_temp_files, Fs, MemFs};
    use crate::wcxhead::{E_EABORTED, E_ECREATE, E_EWRITE, E_NO_FILES};
    use serial_test::serial;
    use std::path::Path;
    use std::sync::Mutex;

    /// The ANSI file written before the switch is not UTF-8: its bytes must be
    /// decoded through the system code page, otherwise re-reading a name like
    /// "Привет.txt" in cp1251 fails with an invalid UTF-8 error.
    #[test]
    #[serial]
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
        assert_eq!(
            escape_filename(r"name\with\backslashes"),
            r"name\with\backslashes"
        );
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
        assert_eq!(
            escape_filename("name\nwith\nnewlines"),
            "name|nwith|nnewlines"
        );
    }

    #[test]
    fn test_escape_filename_carriage_return() {
        // CR -> |r
        assert_eq!(
            escape_filename("name\rwith\rcarriage"),
            "name|rwith|rcarriage"
        );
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
        assert_eq!(
            escape_filename("normal_filename.txt"),
            "normal_filename.txt"
        );
    }

    // --- pack_files error scenario tests on MemFs ---

    #[test]
    #[serial]
    fn test_pack_files_success_ansi_on_memfs() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");
        fs.create_dir_all(&dir.join("dir")).unwrap(); // proper directory

        let items = vec!["file.txt".to_string(), "dir\\".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());
        let packed = "catalog.txt";

        let result = pack_files(&fs, packed, &src, &items);
        assert_eq!(result, 0);

        let content = fs.file(Path::new(packed)).unwrap();
        let content_str = String::from_utf8(content).unwrap();
        // Should be ANSI (no BOM) since all names are ASCII
        assert!(!content_str.starts_with('\u{FEFF}'));
        assert!(content_str.contains("file.txt"));
        assert!(content_str.contains("dir\\"));
    }

    #[test]
    #[serial]
    fn test_pack_files_success_utf8_on_memfs() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        // Use a name that's not ANSI-representable (emoji)
        fs.put_file(dir.join("😀.txt"), b"content");

        let items = vec!["😀.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());
        let packed = "catalog.txt";

        let result = pack_files(&fs, packed, &src, &items);
        assert_eq!(result, 0);

        let content = fs.file(Path::new(packed)).unwrap();
        // Should be UTF-8 with BOM
        assert!(content.starts_with(&[0xEF, 0xBB, 0xBF]));
        let content_str = String::from_utf8(content[3..].to_vec()).unwrap();
        assert!(content_str.contains("😀.txt"));
    }

    #[test]
    #[serial]
    fn test_pack_files_rename_fails_keeps_old_catalog() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");
        // Pre-existing catalog
        fs.put_file(Path::new("catalog.txt"), b"old catalog");

        let items = vec!["file.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        fs.fail_rename();
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_ECREATE);

        // Old catalog must be intact
        let content = fs.file(Path::new("catalog.txt")).unwrap();
        assert_eq!(content, b"old catalog");

        // No temp files left
        assert_no_temp_files(&fs, Path::new("."));
    }

    #[test]
    #[serial]
    fn test_pack_files_write_error_mid_packing() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file1.txt"), b"content1");
        fs.put_file(dir.join("file2.txt"), b"content2");

        let items = vec!["file1.txt".to_string(), "file2.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());
        let packed = "catalog.txt";

        // Fail write after some bytes (will fail on second file)
        fs.fail_write_after(50);
        let result = pack_files(&fs, packed, &src, &items);
        assert_eq!(result, E_EWRITE);

        // No catalog created (since no previous catalog existed)
        assert!(fs.file(Path::new(packed)).is_none());

        // No temp files left
        assert_no_temp_files(&fs, dir);
    }

    #[test]
    #[serial]
    fn test_pack_files_temp_creation_fails() {
        use crate::logging::{init, reset_for_test};

        reset_for_test();
        let log_path =
            std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
                .join("diskdir.log");
        let _ = std::fs::remove_file(&log_path);
        std::env::set_var("DISKDIR_LOG", "1");
        init();

        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");

        let items = vec!["file.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        fs.fail_temp();
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_ECREATE);

        // Nothing created
        assert!(fs.file(Path::new("catalog.txt")).is_none());
        assert_no_temp_files(&fs, dir);

        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            log.contains("failed to create temporary archive"),
            "log missing temporary-archive error:\n{log}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    /// Progress callback that always returns 0 (cancel).
    unsafe extern "system" fn cancel_progress_ansi(_name: *mut u8, _size: i32) -> i32 {
        eprintln!("cancel_progress_ansi called");
        0
    }

    /// Progress callback that always returns 0 (cancel).
    unsafe extern "system" fn cancel_progress_wide(_name: *mut u16, _size: i32) -> i32 {
        0
    }

    #[test]
    #[serial]
    fn test_pack_files_cancel_ansi_callback() {
        set_process_data(None);
        set_process_data_w(None);
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");
        // Pre-existing catalog in current directory
        fs.put_file(Path::new("catalog.txt"), b"old catalog");

        let items = vec!["file.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        set_process_data(Some(cancel_progress_ansi));
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        set_process_data(None);

        assert_eq!(result, E_EABORTED);

        // Old catalog intact
        let content = fs.file(Path::new("catalog.txt")).unwrap();
        assert_eq!(content, b"old catalog");

        // No temp files left
        assert_no_temp_files(&fs, Path::new("."));
    }

    #[test]
    #[serial]
    fn test_pack_files_cancel_wide_callback() {
        set_process_data(None);
        set_process_data_w(None);
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");
        // Pre-existing catalog in current directory
        fs.put_file(Path::new("catalog.txt"), b"old catalog");

        let items = vec!["file.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        set_process_data_w(Some(cancel_progress_wide));
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        set_process_data_w(None);

        assert_eq!(result, E_EABORTED);

        // Old catalog intact
        let content = fs.file(Path::new("catalog.txt")).unwrap();
        assert_eq!(content, b"old catalog");

        // No temp files left
        assert_no_temp_files(&fs, Path::new("."));
    }

    #[test]
    #[serial]
    fn test_pack_files_all_items_unavailable() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        // Pre-existing catalog
        fs.put_file(Path::new("catalog.txt"), b"old catalog");

        let items = vec!["missing1.txt".to_string(), "missing2.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_NO_FILES);

        // Old catalog intact
        let content = fs.file(Path::new("catalog.txt")).unwrap();
        assert_eq!(content, b"old catalog");

        // No temp files left
        assert_no_temp_files(&fs, dir);
    }

    #[test]
    #[serial]
    fn test_pack_files_flush_error_on_finalize() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");

        let items = vec!["file.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        // Enable flush error - will be triggered on finalize
        fs.fail_flush();
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_EWRITE);

        // No catalog created
        assert!(fs.file(Path::new("catalog.txt")).is_none());

        // No temp files left
        assert_no_temp_files(&fs, dir);
    }

    #[test]
    #[serial]
    fn test_pack_files_utf8_switch_fail_second_temp_creation() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        // First file is ANSI-representable
        fs.put_file(dir.join("ascii.txt"), b"content");
        // Second file needs UTF-8 (emoji)
        fs.put_file(dir.join("😀.txt"), b"content");

        let items = vec!["ascii.txt".to_string(), "😀.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        // Fail temp creation after 1 (first ANSI temp succeeds, second UTF-8 temp fails)
        fs.fail_temp_after(1);
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_EWRITE);

        // No catalog created
        assert!(fs.file(Path::new("catalog.txt")).is_none());

        // No temp files left
        assert_no_temp_files(&fs, dir);
    }

    #[test]
    #[serial]
    fn test_pack_files_utf8_switch_fail_read_ansi() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        // First file is ANSI-representable
        fs.put_file(dir.join("ascii.txt"), b"content");
        // Second file needs UTF-8
        fs.put_file(dir.join("😀.txt"), b"content");

        let items = vec!["ascii.txt".to_string(), "😀.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        // Enable read error - will be triggered when reading the ANSI temp file during switch
        fs.fail_read_after(10);
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_EWRITE);

        // No catalog created
        assert!(fs.file(Path::new("catalog.txt")).is_none());

        // No temp files left
        assert_no_temp_files(&fs, dir);
    }

    #[test]
    #[serial]
    fn test_pack_files_utf8_switch_fail_write_recoding() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        // First file is ANSI-representable
        fs.put_file(dir.join("ascii.txt"), b"content");
        // Second file needs UTF-8
        fs.put_file(dir.join("😀.txt"), b"content");

        let items = vec!["ascii.txt".to_string(), "😀.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        // Fail write during recoding (after ANSI temp is written and read back)
        // Use a lower limit to ensure it triggers during recoding
        fs.fail_write_after(50);
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_EWRITE);

        // No catalog created
        assert!(fs.file(Path::new("catalog.txt")).is_none());

        // No temp files left
        assert_no_temp_files(&fs, dir);
    }

    #[test]
    #[serial]
    fn test_pack_files_remove_file_error_on_cleanup_does_not_change_error() {
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");

        let items = vec!["file.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        // Cause a write error, then also fail remove_file during cleanup
        fs.fail_write_after(10);
        fs.fail_remove_file();
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        // The primary error should be E_EWRITE, not affected by remove_file failure
        assert_eq!(result, E_EWRITE);

        // No catalog created
        assert!(fs.file(Path::new("catalog.txt")).is_none());
    }

    // --- encoding selection ---

    /// A source path that the ANSI code page cannot represent must select
    /// UTF-8 from the first line on, without a rewrite cycle.
    #[test]
    #[serial]
    fn test_pack_files_starts_in_utf8_for_a_non_ansi_source_path() {
        let fs = MemFs::new();
        let src = "😀\\";
        fs.put_file("😀\\file.txt", b"content");

        let items = vec!["file.txt".to_string()];
        let result = pack_files(&fs, "catalog.txt", src, &items);
        assert_eq!(result, 0);

        let content = fs.file(Path::new("catalog.txt")).unwrap();
        assert!(content.starts_with(&[0xEF, 0xBB, 0xBF]));
        let text = String::from_utf8(content[3..].to_vec()).unwrap();
        assert!(
            text.starts_with("😀\\\r\nfile.txt\t7\t"),
            "unexpected catalog content: {text:?}"
        );
    }

    /// Total Commander always sends a trailing backslash, but a malformed call
    /// must not lose the separator between the base directory and the entry.
    #[test]
    #[serial]
    fn test_pack_files_adds_a_missing_trailing_separator_to_the_source_path() {
        let fs = MemFs::new();
        fs.put_file("root\\file.txt", b"content");

        let items = vec!["file.txt".to_string()];
        let result = pack_files(&fs, "catalog.txt", "root", &items);
        assert_eq!(result, 0);

        let content = String::from_utf8(fs.file(Path::new("catalog.txt")).unwrap()).unwrap();
        assert!(
            content.starts_with("root\\\r\n"),
            "source line must end with a separator, got {content:?}"
        );
    }

    /// With an empty SrcPath the entries keep their full relative path instead
    /// of being reduced to the basenames of the last directory record.
    #[test]
    #[serial]
    fn test_pack_files_keeps_full_relative_path_with_empty_source() {
        let fs = MemFs::new();
        fs.put_file("sub\\file.txt", b"content");

        let items = vec!["sub\\file.txt".to_string()];
        let result = pack_files(&fs, "catalog.txt", "", &items);
        assert_eq!(result, 0);

        let content = String::from_utf8(fs.file(Path::new("catalog.txt")).unwrap()).unwrap();
        assert!(
            content.starts_with("sub\\file.txt\t"),
            "empty SrcPath must keep the full relative path, got {content:?}"
        );
    }

    /// A write error on the source-directory line must be reported as E_EWRITE
    /// and must not leave a temporary archive behind.
    #[test]
    #[serial]
    fn test_pack_files_source_line_write_error() {
        use super::WRITE_BUFFER_BYTES;

        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");

        // A source path longer than the write buffer makes the very first
        // write reach the file directly, so the injected error hits the source
        // line instead of a later flush.
        let src = format!(
            "{}{}",
            dir.to_string_lossy(),
            "a".repeat(WRITE_BUFFER_BYTES)
        );
        fs.fail_write_after(0);
        let result = pack_files(&fs, "catalog.txt", &src, &["file.txt".to_string()]);
        assert_eq!(result, E_EWRITE);
        assert!(fs.file(Path::new("catalog.txt")).is_none());
        assert_no_temp_files(&fs, Path::new("."));
    }

    /// After a cancel the remaining items must not be packed at all.
    #[test]
    #[serial]
    fn test_pack_files_cancel_stops_before_the_next_item() {
        set_process_data(None);
        set_process_data_w(None);
        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("first.txt"), b"content");
        fs.put_file(dir.join("second.txt"), b"content");

        let items = vec!["first.txt".to_string(), "second.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());

        set_process_data(Some(cancel_progress_ansi));
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        set_process_data(None);

        assert_eq!(result, E_EABORTED);
        assert!(fs.file(Path::new("catalog.txt")).is_none());
    }

    /// A modification time that cannot be converted must fall back to the
    /// earliest date DOS time can represent instead of failing the whole run.
    #[test]
    #[serial]
    fn test_pack_files_falls_back_to_1980_on_unconvertible_time() {
        use crate::logging::{init, reset_for_test};

        std::env::set_var("DISKDIR_LOG", "1");
        reset_for_test();
        init();

        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        fs.put_file(dir.join("file.txt"), b"content");
        // A FILETIME outside the representable range makes the local-time
        // conversion fail.
        fs.override_metadata_time(u64::MAX);

        let items = vec!["file.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, 0);

        let content = String::from_utf8(fs.file(Path::new("catalog.txt")).unwrap()).unwrap();
        assert!(
            content.contains("1980.1.1"),
            "fallback date missing, got {content:?}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    /// Cleanup failures after a write error are logged and do not change the
    /// reported error code.
    #[test]
    #[serial]
    fn test_pack_files_cleanup_failure_is_logged() {
        use crate::logging::{init, reset_for_test};

        reset_for_test();
        let log_path =
            std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
                .join("diskdir.log");
        let _ = std::fs::remove_file(&log_path);
        std::env::set_var("DISKDIR_LOG", "1");
        init();

        let fs = MemFs::new();
        let dir = Path::new("root");
        fs.create_dir_all(dir).unwrap();
        // Every item is unavailable, so the temporary archive is discarded.
        fs.fail_remove_file();
        let items = vec!["missing.txt".to_string()];
        let src = format!("{}\\", dir.to_string_lossy());
        let result = pack_files(&fs, "catalog.txt", &src, &items);
        assert_eq!(result, E_NO_FILES);

        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            log.contains("failed to delete temporary archive"),
            "log missing cleanup warning:\n{log}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    // --- progress callback state ---

    /// Poison one of the packer callback mutexes so that later locks have to
    /// recover from the poison.
    fn poison(counter: &'static Mutex<Option<super::ProcessDataProc>>) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = counter.lock().unwrap();
            panic!("poison the callback mutex");
        }));
        assert!(result.is_err(), "the helper must have panicked");
    }

    #[test]
    #[serial]
    fn test_packer_callback_state_recovers_from_poisoned_mutexes() {
        poison(&super::PACKER_PROCESS_DATA);
        poison_wide(&super::PACKER_PROCESS_DATA_W);

        // Installing a callback must still work.
        set_process_data(Some(cancel_progress_ansi));
        set_process_data_w(Some(cancel_progress_wide));
        // And so must reading it back.
        assert!(!super::progress("name", 1));
        set_process_data(None);
        set_process_data_w(None);
        assert!(super::progress("name", 1));
    }

    fn poison_wide(counter: &'static Mutex<Option<super::ProcessDataProcW>>) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = counter.lock().unwrap();
            panic!("poison the callback mutex");
        }));
        assert!(result.is_err(), "the helper must have panicked");
    }

    // --- write_line ---

    /// Only the CRLF overflows the buffer: the failure is reported by the
    /// terminator write, not by the line write.
    #[test]
    fn test_write_line_reports_terminator_failures() {
        use super::{PackWriter, WRITE_BUFFER_BYTES};

        let dir = Path::new("root");
        let fs = MemFs::new();
        fs.create_dir_all(dir).unwrap();
        fs.fail_write_after(100);
        let mut writer = PackWriter::new(&fs, dir, false).unwrap();
        // The line, its CRLF and one more byte fit into the buffer, so the
        // line itself stays buffered and the next CRLF is what overflows.
        assert!(
            writer.write_line(&fs, &"a".repeat(WRITE_BUFFER_BYTES - 3)),
            "the line must fit into the buffer"
        );
        // The next line fills the buffer and the CRLF then overflows it.
        assert!(
            !writer.write_line(&fs, "b"),
            "a failing terminator write must be reported"
        );
    }

    /// A failed encoding switch consumes the writer; any later write must be
    /// reported as a failure instead of panicking on a missing writer.
    #[test]
    fn test_write_line_after_a_failed_switch_is_a_failure() {
        use super::PackWriter;

        let dir = Path::new("root");
        let fs = MemFs::new();
        fs.create_dir_all(dir).unwrap();
        // The switch flushes the ANSI file, which fails here.
        fs.fail_flush();
        let mut writer = PackWriter::new(&fs, dir, false).unwrap();
        assert!(
            !writer.write_line(&fs, "😀.txt"),
            "a failed switch must be reported"
        );

        // The writer is gone now, so a later non-ANSI line cannot switch
        // either.
        assert!(
            !writer.write_line(&fs, "😀.txt"),
            "switching without a writer must fail"
        );
        // An ANSI line needs no switch and must also be reported as a failure.
        assert!(
            !writer.write_line(&fs, "plain.txt"),
            "writing without a writer must fail"
        );
        // Finalizing such a writer still reports the temp path for cleanup.
        assert!(writer.finalize().is_some());
    }

    /// The UTF-8 BOM write itself can fail; the half-written temporary file
    /// must then be removed.
    #[test]
    fn test_switch_fails_when_the_bom_cannot_be_written() {
        use super::PackWriter;

        let dir = Path::new("root");
        let fs = MemFs::new();
        fs.create_dir_all(dir).unwrap();
        let mut writer = PackWriter::new(&fs, dir, false).unwrap();

        // Nothing was buffered yet, so flushing the ANSI file succeeds; the
        // new file then rejects the BOM write.
        fs.fail_write_after(0);
        assert!(
            !writer.write_line(&fs, "😀.txt"),
            "a failing BOM write must be reported"
        );
        // The ANSI temp file is still the current one and must be reusable.
        assert!(writer.finalize().is_some());
    }

    /// The ANSI temporary file cannot be re-read for recoding.
    #[test]
    fn test_switch_fails_when_the_ansi_file_cannot_be_read() {
        use super::PackWriter;

        let dir = Path::new("root");
        let fs = MemFs::new();
        fs.create_dir_all(dir).unwrap();
        let mut writer = PackWriter::new(&fs, dir, false).unwrap();
        assert!(writer.write_line(&fs, "ansi.txt"));

        fs.fail_open_read();
        assert!(
            !writer.write_line(&fs, "😀.txt"),
            "an unreadable ANSI file must be reported"
        );
    }
}
