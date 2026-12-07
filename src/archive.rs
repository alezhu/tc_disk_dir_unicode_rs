//! diskdir archive logic: open archive handle, text format parsing,
//! header population for Total Commander, and file extraction.
//!
//! Format (CRLF):
//!   [optional first line without TAB: source directory, e.g. "C:\"]
//!   name<TAB>size<TAB>year.month.day<TAB>hours:minutes.seconds
//! Directory names end with '\'.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::ptr::{self, addr_of_mut};

use crate::constants::{CHUNK_SIZE, FILE_ATTRIBUTE_DIRECTORY, UTF8_BOM};
use crate::dos_time::parse_dos_time;
use crate::encoding::{ansi_to_string, copy_ansi, copy_wide, cstr, string_to_ansi, wide, wstr};
#[cfg(test)]
use crate::fs::MemFs;
use crate::fs::{Fs, FsWriter, RealFs};
use crate::wcxhead::{MAX_PATH_ANSI, MAX_PATH_WIDE, *};
use crate::{log_debug, log_err, log_warn};
use std::fs::File;
use std::io::BufReader;

/// Enum replacing `Box<dyn BufRead + Send>` to avoid dynamic dispatch overhead.
/// In release builds only the `Real` variant is used; `Mem` is for tests.
#[cfg(not(test))]
enum CatalogReader {
    Real(BufReader<File>),
}

#[cfg(test)]
#[allow(dead_code)]
enum CatalogReader {
    Real(BufReader<File>),
    Mem(<MemFs as Fs>::Reader),
}

impl Read for CatalogReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            CatalogReader::Real(r) => r.read(buf),
            #[cfg(test)]
            CatalogReader::Mem(r) => r.read(buf),
        }
    }
}

impl BufRead for CatalogReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        match self {
            CatalogReader::Real(r) => r.fill_buf(),
            #[cfg(test)]
            CatalogReader::Mem(r) => r.fill_buf(),
        }
    }

    fn consume(&mut self, amt: usize) {
        match self {
            CatalogReader::Real(r) => r.consume(amt),
            #[cfg(test)]
            CatalogReader::Mem(r) => r.consume(amt),
        }
    }
}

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
/// Returns the rest of the path including any leading backslash.
/// Examples:
///   "C:\path" -> "\path"
///   "C:path"  -> "path"
fn strip_drive_letter_prefix(path: &str) -> Option<&str> {
    if path.len() >= 2 {
        let c = path.as_bytes()[0];
        if c.is_ascii_alphabetic() && path.as_bytes()[1] == b':' {
            return Some(&path[2..]);
        }
    }
    None
}

/// Find the end of UNC root "server\share\" -> return rest after it with leading backslash.
/// Examples:
///   "server\share\path" -> "\path"
///   "server\share\" -> "\"
///   "server\share" -> ""
fn find_unc_root_end(path: &str) -> &str {
    let mut parts = path.split('\\');
    let server = parts.next(); // server
    let share = parts.next(); // share

    // If we don't have both server and share, return empty (malformed UNC)
    let (Some(server), Some(share)) = (server, share) else {
        return "";
    };

    let prefix_len = server.len() + 1 + share.len(); // server + \ + share

    // A backslash after the share means the path continues: return everything
    // from that backslash onward. "server\share" alone has no relative part.
    if prefix_len < path.len() && path.as_bytes()[prefix_len] == b'\\' {
        &path[prefix_len..]
    } else {
        ""
    }
}

/// Unescape filename from diskdir format.
/// TAB is the field separator and CR/LF end a line, so a name containing them
/// is stored as:
///   |t -> TAB
///   |n -> LF
///   |r -> CR
/// A vertical bar cannot occur in a Windows file name, so it is a safe escape
/// introducer. Everything else is literal, including backslashes: this lets
/// UNC (`\\server\share`) and extended (`\\?\`, `\\.\`) paths pass through
/// unchanged. A bar followed by any other character is kept as is.
pub(crate) fn unescape_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars();
    while let Some(ch) = chars.next() {
        if ch == '|' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('|');
                    out.push(other);
                }
                None => out.push('|'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// A single parsed archive entry.
#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) file_name: String,
    pub(crate) is_dir: bool,
    pub(crate) size: Option<u64>,
    pub(crate) dos_time: i32,
}

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Opaque handle registry key.
type HandleKey = usize;

/// Global handle registry: maps handle keys to Archive instances.
/// Uses Arc<Mutex<Archive>> so that with_archive can clone the Arc under the
/// global lock, release it, and then work with the per-archive mutex. This
/// keeps archives independent of each other instead of serializing every call.
static HANDLE_REGISTRY: OnceLock<Mutex<HashMap<HandleKey, Arc<Mutex<Archive>>>>> = OnceLock::new();

/// Next handle key counter.
static NEXT_HANDLE_KEY: OnceLock<std::sync::atomic::AtomicUsize> = OnceLock::new();

/// Get or initialize the handle registry.
fn registry() -> &'static Mutex<HashMap<HandleKey, Arc<Mutex<Archive>>>> {
    HANDLE_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Lock the global registry, ignoring poisoning.
/// A panic while a handle was inserted or removed must not make every later
/// lookup fail: the map itself is not corrupted by such a panic.
fn lock_registry() -> std::sync::MutexGuard<'static, HashMap<HandleKey, Arc<Mutex<Archive>>>> {
    registry().lock().unwrap_or_else(|e| e.into_inner())
}

/// Get or initialize the next handle key counter.
fn next_handle_key() -> &'static std::sync::atomic::AtomicUsize {
    NEXT_HANDLE_KEY.get_or_init(|| std::sync::atomic::AtomicUsize::new(1))
}

/// Open archive state; stored in the handle registry.
pub(crate) struct Archive {
    name: String,
    reader: CatalogReader,
    utf8: bool,
    src_dir: String,
    /// Whether the optional leading source-directory line has been handled.
    source_line_seen: bool,
    last_cur_dir: String,
    cur: Entry,
    change_vol: Option<ChangeVolProc>,
    change_vol_w: Option<ChangeVolProcW>,
    process_data: Option<ProcessDataProc>,
    process_data_w: Option<ProcessDataProcW>,
    /// Lines already read during format validation, parsed before the reader.
    pending_lines: Vec<Vec<u8>>,
    /// Index of the next pending line.
    pending_pos: usize,
    /// Reusable buffer for reading a single line.
    line_buf: Vec<u8>,
}

/// Maximum bytes in a single archive line (excluding CR/LF). Prevents
/// unbounded memory growth when parsing a malformed file without newlines.
const MAX_LINE_BYTES: usize = 256 * 1024;

/// Read one line (CR/LF stripped) into `buf` with a hard size limit.
///
/// Returns `Ok(false)` at EOF and `Ok(true)` when a line was read.
/// Returns `Err(InvalidData)` when the line exceeds `MAX_LINE_BYTES`; the rest
/// of the oversized line is discarded so parsing can resync at the next line.
fn read_capped_line<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>) -> io::Result<bool> {
    buf.clear();
    // +2 leaves room for a trailing CR/LF on a maximal-size line.
    let limit = MAX_LINE_BYTES + 2;
    let n = reader.by_ref().take(limit as u64).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(false);
    }
    let has_newline = buf.last() == Some(&b'\n');
    if !has_newline && n >= limit {
        // Hit the cap before a newline: drop the remainder of this line.
        skip_line_remainder(reader)?;
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive line exceeds maximum length",
        ));
    }
    while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
        buf.pop();
    }
    if buf.len() > MAX_LINE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive line exceeds maximum length",
        ));
    }
    Ok(true)
}

/// Decode a raw line using the archive encoding.
fn decode_line(buf: &[u8], utf8: bool) -> String {
    if utf8 {
        String::from_utf8_lossy(buf).into_owned()
    } else {
        ansi_to_string(buf)
    }
}

/// Discard bytes up to and including the next `\n` (or EOF).
fn skip_line_remainder<R: BufRead>(reader: &mut R) -> io::Result<()> {
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = available.len();
        reader.consume(len);
    }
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
        let utf8 = self.utf8;
        if let Some(buf) = self.pending_lines.get(self.pending_pos) {
            let line = decode_line(buf, utf8);
            self.pending_pos += 1;
            return Ok(Some(line));
        }
        match read_capped_line(&mut self.reader, &mut self.line_buf) {
            Ok(false) => Ok(None),
            Ok(true) => Ok(Some(decode_line(&self.line_buf, utf8))),
            Err(e) => {
                log_err!("read_line: {}", e);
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
        loop {
            let line = self.next_line()?;

            if !self.source_line_seen {
                self.source_line_seen = true;
                if !line.contains('\t') {
                    log_debug!("next_entry: src_dir line: {}", line);
                    self.src_dir = line;
                    continue;
                }
            }

            // Skip lines without TAB separator (comments, annotations, EOF markers like 0x1A, etc.)
            // The catalog is a plain text file that users may edit manually.
            if !line.contains('\t') {
                log_warn!(
                    "next_entry: skipping line without field separator: {:?}",
                    line
                );
                continue;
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

            // Determine src_dir from the first entry's full path.
            // The drive/UNC root is taken together with the separator that
            // follows it ("C:\", "\\server\share\"), because entry names keep
            // that separator: "C:" + "a\b.txt" would be relative to the current
            // directory of the drive, and "\\server\share" + "dir\f.txt" would
            // lose the separator entirely.
            if self.src_dir.is_empty() {
                let stripped = strip_drive(&full);
                let mut prefix_len = full.len() - stripped.len();
                if stripped.starts_with(['\\', '/']) {
                    prefix_len += 1;
                }
                self.src_dir = full[..prefix_len].to_owned();
                log_debug!("next_entry: determined src_dir={}", self.src_dir);
            }

            let size = psize.and_then(|s| s.trim().parse::<u64>().ok());
            let dos_time = parse_dos_time(pdate, ptime);

            self.cur = Entry {
                file_name: file_name.clone(),
                is_dir,
                size,
                dos_time,
            };

            log_debug!(
                "next_entry: file_name={}, is_dir={}, size={:?}, dos_time={}",
                file_name,
                is_dir,
                size,
                dos_time
            );
            return Ok(self.cur.clone());
        }
    }

    /// Ask TC for a new source file location (ANSI or Unicode callback).
    unsafe fn ask_volume(&self, path: &str) -> Option<String> {
        if let Some(cb) = self.change_vol_w {
            let mut buf = [0u16; MAX_PATH_WIDE];
            copy_wide(buf.as_mut_ptr(), buf.len(), path);
            if cb(buf.as_mut_ptr(), PK_VOL_ASK) == 0 {
                return None;
            }
            Some(wstr(buf.as_ptr()))
        } else if let Some(cb) = self.change_vol {
            let mut buf = [0u8; MAX_PATH_ANSI];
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

/// Execute a closure with the Archive for the given handle, if valid.
/// This avoids returning a lock guard directly, using a closure instead.
/// The global registry lock is only held to look up and clone the Arc.
/// The per-archive mutex is then used for the actual operation, so different
/// archives can be accessed concurrently. It does not make re-entry safe:
/// `std::sync::Mutex` is not reentrant, so calling `with_archive` again for the
/// same handle on the same thread (for example from a TC callback such as
/// `ChangeVolProc`, which runs while the guard is already held) blocks forever.
///
/// Poisoning is ignored on purpose: `ffi_catch!` turns a panic in `f` into an
/// error code, and without the recovery every later call for that handle would
/// fail with `E_BAD_ARCHIVE`.
pub(crate) fn with_archive<F, R>(h: Handle, f: F) -> Option<R>
where
    F: FnOnce(&mut Archive) -> R,
{
    if h <= 0 {
        return None;
    }
    let key = h as HandleKey;
    // Take a clone of the Arc under the global lock, then release it.
    let arc = {
        let guard = lock_registry();
        guard.get(&key)?.clone()
    };
    // Now work with the per-archive mutex.
    let mut guard = arc.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut guard))
}

// Internal function that works with a CatalogReader directly.
fn open_with_reader(reader: CatalogReader, name: String, open_result: &mut i32) -> Handle {
    log_debug!("open: name={}", name);
    let mut reader = reader;
    let mut utf8 = false;
    let mut pending_lines = Vec::new();
    {
        if let Ok(b) = reader.fill_buf() {
            if b.starts_with(&UTF8_BOM) {
                utf8 = true;
                reader.consume(UTF8_BOM.len());
                log_debug!("open: UTF-8 BOM detected");
            }
        }
        let mut first_line = String::new();
        let mut second_line = String::new();
        let mut lines_read = 0;
        let mut buf = Vec::new();
        while lines_read < 2 {
            match read_capped_line(&mut reader, &mut buf) {
                Ok(false) => break, // EOF
                Ok(true) => {
                    if buf.is_empty() {
                        continue; // skip empty lines
                    }
                    let line = decode_line(&buf, utf8);
                    if lines_read == 0 {
                        first_line = line;
                    } else {
                        second_line = line;
                    }
                    lines_read += 1;
                    pending_lines.push(buf.clone());
                }
                Err(e) => {
                    log_err!("open: read error during format validation: {}", e);
                    *open_result = if e.kind() == io::ErrorKind::InvalidData {
                        E_UNKNOWN_FORMAT
                    } else {
                        E_EREAD
                    };
                    return 0;
                }
            }
        }
        // Validate: if first line has no TAB, it's optional src_dir, so second line must have TAB.
        // If first line has TAB, it's the first entry.
        // In either case, we need at least one line with the name<TAB>size separator.
        let has_valid_entry = if first_line.contains('\t') {
            validate_entry_line(&first_line)
        } else if !second_line.is_empty() {
            validate_entry_line(&second_line)
        } else {
            false
        };
        if !has_valid_entry {
            log_warn!(
                "open: invalid format, first_line={:?}, second_line={:?}",
                first_line,
                second_line
            );
            *open_result = E_UNKNOWN_FORMAT;
            return 0;
        }
    }

    let ar = Archive {
        name,
        reader,
        utf8,
        src_dir: String::new(),
        source_line_seen: false,
        last_cur_dir: String::new(),
        cur: Entry {
            file_name: String::new(),
            is_dir: false,
            size: None,
            dos_time: -1,
        },
        change_vol: None,
        change_vol_w: None,
        process_data: None,
        process_data_w: None,
        pending_lines,
        pending_pos: 0,
        line_buf: Vec::new(),
    };
    // Generate a new handle key and store in registry
    let key = next_handle_key().fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let handle = key as Handle;
    lock_registry().insert(key, Arc::new(Mutex::new(ar)));
    log_debug!("open: success, handle={}", handle);
    handle
}

/// Open archive using the real filesystem (production entry point).
pub(crate) fn open_real(name: String, open_result: &mut i32) -> Handle {
    // RealFs opens absolute paths in the extended-length form, so a catalog
    // stored deeper than MAX_PATH can still be opened.
    let reader = match RealFs.open_read(Path::new(&name)) {
        Ok(f) => CatalogReader::Real(f),
        Err(e) => {
            log_err!("open: failed to open file: {}", e);
            *open_result = E_EOPEN;
            return 0;
        }
    };
    open_with_reader(reader, name, open_result)
}

/// Open archive using the in-memory filesystem (test entry point).
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn open_mem(fs: &MemFs, name: String, open_result: &mut i32) -> Handle {
    let reader = match fs.open_read(Path::new(&name)) {
        Ok(r) => CatalogReader::Mem(r),
        Err(e) => {
            log_err!("open: failed to open file: {}", e);
            *open_result = E_EOPEN;
            return 0;
        }
    };
    open_with_reader(reader, name, open_result)
}

/// Validate that a line looks like a diskdir entry: name<TAB>size<TAB>date<TAB>time
/// The line must contain the TAB separator: a plain text line is not an entry.
/// Size may be empty (for directories) or invalid (will be treated as None by parser).
fn validate_entry_line(line: &str) -> bool {
    let mut fields = line.split('\t');
    let name = fields.next().unwrap_or("");
    // A missing size field means the line has no TAB at all, so it is not an entry.
    if fields.next().is_none() {
        return false;
    }
    // Size may be empty or non-numeric; the parser treats those as unknown.
    !name.is_empty()
}

/// Release handle: free archive state.
pub(crate) fn close(h: Handle) {
    if h <= 0 {
        return;
    }
    let key = h as HandleKey;
    if lock_registry().remove(&key).is_some() {
        log_debug!("close: handle={}", h);
    } else {
        log_warn!("close: invalid or already closed handle={}", h);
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
    ptr::write_bytes(data as *mut u8, 0, std::mem::size_of::<HeaderData>());
    copy_ansi(
        addr_of_mut!((*data).arc_name) as *mut u8,
        MAX_PATH_ANSI,
        arc_name,
    );
    copy_ansi(
        addr_of_mut!((*data).file_name) as *mut u8,
        MAX_PATH_ANSI,
        &e.file_name,
    );
    if e.is_dir {
        (*data).file_attr = FILE_ATTRIBUTE_DIRECTORY;
    }
    let sz = e.size.map(|s| s.min(i32::MAX as u64) as i32).unwrap_or(-1);
    (*data).unp_size = sz;
    (*data).pack_size = sz;
    (*data).file_time = e.dos_time;
}

pub(crate) unsafe fn fill_header_ex(data: *mut HeaderDataEx, arc_name: &str, e: &Entry) {
    // Preserve fields owned by Total Commander.
    let cmt_buf = (*data).cmt_buf;
    let cmt_buf_size = (*data).cmt_buf_size;
    let cmt_size = (*data).cmt_size;
    let cmt_state = (*data).cmt_state;
    let reserved = (*data).reserved;
    ptr::write_bytes(data as *mut u8, 0, std::mem::size_of::<HeaderDataEx>());
    (*data).cmt_buf = cmt_buf;
    (*data).cmt_buf_size = cmt_buf_size;
    (*data).cmt_size = cmt_size;
    (*data).cmt_state = cmt_state;
    (*data).reserved = reserved;
    copy_ansi(
        addr_of_mut!((*data).arc_name) as *mut u8,
        MAX_PATH_WIDE,
        arc_name,
    );
    copy_ansi(
        addr_of_mut!((*data).file_name) as *mut u8,
        MAX_PATH_WIDE,
        &e.file_name,
    );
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
    // Preserve fields owned by Total Commander.
    let cmt_buf = (*data).cmt_buf;
    let cmt_buf_size = (*data).cmt_buf_size;
    let cmt_size = (*data).cmt_size;
    let cmt_state = (*data).cmt_state;
    let reserved = (*data).reserved;
    ptr::write_bytes(data as *mut u8, 0, std::mem::size_of::<HeaderDataExW>());
    (*data).cmt_buf = cmt_buf;
    (*data).cmt_buf_size = cmt_buf_size;
    (*data).cmt_size = cmt_size;
    (*data).cmt_state = cmt_state;
    (*data).reserved = reserved;
    copy_wide(
        addr_of_mut!((*data).arc_name) as *mut u16,
        MAX_PATH_WIDE,
        arc_name,
    );
    copy_wide(
        addr_of_mut!((*data).file_name) as *mut u16,
        MAX_PATH_WIDE,
        &e.file_name,
    );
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

/// Derive the new base directory from a successfully opened source path by
/// stripping the entry's full relative path from it.
///
/// The catalogue stores only the base directory; every entry path is built as
/// `src_dir + relative_path`. When the user relocates the tree and supplies
/// the full path of one entry, the new base is the opened path without that
/// entry's relative part, e.g. `E:\Photos\trip\1.jpg` minus `trip\1.jpg`
/// gives `E:\Photos\`.
///
/// Returns `None` when the opened path does not end with the relative path at a
/// directory boundary, so an unrelated path never replaces the base.
fn strip_entry_rel_path(opened: &str, rel_path: &str) -> Option<String> {
    let rel = rel_path.trim_start_matches(['\\', '/']);
    if rel.is_empty() {
        return None;
    }
    let split = opened.len().checked_sub(rel.len())?;
    if !opened.is_char_boundary(split) {
        return None;
    }
    let (base, tail) = opened.split_at(split);
    if tail.to_lowercase() != rel.to_lowercase() {
        return None;
    }
    // Keep the base meaningful: the relative path must start at a directory
    // boundary ("E:\PhotosX" is not a base for "1.jpg" in "E:\PhotosX1.jpg").
    if base.is_empty() || !base.ends_with(['\\', '/']) {
        return None;
    }
    let mut base = base.to_owned();
    // src_dir is concatenated with the relative path, so it must end with a
    // backslash.
    if !base.ends_with('\\') {
        base.push('\\');
    }
    Some(base)
}

/// Progress callback chosen for the current entry.
#[derive(Clone, Copy)]
enum ProgressCallback {
    /// Unicode callback (preferred).
    Wide(ProcessDataProcW),
    /// ANSI fallback.
    Ansi(ProcessDataProc),
}

/// ProcessFile / ProcessFileW: extract or test current entry.
pub(crate) unsafe fn process_file<F: Fs>(
    fs: &F,
    ar: &mut Archive,
    operation: i32,
    dest_path: Option<String>,
    dest_name: Option<String>,
) -> i32 {
    log_debug!(
        "process_file: operation={}, cur_file_name={}, cur_is_dir={}, cur_unp_size={:?}",
        operation,
        ar.cur.file_name,
        ar.cur.is_dir,
        ar.cur.size
    );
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
            // as in original: full relative path is appended.
            // Trim a leading separator so a name like "\dir\file" appended to a
            // target dir ending with '\' does not produce a doubled '\\'.
            None => trg.push_str(ar.cur.file_name.trim_start_matches(['\\', '/'])),
        }
    }
    log_debug!("process_file: target path={}", trg);

    // Directories: just create
    if ar.cur.is_dir {
        if operation == PK_EXTRACT {
            if let Err(e) = fs.create_dir_all(Path::new(&trg)) {
                log_err!("process_file: failed to create directory {}: {}", trg, e);
                return E_ECREATE;
            }
        }
        return 0;
    }

    // Source file (ask user for new path on failure).
    // Trim a leading separator from the entry name: src_dir already ends with
    // '\', so a name like "\dir\file" would otherwise yield "C:\\dir\\file"
    // (Windows normalizes it, but the doubled '\\' leaks into logs).
    let mut src_path = format!(
        "{}{}",
        ar.src_dir,
        ar.cur.file_name.trim_start_matches(['\\', '/'])
    );
    log_debug!("process_file: source path={}", src_path);
    const MAX_VOLUME_RETRIES: u32 = 3;
    let mut retries = 0;
    let mut asked_path = false;
    let mut src = loop {
        match fs.open_read(Path::new(&src_path)) {
            Ok(f) => {
                // The user supplied a new location: remember it for the
                // following entries. Strip the entry's full relative path from
                // the opened path instead of taking its parent, otherwise the
                // rest of the relative path would be duplicated for the next
                // file (e.g. base "E:\Photos\trip\" + "trip\2.jpg").
                if asked_path {
                    match strip_entry_rel_path(&src_path, &ar.cur.file_name) {
                        Some(base) => {
                            log_debug!("process_file: new src_dir={}", base);
                            ar.src_dir = base;
                        }
                        None => log_debug!(
                            "process_file: opened path {} does not end with relative path {}, keeping src_dir={}",
                            src_path, ar.cur.file_name, ar.src_dir
                        ),
                    }
                }
                break f;
            }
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
                        asked_path = true;
                    }
                }
            }
        }
    };

    // Use temp file: write to unique *.tmp in same directory, rename on success, delete on error/cancel.
    // The temporary file must live next to the final target for a same-volume
    // atomic rename. A file entry may arrive before any directory record for
    // its parent (or the catalog may omit it entirely), so create the parent
    // first instead of failing on a missing destination directory.
    let (tmp_path, mut out) = if operation == PK_EXTRACT {
        let target_dir = Path::new(&trg).parent().unwrap_or(Path::new("."));
        if let Err(e) = fs.create_dir_all(target_dir) {
            log_err!(
                "process_file: failed to create directory {:?}: {}",
                target_dir,
                e
            );
            return E_ECREATE;
        }
        match fs.create_temp(target_dir, "uc") {
            Ok((path, file)) => (path, Some(file)),
            Err(e) => {
                log_err!(
                    "process_file: failed to create temporary file in {:?}: {}",
                    target_dir,
                    e
                );
                return E_ECREATE;
            }
        }
    } else {
        (PathBuf::new(), None)
    };
    log_debug!("process_file: temp path={}", tmp_path.display());

    // filename for progress callback
    let mut name_a = string_to_ansi(&ar.cur.file_name);
    name_a.push(0);
    let mut name_w = wide(&ar.cur.file_name);
    // The progress callback is only registered for entries with a known size;
    // a Unicode callback takes precedence over an ANSI one.
    let progress_cb = if ar.cur.size.unwrap_or(0) == 0 {
        None
    } else if let Some(cb) = ar.process_data_w {
        Some(ProgressCallback::Wide(cb))
    } else {
        ar.process_data.map(ProgressCallback::Ansi)
    };

    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut result = 0i32;
    let mut total_read = 0u64;
    let mut cancelled = false;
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
        if let Some(cb) = progress_cb {
            // WCX tProcessDataProc: Size is the number of bytes processed
            // since the previous call, so pass this chunk's size (`n`), not
            // the running `total_read`.
            let go = match cb {
                ProgressCallback::Wide(cb) => cb(name_w.as_mut_ptr(), n as i32),
                ProgressCallback::Ansi(cb) => cb(name_a.as_mut_ptr(), n as i32),
            };
            if go == 0 {
                log_debug!("process_file: user cancelled via progress callback");
                cancelled = true;
                result = E_EABORTED;
                break;
            }
        }
    }
    log_debug!("process_file: total bytes read={}", total_read);

    // The size in the catalog is what the source had when the catalog was
    // created. The source may have been edited since, so a mismatch must not
    // fail the extraction (the original diskdir never checked it either):
    // copy what is actually there and record the difference in the log.
    if result == 0 && !cancelled {
        if let Some(expected) = ar.cur.size {
            if total_read != expected {
                log_warn!(
                    "process_file: size mismatch: expected {} bytes, got {} bytes, copying the source as is",
                    expected,
                    total_read
                );
            }
        }
    }

    if result == 0 && !cancelled {
        // Set time on temp file while handle is still open (avoids extra
        // CreateFile). PK_TEST has no temporary file, so there is nothing to
        // timestamp.
        if let Some(f) = out.as_mut() {
            if let Err(e) = f.set_dos_time(ar.cur.dos_time) {
                log_warn!(
                    "process_file: failed to set file time on {}: {}",
                    tmp_path.display(),
                    e
                );
            }
        }
    }

    // Drop out before filesystem ops (file gets closed)
    drop(out);

    if result == 0 && !cancelled && operation == PK_EXTRACT {
        // Atomic replace (on Windows rename is atomic for same-volume replacement)
        if let Err(e) = fs.rename(&tmp_path, Path::new(&trg)) {
            log_err!("process_file: failed to rename temp file to target: {}", e);
            result = E_EWRITE;
        }
    }

    // On error or cancel during extraction, delete temp file.
    // For PK_TEST no temp file is created, so skip cleanup.
    if operation == PK_EXTRACT && (result != 0 || cancelled) {
        if let Err(e) = fs.remove_file(&tmp_path) {
            log_warn!(
                "process_file: failed to delete temp file {}: {}",
                tmp_path.display(),
                e
            );
        }
    }

    log_debug!("process_file: result={}", result);
    result
}

#[cfg(test)]
mod tests {
    use super::{
        close, fill_header_ex, find_unc_root_end, open_mem, open_real, process_file,
        read_capped_line, strip_drive, strip_drive_letter_prefix, strip_entry_rel_path,
        unescape_filename, with_archive, Entry, MAX_LINE_BYTES, MAX_PATH_ANSI, PK_EXTRACT,
    };
    use crate::fs::{Fs, MemFs, RealFs};
    use crate::wcxhead::{
        HeaderDataEx, E_EABORTED, E_ECREATE, E_END_ARCHIVE, E_EOPEN, E_EREAD, E_EWRITE,
        E_UNKNOWN_FORMAT, PK_TEST,
    };
    use serial_test::serial;
    use std::fs;
    use std::io::Read;
    use std::sync::Mutex;

    #[test]
    fn test_open_rejects_plain_text_lines() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("plain.txt");
        // Two plain text lines: the first could pass for a source folder and
        // the second for an entry without the TAB separator.
        fs::write(&archive_path, "first line\r\nsecond line\r\n").unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );

        assert_eq!(handle, 0, "plain text must not open as a catalog");
        assert_eq!(open_result, E_UNKNOWN_FORMAT);
    }

    #[test]
    fn test_open_accepts_entry_with_unknown_size() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            "C:\\\r\nfile.txt\tunknown\t2024.01.15\t12:30:45\r\n",
        )
        .unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let entry = with_archive(handle, |ar| ar.next_entry()).unwrap();
        close(handle);

        assert_eq!(entry.unwrap().size, None);
    }

    #[test]
    fn test_next_entry_skips_line_without_separator() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            "C:\\\r\nfile.txt\t5\t2024.01.15\t12:30:45\r\nplain text\r\nanother.txt\t10\t2024.01.15\t12:30:45\r\n",
        )
        .unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let (entry1, entry2, bad) = with_archive(handle, |ar| {
            let entry1 = ar.next_entry().unwrap();
            let entry2 = ar.next_entry().unwrap();
            (entry1, entry2, ar.next_entry().err())
        })
        .unwrap();
        close(handle);

        assert_eq!(entry1.file_name, "file.txt");
        assert_eq!(entry2.file_name, "another.txt");
        assert_eq!(
            bad,
            Some(E_END_ARCHIVE),
            "should reach end of archive after skipping invalid line"
        );
    }

    #[test]
    fn test_next_entry_skips_plain_line_after_relative_entry() {
        // A relative entry leaves src_dir unknown; the source line detection
        // must still not swallow the following plain text line.
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            "file.txt\t5\t2024.01.15\t12:30:45\r\nplain text\r\nanother.txt\t10\t2024.01.15\t12:30:45\r\n",
        )
        .unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let (entry1, entry2, bad) = with_archive(handle, |ar| {
            let entry1 = ar.next_entry().unwrap();
            let entry2 = ar.next_entry().unwrap();
            (entry1, entry2, ar.next_entry().err())
        })
        .unwrap();
        close(handle);

        assert_eq!(entry1.file_name, "file.txt");
        assert_eq!(entry2.file_name, "another.txt");
        assert_eq!(
            bad,
            Some(E_END_ARCHIVE),
            "should reach end of archive after skipping invalid line"
        );
    }

    #[test]
    fn test_extract_creates_missing_destination_directory() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        fs::write(src_dir.join("sub").join("file.txt"), b"payload").unwrap();

        // No directory record for "sub": the file arrives before its parent
        // directory exists at the destination.
        let archive_path = dir.path().join("catalog.txt");
        let content = format!(
            "{}\\{nl}sub\\file.txt\t7\t2024.01.15\t12:30:45{nl}",
            src_dir.to_string_lossy(),
            nl = "\r\n"
        );
        fs::write(&archive_path, content).unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let dest = dir.path().join("missing").join("nested");
        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(
                    &RealFs,
                    ar,
                    PK_EXTRACT,
                    Some(dest.to_string_lossy().into_owned()),
                    None,
                )
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0, "extraction failed with {result}");
        assert_eq!(
            fs::read(dest.join("sub").join("file.txt")).unwrap(),
            b"payload"
        );
    }

    /// A destination folder deeper than `MAX_PATH` must still be created and
    /// the file copied into it. Total Commander cannot be assumed to be
    /// long-path aware, so the paths handed to Win32 have to carry the
    /// extended-length prefix.
    #[test]
    fn test_extract_into_destination_beyond_max_path() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        fs::write(src_dir.join("sub").join("file.txt"), b"payload").unwrap();

        let archive_path = dir.path().join("catalog.txt");
        // A directory record and a file below it: the directory record makes
        // the plugin create a directory whose path ends with a separator.
        let content = format!(
            "{}\\{nl}sub\\\t0\t2024.01.15\t12:30:45{nl}sub\\file.txt\t7\t2024.01.15\t12:30:45{nl}",
            src_dir.to_string_lossy(),
            nl = "\r\n"
        );
        fs::write(&archive_path, content).unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let mut dest = dir.path().to_path_buf();
        while dest.as_os_str().len() <= 260 {
            dest.push("segment-longer-than-14");
        }
        let dest_str = dest.to_string_lossy().into_owned();

        let results = unsafe {
            with_archive(handle, |ar| {
                let mut results = Vec::new();
                for _ in 0..2 {
                    ar.next_entry().unwrap();
                    results.push(process_file(
                        &RealFs,
                        ar,
                        PK_EXTRACT,
                        Some(dest_str.clone()),
                        None,
                    ));
                }
                results
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(results, vec![0, 0], "extraction failed: {results:?}");

        // Read back through RealFs as well: plain std::fs would fail here in a
        // process that is not long-path aware.
        let target = dest.join("sub").join("file.txt");
        let mut reader = RealFs.open_read(&target).unwrap();
        let mut content = Vec::new();
        reader.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"payload");
    }

    #[test]
    #[serial]
    fn test_extract_copies_source_with_different_size() {
        // The catalog is a snapshot: the source may have been edited after it
        // was created. A size mismatch is only logged; the current file must
        // still be copied, both when it grew and when it shrank.
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("shorter.txt"), b"payload").unwrap();
        fs::write(src_dir.join("longer.txt"), b"new").unwrap();

        let archive_path = dir.path().join("catalog.txt");
        let content = format!(
            "{}\\{nl}shorter.txt\t99\t2024.01.15\t12:30:45{nl}longer.txt\t1\t2024.01.15\t12:30:45{nl}",
            src_dir.to_string_lossy(),
            nl = "\r\n"
        );
        fs::write(&archive_path, content).unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let dest = dir.path().join("out");
        let dest_str = dest.to_string_lossy().into_owned();
        start_logging();
        let results = unsafe {
            with_archive(handle, |ar| {
                let mut results = Vec::new();
                while ar.next_entry().is_ok() {
                    results.push(process_file(
                        &RealFs,
                        ar,
                        PK_EXTRACT,
                        Some(dest_str.clone()),
                        None,
                    ));
                }
                results
            })
            .unwrap()
        };
        close(handle);
        let log = stop_logging();

        assert_eq!(results, vec![0, 0], "extraction failed with {results:?}");
        assert_eq!(fs::read(dest.join("shorter.txt")).unwrap(), b"payload");
        assert_eq!(fs::read(dest.join("longer.txt")).unwrap(), b"new");
        assert!(
            log.contains("size mismatch"),
            "log missing size-mismatch warning:\n{log}"
        );
    }

    // --- strip_entry_rel_path tests ---

    #[test]
    fn test_strip_entry_rel_path_returns_base() {
        // Relocated tree: strip the whole relative path, not just the parent.
        assert_eq!(
            strip_entry_rel_path(r"E:\Photos\trip\1.jpg", r"trip\1.jpg").as_deref(),
            Some(r"E:\Photos\")
        );
    }

    #[test]
    fn test_strip_entry_rel_path_adds_trailing_separator() {
        assert_eq!(
            strip_entry_rel_path(r"E:\Photos\trip\1.jpg", r"trip\1.jpg").as_deref(),
            Some(r"E:\Photos\")
        );
        assert_eq!(
            strip_entry_rel_path(r"E:\Photos\trip\sub\1.jpg", r"trip\sub\1.jpg").as_deref(),
            Some(r"E:\Photos\")
        );
    }

    #[test]
    fn test_strip_entry_rel_path_keeps_nested_base() {
        assert_eq!(
            strip_entry_rel_path(r"E:\Backup\Photos\trip\1.jpg", r"trip\1.jpg").as_deref(),
            Some(r"E:\Backup\Photos\")
        );
    }

    #[test]
    fn test_strip_entry_rel_path_is_case_insensitive() {
        assert_eq!(
            strip_entry_rel_path(r"e:\photos\Trip\1.JPG", r"trip\1.jpg").as_deref(),
            Some(r"e:\photos\")
        );
    }

    #[test]
    fn test_strip_entry_rel_path_ignores_leading_separator() {
        assert_eq!(
            strip_entry_rel_path(r"E:\Photos\trip\1.jpg", r"\trip\1.jpg").as_deref(),
            Some(r"E:\Photos\")
        );
    }

    #[test]
    fn test_strip_entry_rel_path_rejects_mismatched_suffix() {
        // The opened path is not this entry: base must stay unchanged.
        assert_eq!(
            strip_entry_rel_path(r"E:\Photos\trip\2.jpg", r"trip\1.jpg"),
            None
        );
        // No separator before the relative part ("X1.jpg" is a different file).
        assert_eq!(strip_entry_rel_path(r"E:\PhotosX1.jpg", r"1.jpg"), None);
        // The entry path itself without a base is not a base directory.
        assert_eq!(strip_entry_rel_path(r"trip\1.jpg", r"trip\1.jpg"), None);
        assert_eq!(strip_entry_rel_path(r"E:\Photos\trip\1.jpg", ""), None);
    }

    // --- volume change (relocated tree) ---

    /// Root the test callback redirects the stale base to.
    static RELOCATED_ROOT: Mutex<String> = Mutex::new(String::new());

    /// Source paths observed by the volume-change callback; used to assert no
    /// doubled backslash is produced for entry names with a leading '\'.
    static ASKED_SOURCE_PATHS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// Stale base stored in the catalogue; it never exists on disk.
    const STALE_ROOT: &str = r"Z:\no-such-volume\";

    /// ChangeVolProcW-like ANSI callback: redirect the stale base to the
    /// temporary directory while keeping the relative path TC appended.
    unsafe extern "system" fn relocate_volume(arc_name: *mut u8, _mode: i32) -> i32 {
        let asked = super::cstr(arc_name);
        let root = RELOCATED_ROOT.lock().unwrap().clone();
        let tail = asked.strip_prefix(STALE_ROOT).unwrap_or(asked.as_str());
        super::copy_ansi(arc_name, MAX_PATH_ANSI, &format!("{root}{tail}"));
        1
    }

    /// ChangeVol callback that mirrors `relocate_volume` while recording the
    /// exact path TC asked about, so the test can assert on it.
    unsafe extern "system" fn capture_volume(arc_name: *mut u8, _mode: i32) -> i32 {
        let asked = super::cstr(arc_name);
        ASKED_SOURCE_PATHS.lock().unwrap().push(asked.clone());
        let root = RELOCATED_ROOT.lock().unwrap().clone();
        let tail = asked.strip_prefix(STALE_ROOT).unwrap_or(asked.as_str());
        super::copy_ansi(arc_name, MAX_PATH_ANSI, &format!("{root}{tail}"));
        1
    }

    // The volume-change callback is global (RELOCATED_ROOT), so these tests
    // must not run in parallel with each other.
    #[test]
    #[serial(volume_callback)]
    fn test_volume_change_updates_base_directory() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("Photos");
        fs::create_dir_all(photos.join("trip")).unwrap();
        fs::write(photos.join("trip").join("1.jpg"), b"first").unwrap();
        fs::write(photos.join("trip").join("2.jpg"), b"second").unwrap();

        let mut relocated = photos.to_string_lossy().into_owned();
        relocated.push('\\');
        *RELOCATED_ROOT.lock().unwrap() = relocated.clone();

        let archive_path = dir.path().join("catalog.txt");
        let content = format!(
            "{STALE_ROOT}\r\ntrip\\1.jpg\t5\t2024.01.15\t12:30:45\r\ntrip\\2.jpg\t6\t2024.01.15\t12:30:45\r\n"
        );
        fs::write(&archive_path, content).unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let dest = dir.path().join("out");
        let dest_str = dest.to_string_lossy().into_owned();
        let (results, src_dir) = unsafe {
            with_archive(handle, |ar| {
                ar.set_change_vol(Some(relocate_volume));
                let mut results = Vec::new();
                for _ in 0..2 {
                    ar.next_entry().unwrap();
                    results.push(process_file(
                        &RealFs,
                        ar,
                        PK_EXTRACT,
                        Some(dest_str.clone()),
                        None,
                    ));
                }
                (results, ar.src_dir.clone())
            })
            .unwrap()
        };
        close(handle);
        *RELOCATED_ROOT.lock().unwrap() = String::new();

        assert_eq!(results, vec![0, 0], "extraction failed: {results:?}");
        // The first file came from the callback; the base must be the tree
        // root, not the immediate parent of the relocated file.
        assert_eq!(src_dir, relocated);
        assert_eq!(fs::read(dest.join("trip").join("1.jpg")).unwrap(), b"first");
        assert_eq!(
            fs::read(dest.join("trip").join("2.jpg")).unwrap(),
            b"second"
        );
    }

    /// Regression test: an entry name with a leading '\' concatenated with a
    /// `src_dir` that already ends with '\' must not produce a doubled '\\'.
    /// Windows normalizes `Z:\dir\\file.txt`, but the doubled separator leaks
    /// into the path passed to the volume-change callback and into logs.
    #[test]
    #[serial(volume_callback)]
    fn test_process_file_no_doubled_separator_for_leading_backslash_name() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("Photos");
        fs::create_dir_all(photos.join("trip")).unwrap();
        fs::write(photos.join("trip").join("1.jpg"), b"first").unwrap();
        fs::write(photos.join("trip").join("2.jpg"), b"second").unwrap();

        let mut relocated = photos.to_string_lossy().into_owned();
        relocated.push('\\');
        *RELOCATED_ROOT.lock().unwrap() = relocated.clone();
        ASKED_SOURCE_PATHS.lock().unwrap().clear();

        let archive_path = dir.path().join("catalog.txt");
        // First line without TAB is the source dir; entry names carry a leading '\'.
        let content = format!(
            "{STALE_ROOT}\r\n\\trip\\1.jpg\t5\t2024.01.15\t12:30:45\r\n\\trip\\2.jpg\t6\t2024.01.15\t12:30:45\r\n"
        );
        fs::write(&archive_path, content).unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let dest = dir.path().join("out");
        let dest_str = dest.to_string_lossy().into_owned();
        let results = unsafe {
            with_archive(handle, |ar| {
                ar.set_change_vol(Some(capture_volume));
                let mut results = Vec::new();
                for _ in 0..2 {
                    ar.next_entry().unwrap();
                    results.push(process_file(
                        &RealFs,
                        ar,
                        PK_EXTRACT,
                        Some(dest_str.clone()),
                        None,
                    ));
                }
                results
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(results, vec![0, 0], "extraction failed: {results:?}");
        assert_eq!(fs::read(dest.join("trip").join("1.jpg")).unwrap(), b"first");
        assert_eq!(
            fs::read(dest.join("trip").join("2.jpg")).unwrap(),
            b"second"
        );

        // No observed source path may contain a doubled backslash.
        let asked: Vec<String> = ASKED_SOURCE_PATHS.lock().unwrap().clone();
        *RELOCATED_ROOT.lock().unwrap() = String::new();
        ASKED_SOURCE_PATHS.lock().unwrap().clear();
        assert!(
            asked.iter().all(|p| !p.contains("\\\\")),
            "source path contained doubled backslash: {asked:?}"
        );
    }

    #[test]
    #[serial]
    fn test_with_archive_recovers_poisoned_mutex() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(&archive_path, "file.txt\t5\t2024.01.15\t12:30:45\r\n").unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        // A panic while the per-archive guard is held poisons the mutex.
        let panicked = std::panic::catch_unwind(|| {
            with_archive(handle, |_| panic!("simulated failure"));
        });
        assert!(panicked.is_err(), "the closure must have panicked");

        // The handle must stay usable instead of reporting E_BAD_ARCHIVE forever.
        let name = with_archive(handle, |ar| ar.next_entry().unwrap().file_name);
        close(handle);

        assert_eq!(name.as_deref(), Some("file.txt"));
    }

    #[test]
    fn test_unescape_filename_tab() {
        // |t -> TAB
        assert_eq!(unescape_filename(r"name|twith|ttabs"), "name\twith\ttabs");
    }

    #[test]
    fn test_unescape_filename_backslash_preserved() {
        // Backslash is never an escape character (path separator)
        assert_eq!(
            unescape_filename(r"name\with\backslashes"),
            r"name\with\backslashes"
        );
    }

    #[test]
    fn test_unescape_filename_leading_tab_name() {
        // A real name that starts with TAB is stored as "|tfile".
        assert_eq!(unescape_filename(r"|tfile"), "\tfile");
    }

    #[test]
    fn test_unescape_filename_newline() {
        // |n -> LF
        assert_eq!(
            unescape_filename(r"name|nwith|nnewlines"),
            "name\nwith\nnewlines"
        );
    }

    #[test]
    fn test_unescape_filename_carriage_return() {
        // |r -> CR
        assert_eq!(
            unescape_filename(r"name|rwith|rcarriage"),
            "name\rwith\rcarriage"
        );
    }

    #[test]
    fn test_unescape_filename_mixed() {
        // |t -> TAB, |n -> LF, |r -> CR, backslash stays literal
        assert_eq!(unescape_filename(r"a|t|n|r\b"), "a\t\n\r\\b");
    }

    #[test]
    fn test_unescape_filename_empty() {
        assert_eq!(unescape_filename(""), "");
    }

    #[test]
    fn test_unescape_filename_no_special_chars() {
        assert_eq!(
            unescape_filename("normal_filename.txt"),
            "normal_filename.txt"
        );
    }

    #[test]
    fn test_unescape_filename_unknown_sequence_passes_through() {
        // Only |t, |n and |r are escapes; anything else is literal.
        assert_eq!(unescape_filename(r"test|x"), r"test|x");
        assert_eq!(unescape_filename(r"test|"), r"test|");
        assert_eq!(unescape_filename(r"test||"), r"test||");
    }

    #[test]
    fn test_unescape_filename_keeps_unc_prefix() {
        // Backslash is never escaped, so "\\" at the start of a full path stays.
        assert_eq!(
            unescape_filename(r"\\server\share\dir\file.txt"),
            r"\\server\share\dir\file.txt"
        );
        assert_eq!(unescape_filename(r"\\server\share\"), r"\\server\share\");
    }

    #[test]
    fn test_unescape_filename_keeps_extended_length_prefix() {
        assert_eq!(
            unescape_filename(r"\\?\C:\dir\file.txt"),
            r"\\?\C:\dir\file.txt"
        );
        assert_eq!(
            unescape_filename(r"\\?\UNC\server\share\dir\file.txt"),
            r"\\?\UNC\server\share\dir\file.txt"
        );
        assert_eq!(
            unescape_filename(r"\\.\C:\dir\file.txt"),
            r"\\.\C:\dir\file.txt"
        );
    }

    #[test]
    fn test_unescape_filename_unc_with_escaped_tab() {
        // Backslashes are literal, while |t is still decoded inside a UNC path.
        assert_eq!(
            unescape_filename(r"\\server\share\a|tb"),
            "\\\\server\\share\\a\tb"
        );
    }

    #[test]
    fn test_next_entry_recognizes_full_path_prefixes() {
        // src_dir captures the root together with its trailing separator, so
        // it always ends with a separator and joining it with the entry name
        // rebuilds the original full path.
        let cases = [
            (r"C:\dir\file.txt", r"\dir\file.txt", r"C:\"),
            (r"C:dir\file.txt", r"dir\file.txt", r"C:"),
            (
                r"\\server\share\dir\file.txt",
                r"\dir\file.txt",
                r"\\server\share\",
            ),
            (
                r"\\nas\share\dir\file.txt",
                r"\dir\file.txt",
                r"\\nas\share\",
            ),
            (r"\\?\C:\dir\file.txt", r"\dir\file.txt", r"\\?\C:\"),
            (
                r"\\?\UNC\server\share\dir\file.txt",
                r"\dir\file.txt",
                r"\\?\UNC\server\share\",
            ),
        ];
        for (full, expected_name, expected_src_dir) in cases {
            let dir = tempfile::tempdir().unwrap();
            let archive_path = dir.path().join("catalog.txt");
            fs::write(
                &archive_path,
                format!("{full}\t1\t2024.01.15\t12:30:45\r\n"),
            )
            .unwrap();

            let mut open_result = 0;
            let handle = open_real(
                archive_path.to_string_lossy().into_owned(),
                &mut open_result,
            );
            assert_ne!(handle, 0, "open failed with {open_result} for {full}");

            let (entry, src_dir) =
                with_archive(handle, |ar| (ar.next_entry().unwrap(), ar.src_dir.clone())).unwrap();
            close(handle);

            assert_eq!(entry.file_name, expected_name, "file_name for {full}");
            assert_eq!(src_dir, expected_src_dir, "src_dir for {full}");

            let joined = format!(
                "{src_dir}{}",
                entry.file_name.trim_start_matches(['\\', '/'])
            );
            assert_eq!(joined, full, "src_dir + file_name for {full}");
        }
    }

    #[test]
    fn test_full_path_without_header_line_extracts_real_file() {
        // A catalog whose first line is already a full-path entry (no src_dir
        // header) must still resolve the source: the drive root taken from the
        // entry has to keep its separator, otherwise "C:" + "dir\file.txt"
        // points at the current directory of the drive instead of its root.
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("sub").join("file.txt");
        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::write(&src, b"payload").unwrap();

        let full = src.to_string_lossy().into_owned();
        // The temporary directory lives on a local drive, e.g. "C:\Users\...".
        assert!(
            full.len() > 3 && full.as_bytes()[1] == b':' && full.as_bytes()[2] == b'\\',
            "unexpected temp path: {full}"
        );
        let drive_root = full[..3].to_owned(); // e.g. "C:\"
        let rel_path = full[2..].to_owned(); // e.g. "\Users\...\file.txt"
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!("{full}\t7\t2024.01.15\t12:30:45\r\n"),
        )
        .unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let dest = dir.path().join("out").join("nested");
        let dest_str = dest.to_string_lossy().into_owned();
        let (result, src_dir, file_name) = unsafe {
            with_archive(handle, |ar| {
                let entry = ar.next_entry().unwrap();
                let result = process_file(
                    &RealFs,
                    ar,
                    PK_EXTRACT,
                    Some(dest_str.clone()),
                    Some("file.txt".to_owned()),
                );
                (result, ar.src_dir.clone(), entry.file_name)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0, "extraction failed with {result}");
        assert_eq!(src_dir, drive_root, "src_dir must be the root of the drive");
        assert_eq!(
            file_name, rel_path,
            "file_name must be the path inside the root"
        );
        assert_eq!(fs::read(dest.join("file.txt")).unwrap(), b"payload");
    }

    // --- strip_drive tests ---

    #[test]
    fn test_strip_drive_letter_with_backslash() {
        // "C:\path" -> "\path"
        assert_eq!(strip_drive(r"C:\path"), r"\path");
    }

    #[test]
    fn test_strip_drive_letter_without_backslash() {
        // "C:path" -> "path"
        assert_eq!(strip_drive(r"C:path"), "path");
    }

    #[test]
    fn test_strip_drive_letter_lowercase() {
        // "d:\folder" -> "\folder"
        assert_eq!(strip_drive(r"d:\folder"), r"\folder");
    }

    #[test]
    fn test_strip_drive_unc_with_path() {
        // "\\server\share\path" -> "\path"
        assert_eq!(strip_drive(r"\\server\share\path"), r"\path");
    }

    #[test]
    fn test_strip_drive_unc_root_only() {
        // "\\server\share" -> "" (edge case: no path after share)
        assert_eq!(strip_drive(r"\\server\share"), "");
    }

    #[test]
    fn test_strip_drive_unc_root_with_trailing_backslash() {
        // "\\server\share\" -> "\"
        assert_eq!(strip_drive(r"\\server\share\"), r"\");
    }

    #[test]
    fn test_strip_drive_extended_letter() {
        // "\\?\C:\path" -> "\path"
        assert_eq!(strip_drive(r"\\?\C:\path"), r"\path");
    }

    #[test]
    fn test_strip_drive_extended_unc() {
        // "\\?\UNC\server\share\path" -> "\path"
        assert_eq!(strip_drive(r"\\?\UNC\server\share\path"), r"\path");
    }

    #[test]
    fn test_strip_drive_extended_unc_root_only() {
        // "\\?\UNC\server\share" -> ""
        assert_eq!(strip_drive(r"\\?\UNC\server\share"), "");
    }

    #[test]
    fn test_strip_drive_no_prefix() {
        // "relative\path" -> "relative\path"
        assert_eq!(strip_drive(r"relative\path"), r"relative\path");
    }

    #[test]
    fn test_strip_drive_empty() {
        assert_eq!(strip_drive(""), "");
    }

    // --- find_unc_root_end tests ---

    #[test]
    fn test_find_unc_root_end_with_path() {
        // "server\share\path" -> "\path"
        assert_eq!(find_unc_root_end(r"server\share\path"), r"\path");
    }

    #[test]
    fn test_find_unc_root_end_root_only() {
        // "server\share" -> ""
        assert_eq!(find_unc_root_end(r"server\share"), "");
    }

    #[test]
    fn test_find_unc_root_end_with_trailing_backslash() {
        // "server\share\" -> "\"
        assert_eq!(find_unc_root_end(r"server\share\"), r"\");
    }

    #[test]
    fn test_find_unc_root_end_malformed_no_share() {
        // "server" -> ""
        assert_eq!(find_unc_root_end("server"), "");
    }

    // --- strip_drive_letter_prefix tests ---

    #[test]
    fn test_strip_drive_letter_prefix_with_backslash() {
        assert_eq!(strip_drive_letter_prefix(r"C:\path"), Some(r"\path"));
    }

    #[test]
    fn test_strip_drive_letter_prefix_without_backslash() {
        assert_eq!(strip_drive_letter_prefix(r"C:path"), Some("path"));
    }

    #[test]
    fn test_strip_drive_letter_prefix_invalid() {
        assert_eq!(strip_drive_letter_prefix(r"1:\path"), None);
        assert_eq!(strip_drive_letter_prefix(r"path"), None);
        assert_eq!(strip_drive_letter_prefix(r"C"), None);
    }

    // --- read_capped_line tests ---

    #[test]
    fn test_read_capped_line_handles_crlf_and_eof() {
        let data = b"first\r\nsecond";
        let mut reader = std::io::BufReader::new(&data[..]);
        let mut buf = Vec::new();

        assert!(read_capped_line(&mut reader, &mut buf).unwrap());
        assert_eq!(buf, b"first");
        assert!(read_capped_line(&mut reader, &mut buf).unwrap());
        assert_eq!(buf, b"second");
        assert!(!read_capped_line(&mut reader, &mut buf).unwrap());
    }

    #[test]
    fn test_read_capped_line_rejects_oversized_and_resyncs() {
        let mut data = vec![b'A'; MAX_LINE_BYTES + 10];
        data.extend_from_slice(b"\nnext\r\n");
        let mut reader = std::io::BufReader::new(&data[..]);
        let mut buf = Vec::new();

        let err = read_capped_line(&mut reader, &mut buf).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        // Parsing must resume at the next line after the oversized one.
        assert!(read_capped_line(&mut reader, &mut buf).unwrap());
        assert_eq!(buf, b"next");
    }

    #[test]
    fn test_read_capped_line_accepts_max_length() {
        let mut data = vec![b'A'; MAX_LINE_BYTES];
        data.extend_from_slice(b"\r\n");
        let mut reader = std::io::BufReader::new(&data[..]);
        let mut buf = Vec::new();

        assert!(read_capped_line(&mut reader, &mut buf).unwrap());
        assert_eq!(buf.len(), MAX_LINE_BYTES);
    }

    #[test]
    fn test_read_capped_line_limit_is_exact() {
        // The limit applies to the line bytes alone, so a CR/LF terminator must
        // not shrink the accepted maximum: the check runs after the terminator
        // is stripped, which makes the boundary exact for every terminator.
        for terminator in [b"\r\n".as_slice(), b"\n".as_slice()] {
            let mut buf = Vec::new();

            // A maximal line is accepted for both terminators.
            let mut data = vec![b'A'; MAX_LINE_BYTES];
            data.extend_from_slice(terminator);
            let mut reader = std::io::BufReader::new(&data[..]);
            assert!(read_capped_line(&mut reader, &mut buf).unwrap());
            assert_eq!(buf.len(), MAX_LINE_BYTES);

            // One byte over the limit is rejected, even though the terminator
            // still fits into the read budget, and parsing resyncs afterwards.
            let mut data = vec![b'A'; MAX_LINE_BYTES + 1];
            data.extend_from_slice(terminator);
            data.extend_from_slice(b"next\r\n");
            let mut reader = std::io::BufReader::new(&data[..]);
            let err = read_capped_line(&mut reader, &mut buf).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

            assert!(read_capped_line(&mut reader, &mut buf).unwrap());
            assert_eq!(buf, b"next");
        }
    }

    // --- reader plumbing ---

    /// The handle reader implements both `Read` and `BufRead`; the line parser
    /// uses `BufRead`, but both traits must work for both backends.
    #[test]
    fn test_catalog_reader_reads_from_the_real_backend() {
        use std::io::Read;

        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        // Three lines: the two used for format validation stay pending, the
        // rest is still available through the raw reader.
        fs::write(
            &archive_path,
            "C:\\\r\nfile.txt\t5\t2024.1.15\t12:30:45\r\nremaining\r\n",
        )
        .unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let read = with_archive(handle, |ar| {
            let mut buf = [0u8; 9];
            let n = ar.reader.read(&mut buf).unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        })
        .unwrap();
        close(handle);

        assert_eq!(read, "remaining");
    }

    #[test]
    fn test_catalog_reader_reads_from_the_memory_backend() {
        use std::io::Read;

        let mem = MemFs::new();
        let handle = open_mem_catalog(
            &mem,
            "C:\\\r\nfile.txt\t5\t2024.1.15\t12:30:45\r\nremaining\r\n",
        );
        let read = with_archive(handle, |ar| {
            let mut buf = [0u8; 9];
            let n = ar.reader.read(&mut buf).unwrap();
            String::from_utf8_lossy(&buf[..n]).into_owned()
        })
        .unwrap();
        close(handle);

        assert_eq!(read, "remaining");
    }

    /// Open an in-memory catalog with the given content.
    fn open_mem_catalog(mem: &MemFs, content: &str) -> super::Handle {
        mem.put_file("catalog.txt", content);
        let mut open_result = 0;
        let handle = open_mem(mem, "catalog.txt".to_string(), &mut open_result);
        assert_ne!(handle, 0, "open failed with {open_result}");
        handle
    }

    #[test]
    fn test_open_mem_reports_a_missing_file() {
        let mem = MemFs::new();
        let mut open_result = 0;
        let handle = open_mem(&mem, "missing.txt".to_string(), &mut open_result);

        assert_eq!(handle, 0);
        assert_eq!(open_result, E_EOPEN);
    }

    #[test]
    fn test_open_mem_reports_a_read_error_as_e_eread() {
        let mem = MemFs::new();
        mem.put_file(
            "catalog.txt",
            "C:\\\r\nfile.txt\t5\t2024.1.15\t12:30:45\r\n",
        );
        // The reader fails before the first byte, so format validation cannot
        // even read the first line.
        mem.fail_read_after(0);

        let mut open_result = 0;
        let handle = open_mem(&mem, "catalog.txt".to_string(), &mut open_result);

        assert_eq!(handle, 0);
        assert_eq!(open_result, E_EREAD);
    }

    #[test]
    fn test_open_skips_leading_empty_lines() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            "\r\n\r\nfile.txt\t5\t2024.1.15\t12:30:45\r\n",
        )
        .unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let entry = with_archive(handle, |ar| ar.next_entry().unwrap()).unwrap();
        close(handle);

        assert_eq!(entry.file_name, "file.txt");
    }

    #[test]
    fn test_open_rejects_a_catalog_without_any_entry() {
        // A single source-directory line has no entry line after it.
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(&archive_path, "C:\\\r\n").unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );

        assert_eq!(handle, 0);
        assert_eq!(open_result, E_UNKNOWN_FORMAT);
    }

    #[test]
    #[serial]
    fn test_open_logs_the_rejected_header_lines() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(&archive_path, "C:\\\r\n").unwrap();
        start_logging();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );

        assert_eq!(handle, 0);
        let log = stop_logging();
        assert!(
            log.contains("invalid format"),
            "log missing format rejection:\n{log}"
        );
    }

    #[test]
    #[serial]
    fn test_next_entry_logs_a_skipped_line() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            "C:\\\r\nfile.txt\t5\t2024.1.15\t12:30:45\r\nannotation\r\n",
        )
        .unwrap();
        start_logging();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");
        let entry = with_archive(handle, |ar| {
            ar.next_entry().unwrap();
            ar.next_entry()
        })
        .unwrap();
        close(handle);

        assert_eq!(entry.err(), Some(E_END_ARCHIVE));
        let log = stop_logging();
        assert!(
            log.contains("skipping line without field separator"),
            "log missing skipped-line warning:\n{log}"
        );
    }

    /// Enable logging into `%TEMP%\diskdir.log` and clear the previous content.
    /// Must be called with the serial test lock held.
    fn start_logging() {
        crate::logging::reset_for_test();
        let _ = fs::remove_file(log_path());
        std::env::set_var("DISKDIR_LOG", "1");
        crate::logging::init();
    }

    /// Disable logging and return what was written. Must be called with the
    /// serial test lock held.
    fn stop_logging() -> String {
        std::env::remove_var("DISKDIR_LOG");
        crate::logging::reset_for_test();
        fs::read_to_string(log_path()).unwrap_or_default()
    }

    fn log_path() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
            .join("diskdir.log")
    }

    #[test]
    fn test_next_entry_reports_e_eread_for_an_oversized_line() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        // Two valid lines let the format validation pass, then a line beyond
        // the parser cap appears while entries are read.
        let mut content = String::from("C:\\\r\nfile.txt\t5\t2024.1.15\t12:30:45\r\n");
        content.push_str(&"A".repeat(MAX_LINE_BYTES + 10));
        content.push_str("\r\n");
        fs::write(&archive_path, content).unwrap();

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let (first, second) = with_archive(handle, |ar| {
            let first = ar.next_entry().unwrap();
            let second = ar.next_entry().err();
            (first, second)
        })
        .unwrap();
        close(handle);

        assert_eq!(first.file_name, "file.txt");
        assert_eq!(second, Some(E_EREAD), "oversized line must report E_EREAD");
    }

    // --- invalid handles ---

    #[test]
    fn test_with_archive_rejects_non_positive_handles() {
        assert!(with_archive(0, |_| ()).is_none());
        assert!(with_archive(-1, |_| ()).is_none());
    }

    #[test]
    #[serial]
    fn test_close_ignores_invalid_and_already_closed_handles() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(&archive_path, "file.txt\t5\t2024.1.15\t12:30:45\r\n").unwrap();
        start_logging();

        close(0);
        close(-1);

        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");
        close(handle);
        // Closing twice must not panic; the second call only warns.
        close(handle);

        let log = stop_logging();
        assert!(
            log.contains("invalid or already closed handle"),
            "log missing stale-handle warning:\n{log}"
        );
    }

    // --- device paths ---

    #[test]
    fn test_strip_drive_device_paths() {
        // "\\.\" is the device namespace, handled like "\\?\".
        assert_eq!(strip_drive(r"\\.\C:\path"), r"\path");
        assert_eq!(strip_drive(r"\\.\UNC\server\share\path"), r"\path");
        assert_eq!(strip_drive(r"\\.\foo"), "foo");
        // A "\\?\" prefix without a drive or UNC root is dropped as is.
        assert_eq!(strip_drive(r"\\?\foo"), "foo");
    }

    // --- header filling for unknown and large sizes ---

    #[test]
    fn test_fill_header_ex_reports_unknown_and_wide_sizes() {
        let mut header: HeaderDataEx = unsafe { std::mem::zeroed() };

        let unknown = Entry {
            file_name: "file.txt".to_string(),
            is_dir: false,
            size: None,
            dos_time: -1,
        };
        unsafe { fill_header_ex(&mut header, "catalog.txt", &unknown) };
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size).read_unaligned() },
            -1
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size_high).read_unaligned() },
            -1
        );

        // 0x1_0000_0005: both words carry a part of the size.
        let large = Entry {
            file_name: "file.txt".to_string(),
            is_dir: false,
            size: Some(0x1_0000_0005),
            dos_time: -1,
        };
        unsafe { fill_header_ex(&mut header, "catalog.txt", &large) };
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size).read_unaligned() },
            5
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size_high).read_unaligned() },
            1
        );
    }

    // --- strip_entry_rel_path edge cases ---

    #[test]
    fn test_strip_entry_rel_path_rejects_a_split_inside_a_character() {
        // "E:\Ж1.jpg" minus "Ж.jpg" would split the two-byte "Ж"; such a path
        // cannot be a base directory.
        assert_eq!(strip_entry_rel_path("E:\\Ж1.jpg", "Ж.jpg"), None);
    }

    #[test]
    fn test_strip_entry_rel_path_normalizes_a_forward_slash_base() {
        assert_eq!(
            strip_entry_rel_path("E:/Photos/trip/1.jpg", "trip/1.jpg").as_deref(),
            Some("E:/Photos/\\")
        );
    }

    // --- process_file on the in-memory filesystem ---

    #[test]
    fn test_process_file_reports_a_read_error() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        // The source reader fails after four bytes.
        mem.fail_read_after(4);

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, E_EREAD);
        assert!(mem.file("dest\\file.txt").is_none());
    }

    #[test]
    fn test_process_file_retries_an_interrupted_read() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        mem.fail_read_interrupted_once();

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0, "an interrupted read must be retried");
        assert_eq!(mem.file("dest\\file.txt").as_deref(), Some(&b"payload"[..]));
    }

    #[test]
    fn test_process_file_reports_a_write_error() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        // Only three of the seven bytes can be written.
        mem.fail_write_after(3);

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, E_EWRITE);
        assert!(mem.file("dest\\file.txt").is_none());
    }

    #[test]
    #[serial]
    fn test_process_file_reports_a_temporary_file_error() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        mem.fail_temp();
        start_logging();

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);
        let log = stop_logging();

        assert_eq!(result, E_ECREATE);
        assert!(
            log.contains("failed to create temporary file"),
            "log missing temporary-file error:\n{log}"
        );
    }

    #[test]
    fn test_process_file_tests_a_directory_without_creating_it() {
        let mem = MemFs::new();
        let handle = open_mem_catalog(&mem, "root\\\r\nsub\\\t0\t2024.1.15\t12:30:45\r\n");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                // PK_TEST must not create anything on disk.
                process_file(&mem, ar, PK_TEST, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0);
        assert!(
            mem.list_dir(std::path::Path::new("dest")).is_empty(),
            "testing a directory must not create it"
        );
    }

    #[test]
    fn test_process_file_reports_a_rename_error() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        mem.fail_rename();

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, E_EWRITE);
    }

    #[test]
    fn test_process_file_accepts_a_destination_without_trailing_separator() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                // "dest" has no trailing separator: it must be added.
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0);
        assert_eq!(mem.file("dest\\file.txt").as_deref(), Some(&b"payload"[..]));
    }

    /// Progress callbacks are invoked per chunk for entries with a known size.
    static EXTRACT_PROGRESS: Mutex<(usize, usize)> = Mutex::new((0, 0));

    unsafe extern "system" fn count_progress_ansi(_name: *mut u8, _size: i32) -> i32 {
        EXTRACT_PROGRESS.lock().unwrap().0 += 1;
        1
    }

    unsafe extern "system" fn count_progress_wide(_name: *mut u16, _size: i32) -> i32 {
        EXTRACT_PROGRESS.lock().unwrap().1 += 1;
        1
    }

    unsafe extern "system" fn cancel_extract(_name: *mut u8, _size: i32) -> i32 {
        0
    }

    #[test]
    #[serial]
    fn test_process_file_reports_progress_to_both_callbacks() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        *EXTRACT_PROGRESS.lock().unwrap() = (0, 0);

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_process_data(Some(count_progress_ansi));
                ar.set_process_data_w(Some(count_progress_wide));
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0);
        // The wide callback wins when both are registered.
        let (ansi, wide) = *EXTRACT_PROGRESS.lock().unwrap();
        assert_eq!(ansi, 0, "the ANSI callback must not be used");
        assert!(wide > 0, "the wide callback must be used");
    }

    #[test]
    #[serial]
    fn test_process_file_reports_progress_to_the_ansi_callback() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        *EXTRACT_PROGRESS.lock().unwrap() = (0, 0);

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_process_data(Some(count_progress_ansi));
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0);
        let (ansi, wide) = *EXTRACT_PROGRESS.lock().unwrap();
        assert!(ansi > 0, "the ANSI callback must be used");
        assert_eq!(wide, 0);
    }

    #[test]
    #[serial]
    fn test_process_file_cancel_removes_the_temporary_file() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_process_data(Some(cancel_extract));
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, E_EABORTED);
        assert!(mem.file("dest\\file.txt").is_none());
        // The temporary file must be gone as well.
        assert!(mem.list_dir(std::path::Path::new("dest")).is_empty());
    }

    #[test]
    #[serial]
    fn test_process_file_logs_a_failed_file_time() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        mem.fail_set_dos_time();
        start_logging();

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);
        let log = stop_logging();

        // A file time that cannot be set is not fatal: the file is extracted.
        assert_eq!(result, 0);
        assert_eq!(mem.file("dest\\file.txt").as_deref(), Some(&b"payload"[..]));
        assert!(
            log.contains("failed to set file time"),
            "log missing file-time warning:\n{log}"
        );
    }

    #[test]
    #[serial]
    fn test_process_file_logs_a_cleanup_failure_after_cancel() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t7\t2024.1.15\t12:30:45\r\n");
        mem.fail_remove_file();
        start_logging();

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_process_data(Some(cancel_extract));
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);
        let log = stop_logging();

        assert_eq!(result, E_EABORTED);
        assert!(
            log.contains("failed to delete temp file"),
            "log missing cleanup warning:\n{log}"
        );
    }

    /// An entry without a size cannot be compared against the copied length.
    #[test]
    fn test_process_file_accepts_an_entry_without_size() {
        let mem = MemFs::new();
        mem.put_file("root\\file.txt", b"payload");
        let handle = open_mem_catalog(&mem, "root\\\r\nfile.txt\t\t2024.1.15\t12:30:45\r\n");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&mem, ar, PK_EXTRACT, Some("dest".to_string()), None)
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, 0);
        assert_eq!(mem.file("dest\\file.txt").as_deref(), Some(&b"payload"[..]));
    }

    #[test]
    #[serial]
    fn test_process_file_reports_a_failing_directory_creation() {
        // The destination is below a regular file, so no directory can be
        // created for the entry.
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, b"x").unwrap();

        let archive_path = dir.path().join("catalog.txt");
        fs::write(&archive_path, "C:\\\r\nsub\\\t0\t2024.1.15\t12:30:45\r\n").unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");
        start_logging();

        let dest = format!("{}\\nested", blocker.display());
        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(&RealFs, ar, PK_EXTRACT, Some(dest), None)
            })
            .unwrap()
        };
        close(handle);
        let log = stop_logging();

        assert_eq!(result, E_ECREATE);
        assert!(
            log.contains("failed to create directory"),
            "log missing directory-creation error:\n{log}"
        );
    }

    #[test]
    #[serial]
    fn test_process_file_reports_a_failing_target_directory_creation() {
        // The parent directory of the target is a regular file.
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("file.txt"), b"payload").unwrap();
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, b"x").unwrap();

        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!(
                "{}\\{nl}file.txt\t7\t2024.1.15\t12:30:45{nl}",
                src_dir.display(),
                nl = "\r\n"
            ),
        )
        .unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");
        start_logging();

        // The target is "<blocker>\file.txt", whose parent is a file.
        let dest = format!("{}\\", blocker.display());
        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(
                    &RealFs,
                    ar,
                    PK_EXTRACT,
                    Some(dest),
                    Some("file.txt".to_string()),
                )
            })
            .unwrap()
        };
        close(handle);
        let log = stop_logging();

        assert_eq!(result, E_ECREATE);
        assert!(
            log.contains("failed to create directory"),
            "log missing directory-creation error:\n{log}"
        );
    }

    // --- volume change failures ---

    /// Callback that keeps pointing at a path that does not exist.
    unsafe extern "system" fn point_to_a_missing_volume(arc_name: *mut u8, _mode: i32) -> i32 {
        super::copy_ansi(arc_name, MAX_PATH_ANSI, r"Z:\still-missing\1.jpg");
        1
    }

    /// Callback that cancels the volume change.
    unsafe extern "system" fn cancel_volume_change(_arc_name: *mut u8, _mode: i32) -> i32 {
        0
    }

    /// Wide callback that cancels the volume change.
    unsafe extern "system" fn cancel_volume_change_w(_arc_name: *mut u16, _mode: i32) -> i32 {
        0
    }

    #[test]
    #[serial(volume_callback)]
    fn test_volume_change_gives_up_after_the_retry_limit() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!("{STALE_ROOT}\r\ntrip\\1.jpg\t5\t2024.1.15\t12:30:45\r\n"),
        )
        .unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_change_vol(Some(point_to_a_missing_volume));
                process_file(
                    &RealFs,
                    ar,
                    PK_EXTRACT,
                    Some(dir.path().join("out").to_string_lossy().into_owned()),
                    None,
                )
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, E_EOPEN, "retries must stop with an open error");
    }

    #[test]
    #[serial(volume_callback)]
    fn test_volume_change_cancel_returns_an_open_error() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!("{STALE_ROOT}\r\ntrip\\1.jpg\t5\t2024.1.15\t12:30:45\r\n"),
        )
        .unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_change_vol(Some(cancel_volume_change));
                process_file(
                    &RealFs,
                    ar,
                    PK_EXTRACT,
                    Some(dir.path().join("out").to_string_lossy().into_owned()),
                    None,
                )
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(
            result, E_EOPEN,
            "a cancelled volume change is an open error"
        );
    }

    /// Without a registered callback a missing source is reported as an open
    /// error, and the ANSI/wide paths must not invent a path.
    #[test]
    #[serial(volume_callback)]
    fn test_missing_source_without_callback_is_an_open_error() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!("{STALE_ROOT}\r\ntrip\\1.jpg\t5\t2024.1.15\t12:30:45\r\n"),
        )
        .unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                process_file(
                    &RealFs,
                    ar,
                    PK_EXTRACT,
                    Some(dir.path().join("out").to_string_lossy().into_owned()),
                    None,
                )
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, E_EOPEN);
    }

    /// Wide volume callback: the buffer carries UTF-16 and the returned path
    /// replaces the stale base.
    unsafe extern "system" fn relocate_volume_w(arc_name: *mut u16, _mode: i32) -> i32 {
        let asked = super::wstr(arc_name);
        let root = RELOCATED_ROOT.lock().unwrap().clone();
        let tail = asked.strip_prefix(STALE_ROOT).unwrap_or(asked.as_str());
        let new_path = super::wide(&format!("{root}{tail}"));
        std::ptr::copy_nonoverlapping(new_path.as_ptr(), arc_name, new_path.len());
        1
    }

    #[test]
    #[serial(volume_callback)]
    fn test_wide_volume_change_relocates_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("Photos");
        fs::create_dir_all(photos.join("trip")).unwrap();
        fs::write(photos.join("trip").join("1.jpg"), b"first").unwrap();

        let mut relocated = photos.to_string_lossy().into_owned();
        relocated.push('\\');
        *RELOCATED_ROOT.lock().unwrap() = relocated.clone();

        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!("{STALE_ROOT}\r\ntrip\\1.jpg\t5\t2024.1.15\t12:30:45\r\n"),
        )
        .unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let dest = dir.path().join("out");
        let dest_str = dest.to_string_lossy().into_owned();
        let (result, src_dir) = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_change_vol_w(Some(relocate_volume_w));
                let result = process_file(&RealFs, ar, PK_EXTRACT, Some(dest_str), None);
                (result, ar.src_dir.clone())
            })
            .unwrap()
        };
        close(handle);
        *RELOCATED_ROOT.lock().unwrap() = String::new();

        assert_eq!(result, 0, "extraction failed with {result}");
        assert_eq!(src_dir, relocated);
        assert_eq!(fs::read(dest.join("trip").join("1.jpg")).unwrap(), b"first");
    }

    #[test]
    #[serial(volume_callback)]
    fn test_wide_volume_change_cancel_returns_an_open_error() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!("{STALE_ROOT}\r\ntrip\\1.jpg\t5\t2024.1.15\t12:30:45\r\n"),
        )
        .unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        let result = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_change_vol_w(Some(cancel_volume_change_w));
                process_file(
                    &RealFs,
                    ar,
                    PK_EXTRACT,
                    Some(dir.path().join("out").to_string_lossy().into_owned()),
                    None,
                )
            })
            .unwrap()
        };
        close(handle);

        assert_eq!(result, E_EOPEN);
    }

    /// A redirected path that does not end with the entry's relative path must
    /// not replace the base directory; the mismatch is only logged.
    #[test]
    #[serial(volume_callback)]
    #[serial]
    fn test_volume_change_keeps_the_base_when_the_path_does_not_match() {
        let dir = tempfile::tempdir().unwrap();
        let relocated = dir.path().join("relocated");
        fs::create_dir_all(&relocated).unwrap();
        fs::write(relocated.join("1.jpg"), b"first").unwrap();

        let mut relocated_root = relocated.to_string_lossy().into_owned();
        relocated_root.push('\\');
        *RELOCATED_ROOT.lock().unwrap() = relocated_root.clone();

        let archive_path = dir.path().join("catalog.txt");
        fs::write(
            &archive_path,
            format!("{STALE_ROOT}\r\ntrip\\1.jpg\t5\t2024.1.15\t12:30:45\r\n"),
        )
        .unwrap();
        let mut open_result = 0;
        let handle = open_real(
            archive_path.to_string_lossy().into_owned(),
            &mut open_result,
        );
        assert_ne!(handle, 0, "open failed with {open_result}");

        // The callback returns a path whose tail is just "1.jpg", not
        // "trip\1.jpg", so it cannot be used as the new base directory.
        start_logging();
        let dest = dir.path().join("out");
        let dest_str = dest.to_string_lossy().into_owned();
        let (result, src_dir) = unsafe {
            with_archive(handle, |ar| {
                ar.next_entry().unwrap();
                ar.set_change_vol(Some(relocate_to_basename));
                let result = process_file(&RealFs, ar, PK_EXTRACT, Some(dest_str), None);
                (result, ar.src_dir.clone())
            })
            .unwrap()
        };
        close(handle);
        let log = stop_logging();
        *RELOCATED_ROOT.lock().unwrap() = String::new();

        assert_eq!(result, 0, "extraction failed with {result}");
        assert_eq!(
            src_dir, STALE_ROOT,
            "the base directory must stay unchanged"
        );
        assert!(
            log.contains("does not end with relative path"),
            "log missing base-directory warning:\n{log}"
        );
    }

    /// Redirect the stale base to the relocation root while dropping the
    /// directory part of the relative path.
    unsafe extern "system" fn relocate_to_basename(arc_name: *mut u8, _mode: i32) -> i32 {
        let asked = super::cstr(arc_name);
        let root = RELOCATED_ROOT.lock().unwrap().clone();
        let base = asked.rsplit('\\').next().unwrap_or(asked.as_str());
        super::copy_ansi(arc_name, MAX_PATH_ANSI, &format!("{root}{base}"));
        1
    }
}
