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
    create_unique_temp_with(dir, prefix, current_seed(), &NAME_COUNTER)
}

/// Time plus the process-wide counter gives a different seed to every call
/// and to every process that writes into the same directory.
fn current_seed() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u32)
        .unwrap_or(0)
        ^ std::process::id()
}

/// Implementation of [`create_unique_temp`] with an explicit seed and counter,
/// so the collision handling can be tested deterministically.
fn create_unique_temp_with(
    dir: &Path,
    prefix: &str,
    seed: u32,
    counter: &AtomicU32,
) -> io::Result<(String, File)> {
    let prefix: String = prefix
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(3)
        .collect();

    for attempt in 0..MAX_NAME_ATTEMPTS {
        let n = counter.fetch_add(1, Ordering::Relaxed);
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
    use super::{create_unique_temp, create_unique_temp_with, MAX_NAME_ATTEMPTS};
    use crate::fs::{Fs, RealFs};
    use std::fs;
    use std::sync::atomic::AtomicU32;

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

    #[test]
    fn prefix_is_reduced_to_alphanumerics() {
        let dir = tempfile::tempdir().unwrap();
        let (path, file) = create_unique_temp(dir.path(), "u-c!x").unwrap();
        drop(file);

        let name = std::path::Path::new(&path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            name.starts_with("ucx"),
            "prefix must keep only alphanumerics: {name}"
        );
    }

    #[test]
    fn reports_a_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("no-such-dir");
        let err = create_unique_temp(&missing, "uc")
            .expect_err("creating a temporary file in a missing directory must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    /// An existing file with the generated name is skipped and the next name is
    /// tried, without touching the existing file.
    #[test]
    fn skips_an_existing_name() {
        let dir = tempfile::tempdir().unwrap();
        let seed = 0x1234_5678u32;
        let counter = AtomicU32::new(0);

        // The first attempt uses `seed + 0 + 0`.
        let occupied = dir.path().join(format!("uc{seed:08x}.tmp"));
        fs::write(&occupied, b"occupied").unwrap();

        let (path, file) = create_unique_temp_with(dir.path(), "uc", seed, &counter).unwrap();
        drop(file);

        assert_ne!(
            std::path::Path::new(&path),
            occupied.as_path(),
            "the occupied name must be skipped"
        );
        assert_eq!(fs::read(&occupied).unwrap(), b"occupied");
    }

    /// A directory where every candidate name is taken reports a clear error
    /// instead of looping forever.
    #[test]
    fn reports_exhausted_names() {
        let dir = tempfile::tempdir().unwrap();
        let seed = 0x0BAD_F00Du32;
        let counter = AtomicU32::new(0);

        // Attempt `i` uses `seed + i + i`, because the counter advances by one
        // per attempt.
        for attempt in 0..MAX_NAME_ATTEMPTS {
            let name = format!("uc{:08x}.tmp", seed.wrapping_add(attempt * 2));
            fs::write(dir.path().join(name), b"occupied").unwrap();
        }

        let err = create_unique_temp_with(dir.path(), "uc", seed, &counter)
            .expect_err("all candidate names are taken");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(err.to_string(), "no free temporary file name");
    }
}
