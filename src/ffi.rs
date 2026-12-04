//! Объявления FFI-интерфейса WCX-плагина Total Commander.
//!
//! Здесь только то, что должно совпадать с оригинальным `diskdir.h`
//! байт в байт: коды ошибок, флаги, структуры и сигнатуры колбэков.
//! Никакой логики — чтобы ABI-часть можно было сверять отдельно от
//! реализации.

/// Непрозрачный хэндл архива, который плагин возвращает Total Commander.
pub type Handle = isize;

// -------------------------------------------------------- коды ошибок WCX

pub const E_END_ARCHIVE: i32 = 10;
pub const E_NO_MEMORY: i32 = 11;
pub const E_BAD_DATA: i32 = 12;
pub const E_BAD_ARCHIVE: i32 = 13;
pub const E_UNKNOWN_FORMAT: i32 = 14;
pub const E_EOPEN: i32 = 15;
pub const E_ECREATE: i32 = 16;
pub const E_ECLOSE: i32 = 17;
pub const E_EREAD: i32 = 18;
pub const E_EWRITE: i32 = 19;
pub const E_SMALL_BUF: i32 = 20;
pub const E_EABORTED: i32 = 21;
pub const E_NO_FILES: i32 = 22;
pub const E_TOO_MANY_FILES: i32 = 23;
pub const E_NOT_SUPPORTED: i32 = 24;

// ------------------------------------------------ операции ProcessFile

pub const PK_SKIP: i32 = 0;
pub const PK_TEST: i32 = 1;
pub const PK_EXTRACT: i32 = 2;

// ------------------------------------------------- режим ChangeVolProc

pub const PK_VOL_ASK: i32 = 0;
pub const PK_VOL_NOTIFY: i32 = 1;

// ------------------------------------------------------ флаги GetPackerCaps

pub const PK_CAPS_NEW: i32 = 1;
pub const PK_CAPS_MODIFY: i32 = 2;
pub const PK_CAPS_MULTIPLE: i32 = 4;
pub const PK_CAPS_DELETE: i32 = 8;
pub const PK_CAPS_OPTIONS: i32 = 16;

pub const FILE_ATTRIBUTE_DIRECTORY: i32 = 0x10;

// --------------------------------------------------------------- колбэки

pub type ChangeVolProc = unsafe extern "system" fn(arc_name: *mut u8, mode: i32) -> i32;
pub type ProcessDataProc = unsafe extern "system" fn(file_name: *mut u8, size: i32) -> i32;
pub type ChangeVolProcW = unsafe extern "system" fn(arc_name: *mut u16, mode: i32) -> i32;
pub type ProcessDataProcW = unsafe extern "system" fn(file_name: *mut u16, size: i32) -> i32;

// --------------------------------------------------------------- структуры

#[repr(C, packed(1))]
pub struct HeaderData {
    pub(crate) arc_name: [u8; 260],
    pub(crate) file_name: [u8; 260],
    pub(crate) flags: i32,
    pub(crate) pack_size: i32,
    pub(crate) unp_size: i32,
    pub(crate) host_os: i32,
    pub(crate) file_crc: i32,
    pub(crate) file_time: i32,
    pub(crate) unp_ver: i32,
    pub(crate) method: i32,
    pub(crate) file_attr: i32,
    pub(crate) cmt_buf: *mut u8,
    pub(crate) cmt_buf_size: i32,
    pub(crate) cmt_size: i32,
    pub(crate) cmt_state: i32,
}

#[repr(C, packed(1))]
pub struct HeaderDataEx {
    pub(crate) arc_name: [u8; 1024],
    pub(crate) file_name: [u8; 1024],
    pub(crate) flags: i32,
    pub(crate) pack_size: i32,
    pub(crate) pack_size_high: i32,
    pub(crate) unp_size: i32,
    pub(crate) unp_size_high: i32,
    pub(crate) host_os: i32,
    pub(crate) file_crc: i32,
    pub(crate) file_time: i32,
    pub(crate) unp_ver: i32,
    pub(crate) method: i32,
    pub(crate) file_attr: i32,
    pub(crate) cmt_buf: *mut u8,
    pub(crate) cmt_buf_size: i32,
    pub(crate) cmt_size: i32,
    pub(crate) cmt_state: i32,
    pub(crate) reserved: [u8; 1024],
}

#[repr(C, packed(1))]
pub struct HeaderDataExW {
    pub(crate) arc_name: [u16; 1024],
    pub(crate) file_name: [u16; 1024],
    pub(crate) flags: i32,
    pub(crate) pack_size: i32,
    pub(crate) pack_size_high: i32,
    pub(crate) unp_size: i32,
    pub(crate) unp_size_high: i32,
    pub(crate) host_os: i32,
    pub(crate) file_crc: i32,
    pub(crate) file_time: i32,
    pub(crate) unp_ver: i32,
    pub(crate) method: i32,
    pub(crate) file_attr: i32,
    pub(crate) cmt_buf: *mut u8,
    pub(crate) cmt_buf_size: i32,
    pub(crate) cmt_size: i32,
    pub(crate) cmt_state: i32,
    pub(crate) reserved: [u8; 1024],
}

#[repr(C, packed(1))]
pub struct OpenArchiveData {
    pub(crate) arc_name: *const u8,
    pub(crate) open_mode: i32,
    pub(crate) open_result: i32,
    pub(crate) cmt_buf: *mut u8,
    pub(crate) cmt_buf_size: i32,
    pub(crate) cmt_size: i32,
    pub(crate) cmt_state: i32,
}

#[repr(C, packed(1))]
pub struct OpenArchiveDataW {
    pub(crate) arc_name: *const u16,
    pub(crate) open_mode: i32,
    pub(crate) open_result: i32,
    pub(crate) cmt_buf: *mut u16,
    pub(crate) cmt_buf_size: i32,
    pub(crate) cmt_size: i32,
    pub(crate) cmt_state: i32,
}
