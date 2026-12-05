//! Unique temporary files placed next to their final destination.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::GetTempFileNameW;

use crate::ffi::MAX_PATH_WIDE;

/// Create a unique, zero-length temporary file inside `dir` and return its path.
///
/// `prefix` seeds the generated name (Windows uses at most its first three
/// characters). The file is created in the destination directory on purpose:
/// a later `fs::rename` to the final name then stays on the same volume and can
/// replace an existing file atomically.
pub(crate) fn create_unique_temp(dir: &Path, prefix: &str) -> io::Result<String> {
    let dir_w: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let prefix_w: Vec<u16> = prefix.encode_utf16().chain(std::iter::once(0)).collect();
    let mut name = [0u16; MAX_PATH_WIDE];
    // Returns the unique number used in the name, or zero on failure.
    if unsafe { GetTempFileNameW(dir_w.as_ptr(), prefix_w.as_ptr(), 0, name.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(MAX_PATH_WIDE);
    Ok(String::from_utf16_lossy(&name[..len]))
}
