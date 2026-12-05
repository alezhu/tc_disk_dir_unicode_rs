//! diskdir archive logic: open archive handle, text format parsing,
//! header population for Total Commander, and file extraction.
//!
//! Format (CRLF):
//!   [optional first line without TAB: source directory, e.g. "C:\"]
//!   name<TAB>size<TAB>year.month.day<TAB>hours:minutes.seconds
//! Directory names end with '\'.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::ptr::{self, addr_of_mut};

use crate::dos_time::{parse_dos_time, set_file_dos_time_by_path};
use crate::encoding::{ansi_to_string, copy_ansi, copy_wide, cstr, string_to_ansi, wide, wstr};
use crate::ffi::*;
use crate::{log_debug, log_err, log_warn};

/// Strip drive/UNC prefix from a Windows path, returning the relative part.
/// Handles:
///   - "C:\path" -> "\path"
///   - "C:path"  -> "path" (relative to current dir on C:)
///   - "\\server\share\path" -> "\path"
///   - "\\?\C:\path" -> "\path"
///   - "\\?\UNC\server\share\path" -> "\path"
fn strip_drive(path: &str) -> &str {
    let p = path;
    // Extended-length prefix: \\?\ or \\.\
    if let Some(rest) = p.strip_prefix(r"\\?\") {
        // \\?\C:\... or \\?\UNC\server\share\...
        if let Some(rest) = rest.strip_prefix("UNC\\") {
            return find_unc_root_end(rest);
        } else if let Some(rest) = strip_drive_letter_prefix(rest) {
            return rest;
        }
        return rest;
    }
    if let Some(rest) = p.strip_prefix(r"\\.\") {
        if let Some(rest) = rest.strip_prefix("UNC\\") {
            return find_unc_root_end(rest);
        } else if let Some(rest) = strip_drive_letter_prefix(rest) {
            return rest;
        }
        return rest;
    }
    // UNC path: \\server\share\...
    if let Some(rest) = p.strip_prefix(r"\\") {
        return find_unc_root_end(rest);
    }
    // Drive letter: C:\ or C:
    if let Some(rest) = strip_drive_letter_prefix(p) {
        return rest;
    }
    // No recognized prefix
    p
}

/// Strip "X:\" or "X:" prefix (X = A-Z, a-z).
fn strip_drive_letter_prefix(path: &str) -> Option<&str> {
    if path.len() >= 2 {
        let c = path.as_bytes()[0];
        if (c >= b'A' && c <= b'Z') || (c >= b'a' && c <= b'z') {
            if path.as_bytes()[1] == b':' {
                return Some(path[2..].strip_prefix('\\').unwrap_or(&path[2..]));
            }
        }
    }
    None
}

/// Find the end of UNC root "server\share\" -> return rest after it with leading backslash.
fn find_unc_root_end(path: &str) -> &str {
    let mut parts = path.split('\\');
    parts.next(); // server
    parts.next(); // share
    // Return the rest joined with backslash, prefixed with backslash if there's more
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        path
    } else {
        // We need to return a slice of the original string, not a new string
        // Find the position after "server\share\"
        let server_len = path.split('\\').next().map_or(0, |s| s.len());
        let share_len = path[server_len + 1..].split('\\').next().map_or(0, |s| s.len());
        let prefix_len = server_len + 1 + share_len + 1; // server + \ + share + \
        if prefix_len <= path.len() {
            &path[prefix_len..]
        } else {
            path
        }
    }
}

/// Unescape filename from diskdir format.
/// \t -> TAB (TAB is the field separator)
fn unescape_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some('t') = chars.peek() {
                chars.next();
                out.push('\t');
            } else {
                out.push('\\');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// A single parsed archive entry.
pub(crate) struct Entry {
    pub(crate) file_name: String,
    pub(crate) is_dir: bool,
    pub(crate) size: Option<u64>,
    pub(crate) dos_time: i32,
}

/// Open archive state; the address of this struct is the `Handle`.
pub(crate) struct Archive {
    name: String,
    reader: BufReader<File>,
    utf8: bool,
    src_dir: String,
    last_cur_dir: String,
    cur_file_name: String,
    cur_is_dir: bool,
    cur_unp_size: u64,
    cur_file_time: i32,
    change_vol: Option<ChangeVolProc>,
    change_vol_w: Option<ChangeVolProcW>,
    process_data: Option<ProcessDataProc>,
    process_data_w: Option<ProcessDataProcW>,
}

impl Archive {
    /// Archive name as passed by Total Commander.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn set_change_vol(&mut self, proc_: Option<ChangeVolProc>) {
        self.change_vol = proc_;
    }

    pub(crate) fn set_change_vol_w(&mut self, proc_: Option<ChangeVolProcW>) {
        self.change_vol_w = proc_;
    }

    pub(crate) fn set_process_data(&mut self, proc_: Option<ProcessDataProc>) {
        self.process_data = proc_;
    }

    pub(crate) fn set_process_data_w(&mut self, proc_: Option<ProcessDataProcW>) {
        self.process_data_w = proc_;
    }

    fn read_line(&mut self) -> Result<Option<String>, ()> {
        let mut buf = Vec::new();
        match self.reader.read_until(b'\n', &mut buf) {
            Ok(0) => Ok(None),
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
                    buf.pop();
                }
                Ok(Some(if self.utf8 {
                    String::from_utf8_lossy(&buf).into_owned()
                } else {
                    ansi_to_string(&buf)
                }))
            }
            Err(e) => {
                log_err!("read_line: IO error: {}", e);
                Err(())
            }
        }
    }

    fn next_line(&mut self) -> Result<String, i32> {
        loop {
            match self.read_line() {
                Ok(Some(l)) if l.is_empty() => continue,
                Ok(Some(l)) => return Ok(l),
                Ok(None) => return Err(E_END_ARCHIVE),
                Err(_) => {
                    log_err!("next_line: read error, returning E_EREAD");
                    return Err(E_EREAD);
                }
            }
        }
    }

    /// Common part of ReadHeader / ReadHeaderEx / ReadHeaderExW.
    pub(crate) fn next_entry(&mut self) -> Result<Entry, i32> {
        let mut line = self.next_line()?;

        if self.src_dir.is_empty() && !line.contains('\t') {
            log_debug!("next_entry: src_dir line: {}", line);
            self.src_dir = line;
            line = self.next_line()?;
        }

        let mut fields = line.split('\t');
        let name_escaped = fields.next().unwrap_or("");
        // Unescape TAB and backslash in filename
        let name = unescape_filename(name_escaped);
        let psize = fields.next();
        let pdate = fields.next();
        let ptime = fields.next();

        let is_dir = name.ends_with('\\');

        let full: String = if !name.contains('\\') {
            format!("{}{}", self.last_cur_dir, name)
        } else {
            if is_dir {
                self.last_cur_dir = name.to_owned();
            }
            name.to_owned()
        };

        // Strip drive/UNC prefix to get relative file_name
        let file_name = strip_drive(&full).to_owned();

        // Determine src_dir from the first entry's full path
        if self.src_dir.is_empty() {
            let stripped = strip_drive(&full);
            let prefix_len = full.len() - stripped.len();
            self.src_dir = full[..prefix_len].to_owned();
            log_debug!("next_entry: determined src_dir={}", self.src_dir);
        }

        let size = psize.and_then(|s| s.trim().parse::<u64>().ok());
        let dos_time = parse_dos_time(pdate, ptime);

        self.cur_file_name = file_name.clone();
        self.cur_is_dir = is_dir;
        self.cur_file_time = dos_time;
        self.cur_unp_size = size.unwrap_or(0);

        log_debug!("next_entry: file_name={}, is_dir={}, size={:?}, dos_time={}", file_name, is_dir, size, dos_time);
        Ok(Entry { file_name, is_dir, size, dos_time })
    }

    /// Ask TC for a new source file location (ANSI or Unicode callback).
    unsafe fn ask_volume(&self, path: &str) -> Option<String> {
        if let Some(cb) = self.change_vol_w {
            let mut buf = [0u16; 1024];
            copy_wide(buf.as_mut_ptr(), buf.len(), path);
            if cb(buf.as_mut_ptr(), PK_VOL_ASK) == 0 {
                return None;
            }
            Some(wstr(buf.as_ptr()))
        } else if let Some(cb) = self.change_vol {
            let mut buf = [0u8; 260];
            copy_ansi(buf.as_mut_ptr(), buf.len(), path);
            if cb(buf.as_mut_ptr(), PK_VOL_ASK) == 0 {
                return None;
            }
            Some(cstr(buf.as_ptr()))
        } else {
            None
        }
    }
}

/// Get `Archive` from the handle returned to Total Commander.
pub(crate) unsafe fn archive_from_handle<'a>(h: Handle) -> Option<&'a mut Archive> {
    if h == 0 || h == -1 {
        None
    } else {
        Some(&mut *(h as *mut Archive))
    }
}

/// Open archive and return handle (0 on error, code in `open_result`).
pub(crate) fn open(name: String, open_result: &mut i32) -> Handle {
    log_debug!("open: name={}", name);
    match File::open(&name) {
        Ok(f) => {
            let mut reader = BufReader::new(f);
            let mut utf8 = false;
            if let Ok(b) = reader.fill_buf() {
                if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
                    utf8 = true;
                    reader.consume(3);
                    log_debug!("open: UTF-8 BOM detected");
                }
            }
            // Peek first few lines to validate format before accepting.
            // Format: optional first line without TAB (src_dir), then lines with TAB-separated fields.
            let mut first_line = String::new();
            let mut second_line = String::new();
            let mut lines_read = 0;
            let mut buf = Vec::new();
            while lines_read < 2 {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) => break, // EOF
                    Ok(_) => {
                        while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
                            buf.pop();
                        }
                        if buf.is_empty() {
                            continue; // skip empty lines
                        }
                        let line = if utf8 {
                            String::from_utf8_lossy(&buf).into_owned()
                        } else {
                            ansi_to_string(&buf)
                        };
                        if lines_read == 0 {
                            first_line = line;
                        } else {
                            second_line = line;
                        }
                        lines_read += 1;
                    }
                    Err(e) => {
                        log_err!("open: read error during format validation: {}", e);
                        *open_result = E_EREAD;
                        return 0;
                    }
                }
            }
            // Validate: if first line has no TAB, it's optional src_dir, so second line must have TAB.
            // If first line has TAB, it's the first entry.
            // In either case, we need at least one line with TAB and >= 2 fields (name + size).
            let has_valid_entry = if first_line.contains('\t') {
                validate_entry_line(&first_line)
            } else if !second_line.is_empty() {
                validate_entry_line(&second_line)
            } else {
                false
            };
            if !has_valid_entry {
                log_warn!("open: invalid format, first_line={:?}, second_line={:?}", first_line, second_line);
                *open_result = E_UNKNOWN_FORMAT;
                return 0;
            }
            // Rewind reader to beginning (after BOM if present)
            // Since we consumed from the reader, we need to recreate it.
            // Simpler: just use the same reader (already positioned after the peeked lines).
            // But Archive::next_entry expects to read from the start. We'll let it re-read.
            // To avoid re-reading, we can just keep the reader as-is; next_entry will continue from here.
            // However, next_entry has logic to handle optional src_dir line. That logic expects to read from start.
            // Best: rewind by dropping and reopening, or just accept that we pre-read some lines.
            // For simplicity, we'll keep the reader at current position and adjust Archive to handle pre-read lines.
            // Actually, the simplest approach: don't pre-read, just validate the first entry line in next_entry.
            // But we already read lines... Let me rewind by creating a new reader.
            drop(reader);
            let f2 = match File::open(&name) {
                Ok(f) => f,
                Err(e) => {
                    log_err!("open: failed to reopen file after validation: {}", e);
                    *open_result = E_EOPEN;
                    return 0;
                }
            };
            let mut reader2 = BufReader::new(f2);
            if utf8 {
                let _ = reader2.fill_buf(); // consume BOM
                let _ = reader2.consume(3);
            }
            let ar = Box::new(Archive {
                name,
                reader: reader2,
                utf8,
                src_dir: String::new(),
                last_cur_dir: String::new(),
                cur_file_name: String::new(),
                cur_is_dir: false,
                cur_unp_size: 0,
                cur_file_time: -1,
                change_vol: None,
                change_vol_w: None,
                process_data: None,
                process_data_w: None,
            });
            let handle = Box::into_raw(ar) as Handle;
            log_debug!("open: success, handle={}", handle);
            handle
        }
        Err(e) => {
            log_err!("open: failed to open file: {}", e);
            *open_result = E_EOPEN;
            0
        }
    }
}

/// Validate that a line looks like a diskdir entry: name<TAB>size<TAB>date<TAB>time
fn validate_entry_line(line: &str) -> bool {
    let mut fields = line.split('\t');
    let name = fields.next().unwrap_or("");
    let size = fields.next().unwrap_or("");
    // At minimum: name and size must be present
    if name.is_empty() || size.is_empty() {
        return false;
    }
    // Size should be a number (or empty for dirs)
    if !size.trim().is_empty() && size.trim().parse::<u64>().is_err() {
        return false;
    }
    // Date and time are optional in archive format, but if present should be parseable
    // (parse_dos_time handles None gracefully)
    true
}

/// Release handle: free archive state.
pub(crate) unsafe fn close(h: Handle) {
    if h != 0 && h != -1 {
        log_debug!("close: handle={}", h);
        drop(Box::from_raw(h as *mut Archive));
    }
}

// ------------------------------------------------- header filling

fn size_parts(size: Option<u64>) -> (i32, i32) {
    match size {
        Some(s) => (s as u32 as i32, (s >> 32) as u32 as i32),
        None => (-1, -1),
    }
}

pub(crate) unsafe fn fill_header(data: *mut HeaderData, arc_name: &str, e: &Entry) {
    ptr::write_bytes(data, 0, 1);
    copy_ansi(addr_of_mut!((*data).arc_name) as *mut u8, 260, arc_name);
    copy_ansi(addr_of_mut!((*data).file_name) as *mut u8, 260, &e.file_name);
    if e.is_dir {
        (*data).file_attr = FILE_ATTRIBUTE_DIRECTORY;
    }
    let sz = e.size.map(|s| s.min(i32::MAX as u64) as i32).unwrap_or(-1);
    (*data).unp_size = sz;
    (*data).pack_size = sz;
    (*data).file_time = e.dos_time;
}

pub(crate) unsafe fn fill_header_ex(data: *mut HeaderDataEx, arc_name: &str, e: &Entry) {
    // Don't touch reserved (and comment fields): their size in TC header doesn't depend on us.
    let head = std::mem::offset_of!(HeaderDataEx, reserved);
    ptr::write_bytes(data as *mut u8, 0, head);
    copy_ansi(addr_of_mut!((*data).arc_name) as *mut u8, 1024, arc_name);
    copy_ansi(addr_of_mut!((*data).file_name) as *mut u8, 1024, &e.file_name);
    if e.is_dir {
        (*data).file_attr = FILE_ATTRIBUTE_DIRECTORY;
    }
    let (lo, hi) = size_parts(e.size);
    (*data).unp_size = lo;
    (*data).unp_size_high = hi;
    (*data).pack_size = lo;
    (*data).pack_size_high = hi;
    (*data).file_time = e.dos_time;
}

pub(crate) unsafe fn fill_header_ex_w(data: *mut HeaderDataExW, arc_name: &str, e: &Entry) {
    // Don't touch Reserved: its size in TC header doesn't depend on us.
    let head = std::mem::offset_of!(HeaderDataExW, reserved);
    ptr::write_bytes(data as *mut u8, 0, head);
    copy_wide(addr_of_mut!((*data).arc_name) as *mut u16, 1024, arc_name);
    copy_wide(addr_of_mut!((*data).file_name) as *mut u16, 1024, &e.file_name);
    if e.is_dir {
        (*data).file_attr = FILE_ATTRIBUTE_DIRECTORY;
    }
    let (lo, hi) = size_parts(e.size);
    (*data).unp_size = lo;
    (*data).unp_size_high = hi;
    (*data).pack_size = lo;
    (*data).pack_size_high = hi;
    (*data).file_time = e.dos_time;
}

// ------------------------------------------------------------- extraction

fn create_valid_outfile(path: &str) -> io::Result<File> {
    match File::create(path) {
        Ok(f) => Ok(f),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = Path::new(path).parent() {
                fs::create_dir_all(parent)?;
            }
            File::create(path)
        }
        Err(e) => Err(e),
    }
}

/// ProcessFile / ProcessFileW: extract or test current entry.
pub(crate) unsafe fn process_file(
    ar: &mut Archive,
    operation: i32,
    dest_path: Option<String>,
    dest_name: Option<String>,
) -> i32 {
    log_debug!("process_file: operation={}, cur_file_name={}, cur_is_dir={}, cur_unp_size={}", operation, ar.cur_file_name, ar.cur_is_dir, ar.cur_unp_size);
    if operation != PK_EXTRACT && operation != PK_TEST {
        log_debug!("process_file: operation is PK_SKIP, returning 0");
        return 0; // PK_SKIP
    }

    // Target path
    let mut trg = String::new();
    if let Some(dp) = dest_path {
        trg = dp;
        if !trg.is_empty() && !trg.ends_with('\\') {
            trg.push('\\');
        }
    }
    if operation == PK_EXTRACT {
        match dest_name {
            Some(n) => trg.push_str(&n),
            // as in original: full relative path is appended
            None => trg.push_str(&ar.cur_file_name),
        }
    }
    log_debug!("process_file: target path={}", trg);

    // Directories: just create
    if ar.cur_is_dir {
        if operation == PK_EXTRACT {
            if let Err(e) = fs::create_dir_all(&trg) {
                log_err!("process_file: failed to create directory {}: {}", trg, e);
                return E_ECREATE;
            }
        }
        return 0;
    }

    // Source file (ask user for new path on failure)
    let mut src_path = format!("{}{}", ar.src_dir, ar.cur_file_name);
    log_debug!("process_file: source path={}", src_path);
    const MAX_VOLUME_RETRIES: u32 = 3;
    let mut retries = 0;
    let mut src = loop {
        match File::open(&src_path) {
            Ok(f) => break f,
            Err(e) => {
                log_warn!("process_file: failed to open source {}: {}", src_path, e);
                if retries >= MAX_VOLUME_RETRIES {
                    log_err!("process_file: max volume retries reached");
                    return E_EOPEN;
                }
                retries += 1;
                match ar.ask_volume(&src_path) {
                    None => {
                        log_err!("process_file: user cancelled volume change");
                        return E_EOPEN;
                    }
                    Some(new_path) => {
                        log_debug!("process_file: new source path from user: {}", new_path);
                        src_path = new_path;
                        if let Some(parent) = Path::new(&src_path).parent() {
                            ar.src_dir = parent.to_string_lossy().into_owned();
                            if !ar.src_dir.is_empty() && !ar.src_dir.ends_with('\\') {
                                ar.src_dir.push('\\');
                            }
                        }
                    }
                }
            }
        }
    };

    // Use temp file: write to *.tmp, rename on success, delete on error/cancel.
    let mut tmp_path = trg.clone();
    tmp_path.push_str(".tmp");
    log_debug!("process_file: temp path={}", tmp_path);

    let mut out = if operation == PK_EXTRACT {
        match create_valid_outfile(&tmp_path) {
            Ok(f) => Some(f),
            Err(e) => {
                log_err!("process_file: failed to create temp file {}: {}", tmp_path, e);
                return E_ECREATE;
            }
        }
    } else {
        None
    };

    // filename for progress callback
    let mut name_a = string_to_ansi(&ar.cur_file_name);
    name_a.push(0);
    let mut name_w = wide(&ar.cur_file_name);
    let show_progress =
        ar.cur_unp_size > 0 && (ar.process_data_w.is_some() || ar.process_data.is_some());

    let mut buf = vec![0u8; 32768];
    let mut result = 0i32;
    let mut total_read = 0u64;
    loop {
        let n = match src.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                log_err!("process_file: read error: {}", e);
                result = E_EREAD;
                break;
            }
        };
        if n == 0 {
            break;
        }
        total_read += n as u64;
        if let Some(o) = out.as_mut() {
            if let Err(e) = o.write_all(&buf[..n]) {
                log_err!("process_file: write error: {}", e);
                result = E_EWRITE;
                break;
            }
        }
        if show_progress {
            let go = if let Some(cb) = ar.process_data_w {
                cb(name_w.as_mut_ptr(), n as i32)
            } else {
                (ar.process_data.unwrap())(name_a.as_mut_ptr(), n as i32)
            };
            if go == 0 {
                log_debug!("process_file: user cancelled via progress callback");
                result = 0; // cancelled by user (like UnRAR.DLL — no error)
                break;
            }
        }
    }
    log_debug!("process_file: total bytes read={}", total_read);

    // Drop out before filesystem ops (file gets closed)
    drop(out);

    if result == 0 && operation == PK_EXTRACT {
        // Set time on temp file
        let _ = set_file_dos_time_by_path(&tmp_path, ar.cur_file_time);
        // Atomic replace (on Windows rename is atomic for same-volume replacement)
        if let Err(e) = fs::rename(&tmp_path, &trg) {
            log_err!("process_file: failed to rename temp file to target: {}", e);
            result = E_EWRITE;
        }
    }

    // On any error or cancel, delete temp file
    if result != 0 || operation != PK_EXTRACT {
        if let Err(e) = fs::remove_file(&tmp_path) {
            log_warn!("process_file: failed to delete temp file {}: {}", tmp_path, e);
        }
    }

    log_debug!("process_file: result={}", result);
    result
}
