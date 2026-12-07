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
    if !(1980..=2107).contains(&y) || !valid_day(y, mo, d) || h > 23 || mi > 59 || s > 59 {
        return -1;
    }
    let date = ((y - 1980) as u32) << 9 | ((mo as u32) << 5) | d as u32;
    let time = ((h as u32) << 11) | ((mi as u32) << 5) | (s as u32 >> 1);
    ((date << 16) | time) as i32
}

/// Whether `day` exists in `month` of `year`. An out-of-range month or day is
/// rejected, so this is the single place that validates a calendar date.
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
    if !valid_day(y, mo, d) {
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

/// Error for a Win32 call that unexpectedly failed.
///
/// These branches are defensive: on a working Windows host the time-zone calls
/// cannot fail for a value produced by `FileTimeToSystemTime`, so they are not
/// covered by tests. They must still be handled, otherwise a broken system
/// time-zone configuration would silently produce a wrong file time.
fn win32_error(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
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
            return Err(win32_error("FileTimeToSystemTime failed"));
        }

        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        if GetTimeZoneInformation(&mut tzi) == u32::MAX {
            return Err(win32_error("GetTimeZoneInformation failed"));
        }

        let mut local_st: SYSTEMTIME = std::mem::zeroed();
        if SystemTimeToTzSpecificLocalTime(&tzi, &utc_st, &mut local_st) == 0 {
            return Err(win32_error("SystemTimeToTzSpecificLocalTime failed"));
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
        return Err(win32_error("GetTimeZoneInformation failed"));
    }

    let mut utc_st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        if TzSpecificLocalTimeToSystemTime(&tzi, &local_st, &mut utc_st) == 0 {
            return Err(win32_error("TzSpecificLocalTimeToSystemTime failed"));
        }
    }

    let mut utc: FILETIME = unsafe { std::mem::zeroed() };
    unsafe {
        if SystemTimeToFileTime(&utc_st, &mut utc) == 0 {
            return Err(win32_error("SystemTimeToFileTime failed"));
        }
    }
    Ok(utc)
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
        local_systemtime_from_filetime, pack_dos_time, parse_dos_time, set_file_dos_time_by_handle,
    };
    use std::os::windows::fs::MetadataExt;

    /// Set the DOS time on a freshly created file and read it back through the
    /// metadata the plugin uses.
    fn set_time_and_read_back(dos: i32) -> std::io::Result<(u16, u16, u16, u16, u16, u16)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("time.txt");
        std::fs::write(&path, b"x")?;
        let file = std::fs::File::options().write(true).open(&path)?;
        set_file_dos_time_by_handle(&file, dos)?;
        drop(file);

        let md = std::fs::metadata(&path)?;
        let st = local_systemtime_from_filetime(md.last_write_time())?;
        Ok((
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond,
        ))
    }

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
        let dos = pack_dos_time(2024, 5, 6, 7, 8, 10);
        assert_eq!(
            set_time_and_read_back(dos).unwrap(),
            (2024, 5, 6, 7, 8, 10),
            "the DOS time must survive the round trip"
        );
    }

    #[test]
    fn unknown_dos_time_is_a_no_op() {
        // -1 means "unknown time": nothing to set, and no error even for a
        // file that was opened without write attributes.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("noop.txt");
        std::fs::write(&path, b"x").unwrap();
        let file = std::fs::File::open(&path).unwrap();

        assert!(set_file_dos_time_by_handle(&file, -1).is_ok());
    }

    #[test]
    fn months_with_thirty_days_are_validated() {
        for month in [4u16, 6, 9, 11] {
            assert_eq!(
                parse_dos_time(Some(&format!("2026.{month:02}.30")), None),
                pack_dos_time(2026, month, 30, 0, 0, 0),
                "the 30th must exist in month {month}"
            );
            assert_eq!(
                parse_dos_time(Some(&format!("2026.{month:02}.31")), None),
                -1,
                "the 31st must not exist in month {month}"
            );
        }
    }

    #[test]
    fn time_without_separator_is_treated_as_midnight() {
        // A malformed time field is ignored instead of rejecting the entry.
        assert_eq!(
            parse_dos_time(Some("2026.03.04"), Some("1230")),
            pack_dos_time(2026, 3, 4, 0, 0, 0)
        );
    }

    #[test]
    fn filetime_out_of_range_is_reported_as_invalid_data() {
        // FileTimeToSystemTime rejects values outside the FILETIME range.
        let err = local_systemtime_from_filetime(u64::MAX)
            .err()
            .expect("out-of-range FILETIME must not convert");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn invalid_local_time_cannot_be_converted_to_utc() {
        // A DOS date with month 0 and day 0 is not a real SYSTEMTIME, so the
        // local-to-UTC conversion must report an error instead of a bogus time.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zero.txt");
        std::fs::write(&path, b"x").unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();

        let err = set_file_dos_time_by_handle(&file, 0).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn handle_without_write_attributes_reports_an_error() {
        // SetFileTime needs FILE_WRITE_ATTRIBUTES; a read-only handle does not
        // have it, so the OS error must be surfaced.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("readonly.txt");
        std::fs::write(&path, b"x").unwrap();
        let file = std::fs::File::open(&path).unwrap();

        let dos = pack_dos_time(2024, 5, 6, 7, 8, 10);
        let err = set_file_dos_time_by_handle(&file, dos).unwrap_err();
        assert_eq!(
            err.raw_os_error(),
            Some(5),
            "expected ERROR_ACCESS_DENIED, got {err}"
        );
    }
}
