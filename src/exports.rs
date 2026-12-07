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

/// Run an FFI body, catching panics so a bug in the plugin cannot abort the
/// Total Commander process. Returns `on_panic` if the body panicked.
///
/// Requires `panic = "unwind"` (see `[profile.release]` in `Cargo.toml`);
/// with `panic = "abort"` `catch_unwind` is a no-op.
fn ffi_guard<T>(on_panic: T, body: impl FnOnce() -> T) -> T {
    match panic::catch_unwind(panic::AssertUnwindSafe(body)) {
        Ok(res) => res,
        Err(_) => {
            log_err!("FFI function panicked, returning error");
            on_panic
        }
    }
}

/// Shared body of the ANSI and Unicode OpenArchive exports: opens the catalog
/// and returns (handle, open_result). `name` is `None` when the data pointer
/// was unreadable.
fn open_archive_impl(name: Option<String>, log_name: &str) -> (Handle, i32) {
    init();
    let name = name.unwrap_or_default();
    log_debug!("{}: arc_name={:?}", log_name, name);
    let mut open_result = 0;
    let h = open_real(name, &mut open_result);
    // Per WCX spec open_result = 0 on success, else error code.
    let open_result_val = if h == 0 { open_result } else { 0 };
    log_debug!(
        "{}: handle={}, open_result={}",
        log_name,
        h,
        open_result_val
    );
    (h, open_result_val)
}

/// Shared body of the header-reading exports (ReadHeader / ReadHeaderEx /
/// ReadHeaderExW). `fill` writes the entry into the caller-provided struct.
fn read_header_impl<D>(
    h: Handle,
    data: *mut D,
    log_name: &str,
    fill: impl FnOnce(&crate::archive::Archive, *mut D, &crate::archive::Entry),
) -> i32 {
    if data.is_null() {
        log_debug!("{}: null data pointer", log_name);
        return E_BAD_DATA;
    }
    with_archive(h, |ar| {
        let e = match ar.next_entry() {
            Ok(e) => e,
            Err(c) => return c,
        };
        fill(ar, data, &e);
        0
    })
    .unwrap_or(E_BAD_ARCHIVE)
}

/// Shared body of the ProcessFile exports.
fn process_file_impl(
    h: Handle,
    operation: i32,
    dest_path: Option<String>,
    dest_name: Option<String>,
) -> i32 {
    with_archive(h, |ar| unsafe {
        process_file(&RealFs, ar, operation, dest_path, dest_name)
    })
    .unwrap_or(E_BAD_ARCHIVE)
}

/// Shared body of the PackFiles exports. `packed_file` is `None` when the
/// pointer was null or unreadable.
fn pack_files_impl(
    packed_file: Option<String>,
    src_path: Option<String>,
    add_list: Vec<String>,
    log_name: &str,
) -> i32 {
    init();
    let Some(packed_file) = packed_file else {
        log_debug!("{}: null packed_file pointer", log_name);
        return E_BAD_DATA;
    };
    pack::pack_files(
        &RealFs,
        &packed_file,
        &src_path.unwrap_or_default(),
        &add_list,
    )
}

/// Shared body of the callback-setter exports: applies `apply_archive` to the
/// archive handle (a no-op for unknown/invalid handles).
fn set_callback_impl(h: Handle, apply_archive: impl FnOnce(&mut crate::archive::Archive)) -> i32 {
    with_archive(h, apply_archive);
    0
}

/// Shared body of the `SetProcessDataProc` exports, which also handle the
/// packer pseudo-handle (-1).
fn set_process_data_impl(
    h: Handle,
    apply_archive: impl FnOnce(&mut crate::archive::Archive),
    apply_packer: impl FnOnce(),
) -> i32 {
    if h == -1 {
        apply_packer();
    } else {
        with_archive(h, apply_archive);
    }
    0
}

// ------------------------------------------------------ export: ANSI

#[no_mangle]
pub unsafe extern "system" fn OpenArchive(data: *mut OpenArchiveData) -> Handle {
    ffi_guard(0, || {
        if data.is_null() {
            log_debug!("OpenArchive: null data pointer");
            return 0;
        }
        let d = &mut *data;
        // Total Commander always supplies a name, but a null pointer must not
        // reach the C-string reader.
        let (h, open_result) = open_archive_impl(opt_cstr(d.arc_name), "OpenArchive");
        d.open_result = open_result;
        h
    })
}

#[no_mangle]
pub unsafe extern "system" fn CloseArchive(h: Handle) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        close(h);
        0
    })
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeader(h: Handle, data: *mut HeaderData) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        read_header_impl(h, data, "ReadHeader", |ar, data, e| {
            fill_header(data, ar.name(), e)
        })
    })
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeaderEx(h: Handle, data: *mut HeaderDataEx) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        read_header_impl(h, data, "ReadHeaderEx", |ar, data, e| {
            fill_header_ex(data, ar.name(), e)
        })
    })
}

#[no_mangle]
pub unsafe extern "system" fn ProcessFile(
    h: Handle,
    operation: i32,
    dest_path: *const u8,
    dest_name: *const u8,
) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        process_file_impl(h, operation, opt_cstr(dest_path), opt_cstr(dest_name))
    })
}

#[no_mangle]
pub unsafe extern "system" fn SetChangeVolProc(h: Handle, proc_: Option<ChangeVolProc>) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        set_callback_impl(h, |ar| ar.set_change_vol(proc_))
    })
}

#[no_mangle]
pub unsafe extern "system" fn SetProcessDataProc(h: Handle, proc_: Option<ProcessDataProc>) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        set_process_data_impl(
            h,
            |ar| ar.set_process_data(proc_),
            || pack::set_process_data(proc_),
        )
    })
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
    ffi_guard(E_NOT_SUPPORTED, || {
        let packed_file = if packed_file.is_null() {
            None
        } else {
            Some(cstr(packed_file))
        };
        pack_files_impl(
            packed_file,
            opt_cstr(src_path),
            ansi_list(add_list),
            "PackFiles",
        )
    })
}

#[no_mangle]
pub unsafe extern "system" fn DeleteFiles(_packed_file: *const u8, _delete_list: *const u8) -> i32 {
    ffi_guard(E_NOT_SUPPORTED, || E_NOT_SUPPORTED)
}

// --------------------------------------------------- export: Unicode

#[no_mangle]
pub unsafe extern "system" fn OpenArchiveW(data: *mut OpenArchiveDataW) -> Handle {
    ffi_guard(0, || {
        if data.is_null() {
            log_debug!("OpenArchiveW: null data pointer");
            return 0;
        }
        let d = &mut *data;
        // Total Commander always supplies a name, but a null pointer must not
        // reach the C-string reader.
        let (h, open_result) = open_archive_impl(opt_wstr(d.arc_name), "OpenArchiveW");
        d.open_result = open_result;
        h
    })
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeaderExW(h: Handle, data: *mut HeaderDataExW) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        read_header_impl(h, data, "ReadHeaderExW", |ar, data, e| {
            fill_header_ex_w(data, ar.name(), e)
        })
    })
}

#[no_mangle]
pub unsafe extern "system" fn ProcessFileW(
    h: Handle,
    operation: i32,
    dest_path: *const u16,
    dest_name: *const u16,
) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        process_file_impl(h, operation, opt_wstr(dest_path), opt_wstr(dest_name))
    })
}

#[no_mangle]
pub unsafe extern "system" fn SetChangeVolProcW(h: Handle, proc_: Option<ChangeVolProcW>) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        set_callback_impl(h, |ar| ar.set_change_vol_w(proc_))
    })
}

#[no_mangle]
pub unsafe extern "system" fn SetProcessDataProcW(
    h: Handle,
    proc_: Option<ProcessDataProcW>,
) -> i32 {
    ffi_guard(E_BAD_ARCHIVE, || {
        set_process_data_impl(
            h,
            |ar| ar.set_process_data_w(proc_),
            || pack::set_process_data_w(proc_),
        )
    })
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
    ffi_guard(E_NOT_SUPPORTED, || {
        let packed_file = if packed_file.is_null() {
            None
        } else {
            Some(wstr(packed_file))
        };
        pack_files_impl(
            packed_file,
            opt_wstr(src_path),
            wide_list(add_list),
            "PackFilesW",
        )
    })
}

#[no_mangle]
pub unsafe extern "system" fn DeleteFilesW(
    _packed_file: *const u16,
    _delete_list: *const u16,
) -> i32 {
    ffi_guard(E_NOT_SUPPORTED, || E_NOT_SUPPORTED)
}

// --------------------------------------- export: no Unicode versions

#[no_mangle]
pub unsafe extern "system" fn GetPackerCaps() -> i32 {
    ffi_guard(0, || PK_CAPS_NEW | PK_CAPS_MULTIPLE | PK_CAPS_OPTIONS)
}

/// Title of the "About" dialog shown by `ConfigurePacker`.
fn about_title() -> Vec<u16> {
    wide("About diskdir unicode")
}

/// Body text of the "About" dialog shown by `ConfigurePacker`.
fn about_text() -> Vec<u16> {
    wide(
        "Diskdir plugin, Copyright © 1999-2012 by Christian Ghisler\n\
         Rust unicode port © 2026 by Alexandr Zhuravlev ",
    )
}

/// Show the plugin's "About" dialog (Total Commander Options > Packer).
///
/// Not covered by tests: the call blocks on a modal message box until the user
/// closes it, so invoking it from the test runner would hang the suite. The
/// strings it displays are covered through `about_title` and `about_text`.
#[no_mangle]
pub unsafe extern "system" fn ConfigurePacker(parent: HWND, _dll_instance: isize) {
    ffi_guard((), || {
        let text = about_text();
        let title = about_title();
        MessageBoxW(parent, text.as_ptr(), title.as_ptr(), MB_ICONINFORMATION);
    })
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

    /// The panic guard is the last line of defence for the Total Commander
    /// process: a panic in a plugin function must become an error code.
    #[test]
    fn ffi_guard_converts_a_panic_into_the_error_value() {
        assert_eq!(ffi_guard(-1, || panic!("simulated failure")), -1);
        assert_eq!(ffi_guard(0, || 42), 42);
    }

    #[test]
    fn about_dialog_texts_are_nul_terminated() {
        for text in [about_title(), about_text()] {
            assert_eq!(text.last(), Some(&0), "text must be NUL-terminated");
            assert!(text.len() > 1);
        }
        let title = about_title();
        assert_eq!(
            unsafe { crate::encoding::wstr(title.as_ptr()) },
            "About diskdir unicode"
        );
        // The copyright line must stay byte-identical to the original plugin.
        let text = about_text();
        assert_eq!(
            unsafe { crate::encoding::wstr(text.as_ptr()) },
            "Diskdir plugin, Copyright © 1999-2012 by Christian Ghisler\n\
             Rust unicode port © 2026 by Alexandr Zhuravlev "
        );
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
        use crate::logging::{init, reset_for_test};

        reset_for_test();
        let log_path =
            std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
                .join("diskdir.log");
        let _ = std::fs::remove_file(&log_path);
        std::env::set_var("DISKDIR_LOG", "1");
        init();

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.txt");
        std::fs::write(&path, "test.txt\t123\t2024.01.15\t12:30:45\r\n").unwrap();

        let name = wide(&path.to_string_lossy());
        let mut data = open_data_w(name.as_ptr());
        let h = unsafe { OpenArchiveW(&mut data) };
        let open_result = open_result_of(std::ptr::addr_of!(data.open_result));
        assert_ne!(h, 0, "valid catalog must open, open_result={}", open_result);
        unsafe { CloseArchive(h) };

        // The Unicode entry point must log the name and the resulting handle.
        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            log.contains("OpenArchiveW: arc_name="),
            "log missing the archive name:\n{log}"
        );
        assert!(
            log.contains("OpenArchiveW: handle="),
            "log missing the handle:\n{log}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    // ------------------------------------------------------ null arguments

    #[test]
    #[serial]
    fn open_archive_functions_reject_a_null_data_pointer() {
        assert_eq!(unsafe { OpenArchive(std::ptr::null_mut()) }, 0);
        assert_eq!(unsafe { OpenArchiveW(std::ptr::null_mut()) }, 0);
    }

    #[test]
    #[serial]
    fn read_header_functions_reject_a_null_data_pointer() {
        assert_eq!(
            unsafe { ReadHeader(1, std::ptr::null_mut()) },
            E_BAD_DATA,
            "ReadHeader must reject a null header"
        );
        assert_eq!(
            unsafe { ReadHeaderEx(1, std::ptr::null_mut()) },
            E_BAD_DATA,
            "ReadHeaderEx must reject a null header"
        );
        assert_eq!(
            unsafe { ReadHeaderExW(1, std::ptr::null_mut()) },
            E_BAD_DATA,
            "ReadHeaderExW must reject a null header"
        );
    }

    #[test]
    #[serial]
    fn read_header_functions_reject_an_unknown_handle() {
        let mut header: HeaderData = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { ReadHeader(9_999_999, &mut header) }, E_BAD_ARCHIVE);
        let mut header_ex: HeaderDataEx = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { ReadHeaderEx(9_999_999, &mut header_ex) },
            E_BAD_ARCHIVE
        );
        let mut header_ex_w: HeaderDataExW = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { ReadHeaderExW(9_999_999, &mut header_ex_w) },
            E_BAD_ARCHIVE
        );
    }

    #[test]
    #[serial]
    fn pack_files_functions_reject_a_null_packed_file() {
        let list = [0u8];
        assert_eq!(
            unsafe {
                PackFiles(
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    list.as_ptr(),
                    0,
                )
            },
            E_BAD_DATA
        );

        let wide_list = [0u16];
        assert_eq!(
            unsafe {
                PackFilesW(
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    wide_list.as_ptr(),
                    0,
                )
            },
            E_BAD_DATA
        );
    }

    // -------------------------------------------------- header population

    /// Catalog with a directory record and a file record, opened for reading.
    fn open_catalog(dir: &TempDir) -> Handle {
        let path = dir.path().join("catalog.txt");
        std::fs::write(
            &path,
            "C:\\\r\ndir\\\t0\t2024.1.15\t12:30:45\r\nfile.txt\t5\t2024.1.15\t12:30:45\r\n",
        )
        .unwrap();
        let mut name = crate::encoding::string_to_ansi(&path.to_string_lossy());
        name.push(0);
        let mut data = open_data(name.as_ptr());
        let h = unsafe { OpenArchive(&mut data) };
        assert_ne!(h, 0, "catalog must open");
        h
    }

    #[test]
    #[serial]
    fn read_header_fills_the_ansi_header() {
        let dir = TempDir::new().unwrap();
        let h = open_catalog(&dir);

        let mut header: HeaderData = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { ReadHeader(h, &mut header) }, 0);

        let name_ptr = std::ptr::addr_of!(header.file_name) as *const u8;
        let name = unsafe { crate::encoding::cstr(name_ptr) };
        assert_eq!(name, "dir\\");
        let attr = unsafe { std::ptr::addr_of!(header.file_attr).read_unaligned() };
        assert_eq!(attr, crate::constants::FILE_ATTRIBUTE_DIRECTORY);

        // The second entry is a file with a known size. It is stored below the
        // directory record, so its name is resolved against that record.
        let mut header: HeaderData = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { ReadHeader(h, &mut header) }, 0);
        let name_ptr = std::ptr::addr_of!(header.file_name) as *const u8;
        assert_eq!(unsafe { crate::encoding::cstr(name_ptr) }, "dir\\file.txt");
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size).read_unaligned() },
            5
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.pack_size).read_unaligned() },
            5
        );
        let attr = unsafe { std::ptr::addr_of!(header.file_attr).read_unaligned() };
        assert_eq!(attr, 0, "files must not carry the directory attribute");

        // Past the last entry the read must report the end of the archive.
        assert_eq!(
            unsafe { ReadHeader(h, &mut header) },
            E_END_ARCHIVE,
            "no further entries exist"
        );

        unsafe { CloseArchive(h) };
    }

    /// A pointer value the plugin must copy through untouched. It is never
    /// dereferenced, so a dangling value is enough to prove preservation.
    fn owned_pointer() -> *mut u8 {
        std::ptr::NonNull::<u8>::dangling().as_ptr()
    }

    #[test]
    #[serial]
    fn read_header_ex_preserves_fields_owned_by_total_commander() {
        let dir = TempDir::new().unwrap();
        let h = open_catalog(&dir);

        let mut header: HeaderDataEx = unsafe { std::mem::zeroed() };
        header.cmt_buf = owned_pointer();
        header.cmt_buf_size = 2;
        header.cmt_size = 3;
        header.cmt_state = 4;
        header.reserved[0] = 5;

        assert_eq!(unsafe { ReadHeaderEx(h, &mut header) }, 0);

        // Comment and reserved fields belong to Total Commander and must
        // survive the header rewrite.
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.cmt_buf).read_unaligned() },
            owned_pointer()
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.cmt_buf_size).read_unaligned() },
            2
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.cmt_size).read_unaligned() },
            3
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.cmt_state).read_unaligned() },
            4
        );
        assert_eq!(header.reserved[0], 5);

        let name_ptr = std::ptr::addr_of!(header.file_name) as *const u8;
        assert_eq!(unsafe { crate::encoding::cstr(name_ptr) }, "dir\\");
        let attr = unsafe { std::ptr::addr_of!(header.file_attr).read_unaligned() };
        assert_eq!(attr, crate::constants::FILE_ATTRIBUTE_DIRECTORY);

        // Read the file entry and then the end of the archive.
        assert_eq!(unsafe { ReadHeaderEx(h, &mut header) }, 0);
        assert_eq!(
            unsafe { ReadHeaderEx(h, &mut header) },
            E_END_ARCHIVE,
            "no further entries exist"
        );

        unsafe { CloseArchive(h) };
    }

    #[test]
    #[serial]
    fn read_header_ex_reports_sizes_above_the_low_word() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("big.txt");
        // 0x1_0000_0005 = 4294967301: the low and high words differ.
        std::fs::write(&path, "big.bin\t4294967301\t2024.1.15\t12:30:45\r\n").unwrap();
        let mut name = crate::encoding::string_to_ansi(&path.to_string_lossy());
        name.push(0);
        let mut data = open_data(name.as_ptr());
        let h = unsafe { OpenArchive(&mut data) };
        assert_ne!(h, 0, "catalog must open");

        let mut header: HeaderDataEx = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { ReadHeaderEx(h, &mut header) }, 0);
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size).read_unaligned() },
            5
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size_high).read_unaligned() },
            1
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.pack_size_high).read_unaligned() },
            1
        );

        unsafe { CloseArchive(h) };
    }

    #[test]
    #[serial]
    fn read_header_ex_w_fills_the_wide_header() {
        let dir = TempDir::new().unwrap();
        let h = open_catalog(&dir);

        let mut header: HeaderDataExW = unsafe { std::mem::zeroed() };
        header.cmt_buf = owned_pointer();
        header.cmt_state = 7;
        assert_eq!(unsafe { ReadHeaderExW(h, &mut header) }, 0);

        assert_eq!(
            unsafe { std::ptr::addr_of!(header.cmt_buf).read_unaligned() },
            owned_pointer()
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.cmt_state).read_unaligned() },
            7
        );
        let name_ptr = std::ptr::addr_of!(header.file_name) as *const u16;
        assert_eq!(unsafe { crate::encoding::wstr(name_ptr) }, "dir\\");
        let attr = unsafe { std::ptr::addr_of!(header.file_attr).read_unaligned() };
        assert_eq!(attr, crate::constants::FILE_ATTRIBUTE_DIRECTORY);

        // A file entry reports its size in both the low and the high word.
        assert_eq!(unsafe { ReadHeaderExW(h, &mut header) }, 0);
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size).read_unaligned() },
            5
        );
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size_high).read_unaligned() },
            0
        );

        assert_eq!(
            unsafe { ReadHeaderExW(h, &mut header) },
            E_END_ARCHIVE,
            "no further entries exist"
        );

        unsafe { CloseArchive(h) };
    }

    #[test]
    #[serial]
    fn read_header_reports_an_unknown_size_as_minus_one() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("unknown.txt");
        std::fs::write(&path, "file.txt\t\t2024.1.15\t12:30:45\r\n").unwrap();
        let mut name = crate::encoding::string_to_ansi(&path.to_string_lossy());
        name.push(0);
        let mut data = open_data(name.as_ptr());
        let h = unsafe { OpenArchive(&mut data) };
        assert_ne!(h, 0, "catalog must open");

        let mut header: HeaderData = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { ReadHeader(h, &mut header) }, 0);
        assert_eq!(
            unsafe { std::ptr::addr_of!(header.unp_size).read_unaligned() },
            -1,
            "an unknown size must be reported as -1"
        );

        unsafe { CloseArchive(h) };
    }

    // -------------------------------------------------------- callbacks

    unsafe extern "system" fn change_vol_ansi(_name: *mut u8, _mode: i32) -> i32 {
        1
    }

    unsafe extern "system" fn change_vol_wide(_name: *mut u16, _mode: i32) -> i32 {
        1
    }

    unsafe extern "system" fn process_data_ansi(_name: *mut u8, _size: i32) -> i32 {
        1
    }

    unsafe extern "system" fn process_data_wide(_name: *mut u16, _size: i32) -> i32 {
        1
    }

    #[test]
    #[serial]
    fn callback_setters_accept_handles_and_the_packer_pseudo_handle() {
        let dir = TempDir::new().unwrap();
        let h = open_catalog(&dir);

        assert_eq!(
            unsafe { SetChangeVolProc(h, Some(change_vol_ansi)) },
            0,
            "ChangeVolProc must be accepted"
        );
        assert_eq!(
            unsafe { SetChangeVolProcW(h, Some(change_vol_wide)) },
            0,
            "ChangeVolProcW must be accepted"
        );
        assert_eq!(
            unsafe { SetProcessDataProc(h, Some(process_data_ansi)) },
            0,
            "ProcessDataProc must be accepted"
        );
        assert_eq!(
            unsafe { SetProcessDataProcW(h, Some(process_data_wide)) },
            0,
            "ProcessDataProcW must be accepted"
        );
        unsafe { CloseArchive(h) };

        // The callbacks themselves report success when invoked.
        assert_eq!(
            unsafe { change_vol_ansi(std::ptr::null_mut(), 0) },
            1,
            "the ANSI volume callback must report success"
        );
        assert_eq!(
            unsafe { change_vol_wide(std::ptr::null_mut(), 0) },
            1,
            "the wide volume callback must report success"
        );
        assert_eq!(
            unsafe { process_data_ansi(std::ptr::null_mut(), 0) },
            1,
            "the ANSI progress callback must report success"
        );
        assert_eq!(
            unsafe { process_data_wide(std::ptr::null_mut(), 0) },
            1,
            "the wide progress callback must report success"
        );

        // The packer passes handle -1: the callback is stored globally.
        assert_eq!(
            unsafe { SetProcessDataProc(-1, Some(process_data_ansi)) },
            0
        );
        assert_eq!(
            unsafe { SetProcessDataProcW(-1, Some(process_data_wide)) },
            0
        );
        assert_eq!(unsafe { SetProcessDataProc(-1, None) }, 0);
        assert_eq!(unsafe { SetProcessDataProcW(-1, None) }, 0);
    }

    // ------------------------------------------------------- packing

    #[test]
    #[serial]
    fn pack_files_creates_a_catalog_from_the_add_list() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("file.txt"), b"content").unwrap();

        let packed = dir.path().join("out.txt");
        let mut packed_name = crate::encoding::string_to_ansi(&packed.to_string_lossy());
        packed_name.push(0);
        let mut src_name = crate::encoding::string_to_ansi(&format!("{}\\", src.display()));
        src_name.push(0);
        // AddList is a double-null-terminated list of ANSI strings.
        let mut add_list = crate::encoding::string_to_ansi("file.txt");
        add_list.push(0);
        add_list.push(0);

        let result = unsafe {
            PackFiles(
                packed_name.as_ptr(),
                std::ptr::null(),
                src_name.as_ptr(),
                add_list.as_ptr(),
                0,
            )
        };
        assert_eq!(result, 0, "packing failed with {result}");

        let content = std::fs::read_to_string(&packed).unwrap();
        assert!(content.contains("file.txt\t7\t"), "got {content:?}");
    }

    #[test]
    #[serial]
    fn pack_files_w_creates_a_catalog_from_the_wide_add_list() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("file.txt"), b"content").unwrap();

        let packed = dir.path().join("out.txt");
        let packed_name = wide(&packed.to_string_lossy());
        let src_name = wide(&format!("{}\\", src.display()));
        let mut add_list = wide("file.txt");
        add_list.push(0);

        let result = unsafe {
            PackFilesW(
                packed_name.as_ptr(),
                std::ptr::null(),
                src_name.as_ptr(),
                add_list.as_ptr(),
                0,
            )
        };
        assert_eq!(result, 0, "packing failed with {result}");

        let content = std::fs::read_to_string(&packed).unwrap();
        assert!(content.contains("file.txt\t7\t"), "got {content:?}");
    }

    #[test]
    #[serial]
    fn pack_files_with_an_empty_add_list_reports_no_files() {
        let dir = TempDir::new().unwrap();
        let packed = dir.path().join("out.txt");
        let mut packed_name = crate::encoding::string_to_ansi(&packed.to_string_lossy());
        packed_name.push(0);
        let mut src_name = crate::encoding::string_to_ansi(&format!("{}\\", dir.path().display()));
        src_name.push(0);
        let empty_list = [0u8];

        let result = unsafe {
            PackFiles(
                packed_name.as_ptr(),
                std::ptr::null(),
                src_name.as_ptr(),
                empty_list.as_ptr(),
                0,
            )
        };
        assert_eq!(result, E_NO_FILES);
    }

    #[test]
    #[serial]
    fn delete_files_is_not_supported() {
        assert_eq!(
            unsafe { DeleteFiles(std::ptr::null(), std::ptr::null()) },
            E_NOT_SUPPORTED
        );
        assert_eq!(
            unsafe { DeleteFilesW(std::ptr::null(), std::ptr::null()) },
            E_NOT_SUPPORTED
        );
    }

    #[test]
    #[serial]
    fn get_packer_caps_reports_new_multiple_and_options() {
        let caps = unsafe { GetPackerCaps() };
        assert_eq!(caps, PK_CAPS_NEW | PK_CAPS_MULTIPLE | PK_CAPS_OPTIONS);
    }

    // ------------------------------------------------------- process file

    #[test]
    #[serial]
    fn process_file_functions_reject_an_unknown_handle() {
        assert_eq!(
            unsafe { ProcessFile(9_999_999, PK_SKIP, std::ptr::null(), std::ptr::null()) },
            E_BAD_ARCHIVE
        );
        assert_eq!(
            unsafe { ProcessFileW(9_999_999, PK_SKIP, std::ptr::null(), std::ptr::null()) },
            E_BAD_ARCHIVE
        );
    }

    #[test]
    #[serial]
    fn process_file_skips_when_total_commander_asks_to() {
        let dir = TempDir::new().unwrap();
        let h = open_catalog(&dir);

        assert_eq!(
            unsafe { ProcessFile(h, PK_SKIP, std::ptr::null(), std::ptr::null()) },
            0
        );
        assert_eq!(
            unsafe { ProcessFileW(h, PK_SKIP, std::ptr::null(), std::ptr::null()) },
            0
        );

        unsafe { CloseArchive(h) };
    }

    #[test]
    #[serial]
    fn process_file_tests_an_entry_without_writing_it() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("file.txt"), b"payload").unwrap();

        let path = dir.path().join("catalog.txt");
        std::fs::write(
            &path,
            format!(
                "{}\\{nl}file.txt\t7\t2024.1.15\t12:30:45{nl}",
                src.display(),
                nl = "\r\n"
            ),
        )
        .unwrap();
        let mut name = crate::encoding::string_to_ansi(&path.to_string_lossy());
        name.push(0);
        let mut data = open_data(name.as_ptr());
        let h = unsafe { OpenArchive(&mut data) };
        assert_ne!(h, 0, "catalog must open");

        // Total Commander always reads the header of the entry to process
        // first; ProcessFile works on the current entry.
        let mut header: HeaderData = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { ReadHeader(h, &mut header) }, 0);

        // PK_TEST reads the source but writes nothing.
        assert_eq!(
            unsafe { ProcessFile(h, PK_TEST, std::ptr::null(), std::ptr::null()) },
            0,
            "testing an entry must succeed"
        );

        unsafe { CloseArchive(h) };
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "no temporary file may be created");
    }

    #[test]
    #[serial]
    fn close_archive_releases_the_handle() {
        let dir = TempDir::new().unwrap();
        let h = open_catalog(&dir);
        assert_eq!(unsafe { CloseArchive(h) }, 0);

        // The handle is gone, so a second close still reports success (close
        // is idempotent) and header reads fail.
        assert_eq!(unsafe { CloseArchive(h) }, 0);
        let mut header: HeaderData = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { ReadHeader(h, &mut header) }, E_BAD_ARCHIVE);
    }
}
