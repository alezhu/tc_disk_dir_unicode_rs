//! Exported WCX plugin functions (ANSI and Unicode).
//!
//! Intentionally thin layer: only marshaling "raw" Total Commander
//! pointers to Rust types and back. All logic is in `archive`, `pack`,
//! `dos_time`, `encoding`.

use std::panic;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION};

use crate::archive::{
    close, fill_header, fill_header_ex, fill_header_ex_w, open_real, process_file, with_archive,
};
use crate::encoding::{ansi_list, cstr, opt_cstr, opt_wstr, wide, wide_list, wstr};
use crate::fs::RealFs;
use crate::logging::init;
use crate::pack;
use crate::wcxhead::*;
use crate::{log_debug, log_err};

/// Catch panics in FFI functions to prevent aborting Total Commander process.
/// Returns a default error value on panic.
///
/// Requires `panic = "unwind"` (see `[profile.release]` in `Cargo.toml`);
/// with `panic = "abort"` `catch_unwind` is a no-op.
macro_rules! ffi_catch {
    ($body:expr, $on_panic:expr) => {
        match panic::catch_unwind(panic::AssertUnwindSafe(|| $body)) {
            Ok(res) => res,
            Err(_) => {
                log_err!("FFI function panicked, returning error");
                $on_panic
            }
        }
    };
}

// ------------------------------------------------------ export: ANSI

#[no_mangle]
pub unsafe extern "system" fn OpenArchive(data: *mut OpenArchiveData) -> Handle {
    ffi_catch!(
        {
            init();
            if data.is_null() {
                log_debug!("OpenArchive: null data pointer");
                return 0;
            }
            let d = &mut *data;
            // Total Commander always supplies a name, but a null pointer must not
            // reach the C-string reader.
            let name = opt_cstr(d.arc_name).unwrap_or_default();
            log_debug!("OpenArchive: arc_name={:?}", name);
            let mut open_result = 0;
            let h = open_real(name, &mut open_result);
            // Per WCX spec open_result = 0 on success, else error code.
            let open_result_val = if h == 0 { open_result } else { 0 };
            d.open_result = open_result_val;
            log_debug!("OpenArchive: handle={}, open_result={}", h, open_result_val);
            h
        },
        0
    )
}

#[no_mangle]
pub unsafe extern "system" fn CloseArchive(h: Handle) -> i32 {
    ffi_catch!(
        {
            close(h);
            0
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeader(h: Handle, data: *mut HeaderData) -> i32 {
    ffi_catch!(
        {
            if data.is_null() {
                log_debug!("ReadHeader: null data pointer");
                return E_BAD_DATA;
            }
            with_archive(h, |ar| {
                let e = match ar.next_entry() {
                    Ok(e) => e,
                    Err(c) => return c,
                };
                fill_header(data, ar.name(), &e);
                0
            })
            .unwrap_or(E_BAD_ARCHIVE)
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeaderEx(h: Handle, data: *mut HeaderDataEx) -> i32 {
    ffi_catch!(
        {
            if data.is_null() {
                log_debug!("ReadHeaderEx: null data pointer");
                return E_BAD_DATA;
            }
            with_archive(h, |ar| {
                let e = match ar.next_entry() {
                    Ok(e) => e,
                    Err(c) => return c,
                };
                fill_header_ex(data, ar.name(), &e);
                0
            })
            .unwrap_or(E_BAD_ARCHIVE)
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn ProcessFile(
    h: Handle,
    operation: i32,
    dest_path: *const u8,
    dest_name: *const u8,
) -> i32 {
    ffi_catch!(
        {
            with_archive(h, |ar| {
                process_file(
                    &RealFs,
                    ar,
                    operation,
                    opt_cstr(dest_path),
                    opt_cstr(dest_name),
                )
            })
            .unwrap_or(E_BAD_ARCHIVE)
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn SetChangeVolProc(h: Handle, proc_: Option<ChangeVolProc>) -> i32 {
    ffi_catch!(
        {
            with_archive(h, |ar| {
                ar.set_change_vol(proc_);
            });
            0
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn SetProcessDataProc(h: Handle, proc_: Option<ProcessDataProc>) -> i32 {
    ffi_catch!(
        {
            if h == -1 {
                pack::set_process_data(proc_);
            } else {
                with_archive(h, |ar| {
                    ar.set_process_data(proc_);
                });
            }
            0
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn PackFiles(
    packed_file: *const u8,
    _sub_path: *const u8,
    src_path: *const u8,
    add_list: *const u8,
    _flags: i32,
) -> i32 {
    // Note: _flags may contain PK_PACK_MOVE_FILES (1) when the user presses F6 (Move)
    // in Total Commander. This plugin creates text catalogs, not archives, so it does
    // not delete original files. For directories this is safe (originals stay), but a
    // user invoking Move may expect files to be moved. The flag is intentionally ignored.
    ffi_catch!(
        {
            init();
            if packed_file.is_null() {
                log_debug!("PackFiles: null packed_file pointer");
                return E_BAD_DATA;
            }
            let src = opt_cstr(src_path).unwrap_or_default();
            pack::pack_files(&RealFs, &cstr(packed_file), &src, &ansi_list(add_list))
        },
        E_NOT_SUPPORTED
    )
}

#[no_mangle]
pub unsafe extern "system" fn DeleteFiles(_packed_file: *const u8, _delete_list: *const u8) -> i32 {
    ffi_catch!({ E_NOT_SUPPORTED }, E_NOT_SUPPORTED)
}

// --------------------------------------------------- export: Unicode

#[no_mangle]
pub unsafe extern "system" fn OpenArchiveW(data: *mut OpenArchiveDataW) -> Handle {
    ffi_catch!(
        {
            init();
            if data.is_null() {
                log_debug!("OpenArchiveW: null data pointer");
                return 0;
            }
            let d = &mut *data;
            // Total Commander always supplies a name, but a null pointer must not
            // reach the C-string reader.
            let name = opt_wstr(d.arc_name).unwrap_or_default();
            log_debug!("OpenArchiveW: arc_name={:?}", name);
            let mut open_result = 0;
            let h = open_real(name, &mut open_result);
            let open_result_val = if h == 0 { open_result } else { 0 };
            d.open_result = open_result_val;
            log_debug!(
                "OpenArchiveW: handle={}, open_result={}",
                h,
                open_result_val
            );
            h
        },
        0
    )
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeaderExW(h: Handle, data: *mut HeaderDataExW) -> i32 {
    ffi_catch!(
        {
            if data.is_null() {
                log_debug!("ReadHeaderExW: null data pointer");
                return E_BAD_DATA;
            }
            with_archive(h, |ar| {
                let e = match ar.next_entry() {
                    Ok(e) => e,
                    Err(c) => return c,
                };
                fill_header_ex_w(data, ar.name(), &e);
                0
            })
            .unwrap_or(E_BAD_ARCHIVE)
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn ProcessFileW(
    h: Handle,
    operation: i32,
    dest_path: *const u16,
    dest_name: *const u16,
) -> i32 {
    ffi_catch!(
        {
            with_archive(h, |ar| {
                process_file(
                    &RealFs,
                    ar,
                    operation,
                    opt_wstr(dest_path),
                    opt_wstr(dest_name),
                )
            })
            .unwrap_or(E_BAD_ARCHIVE)
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn SetChangeVolProcW(h: Handle, proc_: Option<ChangeVolProcW>) -> i32 {
    ffi_catch!(
        {
            with_archive(h, |ar| {
                ar.set_change_vol_w(proc_);
            });
            0
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn SetProcessDataProcW(
    h: Handle,
    proc_: Option<ProcessDataProcW>,
) -> i32 {
    ffi_catch!(
        {
            if h == -1 {
                pack::set_process_data_w(proc_);
            } else {
                with_archive(h, |ar| {
                    ar.set_process_data_w(proc_);
                });
            }
            0
        },
        E_BAD_ARCHIVE
    )
}

#[no_mangle]
pub unsafe extern "system" fn PackFilesW(
    packed_file: *const u16,
    _sub_path: *const u16,
    src_path: *const u16,
    add_list: *const u16,
    _flags: i32,
) -> i32 {
    // Note: _flags may contain PK_PACK_MOVE_FILES (1) when the user presses F6 (Move)
    // in Total Commander. This plugin creates text catalogs, not archives, so it does
    // not delete original files. For directories this is safe (originals stay), but a
    // user invoking Move may expect files to be moved. The flag is intentionally ignored.
    ffi_catch!(
        {
            init();
            if packed_file.is_null() {
                log_debug!("PackFilesW: null packed_file pointer");
                return E_BAD_DATA;
            }
            let src = opt_wstr(src_path).unwrap_or_default();
            pack::pack_files(&RealFs, &wstr(packed_file), &src, &wide_list(add_list))
        },
        E_NOT_SUPPORTED
    )
}

#[no_mangle]
pub unsafe extern "system" fn DeleteFilesW(
    _packed_file: *const u16,
    _delete_list: *const u16,
) -> i32 {
    ffi_catch!({ E_NOT_SUPPORTED }, E_NOT_SUPPORTED)
}

// --------------------------------------- export: no Unicode versions

#[no_mangle]
pub unsafe extern "system" fn GetPackerCaps() -> i32 {
    ffi_catch!({ PK_CAPS_NEW | PK_CAPS_MULTIPLE | PK_CAPS_OPTIONS }, 0)
}

#[no_mangle]
pub unsafe extern "system" fn ConfigurePacker(parent: HWND, _dll_instance: isize) {
    ffi_catch!(
        {
            let text = wide("Diskdir plugin, Copyright © 1999-2012 by Christian Ghisler\nRust unicode port © 2026 by Alexandr Zhuravlev ");
            let title = wide("About diskdir unicode");
            MessageBoxW(parent, text.as_ptr(), title.as_ptr(), MB_ICONINFORMATION);
        },
        ()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use tempfile::TempDir;

    fn open_data(arc_name: *const u8) -> OpenArchiveData {
        OpenArchiveData {
            arc_name,
            open_mode: 0,
            open_result: 0,
            cmt_buf: std::ptr::null_mut(),
            cmt_buf_size: 0,
            cmt_size: 0,
            cmt_state: 0,
        }
    }

    fn open_data_w(arc_name: *const u16) -> OpenArchiveDataW {
        OpenArchiveDataW {
            arc_name,
            open_mode: 0,
            open_result: 0,
            cmt_buf: std::ptr::null_mut(),
            cmt_buf_size: 0,
            cmt_size: 0,
            cmt_state: 0,
        }
    }

    /// Read the packed `open_result` field without forming an unaligned reference.
    fn open_result_of(field: *const i32) -> i32 {
        unsafe { std::ptr::read_unaligned(field) }
    }

    #[test]
    #[serial]
    fn open_archive_handles_null_arc_name() {
        let mut data = open_data(std::ptr::null());
        let h = unsafe { OpenArchive(&mut data) };
        assert_eq!(h, 0, "null arc_name must not produce a handle");
        let open_result = open_result_of(std::ptr::addr_of!(data.open_result));
        assert_eq!(
            open_result, E_EOPEN,
            "null arc_name must report an open error"
        );
    }

    #[test]
    #[serial]
    fn open_archive_w_handles_null_arc_name() {
        let mut data = open_data_w(std::ptr::null());
        let h = unsafe { OpenArchiveW(&mut data) };
        assert_eq!(h, 0, "null arc_name must not produce a handle");
        let open_result = open_result_of(std::ptr::addr_of!(data.open_result));
        assert_eq!(
            open_result, E_EOPEN,
            "null arc_name must report an open error"
        );
    }

    #[test]
    #[serial]
    fn open_archive_opens_existing_catalog() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "test.txt\t123\t2024.01.15\t12:30:45\r\n").unwrap();

        let mut name = crate::encoding::string_to_ansi(&path.to_string_lossy());
        name.push(0);
        let mut data = open_data(name.as_ptr());
        let h = unsafe { OpenArchive(&mut data) };
        let open_result = open_result_of(std::ptr::addr_of!(data.open_result));
        assert_ne!(h, 0, "valid catalog must open, open_result={}", open_result);
        unsafe { CloseArchive(h) };
    }

    #[test]
    #[serial]
    fn open_archive_w_opens_existing_catalog() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "test.txt\t123\t2024.01.15\t12:30:45\r\n").unwrap();

        let name = wide(&path.to_string_lossy());
        let mut data = open_data_w(name.as_ptr());
        let h = unsafe { OpenArchiveW(&mut data) };
        let open_result = open_result_of(std::ptr::addr_of!(data.open_result));
        assert_ne!(h, 0, "valid catalog must open, open_result={}", open_result);
        unsafe { CloseArchive(h) };
    }
}
