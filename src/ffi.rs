//! FFI declarations for Total Commander WCX plugin interface.
//!
//! Only what must match the original `diskdir.h` byte-for-byte:
//! error codes, flags, structs, and callback signatures.
//! No logic — so ABI can be verified separately from implementation.

/// Opaque archive handle returned by plugin to Total Commander.
pub type Handle = isize;

// -------------------------------------------------------- WCX error codes

/// Maximum path length for ANSI strings (MAX_PATH = 260).
pub const MAX_PATH_ANSI: usize = 260;
/// Maximum path length for Unicode/Wide strings (used by TC for extended headers).
pub const MAX_PATH_WIDE: usize = 1024;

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

// ------------------------------------------------ ProcessFile operations

pub const PK_SKIP: i32 = 0;
pub const PK_TEST: i32 = 1;
pub const PK_EXTRACT: i32 = 2;

// ------------------------------------------------- ChangeVolProc mode

pub const PK_VOL_ASK: i32 = 0;
pub const PK_VOL_NOTIFY: i32 = 1;

// ------------------------------------------------------ GetPackerCaps flags

pub const PK_CAPS_NEW: i32 = 1;
pub const PK_CAPS_MODIFY: i32 = 2;
pub const PK_CAPS_MULTIPLE: i32 = 4;
pub const PK_CAPS_DELETE: i32 = 8;
pub const PK_CAPS_OPTIONS: i32 = 16;

pub const FILE_ATTRIBUTE_DIRECTORY: i32 = 0x10;

// --------------------------------------------------------------- callbacks

pub type ChangeVolProc = unsafe extern "system" fn(arc_name: *mut u8, mode: i32) -> i32;
pub type ProcessDataProc = unsafe extern "system" fn(file_name: *mut u8, size: i32) -> i32;
pub type ChangeVolProcW = unsafe extern "system" fn(arc_name: *mut u16, mode: i32) -> i32;
pub type ProcessDataProcW = unsafe extern "system" fn(file_name: *mut u16, size: i32) -> i32;

// --------------------------------------------------------------- structs

#[repr(C, packed(1))]
pub struct HeaderData {
    pub(crate) arc_name: [u8; MAX_PATH_ANSI],
    pub(crate) file_name: [u8; MAX_PATH_ANSI],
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
    pub(crate) arc_name: [u8; MAX_PATH_WIDE],
    pub(crate) file_name: [u8; MAX_PATH_WIDE],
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
    pub(crate) reserved: [u8; MAX_PATH_WIDE],
}

#[repr(C, packed(1))]
pub struct HeaderDataExW {
    pub(crate) arc_name: [u16; MAX_PATH_WIDE],
    pub(crate) file_name: [u16; MAX_PATH_WIDE],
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
    pub(crate) reserved: [u8; MAX_PATH_WIDE],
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

// Compile-time size assertions for ABI compatibility with packed WCX headers.
// The original C header (wcxhead.h) has no #pragma pack, while the Pascal header
// (wcxhead.pas) uses packed records. On x86 there is no difference; on x64 only
// the unused Cmt* field offsets differ. These assertions ensure the Rust layout
// matches the packed Pascal layout used by Total Commander.
//
// Sizes calculated with #[repr(C, packed(1))]:
// HeaderData:       260+260 + 11*i32 + ptr + 3*i32 = 520 + 44 + 4/8 + 12 = 572/576
// HeaderDataEx:     3*1024 + 14*i32 + ptr = 3072 + 56 + 4/8 = 3132/3136
// HeaderDataExW:    2*2048 + 1024 + 14*i32 + ptr = 4096+1024 + 56 + 4/8 = 5180/5184
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<HeaderData>() == 572);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<HeaderData>() == 576);

#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<HeaderDataEx>() == 3132);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<HeaderDataEx>() == 3136);

#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<HeaderDataExW>() == 5180);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<HeaderDataExW>() == 5184);
