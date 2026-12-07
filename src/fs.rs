//! Filesystem abstraction used by the archive and packer code.
//!
//! Production code uses [`RealFs`], a thin wrapper over `std::fs` and the
//! existing temporary-file helper. Unit tests can substitute an in-memory
//! filesystem and inject I/O failures without touching the real disk.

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

impl Fs for RealFs {
    type Reader = BufReader<File>;
    type Writer = RealFsWriter;

    fn open_read(&self, path: &Path) -> io::Result<Self::Reader> {
        Ok(BufReader::new(File::open(path)?))
    }

    fn create_temp(&self, dir: &Path, prefix: &str) -> io::Result<(PathBuf, Self::Writer)> {
        let (path, file) = create_unique_temp(dir, prefix)?;
        Ok((PathBuf::from(path), RealFsWriter { file }))
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        let md = std::fs::metadata(path)?;
        Ok(FsMetadata {
            is_dir: md.is_dir(),
            len: md.len(),
            last_write_time: md.last_write_time(),
        })
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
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
pub(crate) use mem::MemFs;

/// In-memory filesystem for unit tests.
#[cfg(test)]
mod mem {
    use std::collections::{HashMap, HashSet};
    use std::io::{self, BufRead, Read, Write};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard};

    use super::{Fs, FsMetadata, FsWriter};

    /// Faults that a test can inject into an operation.
    #[derive(Default)]
    struct Faults {
        read_error_after: Option<usize>,
        write_error_after: Option<usize>,
        rename_error: bool,
        set_dos_time_error: bool,
        temp_error: bool,
    }

    #[derive(Default)]
    struct State {
        files: HashMap<PathBuf, Vec<u8>>,
        dirs: HashSet<PathBuf>,
        next_temp: u64,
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
            Self {
                state: Arc::new(Mutex::new(State::default())),
            }
        }

        fn lock(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Put a file directly into the in-memory filesystem.
        pub(crate) fn put_file(&self, path: impl Into<PathBuf>, data: impl Into<Vec<u8>>) {
            let path = path.into();
            let mut state = self.lock();
            if let Some(parent) = path.parent() {
                insert_dir_chain(&mut state.dirs, parent);
            }
            state.files.insert(path, data.into());
        }

        /// Return a copy of a file's contents.
        pub(crate) fn file(&self, path: impl AsRef<Path>) -> Option<Vec<u8>> {
            self.lock().files.get(path.as_ref()).cloned()
        }

        pub(crate) fn fail_read_after(&self, bytes: usize) {
            self.lock().faults.read_error_after = Some(bytes);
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

    impl Fs for MemFs {
        type Reader = MemReader;
        type Writer = MemWriter;

        fn open_read(&self, path: &Path) -> io::Result<Self::Reader> {
            let state = self.lock();
            let data = state.files.get(path).cloned().ok_or_else(|| not_found(path))?;
            Ok(MemReader {
                data,
                pos: 0,
                consumed: 0,
                read_error_after: state.faults.read_error_after,
            })
        }

        fn create_temp(&self, dir: &Path, prefix: &str) -> io::Result<(PathBuf, Self::Writer)> {
            let mut state = self.lock();
            if state.faults.temp_error {
                return Err(io::Error::other("injected temporary file error"));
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
            let path = dir.join(format!("{prefix}{n:08x}.tmp"));
            state.files.insert(path.clone(), Vec::new());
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
            let data = state.files.remove(from).ok_or_else(|| not_found(from))?;
            if let Some(parent) = to.parent() {
                insert_dir_chain(&mut state.dirs, parent);
            }
            state.files.insert(to.to_path_buf(), data);
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            let mut state = self.lock();
            state.files.remove(path).map(|_| ()).ok_or_else(|| not_found(path))
        }

        fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
            let state = self.lock();
            if let Some(data) = state.files.get(path) {
                return Ok(FsMetadata {
                    is_dir: false,
                    len: data.len() as u64,
                    last_write_time: 0,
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
        read_error_after: Option<usize>,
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
            if let Some(limit) = self.read_error_after {
                if self.consumed >= limit && self.pos < self.data.len() {
                    return Err(io::Error::other("injected read error"));
                }
                let end = self.data.len().min(self.pos + (limit - self.consumed));
                return Ok(&self.data[self.pos..end]);
            }
            Ok(&self.data[self.pos..])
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
                    let file = state.files.entry(self.path.clone()).or_default();
                    file.extend_from_slice(&buf[..allowed]);
                    self.written += allowed;
                    return Err(io::Error::other("injected write error"));
                }
                buf.len()
            } else {
                buf.len()
            };
            let file = state.files.entry(self.path.clone()).or_default();
            file.extend_from_slice(&buf[..written]);
            self.written += written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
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

    #[cfg(test)]
    mod tests {
        use std::io::{Read, Write};
        use std::path::Path;

        use crate::fs::{Fs, FsWriter, MemFs};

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
            fs.put_file(&file, b"0123456789");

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
            fs.put_file(&from, b"x");
            assert!(fs.rename(&from, &dir.join("to.txt")).is_err());

            fs.clear_faults();
            fs.fail_set_dos_time();
            let (_, mut writer) = fs.create_temp(dir, "pk").unwrap();
            assert!(writer.set_dos_time(0).is_err());

            fs.clear_faults();
            fs.fail_temp();
            assert!(fs.create_temp(dir, "pk").is_err());
        }
    }
}
