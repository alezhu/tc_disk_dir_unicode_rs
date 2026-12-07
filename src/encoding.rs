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
    if b.is_empty() {
        return String::new();
    }
    unsafe {
        let n = MultiByteToWideChar(CP_ACP, 0, b.as_ptr(), b.len() as i32, null_mut(), 0);
        if n <= 0 {
            log_warn!("ansi_to_string: MultiByteToWideChar failed, using lossy UTF-8 fallback");
            return String::from_utf8_lossy(b).into_owned();
        }
        let mut w = vec![0u16; n as usize];
        MultiByteToWideChar(CP_ACP, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
        String::from_utf16_lossy(&w)
    }
}

/// String -> ANSI bytes.
pub(crate) fn string_to_ansi(s: &str) -> Vec<u8> {
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return Vec::new();
    }
    unsafe {
        let n = WideCharToMultiByte(
            CP_ACP,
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
            CP_ACP,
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
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return true;
    }
    const WC_NO_BEST_FIT_CHARS: u32 = 0x400;
    unsafe {
        let n = WideCharToMultiByte(
            CP_ACP,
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
            CP_ACP,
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
            CP_ACP,
            MB_ERR_INVALID_CHARS,
            b"A".as_ptr(),
            1,
            null_mut(),
            0,
        ) > 0
    };
    if !flag_supported {
        log_warn!(
            "last_complete_ansi_char: MB_ERR_INVALID_CHARS unsupported for CP_ACP, truncating at byte boundary"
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
                CP_ACP,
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
    use super::{ansi_to_string, copy_ansi, copy_wide, string_to_ansi};

    #[test]
    fn ascii_roundtrip() {
        assert_eq!(ansi_to_string(b"dir\\file.txt"), "dir\\file.txt");
        assert_eq!(string_to_ansi("dir\\file.txt"), b"dir\\file.txt");
    }

    #[test]
    fn empty_is_empty() {
        assert_eq!(ansi_to_string(b""), "");
        assert!(string_to_ansi("").is_empty());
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
}
