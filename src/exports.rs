//! Exported WCX plugin functions (ANSI and Unicode).
//!
//! Intentionally thin layer: only marshaling "raw" Total Commander
//! pointers to Rust types and back. All logic is in `archive`, `pack`,
//! `dos_time`, `encoding`.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION};

use crate::archive::{
    archive_from_handle, close, fill_header, fill_header_ex, fill_header_ex_w, open, process_file,
};
use crate::encoding::{ansi_list, cstr, opt_cstr, opt_wstr, wide, wide_list, wstr};
use crate::ffi::*;
use crate::logging::init;
use crate::{log_debug};
use crate::pack;

// ------------------------------------------------------ export: ANSI

#[no_mangle]
pub unsafe extern "system" fn OpenArchive(data: *mut OpenArchiveData) -> Handle {
    init();
    let d = &mut *data;
    let name = cstr(d.arc_name);
    log_debug!("OpenArchive: arc_name={:?}", name);
    let mut open_result = 0;
    let h = open(name, &mut open_result);
    // Per WCX spec open_result = 0 on success, else error code.
    let open_result_val = if h == 0 { open_result } else { 0 };
    d.open_result = open_result_val;
    log_debug!("OpenArchive: handle={}, open_result={}", h, open_result_val);
    h
}

#[no_mangle]
pub unsafe extern "system" fn CloseArchive(h: Handle) -> i32 {
    close(h);
    0
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeader(h: Handle, data: *mut HeaderData) -> i32 {
    let Some(ar) = archive_from_handle(h) else { return E_BAD_ARCHIVE };
    let e = match ar.next_entry() {
        Ok(e) => e,
        Err(c) => return c,
    };
    fill_header(data, ar.name(), &e);
    0
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeaderEx(h: Handle, data: *mut HeaderDataEx) -> i32 {
    let Some(ar) = archive_from_handle(h) else { return E_BAD_ARCHIVE };
    let e = match ar.next_entry() {
        Ok(e) => e,
        Err(c) => return c,
    };
    fill_header_ex(data, ar.name(), &e);
    0
}

#[no_mangle]
pub unsafe extern "system" fn ProcessFile(
    h: Handle,
    operation: i32,
    dest_path: *const u8,
    dest_name: *const u8,
) -> i32 {
    let Some(ar) = archive_from_handle(h) else { return E_BAD_ARCHIVE };
    process_file(ar, operation, opt_cstr(dest_path), opt_cstr(dest_name))
}

#[no_mangle]
pub unsafe extern "system" fn SetChangeVolProc(h: Handle, proc_: Option<ChangeVolProc>) -> i32 {
    if let Some(ar) = archive_from_handle(h) {
        ar.set_change_vol(proc_);
    }
    0
}

#[no_mangle]
pub unsafe extern "system" fn SetProcessDataProc(h: Handle, proc_: Option<ProcessDataProc>) -> i32 {
    if h == -1 {
        pack::set_process_data(proc_);
    } else if let Some(ar) = archive_from_handle(h) {
        ar.set_process_data(proc_);
    }
    0
}

#[no_mangle]
pub unsafe extern "system" fn PackFiles(
    packed_file: *const u8,
    _sub_path: *const u8,
    src_path: *const u8,
    add_list: *const u8,
    _flags: i32,
) -> i32 {
    let src = opt_cstr(src_path).unwrap_or_default();
    pack::pack_files(&cstr(packed_file), &src, &ansi_list(add_list))
}

#[no_mangle]
pub unsafe extern "system" fn DeleteFiles(_packed_file: *const u8, _delete_list: *const u8) -> i32 {
    E_NOT_SUPPORTED
}

// --------------------------------------------------- export: Unicode

#[no_mangle]
pub unsafe extern "system" fn OpenArchiveW(data: *mut OpenArchiveDataW) -> Handle {
    init();
    let d = &mut *data;
    let name = wstr(d.arc_name);
    log_debug!("OpenArchiveW: arc_name={:?}", name);
    let mut open_result = 0;
    let h = open(name, &mut open_result);
    let open_result_val = if h == 0 { open_result } else { 0 };
    d.open_result = open_result_val;
    log_debug!("OpenArchiveW: handle={}, open_result={}", h, open_result_val);
    h
}

#[no_mangle]
pub unsafe extern "system" fn ReadHeaderExW(h: Handle, data: *mut HeaderDataExW) -> i32 {
    let Some(ar) = archive_from_handle(h) else { return E_BAD_ARCHIVE };
    let e = match ar.next_entry() {
        Ok(e) => e,
        Err(c) => return c,
    };
    fill_header_ex_w(data, ar.name(), &e);
    0
}

#[no_mangle]
pub unsafe extern "system" fn ProcessFileW(
    h: Handle,
    operation: i32,
    dest_path: *const u16,
    dest_name: *const u16,
) -> i32 {
    let Some(ar) = archive_from_handle(h) else { return E_BAD_ARCHIVE };
    process_file(ar, operation, opt_wstr(dest_path), opt_wstr(dest_name))
}

#[no_mangle]
pub unsafe extern "system" fn SetChangeVolProcW(h: Handle, proc_: Option<ChangeVolProcW>) -> i32 {
    if let Some(ar) = archive_from_handle(h) {
        ar.set_change_vol_w(proc_);
    }
    0
}

#[no_mangle]
pub unsafe extern "system" fn SetProcessDataProcW(
    h: Handle,
    proc_: Option<ProcessDataProcW>,
) -> i32 {
    if h == -1 {
        pack::set_process_data_w(proc_);
    } else if let Some(ar) = archive_from_handle(h) {
        ar.set_process_data_w(proc_);
    }
    0
}

#[no_mangle]
pub unsafe extern "system" fn PackFilesW(
    packed_file: *const u16,
    _sub_path: *const u16,
    src_path: *const u16,
    add_list: *const u16,
    _flags: i32,
) -> i32 {
    let src = opt_wstr(src_path).unwrap_or_default();
    pack::pack_files(&wstr(packed_file), &src, &wide_list(add_list))
}

#[no_mangle]
pub unsafe extern "system" fn DeleteFilesW(_packed_file: *const u16, _delete_list: *const u16) -> i32 {
    E_NOT_SUPPORTED
}

// --------------------------------------- export: no Unicode versions

#[no_mangle]
pub unsafe extern "system" fn GetPackerCaps() -> i32 {
    PK_CAPS_NEW | PK_CAPS_MULTIPLE | PK_CAPS_OPTIONS
}

#[no_mangle]
pub unsafe extern "system" fn ConfigurePacker(parent: HWND, _dll_instance: isize) {
    let text = wide("Diskdir plugin, Copyright © 1999-2012 by Christian Ghisler\nRust unicode port © 2026 by Alexandr Zhuravlev ");
    let title = wide("About diskdir unicode");
    MessageBoxW(parent, text.as_ptr(), title.as_ptr(), MB_ICONINFORMATION);
}
