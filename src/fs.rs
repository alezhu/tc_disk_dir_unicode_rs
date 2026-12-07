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
    type Reader: BufRead + Send;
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
