//! Filesystem abstraction used by the archive and packer code.
//!
//! Production code uses [`RealFs`], a thin wrapper over `std::fs` and the
//! existing temporary-file helper. Unit tests can substitute an in-memory
//! filesystem and inject I/O failures without touching the real disk.
//!
//! # Long paths
//!
//! The plugin runs inside the Total Commander process, which cannot be assumed
//! to be marked as long-path aware, so Win32 rejects every path longer than
//! `MAX_PATH` (260 characters) unless the path carries the extended-length
//! prefix. Packing and extraction build paths by joining the catalog's base
//! folder with entry names, so a deep tree or a deep destination folder can
//! exceed that limit. [`RealFs`] therefore hands absolute paths to `std::fs` in
//! the extended form (`\\?\C:\dir`, `\\?\UNC\server\share\dir`). Relative paths
//! are left alone: they are resolved against the current directory and this
//! plugin never builds long ones.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::dos_time::set_file_dos_time_by_handle;
use crate::temp_file::create_unique_temp;

/// The metadata fields the plugin needs from a filesystem entry.
pub(crate) struct FsMetadata {
    pub(crate) is_dir: bool,
    pub(crate) len: u64,
    pub(crate) last_write_time: u64,
}

/// Writer returned by [`Fs::create_temp`].
pub(crate) trait FsWriter: Write {
    /// Set the file modification time from DOS time.
    fn set_dos_time(&mut self, dos: i32) -> io::Result<()>;
}

/// Minimal filesystem interface used by the plugin.
pub(crate) trait Fs {
    type Reader: BufRead + Send + 'static;
    type Writer: FsWriter + Send;

    fn open_read(&self, path: &Path) -> io::Result<Self::Reader>;
    fn create_temp(&self, dir: &Path, prefix: &str) -> io::Result<(PathBuf, Self::Writer)>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn metadata(&self, path: &Path) -> io::Result<FsMetadata>;
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
}

/// Thin wrapper over the real Windows filesystem.
pub(crate) struct RealFs;

/// Writer for the real filesystem, backed by an open file handle.
pub(crate) struct RealFsWriter {
    file: File,
}

/// Convert an absolute path to the extended-length form accepted beyond
/// `MAX_PATH`.
///
/// * `C:\dir\file` becomes `\\?\C:\dir\file`.
/// * `\\server\share\dir` becomes `\\?\UNC\server\share\dir`.
///
/// The extended form bypasses Win32 path normalization, so separators are
/// converted to `\` here; a Windows file name cannot contain `/`, which makes
/// the conversion lossless. Paths that are already extended (`\\?\`), device
/// paths (`\\.\`), relative paths and paths containing `.` or `..` components
/// are returned unchanged: the last group needs the Win32 normalization that
/// the extended form disables. A non-Unicode path cannot be rebuilt without
/// loss and is also returned unchanged; all paths in this plugin come from Rust
/// strings, so that case does not occur in practice.
fn extended_path(path: &Path) -> Cow<'_, Path> {
    if !path.is_absolute() {
        return Cow::Borrowed(path);
    }
    let Some(text) = path.to_str() else {
        return Cow::Borrowed(path);
    };
    if text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
        return Cow::Borrowed(path);
    }
    let normalized = text.replace('/', "\\");
    if normalized
        .split('\\')
        .any(|component| component == "." || component == "..")
    {
        return Cow::Borrowed(path);
    }
    if let Some(unc) = normalized.strip_prefix(r"\\") {
        // \\server\share\dir -> \\?\UNC\server\share\dir
        return Cow::Owned(PathBuf::from(format!(r"\\?\UNC\{unc}")));
    }
    // C:\dir -> \\?\C:\dir (a drive-relative "C:dir" is not absolute and was
    // returned above).
    Cow::Owned(PathBuf::from(format!(r"\\?\{normalized}")))
}

impl Fs for RealFs {
    type Reader = BufReader<File>;
    type Writer = RealFsWriter;

    fn open_read(&self, path: &Path) -> io::Result<Self::Reader> {
        Ok(BufReader::new(File::open(extended_path(path).as_ref())?))
    }

    fn create_temp(&self, dir: &Path, prefix: &str) -> io::Result<(PathBuf, Self::Writer)> {
        let (path, file) = create_unique_temp(extended_path(dir).as_ref(), prefix)?;
        Ok((PathBuf::from(path), RealFsWriter { file }))
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(extended_path(from).as_ref(), extended_path(to).as_ref())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(extended_path(path).as_ref())
    }

    fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        let md = std::fs::metadata(extended_path(path).as_ref())?;
        Ok(FsMetadata {
            is_dir: md.is_dir(),
            len: md.len(),
            last_write_time: md.last_write_time(),
        })
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(extended_path(path).as_ref())
    }
}

impl Write for RealFsWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl FsWriter for RealFsWriter {
    fn set_dos_time(&mut self, dos: i32) -> io::Result<()> {
        set_file_dos_time_by_handle(&self.file, dos)
    }
}

#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use mem::{assert_no_temp_files, MemFs};

/// In-memory filesystem for unit tests.
#[cfg(test)]
mod mem {
    use std::collections::{HashMap, HashSet};
    use std::io::{self, BufRead, Read, Write};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::SystemTime;

    use super::{Fs, FsMetadata, FsWriter};

    /// Faults that a test can inject into an operation.
    #[derive(Default)]
    struct Faults {
        read_error_after: Option<usize>,
        read_interrupted_once: bool,
        open_read_error: bool,
        write_error_after: Option<usize>,
        rename_error: bool,
        set_dos_time_error: bool,
        temp_error: bool,
        flush_error: bool,
        remove_file_error: bool,
        temp_fail_after: Option<usize>,
        metadata_time_override: Option<u64>,
    }

    /// Stored file entry with content and metadata.
    #[derive(Clone)]
    struct FileEntry {
        data: Vec<u8>,
        last_write_time: SystemTime,
    }

    #[derive(Default)]
    struct State {
        files: HashMap<PathBuf, FileEntry>,
        dirs: HashSet<PathBuf>,
        next_temp: u64,
        temp_created: usize,
        faults: Faults,
    }

    /// In-memory filesystem backed by a shared map of file contents.
    pub(crate) struct MemFs {
        state: Arc<Mutex<State>>,
    }

    impl Default for MemFs {
        fn default() -> Self {
            Self::new()
        }
    }

    impl MemFs {
        pub(crate) fn new() -> Self {
            let state = Arc::new(Mutex::new(State::default()));
            // The current directory "." should always exist
            state.lock().unwrap().dirs.insert(PathBuf::from("."));
            Self { state }
        }

        fn lock(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Put a file directly into the in-memory filesystem with current time.
        pub(crate) fn put_file(&self, path: impl Into<PathBuf>, data: impl Into<Vec<u8>>) {
            let path = path.into();
            let mut state = self.lock();
            if let Some(parent) = path.parent() {
                insert_dir_chain(&mut state.dirs, parent);
            }
            state.files.insert(
                path,
                FileEntry {
                    data: data.into(),
                    last_write_time: SystemTime::now(),
                },
            );
        }

        /// Put a file with a specific modification time.
        pub(crate) fn put_file_with_time(
            &self,
            path: impl Into<PathBuf>,
            data: impl Into<Vec<u8>>,
            time: SystemTime,
        ) {
            let path = path.into();
            let mut state = self.lock();
            if let Some(parent) = path.parent() {
                insert_dir_chain(&mut state.dirs, parent);
            }
            state.files.insert(
                path,
                FileEntry {
                    data: data.into(),
                    last_write_time: time,
                },
            );
        }

        /// Return a copy of a file's contents.
        pub(crate) fn file(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
            self.lock().files.get(path.as_ref()).map(|e| e.data.clone())
        }

        /// Return a file's modification time.
        pub(crate) fn file_time(&self, path: impl AsRef<Path>) -> Option<SystemTime> {
            self.lock()
                .files
                .get(path.as_ref())
                .map(|e| e.last_write_time)
        }

        /// List all files in a directory (non-recursive).
        pub(crate) fn list_dir(&self, dir: &Path) -> Vec<PathBuf> {
            let state = self.lock();
            state
                .files
                .keys()
                .filter(|p| p.parent() == Some(dir))
                .cloned()
                .collect()
        }

        pub(crate) fn fail_read_after(&self, bytes: usize) {
            self.lock().faults.read_error_after = Some(bytes);
        }

        /// Make the first read of every newly opened reader return
        /// `ErrorKind::Interrupted` once, then succeed.
        pub(crate) fn fail_read_interrupted_once(&self) {
            self.lock().faults.read_interrupted_once = true;
        }

        /// Report this raw FILETIME value from [`Fs::metadata`] for files,
        /// regardless of the stored modification time.
        pub(crate) fn override_metadata_time(&self, filetime: u64) {
            self.lock().faults.metadata_time_override = Some(filetime);
        }

        /// Make every later [`Fs::open_read`] fail.
        pub(crate) fn fail_open_read(&self) {
            self.lock().faults.open_read_error = true;
        }

        pub(crate) fn fail_write_after(&self, bytes: usize) {
            self.lock().faults.write_error_after = Some(bytes);
        }

        pub(crate) fn fail_rename(&self) {
            self.lock().faults.rename_error = true;
        }

        pub(crate) fn fail_set_dos_time(&self) {
            self.lock().faults.set_dos_time_error = true;
        }

        pub(crate) fn fail_temp(&self) {
            self.lock().faults.temp_error = true;
        }

        /// Fail temporary file creation after N successful creations.
        pub(crate) fn fail_temp_after(&self, n: usize) {
            self.lock().faults.temp_fail_after = Some(n);
        }

        pub(crate) fn fail_flush(&self) {
            self.lock().faults.flush_error = true;
        }

        pub(crate) fn fail_remove_file(&self) {
            self.lock().faults.remove_file_error = true;
        }

        pub(crate) fn clear_faults(&self) {
            self.lock().faults = Faults::default();
        }
    }

    fn insert_dir_chain(dirs: &mut HashSet<PathBuf>, path: &Path) {
        let mut current = Some(path);
        while let Some(p) = current {
            dirs.insert(p.to_path_buf());
            current = p.parent();
        }
    }

    fn not_found(path: &Path) -> io::Error {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("no such file or directory: {}", path.display()),
        )
    }

    /// Convert a [`SystemTime`] to the FILETIME value the plugin reads from
    /// `MetadataExt::last_write_time`: 100 ns ticks since 1601-01-01 UTC.
    /// Times before the Unix epoch are clamped to the Unix epoch.
    fn systemtime_to_filetime(time: SystemTime) -> u64 {
        // 11644473600 s between 1601-01-01 and 1970-01-01, in 100 ns ticks.
        const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
        let nanos = time
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        nanos / 100 + UNIX_EPOCH_TICKS
    }

    impl Fs for MemFs {
        type Reader = MemReader;
        type Writer = MemWriter;

        fn open_read(&self, path: &Path) -> io::Result<Self::Reader> {
            let state = self.lock();
            if state.faults.open_read_error {
                return Err(io::Error::other("injected open_read error"));
            }
            let entry = state
                .files
                .get(path)
                .cloned()
                .ok_or_else(|| not_found(path))?;
            Ok(MemReader {
                data: entry.data,
                pos: 0,
                consumed: 0,
                read_error_limit: state.faults.read_error_after.unwrap_or(usize::MAX),
                interrupt_next_read: state.faults.read_interrupted_once,
            })
        }

        fn create_temp(&self, dir: &Path, prefix: &str) -> io::Result<(PathBuf, Self::Writer)> {
            let mut state = self.lock();
            if state.faults.temp_error {
                return Err(io::Error::other("injected temporary file error"));
            }
            // Check fail_after_n
            if let Some(limit) = state.faults.temp_fail_after {
                if state.temp_created >= limit {
                    return Err(io::Error::other("injected temporary file error after N"));
                }
            }
            if !state.dirs.contains(dir) {
                return Err(not_found(dir));
            }
            let prefix: String = prefix
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(3)
                .collect();
            let n = state.next_temp;
            state.next_temp += 1;
            state.temp_created += 1;
            let path = dir.join(format!("{prefix}{n:08x}.tmp"));
            let entry = FileEntry {
                data: Vec::new(),
                last_write_time: SystemTime::now(),
            };
            state.files.insert(path.clone(), entry);
            Ok((
                path.clone(),
                MemWriter {
                    state: Arc::clone(&self.state),
                    path,
                    written: 0,
                },
            ))
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            let mut state = self.lock();
            if state.faults.rename_error {
                return Err(io::Error::other("injected rename error"));
            }
            let entry = state.files.remove(from).ok_or_else(|| not_found(from))?;
            if let Some(parent) = to.parent() {
                insert_dir_chain(&mut state.dirs, parent);
            }
            state.files.insert(to.to_path_buf(), entry);
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            let mut state = self.lock();
            if state.faults.remove_file_error {
                return Err(io::Error::other("injected remove_file error"));
            }
            state
                .files
                .remove(path)
                .map(|_| ())
                .ok_or_else(|| not_found(path))
        }

        fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
            let state = self.lock();
            if let Some(entry) = state.files.get(path) {
                let last_write_time = match state.faults.metadata_time_override {
                    Some(filetime) => filetime,
                    None => systemtime_to_filetime(entry.last_write_time),
                };
                return Ok(FsMetadata {
                    is_dir: false,
                    len: entry.data.len() as u64,
                    last_write_time,
                });
            }
            if state.dirs.contains(path) {
                return Ok(FsMetadata {
                    is_dir: true,
                    len: 0,
                    last_write_time: 0,
                });
            }
            Err(not_found(path))
        }

        fn create_dir_all(&self, path: &Path) -> io::Result<()> {
            insert_dir_chain(&mut self.lock().dirs, path);
            Ok(())
        }
    }

    pub(crate) struct MemReader {
        data: Vec<u8>,
        pos: usize,
        consumed: usize,
        /// Byte offset at which reading starts to fail; `usize::MAX` never fails.
        read_error_limit: usize,
        /// Whether the next `fill_buf` must report `ErrorKind::Interrupted`.
        interrupt_next_read: bool,
    }

    impl Read for MemReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let available = self.fill_buf()?;
            let n = available.len().min(buf.len());
            buf[..n].copy_from_slice(&available[..n]);
            self.consume(n);
            Ok(n)
        }
    }

    impl BufRead for MemReader {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if self.interrupt_next_read {
                self.interrupt_next_read = false;
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "injected interrupted read",
                ));
            }
            let limit = self.read_error_limit;
            if limit == usize::MAX {
                return Ok(&self.data[self.pos..]);
            }
            if self.consumed >= limit && self.pos < self.data.len() {
                return Err(io::Error::other("injected read error"));
            }
            let end = self.data.len().min(self.pos + (limit - self.consumed));
            Ok(&self.data[self.pos..end])
        }

        fn consume(&mut self, amt: usize) {
            let amt = amt.min(self.data.len() - self.pos);
            self.pos += amt;
            self.consumed += amt;
        }
    }

    pub(crate) struct MemWriter {
        state: Arc<Mutex<State>>,
        path: PathBuf,
        written: usize,
    }

    impl Write for MemWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let written = if let Some(limit) = state.faults.write_error_after {
                let allowed = limit.saturating_sub(self.written);
                if buf.len() > allowed {
                    let entry = state
                        .files
                        .entry(self.path.clone())
                        .or_insert_with(|| FileEntry {
                            data: Vec::new(),
                            last_write_time: SystemTime::now(),
                        });
                    entry.data.extend_from_slice(&buf[..allowed]);
                    self.written += allowed;
                    return Err(io::Error::other("injected write error"));
                }
                buf.len()
            } else {
                buf.len()
            };
            let entry = state
                .files
                .entry(self.path.clone())
                .or_insert_with(|| FileEntry {
                    data: Vec::new(),
                    last_write_time: SystemTime::now(),
                });
            entry.data.extend_from_slice(&buf[..written]);
            self.written += written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.faults.flush_error {
                return Err(io::Error::other("injected flush error"));
            }
            Ok(())
        }
    }

    impl FsWriter for MemWriter {
        fn set_dos_time(&mut self, _dos: i32) -> io::Result<()> {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.faults.set_dos_time_error {
                return Err(io::Error::other("injected set_dos_time error"));
            }
            Ok(())
        }
    }

    /// Assert that no temporary files (pk*.tmp or uc*.tmp) remain in the given directory.
    #[cfg(test)]
    pub(crate) fn assert_no_temp_files(fs: &MemFs, dir: &Path) {
        let files = fs.list_dir(dir);
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy();
            assert!(
                !name.starts_with("pk") && !name.starts_with("uc"),
                "temporary file left behind: {}",
                name
            );
            assert!(
                !name.ends_with(".tmp"),
                "temporary file left behind: {}",
                name
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use std::io::{BufRead, Read, Write};
        use std::path::Path;
        use std::time::UNIX_EPOCH;

        use super::{assert_no_temp_files, Fs, FsWriter, MemFs};

        #[test]
        fn mem_fs_supports_basic_file_operations() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();

            let (tmp, mut writer) = fs.create_temp(dir, "pk").unwrap();
            writer.write_all(b"hello").unwrap();
            drop(writer);
            assert_eq!(fs.file(&tmp).as_deref(), Some(&b"hello"[..]));

            let final_path = dir.join("file.txt");
            fs.rename(&tmp, &final_path).unwrap();
            assert!(fs.file(&tmp).is_none());
            assert_eq!(fs.file(&final_path).as_deref(), Some(&b"hello"[..]));

            let mut reader = fs.open_read(&final_path).unwrap();
            let mut text = String::new();
            reader.read_to_string(&mut text).unwrap();
            assert_eq!(text, "hello");

            let md = fs.metadata(&final_path).unwrap();
            assert!(!md.is_dir);
            assert_eq!(md.len, 5);

            fs.remove_file(&final_path).unwrap();
            assert!(fs.open_read(&final_path).is_err());
        }

        #[test]
        fn mem_fs_reports_injected_failures() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let file = dir.join("data.bin");
            fs.put_file(file.clone(), b"0123456789");

            fs.fail_read_after(4);
            let mut reader = fs.open_read(&file).unwrap();
            let mut buf = Vec::new();
            assert!(reader.read_to_end(&mut buf).is_err());

            fs.clear_faults();
            fs.fail_write_after(3);
            let (_, mut writer) = fs.create_temp(dir, "pk").unwrap();
            assert!(writer.write_all(b"abcdef").is_err());

            fs.clear_faults();
            fs.fail_rename();
            let from = dir.join("from.txt");
            fs.put_file(from.clone(), b"x");
            assert!(fs.rename(&from, &dir.join("to.txt")).is_err());

            fs.clear_faults();
            fs.fail_set_dos_time();
            let (_, mut writer) = fs.create_temp(dir, "pk").unwrap();
            assert!(writer.set_dos_time(0).is_err());

            fs.clear_faults();
            fs.fail_temp();
            assert!(fs.create_temp(dir, "pk").is_err());
        }

        #[test]
        fn mem_fs_put_file_with_time_stores_modification_time() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();

            let fixed_time = UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
            fs.put_file_with_time(dir.join("timed.txt"), b"data", fixed_time);

            let stored_time = fs.file_time(dir.join("timed.txt")).unwrap();
            assert_eq!(stored_time, fixed_time);

            // Regular put_file uses current time
            fs.put_file(dir.join("regular.txt"), b"data");
            let regular_time = fs.file_time(dir.join("regular.txt")).unwrap();
            assert!(regular_time >= fixed_time);
        }

        #[test]
        fn mem_fs_metadata_reports_modification_time_as_filetime() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();

            // FILETIME counts 100 ns ticks since 1601-01-01, which is
            // 11644473600 s before the Unix epoch, so +1 s adds 10^7 ticks.
            let path = dir.join("timed.txt");
            fs.put_file_with_time(
                path.clone(),
                b"data",
                UNIX_EPOCH + std::time::Duration::from_secs(1),
            );
            assert_eq!(
                fs.metadata(&path).unwrap().last_write_time,
                11_644_473_601 * 10_000_000
            );

            // A time before the Unix epoch cannot be represented and is
            // clamped to the epoch itself.
            let ancient = dir.join("ancient.txt");
            fs.put_file_with_time(
                ancient.clone(),
                b"data",
                UNIX_EPOCH - std::time::Duration::from_secs(1),
            );
            assert_eq!(
                fs.metadata(&ancient).unwrap().last_write_time,
                11_644_473_600 * 10_000_000
            );
        }

        #[test]
        fn mem_fs_read_error_applies_only_to_readers_opened_afterwards() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let file = dir.join("data.bin");
            fs.put_file(file.clone(), b"0123456789");

            // A reader opened before the fault is not affected by it.
            let mut reader = fs.open_read(&file).unwrap();
            let mut buf = Vec::new();
            assert!(reader.read_to_end(&mut buf).is_ok());
            assert_eq!(buf, b"0123456789");

            // A reader opened afterwards fails once it reaches the limit.
            fs.fail_read_after(4);
            let mut reader2 = fs.open_read(&file).unwrap();
            let mut buf2 = Vec::new();
            assert!(reader2.read_to_end(&mut buf2).is_err());
        }

        #[test]
        fn mem_fs_fail_flush_injects_error() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();

            let (_, mut writer) = fs.create_temp(dir, "pk").unwrap();
            writer.write_all(b"data").unwrap();
            assert!(writer.flush().is_ok());

            fs.fail_flush();
            assert!(writer.flush().is_err());
        }

        #[test]
        fn mem_fs_fail_remove_file_injects_error() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let file1 = dir.join("file.txt");
            fs.put_file(file1.clone(), b"data");

            assert!(fs.remove_file(&file1).is_ok());
            assert!(fs.file(&file1).is_none());

            let file2 = dir.join("file2.txt");
            fs.put_file(file2.clone(), b"data");
            fs.fail_remove_file();
            assert!(fs.remove_file(&file2).is_err());
            assert!(fs.file(&file2).is_some());
        }

        #[test]
        fn mem_fs_fail_temp_after_n_allows_first_n() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();

            fs.fail_temp_after(2);

            // First two should succeed
            let (p1, _) = fs.create_temp(dir, "pk").unwrap();
            let (p2, _) = fs.create_temp(dir, "pk").unwrap();
            assert!(fs.file(&p1).is_some());
            assert!(fs.file(&p2).is_some());

            // Third should fail
            assert!(fs.create_temp(dir, "pk").is_err());
        }

        #[test]
        fn mem_fs_list_dir_returns_files_in_directory() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            fs.put_file(dir.join("a.txt"), b"1");
            fs.put_file(dir.join("b.txt"), b"2");

            let subdir = dir.join("sub");
            fs.create_dir_all(&subdir).unwrap();
            fs.put_file(subdir.join("c.txt"), b"3");

            let files = fs.list_dir(dir);
            assert_eq!(files.len(), 2);
            let names: Vec<_> = files
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
                .collect();
            assert!(names.contains(&"a.txt".to_string()));
            assert!(names.contains(&"b.txt".to_string()));

            let sub_files = fs.list_dir(&subdir);
            assert_eq!(sub_files.len(), 1);
            assert_eq!(sub_files[0].file_name().unwrap(), "c.txt");
        }

        #[test]
        fn mem_fs_assert_no_temp_files_passes_when_clean() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            fs.put_file(dir.join("normal.txt"), b"data");

            // Should not panic
            assert_no_temp_files(&fs, dir);
        }

        #[test]
        #[should_panic(expected = "temporary file left behind")]
        fn mem_fs_assert_no_temp_files_detects_pk_tmp() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            fs.put_file(dir.join("pk123.tmp"), b"temp");

            assert_no_temp_files(&fs, dir);
        }

        #[test]
        #[should_panic(expected = "temporary file left behind")]
        fn mem_fs_assert_no_temp_files_detects_uc_tmp() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            fs.put_file(dir.join("uc456.tmp"), b"temp");

            assert_no_temp_files(&fs, dir);
        }

        #[test]
        fn mem_fs_default_matches_new() {
            let fs = MemFs::default();
            // `new` always registers the current directory, so a relative
            // temp file can be created in it.
            assert!(fs.create_temp(Path::new("."), "pk").is_ok());
        }

        #[test]
        fn mem_fs_put_file_accepts_a_path_without_parent() {
            // The root of the in-memory filesystem has no parent directory to
            // create, so the directory chain is left alone.
            let fs = MemFs::new();
            fs.put_file("", b"root");
            fs.put_file_with_time("", b"root2", UNIX_EPOCH);

            assert_eq!(fs.file("").as_deref(), Some(&b"root2"[..]));
            assert_eq!(fs.file_time("").unwrap(), UNIX_EPOCH);
        }

        #[test]
        fn mem_fs_reports_missing_directory_and_files() {
            let fs = MemFs::new();

            // Temporary file creation requires the directory to exist.
            let err = fs
                .create_temp(Path::new("missing"), "pk")
                .err()
                .expect("temporary file must not be created");
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound);

            // Removing an unknown file reports the missing path.
            let err = fs.remove_file(Path::new("missing.txt")).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        }

        #[test]
        fn mem_fs_rename_accepts_a_target_without_parent() {
            let fs = MemFs::new();
            fs.put_file("from.txt", b"data");

            // A bare file name has no parent directory to register.
            fs.rename(Path::new("from.txt"), Path::new("")).unwrap();
            assert!(fs.file("from.txt").is_none());
            assert_eq!(fs.file("").as_deref(), Some(&b"data"[..]));
        }

        #[test]
        fn mem_writer_recreates_a_removed_temp_file() {
            // A writer keeps writing to its own path even after the file was
            // removed behind its back.
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let (tmp, mut writer) = fs.create_temp(dir, "pk").unwrap();
            fs.remove_file(&tmp).unwrap();
            assert!(fs.file(&tmp).is_none());

            writer.write_all(b"recreated").unwrap();
            assert_eq!(fs.file(&tmp).as_deref(), Some(&b"recreated"[..]));
        }

        #[test]
        fn mem_writer_recreates_a_removed_temp_file_on_a_write_error() {
            // The same recovery is needed when the injected write error fires:
            // the partial data still has to be stored.
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let (tmp, mut writer) = fs.create_temp(dir, "pk").unwrap();
            fs.remove_file(&tmp).unwrap();
            fs.fail_write_after(2);

            let err = writer.write_all(b"abcdef").unwrap_err();
            assert_eq!(err.to_string(), "injected write error");
            assert_eq!(fs.file(&tmp).as_deref(), Some(&b"ab"[..]));
        }

        #[test]
        fn mem_writer_set_dos_time_succeeds_without_fault() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let (_, mut writer) = fs.create_temp(dir, "pk").unwrap();
            assert!(writer.set_dos_time(0).is_ok());
        }

        #[test]
        fn mem_fs_read_can_report_a_single_interruption() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let file = dir.join("data.bin");
            fs.put_file(file.clone(), b"0123456789");
            fs.fail_read_interrupted_once();

            let mut reader = fs.open_read(&file).unwrap();
            let err = reader.fill_buf().unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);

            // The fault is consumed by the first read only.
            let mut buf = Vec::new();
            reader.read_to_end(&mut buf).unwrap();
            assert_eq!(buf, b"0123456789");
        }

        #[test]
        fn mem_fs_can_report_an_arbitrary_metadata_time() {
            let fs = MemFs::new();
            let dir = Path::new("root");
            fs.create_dir_all(dir).unwrap();
            let file = dir.join("data.bin");
            fs.put_file(file.clone(), b"x");

            // A value outside the FILETIME range must reach the caller as is,
            // so callers that convert it can be tested on the failure path.
            fs.override_metadata_time(u64::MAX);
            assert_eq!(fs.metadata(&file).unwrap().last_write_time, u64::MAX);

            // Directories keep their synthetic zero time.
            assert_eq!(fs.metadata(dir).unwrap().last_write_time, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};

    use super::{extended_path, Fs, RealFs};

    /// Build a path longer than `MAX_PATH` under `root`, keeping every
    /// component well below the per-component limit.
    fn path_beyond_max_path(root: &Path) -> PathBuf {
        let mut dir = root.to_path_buf();
        while dir.as_os_str().len() <= 260 {
            dir.push("segment-longer-than-14");
        }
        dir
    }

    #[test]
    fn extended_path_prefixes_drive_absolute_paths() {
        assert_eq!(
            extended_path(Path::new(r"C:\dir\file.txt")).as_ref(),
            Path::new(r"\\?\C:\dir\file.txt")
        );
        assert_eq!(
            extended_path(Path::new(r"d:\dir")).as_ref(),
            Path::new(r"\\?\d:\dir")
        );
    }

    #[test]
    fn extended_path_prefixes_unc_paths() {
        assert_eq!(
            extended_path(Path::new(r"\\server\share\dir\file.txt")).as_ref(),
            Path::new(r"\\?\UNC\server\share\dir\file.txt")
        );
    }

    #[test]
    fn extended_path_normalizes_separators() {
        // The extended form is passed to Win32 as is, so forward slashes must
        // become backslashes first.
        assert_eq!(
            extended_path(Path::new("C:/dir/file.txt")).as_ref(),
            Path::new(r"\\?\C:\dir\file.txt")
        );
        assert_eq!(
            extended_path(Path::new("//server/share/dir")).as_ref(),
            Path::new(r"\\?\UNC\server\share\dir")
        );
    }

    #[test]
    fn extended_path_keeps_relative_and_extended_paths() {
        for path in [
            // Relative paths are resolved against the current directory.
            r"dir\file.txt",
            ".",
            r"..\dir",
            // Drive-relative path: "C:dir" is not "C:\dir".
            r"C:dir\file",
            // Rooted path without a drive: cannot be extended safely.
            r"\dir\file",
            // Already extended or a device path.
            r"\\?\C:\dir",
            r"\\?\UNC\server\share\dir",
            r"\\.\C:\dir",
            // "." and ".." need the Win32 normalization the extended form
            // disables.
            r"C:\dir\.\file.txt",
            r"C:\dir\..\file.txt",
        ] {
            assert_eq!(
                extended_path(Path::new(path)).as_ref(),
                Path::new(path),
                "path must be left unchanged: {path}"
            );
        }
    }

    #[test]
    fn extended_path_keeps_a_non_unicode_path() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        // A lone surrogate has no UTF-8 representation, so the path cannot be
        // rebuilt as an extended-length string and must be left alone.
        let wide: Vec<u16> = "C:\\dir\\".encode_utf16().chain([0xD800]).collect();
        let path = PathBuf::from(OsString::from_wide(&wide));
        assert!(path.is_absolute(), "test path must be absolute");
        assert!(path.to_str().is_none(), "test path must not be UTF-8");
        assert_eq!(extended_path(&path).as_ref(), path.as_path());
    }

    #[test]
    fn real_fs_round_trips_a_path_beyond_max_path() {
        let root = tempfile::tempdir().unwrap();
        let deep = path_beyond_max_path(root.path());
        assert!(
            deep.as_os_str().len() > 260,
            "test path must exceed MAX_PATH: {}",
            deep.display()
        );

        RealFs.create_dir_all(&deep).unwrap();

        // Directory entries from a catalog end with a separator, so the same
        // call must also accept a trailing backslash.
        let nested_with_separator = format!("{}\\", deep.join("nested").display());
        RealFs
            .create_dir_all(Path::new(&nested_with_separator))
            .unwrap();
        assert!(
            RealFs
                .metadata(Path::new(&nested_with_separator))
                .unwrap()
                .is_dir
        );

        let (tmp_path, mut writer) = RealFs.create_temp(&deep, "uc").unwrap();
        writer.write_all(b"payload").unwrap();
        writer.flush().unwrap();
        drop(writer);

        let target = deep.join("result.txt");
        RealFs.rename(&tmp_path, &target).unwrap();

        let md = RealFs.metadata(&target).unwrap();
        assert!(!md.is_dir);
        assert_eq!(md.len, 7);

        let mut reader = RealFs.open_read(&target).unwrap();
        let mut content = Vec::new();
        reader.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"payload");

        RealFs.remove_file(&target).unwrap();
        assert!(RealFs.metadata(&target).is_err());
    }
}
