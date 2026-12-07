//! Unique temporary files placed next to their final destination.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many names to try before reporting that no free one was found.
const MAX_NAME_ATTEMPTS: u32 = 100;

static NAME_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Create a unique, empty temporary file inside `dir` and return its path
/// together with the open handle.
///
/// `prefix` seeds the generated name. The file is created in the destination
/// directory on purpose: a later `fs::rename` to the final name then stays on
/// the same volume and can replace an existing file atomically.
///
/// The name is generated here and claimed with `create_new`, so unlike
/// `GetTempFileNameW` the call is not limited to `MAX_PATH` directories, and a
/// name collision can never truncate an existing file. `dir` must already be in
/// the extended-length form (`\\?\...`) when its path is longer than
/// `MAX_PATH`; [`crate::fs::RealFs`] converts it before calling this function.
/// Drop the returned handle before renaming the file.
pub(crate) fn create_unique_temp(dir: &Path, prefix: &str) -> io::Result<(String, File)> {
    let prefix: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(3)
        .collect();
    // Time plus the process-wide counter gives a different seed to every call
    // and to every process that writes into the same directory.
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u32)
        .unwrap_or(0)
        ^ std::process::id();

    for attempt in 0..MAX_NAME_ATTEMPTS {
        let n = NAME_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!(
            "{}{:08x}.tmp",
            prefix,
            seed.wrapping_add(n).wrapping_add(attempt)
        );
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path.to_string_lossy().into_owned(), file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free temporary file name",
    ))
}

#[cfg(test)]
mod tests {
    use super::create_unique_temp;
    use crate::fs::{Fs, RealFs};
    use std::fs;

    #[test]
    fn creates_distinct_files_in_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (first, first_file) = create_unique_temp(dir.path(), "uc").unwrap();
        drop(first_file);
        let (second, second_file) = create_unique_temp(dir.path(), "uc").unwrap();
        drop(second_file);

        assert_ne!(first, second);
        assert!(fs::metadata(&first).unwrap().is_file());
        assert!(fs::metadata(&second).unwrap().is_file());
    }

    #[test]
    fn creates_file_next_to_a_long_destination_path() {
        let dir = tempfile::tempdir().unwrap();
        // `GetTempFileNameW` rejects a directory path longer than
        // MAX_PATH - 14 characters; this nested directory goes past that, and
        // the full path with the generated name goes past MAX_PATH as well.
        // RealFs opens the directory in the extended-length form, so the test
        // does not depend on the host lifting MAX_PATH for the process.
        let mut deep = dir.path().to_path_buf();
        for _ in 0..10 {
            deep.push("segment-longer-than-14");
        }
        RealFs.create_dir_all(&deep).unwrap();

        let (path, file) = RealFs.create_temp(&deep, "uc").unwrap();
        drop(file);

        assert!(
            path.as_os_str().len() > 260,
            "test path must exceed MAX_PATH: {}",
            path.display()
        );
        assert!(!RealFs.metadata(&path).unwrap().is_dir);
    }
}
