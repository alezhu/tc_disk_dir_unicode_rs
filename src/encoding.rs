//! Conversions between Rust strings, ANSI (system code page)
//! and UTF-16, plus reading C-strings and lists exchanged
//! with Total Commander.

use std::ptr::{null, null_mut};
use std::slice;

use windows_sys::Win32::Globalization::{
    MultiByteToWideChar, WideCharToMultiByte, CP_ACP, MB_ERR_INVALID_CHARS,
};

use crate::{log_debug, log_warn};

const MAX_MARSHAL_STRING_BYTES: usize = 1024 * 1024;

/// ANSI bytes -> string (via system code page).
pub(crate) fn ansi_to_string(b: &[u8]) -> String {
    ansi_to_string_for(b, CP_ACP)
}

/// [`ansi_to_string`] for an explicit code page.
///
/// Production always uses the system ANSI code page; the parameter exists so
/// that the failure fallback can be tested with a code page the system does
/// not know.
fn ansi_to_string_for(b: &[u8], code_page: u32) -> String {
    if b.is_empty() {
        return String::new();
    }
    unsafe {
        let n = MultiByteToWideChar(code_page, 0, b.as_ptr(), b.len() as i32, null_mut(), 0);
        if n <= 0 {
            log_warn!("ansi_to_string: MultiByteToWideChar failed, using lossy UTF-8 fallback");
            return String::from_utf8_lossy(b).into_owned();
        }
        let mut w = vec![0u16; n as usize];
        MultiByteToWideChar(code_page, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
        String::from_utf16_lossy(&w)
    }
}

/// String -> ANSI bytes.
pub(crate) fn string_to_ansi(s: &str) -> Vec<u8> {
    string_to_ansi_for(s, CP_ACP)
}

/// [`string_to_ansi`] for an explicit code page.
fn string_to_ansi_for(s: &str, code_page: u32) -> Vec<u8> {
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return Vec::new();
    }
    unsafe {
        let n = WideCharToMultiByte(
            code_page,
            0,
            w.as_ptr(),
            w.len() as i32,
            null_mut(),
            0,
            null(),
            null_mut(),
        );
        if n <= 0 {
            log_warn!(
                "string_to_ansi: WideCharToMultiByte failed, using lossy fallback for: {}",
                s
            );
            // Fallback: lossy conversion with '?' replacement
            let mut out = Vec::with_capacity(s.len());
            for ch in s.chars() {
                out.push(match ch as u32 {
                    0x0000..=0x007F => ch as u8,
                    _ => b'?',
                });
            }
            return out;
        }
        let mut out = vec![0u8; n as usize];
        let mut used: i32 = 0;
        let default_char = b'?';
        WideCharToMultiByte(
            code_page,
            0,
            w.as_ptr(),
            w.len() as i32,
            out.as_mut_ptr(),
            n,
            &default_char,
            &mut used,
        );
        if used > 0 {
            log_warn!(
                "string_to_ansi: {} characters could not be represented in ANSI, replaced with '?'",
                used
            );
        }
        out
    }
}

/// true if string losslessly converts to ANSI code page.
pub(crate) fn ansi_representable(s: &str) -> bool {
    ansi_representable_for(s, CP_ACP)
}

/// [`ansi_representable`] for an explicit code page.
fn ansi_representable_for(s: &str, code_page: u32) -> bool {
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return true;
    }
    const WC_NO_BEST_FIT_CHARS: u32 = 0x400;
    unsafe {
        let n = WideCharToMultiByte(
            code_page,
            0,
            w.as_ptr(),
            w.len() as i32,
            null_mut(),
            0,
            null(),
            null_mut(),
        );
        if n <= 0 {
            log_debug!("ansi_representable: WideCharToMultiByte failed for: {}", s);
            return false;
        }
        let mut out = vec![0u8; n as usize];
        let mut used: i32 = 0;
        let r = WideCharToMultiByte(
            code_page,
            WC_NO_BEST_FIT_CHARS,
            w.as_ptr(),
            w.len() as i32,
            out.as_mut_ptr(),
            n,
            null(),
            &mut used,
        );
        let representable = r > 0 && used == 0;
        if !representable {
            log_debug!(
                "ansi_representable: string contains non-ANSI characters: {}",
                s
            );
        }
        representable
    }
}

pub(crate) unsafe fn cstr(p: *const u8) -> String {
    let mut n = 0usize;
    while n < MAX_MARSHAL_STRING_BYTES && *p.add(n) != 0 {
        n += 1;
    }
    ansi_to_string(slice::from_raw_parts(p, n))
}

pub(crate) unsafe fn wstr(p: *const u16) -> String {
    let mut n = 0;
    while n < MAX_MARSHAL_STRING_BYTES / 2 && *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf16_lossy(slice::from_raw_parts(p, n))
}

pub(crate) unsafe fn opt_cstr(p: *const u8) -> Option<String> {
    if p.is_null() {
        None
    } else {
        Some(cstr(p))
    }
}

pub(crate) unsafe fn opt_wstr(p: *const u16) -> Option<String> {
    if p.is_null() {
        None
    } else {
        Some(wstr(p))
    }
}

/// List of ANSI strings terminated by double null (AddList / DeleteList).
pub(crate) unsafe fn ansi_list(mut p: *const u8) -> Vec<String> {
    let mut v = Vec::new();
    if p.is_null() {
        return v;
    }
    while *p != 0 {
        let mut n = 0usize;
        while n < MAX_MARSHAL_STRING_BYTES && *p.add(n) != 0 {
            n += 1;
        }
        if n == MAX_MARSHAL_STRING_BYTES {
            break;
        }
        v.push(ansi_to_string(slice::from_raw_parts(p, n)));
        p = p.add(n + 1);
    }
    v
}

/// List of UTF-16 strings terminated by double null.
pub(crate) unsafe fn wide_list(mut p: *const u16) -> Vec<String> {
    let mut v = Vec::new();
    if p.is_null() {
        return v;
    }
    while *p != 0 {
        let mut n = 0;
        while n < MAX_MARSHAL_STRING_BYTES / 2 && *p.add(n) != 0 {
            n += 1;
        }
        if n == MAX_MARSHAL_STRING_BYTES / 2 {
            break;
        }
        v.push(String::from_utf16_lossy(slice::from_raw_parts(p, n)));
        p = p.add(n + 1);
    }
    v
}

/// Find the length of the last complete multi-byte character in an ANSI buffer.
/// Returns the index up to which the buffer contains complete characters.
fn last_complete_ansi_char(bytes: &[u8]) -> usize {
    last_complete_ansi_char_for(bytes, CP_ACP)
}

/// [`last_complete_ansi_char`] for an explicit code page.
///
/// Production always uses the system ANSI code page; the parameter exists so
/// that code-page specific behaviour (multi-byte pages, pages that reject
/// `MB_ERR_INVALID_CHARS`) can be tested on any host.
fn last_complete_ansi_char_for(bytes: &[u8], code_page: u32) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    // MB_ERR_INVALID_CHARS is not supported for every code page / Windows
    // version (e.g. CP_SYMBOL); in that case every probe returns 0 and a
    // validation loop would blank out the whole name. Probe with a single
    // ASCII byte, which is valid on every ANSI code page, to detect whether
    // the flag is accepted.
    let flag_supported = unsafe {
        MultiByteToWideChar(
            code_page,
            MB_ERR_INVALID_CHARS,
            b"A".as_ptr(),
            1,
            null_mut(),
            0,
        ) > 0
    };
    if !flag_supported {
        log_warn!(
            "last_complete_ansi_char: MB_ERR_INVALID_CHARS unsupported for code page {}, truncating at byte boundary",
            code_page
        );
        // Fallback: truncate at cap - 1 (bytes.len()) instead of returning 0.
        return bytes.len();
    }
    // Use MultiByteToWideChar to validate: it fails on incomplete sequences.
    // Validity is not monotonic in the prefix length: a prefix ending in a
    // lead byte is invalid, yet appending that byte's trail byte makes a
    // longer prefix valid again (e.g. CP932). A binary search can therefore
    // stop on a shorter prefix. Walk down from the full length and return
    // the first prefix that decodes completely, which is the longest one.
    let mut end = bytes.len();
    loop {
        unsafe {
            let n = MultiByteToWideChar(
                code_page,
                MB_ERR_INVALID_CHARS,
                bytes.as_ptr(),
                end as i32,
                null_mut(),
                0,
            );
            if n > 0 {
                return end;
            }
        }
        if end == 0 {
            return 0;
        }
        end -= 1;
    }
}

pub(crate) unsafe fn copy_ansi(dst: *mut u8, cap: usize, s: &str) {
    if cap == 0 {
        return;
    }
    let b = string_to_ansi(s);
    let n = if b.len() < cap {
        b.len()
    } else {
        // Truncate at character boundary
        let n = last_complete_ansi_char(&b[..cap - 1]);
        log_warn!(
            "copy_ansi: name truncated to {} of {} ANSI bytes (cap {}): {}",
            n,
            b.len(),
            cap,
            s
        );
        n
    };
    std::ptr::copy_nonoverlapping(b.as_ptr(), dst, n);
    *dst.add(n) = 0;
}

pub(crate) unsafe fn copy_wide(dst: *mut u16, cap: usize, s: &str) {
    if cap == 0 {
        return;
    }
    let w: Vec<u16> = s.encode_utf16().collect();
    let n = wide_truncate_len(&w, cap - 1);
    if n < w.len() {
        log_warn!(
            "copy_wide: name truncated to {} of {} UTF-16 units (cap {}): {}",
            n,
            w.len(),
            cap,
            s
        );
    }
    std::ptr::copy_nonoverlapping(w.as_ptr(), dst, n);
    *dst.add(n) = 0;
}

/// Longest prefix of `units` that fits in `limit` without splitting a
/// surrogate pair. UTF-16 represents one character with one or two units, so
/// cutting between a high and a low surrogate would leave a broken character.
fn wide_truncate_len(units: &[u16], limit: usize) -> usize {
    if units.len() <= limit {
        return units.len();
    }
    if limit > 0 && (0xD800..0xDC00).contains(&units[limit - 1]) {
        limit - 1
    } else {
        limit
    }
}

/// String -> NUL-terminated UTF-16 buffer (for Win32 calls).
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        ansi_list, ansi_representable, ansi_to_string, copy_ansi, copy_wide,
        last_complete_ansi_char, string_to_ansi, wide_list, MAX_MARSHAL_STRING_BYTES,
    };
    use serial_test::serial;
    use std::ptr::null_mut;
    use windows_sys::Win32::Globalization::MultiByteToWideChar;

    #[test]
    fn ascii_roundtrip() {
        assert_eq!(ansi_to_string(b"dir\\file.txt"), "dir\\file.txt");
        assert_eq!(string_to_ansi("dir\\file.txt"), b"dir\\file.txt");
    }

    #[test]
    fn empty_is_empty() {
        assert_eq!(ansi_to_string(b""), "");
        assert!(string_to_ansi("").is_empty());
        // The empty string needs no conversion at all, so it is representable.
        assert!(ansi_representable(""));
    }

    #[test]
    fn copy_ansi_truncates_to_cap_minus_one() {
        let mut buf = [0u8; 5];
        unsafe { copy_ansi(buf.as_mut_ptr(), buf.len(), "abcdefgh") };
        assert_eq!(&buf[..4], b"abcd");
        assert_eq!(buf[4], 0);
    }

    #[test]
    fn copy_wide_truncates_to_cap_minus_one() {
        let mut buf = [0u16; 5];
        unsafe { copy_wide(buf.as_mut_ptr(), buf.len(), "abcdefgh") };
        assert_eq!(
            &buf[..4],
            &[b'a' as u16, b'b' as u16, b'c' as u16, b'd' as u16]
        );
        assert_eq!(buf[4], 0);
    }

    #[test]
    fn copy_wide_does_not_split_surrogate_pair() {
        // "a😀" is 'a' + a high/low surrogate pair. With room for two units
        // the high surrogate is the last unit that fits, so it must be
        // dropped together with the low one.
        let mut buf = [0u16; 3];
        unsafe { copy_wide(buf.as_mut_ptr(), buf.len(), "a\u{1F600}") };
        assert_eq!(&buf[..1], &[b'a' as u16]);
        assert_eq!(buf[1], 0);
    }

    #[test]
    fn copy_wide_keeps_complete_surrogate_pair() {
        let mut buf = [0u16; 4];
        unsafe { copy_wide(buf.as_mut_ptr(), buf.len(), "a\u{1F600}") };
        assert_eq!(&buf[..3], &[b'a' as u16, 0xD83D, 0xDE00]);
        assert_eq!(buf[3], 0);
    }

    #[test]
    fn copy_with_zero_capacity_writes_nothing() {
        // A zero cap cannot even hold the terminator, so the buffers must be
        // left untouched instead of writing out of bounds.
        let mut ansi = [0xAAu8; 2];
        unsafe { copy_ansi(ansi.as_mut_ptr(), 0, "abc") };
        assert_eq!(ansi, [0xAA, 0xAA]);

        let mut wide = [0xAAAAu16; 2];
        unsafe { copy_wide(wide.as_mut_ptr(), 0, "abc") };
        assert_eq!(wide, [0xAAAA, 0xAAAA]);
    }

    #[test]
    fn copy_ansi_with_capacity_one_writes_only_the_terminator() {
        // cap - 1 is the empty prefix, which contains no complete character.
        let mut buf = [0xAAu8; 1];
        unsafe { copy_ansi(buf.as_mut_ptr(), buf.len(), "abcdefgh") };
        assert_eq!(buf, [0]);
    }

    #[test]
    #[serial]
    fn truncation_warnings_are_logged() {
        use crate::logging::{init, reset_for_test};

        reset_for_test();
        let log_path =
            std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
                .join("diskdir.log");
        let _ = std::fs::remove_file(&log_path);
        std::env::set_var("DISKDIR_LOG", "1");
        init();

        let mut ansi = [0u8; 5];
        unsafe { copy_ansi(ansi.as_mut_ptr(), ansi.len(), "abcdefgh") };
        let mut wide = [0u16; 5];
        unsafe { copy_wide(wide.as_mut_ptr(), wide.len(), "abcdefgh") };

        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            log.contains("copy_ansi: name truncated"),
            "log missing ANSI truncation warning:\n{log}"
        );
        assert!(
            log.contains("copy_wide: name truncated"),
            "log missing wide truncation warning:\n{log}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    #[test]
    fn ansi_list_reads_double_null_terminated_strings() {
        let mut buf = Vec::new();
        for name in ["one.txt", "two.txt", "three.txt"] {
            buf.extend_from_slice(name.as_bytes());
            buf.push(0);
        }
        buf.push(0);

        let names = unsafe { ansi_list(buf.as_ptr()) };
        assert_eq!(names, vec!["one.txt", "two.txt", "three.txt"]);
    }

    #[test]
    fn ansi_list_handles_null_and_empty_lists() {
        assert!(unsafe { ansi_list(std::ptr::null()) }.is_empty());

        let buf = [0u8];
        assert!(unsafe { ansi_list(buf.as_ptr()) }.is_empty());
    }

    #[test]
    fn ansi_list_stops_at_an_unterminated_oversized_string() {
        // A list that never terminates must be abandoned instead of reading
        // past the cap.
        let buf = vec![b'A'; MAX_MARSHAL_STRING_BYTES + 8];
        assert!(unsafe { ansi_list(buf.as_ptr()) }.is_empty());
    }

    #[test]
    fn wide_list_reads_double_null_terminated_strings() {
        let mut buf: Vec<u16> = Vec::new();
        for name in ["one.txt", "two.txt", "three.txt"] {
            buf.extend(name.encode_utf16());
            buf.push(0);
        }
        buf.push(0);

        let names = unsafe { wide_list(buf.as_ptr()) };
        assert_eq!(names, vec!["one.txt", "two.txt", "three.txt"]);
    }

    #[test]
    fn wide_list_handles_null_and_empty_lists() {
        assert!(unsafe { wide_list(std::ptr::null()) }.is_empty());

        let buf = [0u16];
        assert!(unsafe { wide_list(buf.as_ptr()) }.is_empty());
    }

    #[test]
    fn wide_list_stops_at_an_unterminated_oversized_string() {
        let buf = vec![b'A' as u16; MAX_MARSHAL_STRING_BYTES / 2 + 8];
        assert!(unsafe { wide_list(buf.as_ptr()) }.is_empty());
    }

    /// Shift-JIS has lead/trail byte pairs, so an incomplete prefix is invalid.
    const CP_SHIFT_JIS: u32 = 932;
    /// CP_SYMBOL rejects `MB_ERR_INVALID_CHARS`.
    const CP_SYMBOL: u32 = 42;

    /// Whether a code page is available on this host.
    fn code_page_available(code_page: u32) -> bool {
        let converted =
            unsafe { MultiByteToWideChar(code_page, 0, b"A".as_ptr(), 1, null_mut(), 0) };
        converted > 0
    }

    #[test]
    fn last_complete_ansi_char_walks_back_to_a_valid_prefix() {
        // Shift-JIS ships with every Windows installation, so the multi-byte
        // truncation logic is always exercised.
        assert!(code_page_available(CP_SHIFT_JIS), "CP932 must be available");
        // 0x81 is a lead byte without a trail byte: no complete character.
        assert_eq!(
            super::last_complete_ansi_char_for(&[0x81], CP_SHIFT_JIS),
            0,
            "a lone lead byte is not a complete character"
        );
        // With one ASCII byte in front, only that byte survives.
        assert_eq!(
            super::last_complete_ansi_char_for(&[b'A', 0x81], CP_SHIFT_JIS),
            1,
            "the trailing lead byte must be dropped"
        );
        // A complete lead/trail pair is kept as is.
        assert_eq!(
            super::last_complete_ansi_char_for(&[b'A', 0x81, 0x40], CP_SHIFT_JIS),
            3,
            "a complete multi-byte character must be kept"
        );
    }

    #[test]
    #[serial]
    fn code_page_without_invalid_char_support_truncates_at_a_byte_boundary() {
        use crate::logging::{init, reset_for_test};

        assert!(
            code_page_available(CP_SYMBOL),
            "CP_SYMBOL must be available"
        );
        reset_for_test();
        let log_path =
            std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
                .join("diskdir.log");
        let _ = std::fs::remove_file(&log_path);
        std::env::set_var("DISKDIR_LOG", "1");
        init();

        // CP_SYMBOL rejects MB_ERR_INVALID_CHARS, so validation is impossible
        // and the whole buffer is kept instead of being blanked out.
        assert_eq!(
            super::last_complete_ansi_char_for(&[b'A', 0xFF], CP_SYMBOL),
            2,
            "without validation the buffer must be kept whole"
        );

        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            log.contains("MB_ERR_INVALID_CHARS unsupported"),
            "log missing code-page warning:\n{log}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    #[test]
    fn last_complete_ansi_char_on_the_system_code_page() {
        // Every ASCII byte is a complete character on any ANSI code page.
        assert_eq!(last_complete_ansi_char(b"abc"), 3);
        assert_eq!(last_complete_ansi_char(b""), 0);
    }

    /// A code page that is not installed makes every conversion fail, which is
    /// the only way to reach the lossy fallbacks.
    const CP_INVALID: u32 = 0x00FF_FFFE;

    #[test]
    #[serial]
    fn ansi_to_string_falls_back_to_lossy_utf8() {
        use crate::logging::{init, reset_for_test};

        reset_for_test();
        let log_path =
            std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
                .join("diskdir.log");
        let _ = std::fs::remove_file(&log_path);
        std::env::set_var("DISKDIR_LOG", "1");
        init();

        // The bytes are valid UTF-8, so the fallback can return them as is.
        assert_eq!(
            super::ansi_to_string_for("Привет".as_bytes(), CP_INVALID),
            "Привет",
            "the fallback must decode the bytes as UTF-8"
        );

        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            log.contains("MultiByteToWideChar failed"),
            "log missing conversion warning:\n{log}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    #[test]
    #[serial]
    fn string_to_ansi_falls_back_to_ascii_with_question_marks() {
        use crate::logging::{init, reset_for_test};

        reset_for_test();
        let log_path =
            std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
                .join("diskdir.log");
        let _ = std::fs::remove_file(&log_path);
        std::env::set_var("DISKDIR_LOG", "1");
        init();

        // ASCII survives, everything else becomes '?'.
        assert_eq!(super::string_to_ansi_for("abЖz", CP_INVALID), b"ab?z");

        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            log.contains("WideCharToMultiByte failed"),
            "log missing conversion warning:\n{log}"
        );

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();
    }

    #[test]
    fn ansi_representable_is_false_when_the_conversion_fails() {
        // A failed query cannot prove representability, so the answer is false.
        assert!(!super::ansi_representable_for("abc", CP_INVALID));
    }
}
