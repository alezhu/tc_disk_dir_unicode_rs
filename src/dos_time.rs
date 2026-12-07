//! Time in diskdir format.
//!
//! Archive stores time as text (`year.month.day`, `hours:minutes.seconds`),
//! Total Commander expects DOS time as `(date << 16) | time`,
//! while filesystem needs `SYSTEMTIME`/`FILETIME`.

use std::io;
use std::ptr::null;

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::SetFileTime;
use windows_sys::Win32::System::Time::{
    FileTimeToSystemTime, GetTimeZoneInformation, SystemTimeToFileTime,
    SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime, TIME_ZONE_INFORMATION,
};

/// DOS time: (date << 16) | time.
/// Returns -1 if any component is out of valid DOS time range.
pub(crate) fn pack_dos_time(y: u16, mo: u16, d: u16, h: u16, mi: u16, s: u16) -> i32 {
    // DOS date: 7 bits year (1980-2107), 4 bits month (1-12), 5 bits day (1-31)
    // DOS time: 5 bits hour (0-23), 6 bits minute (0-59), 5 bits second/2 (0-29, representing 0-58)
    if !(1980..=2107).contains(&y)
        || !(1..=12).contains(&mo)
        || !valid_day(y, mo, d)
        || h > 23
        || mi > 59
        || s > 59
    {
        return -1;
    }
    let date = ((y - 1980) as u32) << 9 | ((mo as u32) << 5) | d as u32;
    let time = ((h as u32) << 11) | ((mi as u32) << 5) | (s as u32 >> 1);
    ((date << 16) | time) as i32
}

fn valid_day(year: u16, month: u16, day: u16) -> bool {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day >= 1 && day <= days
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
    if !(1980..=2107).contains(&y) {
        return -1;
    }
    // Validate month and actual day of month.
    if !(1..=12).contains(&mo) || !valid_day(y, mo, d) {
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
    // Validate time components: hours (0-23), minutes (0-59), seconds (0-59)
    if h > 23 || mi > 59 || s > 59 {
        return -1;
    }
    pack_dos_time(y, mo, d, h, mi, s)
}

/// FILETIME (100-ns since 1601 UTC) -> local SYSTEMTIME.
pub(crate) fn local_systemtime_from_filetime(t: u64) -> io::Result<SYSTEMTIME> {
    let ft = FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    unsafe {
        let mut utc_st: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc_st) == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "FileTimeToSystemTime failed",
            ));
        }

        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        if GetTimeZoneInformation(&mut tzi) == u32::MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "GetTimeZoneInformation failed",
            ));
        }

        let mut local_st: SYSTEMTIME = std::mem::zeroed();
        if SystemTimeToTzSpecificLocalTime(&tzi, &utc_st, &mut local_st) == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SystemTimeToTzSpecificLocalTime failed",
            ));
        }
        Ok(local_st)
    }
}

/// Convert DOS time to FILETIME (UTC).
fn dos_time_to_filetime_utc(dos: u32) -> io::Result<FILETIME> {
    let date = (dos >> 16) as u16;
    let time = (dos & 0xFFFF) as u16;
    let local_st = SYSTEMTIME {
        wYear: ((date >> 9) & 0x7F) + 1980,
        wMonth: (date >> 5) & 0x0F,
        wDayOfWeek: 0,
        wDay: date & 0x1F,
        wHour: time >> 11,
        wMinute: (time >> 5) & 0x3F,
        wSecond: (time & 0x1F) * 2,
        wMilliseconds: 0,
    };

    let mut tzi: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetTimeZoneInformation(&mut tzi) } == u32::MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "GetTimeZoneInformation failed",
        ));
    }

    let mut utc_st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        if TzSpecificLocalTimeToSystemTime(&tzi, &local_st, &mut utc_st) == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "TzSpecificLocalTimeToSystemTime failed",
            ));
        }
    }

    let mut utc: FILETIME = unsafe { std::mem::zeroed() };
    unsafe {
        if SystemTimeToFileTime(&utc_st, &mut utc) == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SystemTimeToFileTime failed",
            ));
        }
    }
    Ok(utc)
}

/// Set file time from DOS format by path (file must be closed).
#[allow(dead_code)]
pub(crate) fn set_file_dos_time_by_path(path: &str, dos: i32) -> io::Result<()> {
    if dos == -1 {
        return Ok(());
    }
    let utc = dos_time_to_filetime_utc(dos as u32)?;
    unsafe {
        use std::fs::OpenOptions;
        use std::os::windows::io::AsRawHandle;
        let f = OpenOptions::new().write(true).open(path)?;
        if SetFileTime(f.as_raw_handle(), null(), null(), &utc) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Set file time from DOS format on an already open file handle.
pub(crate) fn set_file_dos_time_by_handle(file: &std::fs::File, dos: i32) -> io::Result<()> {
    if dos == -1 {
        return Ok(());
    }
    let utc = dos_time_to_filetime_utc(dos as u32)?;
    unsafe {
        use std::os::windows::io::AsRawHandle;
        if SetFileTime(file.as_raw_handle(), null(), null(), &utc) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        local_systemtime_from_filetime, pack_dos_time, parse_dos_time, set_file_dos_time_by_path,
    };
    use std::os::windows::fs::MetadataExt;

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

    #[test]
    fn year_after_2107_returns_unknown() {
        // DOS format cannot represent dates after 2107 (7-bit year field)
        assert_eq!(parse_dos_time(Some("2108.01.01"), Some("0:0.0")), -1);
        assert_eq!(parse_dos_time(Some("2200.12.31"), None), -1);
        assert_eq!(pack_dos_time(2108, 1, 1, 0, 0, 0), -1);
    }

    #[test]
    fn invalid_month_returns_unknown() {
        assert_eq!(parse_dos_time(Some("2026.00.01"), None), -1);
        assert_eq!(parse_dos_time(Some("2026.13.01"), None), -1);
        assert_eq!(pack_dos_time(2026, 0, 1, 0, 0, 0), -1);
        assert_eq!(pack_dos_time(2026, 13, 1, 0, 0, 0), -1);
    }

    #[test]
    fn invalid_day_returns_unknown() {
        assert_eq!(parse_dos_time(Some("2026.01.00"), None), -1);
        assert_eq!(parse_dos_time(Some("2026.01.32"), None), -1);
    }

    #[test]
    fn february_day_must_exist_in_calendar() {
        assert_eq!(parse_dos_time(Some("2023.02.29"), None), -1);
        assert_ne!(parse_dos_time(Some("2024.02.29"), None), -1);
        assert_eq!(pack_dos_time(2026, 1, 0, 0, 0, 0), -1);
        assert_eq!(pack_dos_time(2026, 1, 32, 0, 0, 0), -1);
    }

    #[test]
    fn invalid_hours_returns_unknown() {
        assert_eq!(parse_dos_time(Some("2026.01.01"), Some("24:00.00")), -1);
        assert_eq!(parse_dos_time(Some("2026.01.01"), Some("25:00.00")), -1);
        assert_eq!(pack_dos_time(2026, 1, 1, 24, 0, 0), -1);
    }

    #[test]
    fn invalid_minutes_returns_unknown() {
        assert_eq!(parse_dos_time(Some("2026.01.01"), Some("12:60.00")), -1);
        assert_eq!(parse_dos_time(Some("2026.01.01"), Some("12:99.00")), -1);
        assert_eq!(pack_dos_time(2026, 1, 1, 12, 60, 0), -1);
    }

    #[test]
    fn invalid_seconds_returns_unknown() {
        assert_eq!(parse_dos_time(Some("2026.01.01"), Some("12:00.60")), -1);
        assert_eq!(parse_dos_time(Some("2026.01.01"), Some("12:00.99")), -1);
        assert_eq!(pack_dos_time(2026, 1, 1, 12, 0, 60), -1);
    }

    #[test]
    fn set_file_time_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("time.txt");
        std::fs::write(&path, b"x").unwrap();

        let dos = pack_dos_time(2024, 5, 6, 7, 8, 10);
        set_file_dos_time_by_path(path.to_str().unwrap(), dos).unwrap();

        let md = std::fs::metadata(&path).unwrap();
        let st = local_systemtime_from_filetime(md.last_write_time()).unwrap();
        assert_eq!(
            (st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond),
            (2024, 5, 6, 7, 8, 10)
        );
    }

    #[test]
    fn set_file_time_on_missing_path_reports_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.txt");
        let dos = pack_dos_time(2024, 5, 6, 7, 8, 10);
        assert!(set_file_dos_time_by_path(path.to_str().unwrap(), dos).is_err());
    }

    #[test]
    fn unknown_dos_time_is_a_no_op() {
        // -1 means "unknown time": nothing to set, and no error even for a
        // path that does not exist.
        assert!(set_file_dos_time_by_path("does-not-exist.txt", -1).is_ok());
    }
}
