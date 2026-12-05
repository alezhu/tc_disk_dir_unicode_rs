//! Time in diskdir format.
//!
//! Archive stores time as text (`year.month.day`, `hours:minutes.seconds`),
//! Total Commander expects DOS time as `(date << 16) | time`,
//! while filesystem needs `SYSTEMTIME`/`FILETIME`.

use std::fs::File;
use std::os::windows::io::AsRawHandle;
use std::ptr::null;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::{
    FileTimeToLocalFileTime, LocalFileTimeToFileTime, SetFileTime,
};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};

/// DOS time: (date << 16) | time.
pub(crate) fn pack_dos_time(y: u16, mo: u16, d: u16, h: u16, mi: u16, s: u16) -> i32 {
    let date = ((y.wrapping_sub(1980) as u32) << 9) | ((mo as u32) << 5) | d as u32;
    let time = ((h as u32) << 11) | ((mi as u32) << 5) | (s as u32 >> 1);
    ((date << 16) | time) as i32
}

/// "year.month.day" + "h:min.sec" -> DOS time, or -1 (unknown time).
pub(crate) fn parse_dos_time(date: Option<&str>, time: Option<&str>) -> i32 {
    let Some(date) = date else { return -1 };
    let mut it = date.split('.').map(|s| s.trim().parse::<u16>().ok());
    let (Some(Some(mut y)), Some(Some(mo)), Some(Some(d))) = (it.next(), it.next(), it.next())
    else {
        return -1;
    };
    if y < 1900 {
        y += if y < 80 { 2000 } else { 1900 };
    }
    // DOS time format only supports years 1980-2107 (stored as 0-127)
    if y < 1980 {
        return -1;
    }
    let (mut h, mut mi, mut s) = (0u16, 0u16, 0u16);
    if let Some(t) = time {
        if let Some((hs, rest)) = t.split_once(':') {
            h = hs.trim().parse().unwrap_or(0);
            let (ms, ss) = rest.split_once('.').unwrap_or((rest, ""));
            mi = ms.trim().parse().unwrap_or(0);
            s = ss.trim().parse().unwrap_or(0);
        }
    }
    pack_dos_time(y, mo, d, h, mi, s)
}

/// FILETIME (100-ns since 1601 UTC) -> local SYSTEMTIME.
pub(crate) fn local_systemtime_from_filetime(t: u64) -> SYSTEMTIME {
    let ft = FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    unsafe {
        let mut local: FILETIME = std::mem::zeroed();
        let mut st: SYSTEMTIME = std::mem::zeroed();
        FileTimeToLocalFileTime(&ft, &mut local);
        FileTimeToSystemTime(&local, &mut st);
        st
    }
}

/// Set file time from DOS format by path (file must be closed).
pub(crate) fn set_file_dos_time_by_path(path: &str, dos: i32) -> std::io::Result<()> {
    if dos == -1 {
        return Ok(());
    }
    let t = dos as u32;
    unsafe {
        let date = (t >> 16) as u16;
        let time = (t & 0xFFFF) as u16;
        let st = SYSTEMTIME {
            wYear: ((date >> 9) & 0x7F) + 1980,
            wMonth: (date >> 5) & 0x0F,
            wDayOfWeek: 0,
            wDay: date & 0x1F,
            wHour: time >> 11,
            wMinute: (time >> 5) & 0x3F,
            wSecond: (time & 0x1F) * 2,
            wMilliseconds: 0,
        };
        let mut local: FILETIME = std::mem::zeroed();
        let mut utc: FILETIME = std::mem::zeroed();
        if SystemTimeToFileTime(&st, &mut local) != 0
            && LocalFileTimeToFileTime(&local, &mut utc) != 0
        {
            use std::fs::OpenOptions;
            use std::os::windows::io::AsRawHandle;
            let f = OpenOptions::new().write(true).open(path)?;
            SetFileTime(f.as_raw_handle(), null(), null(), &utc);
        }
    }
    Ok(())
}

/// Set file time from DOS format (for archive extraction).
pub(crate) fn set_file_dos_time(f: &File, dos: i32) {
    if dos == -1 {
        return;
    }
    let t = dos as u32;
    unsafe {
        let date = (t >> 16) as u16;
        let time = (t & 0xFFFF) as u16;
        let st = SYSTEMTIME {
            wYear: ((date >> 9) & 0x7F) + 1980,
            wMonth: (date >> 5) & 0x0F,
            wDayOfWeek: 0,
            wDay: date & 0x1F,
            wHour: time >> 11,
            wMinute: (time >> 5) & 0x3F,
            wSecond: (time & 0x1F) * 2,
            wMilliseconds: 0,
        };
        let mut local: FILETIME = std::mem::zeroed();
        let mut utc: FILETIME = std::mem::zeroed();
        if SystemTimeToFileTime(&st, &mut local) != 0
            && LocalFileTimeToFileTime(&local, &mut utc) != 0
        {
            SetFileTime(f.as_raw_handle(), null(), null(), &utc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{pack_dos_time, parse_dos_time};

    #[test]
    fn pack_and_parse_roundtrip() {
        let dos = pack_dos_time(2026, 12, 4, 9, 5, 30);
        assert_eq!(parse_dos_time(Some("2026.12.04"), Some("9:05.30")), dos);
    }

    #[test]
    fn two_digit_year_is_2000s() {
        assert_eq!(
            parse_dos_time(Some("26.1.2"), Some("0:0.0")),
            pack_dos_time(2026, 1, 2, 0, 0, 0)
        );
    }

    #[test]
    fn missing_or_broken_date_means_unknown() {
        assert_eq!(parse_dos_time(None, Some("1:2.3")), -1);
        assert_eq!(parse_dos_time(Some("bad"), None), -1);
    }

    #[test]
    fn missing_time_defaults_to_midnight() {
        assert_eq!(
            parse_dos_time(Some("2026.03.04"), None),
            pack_dos_time(2026, 3, 4, 0, 0, 0)
        );
    }

    #[test]
    fn year_before_1980_returns_unknown() {
        // DOS format cannot represent dates before 1980
        assert_eq!(parse_dos_time(Some("1979.12.31"), Some("23:59.59")), -1);
        assert_eq!(parse_dos_time(Some("1900.01.01"), None), -1);
    }
}
