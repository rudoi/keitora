//! The local zone's offset from UTC at a given instant (the drawer's health and agent
//! update times), with the daylight saving rule in force then, not now's.

/// Milliseconds from 1601-01-01 (a `FILETIME`'s origin) to the Unix epoch.
#[cfg(any(windows, test))]
const FILETIME_EPOCH_MS: i64 = 11_644_473_600_000;

/// Epoch `ms` as a `FILETIME`'s 100 ns ticks since 1601.
#[cfg(any(windows, test))]
pub fn filetime_ticks(ms: i64) -> u64 {
    ((ms + FILETIME_EPOCH_MS) * 10_000) as u64
}

/// The minutes east of UTC between a UTC `FILETIME` and the same instant's local one.
#[cfg(any(windows, test))]
pub fn ticks_offset_min(utc: u64, local: u64) -> i32 {
    ((local as i64 - utc as i64) / 600_000_000) as i32
}

/// The local zone's offset from UTC in minutes east at epoch `ms`: the daylight saving
/// rule in force then, not now's.
#[cfg(windows)]
pub fn local_offset_min_at(ms: i64) -> i32 {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    };
    let ticks = filetime_ticks(ms);
    let utc_ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: each call reads and fills the structs it is given; zeroed is a valid start,
    // and a null zone means the current one (with its rules for that date).
    let local_ft = unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        let mut ft: FILETIME = std::mem::zeroed();
        if FileTimeToSystemTime(&utc_ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            || SystemTimeToFileTime(&local, &mut ft) == 0
        {
            return 0;
        }
        ft
    };
    let local = (u64::from(local_ft.dwHighDateTime) << 32) | u64::from(local_ft.dwLowDateTime);
    ticks_offset_min(ticks, local)
}

/// The local zone's offset from UTC; elsewhere UTC, until the app reads the zone there.
#[cfg(not(windows))]
pub fn local_offset_min_at(_ms: i64) -> i32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_767_261_600_000; // 2026-01-01T10:00:00Z

    /// The Unix epoch is 11 644 473 600 s after 1601 in 100 ns ticks; the offset is the
    /// local ticks' lead in minutes.
    #[test]
    fn filetime_ticks_and_their_offset() {
        assert_eq!(filetime_ticks(0), 116_444_736_000_000_000);
        assert_eq!(filetime_ticks(1), 116_444_736_000_010_000);
        let t = filetime_ticks(T0);
        assert_eq!(ticks_offset_min(t, t + 90 * 600_000_000), 90);
        assert_eq!(ticks_offset_min(t, t - 300 * 600_000_000), -300);
    }

    /// The offset is a whole number of minutes within a day either way, winter and summer.
    #[test]
    fn the_local_offset_is_sane() {
        let july = T0 + 181 * 86_400_000;
        for ms in [T0, july] {
            assert!(local_offset_min_at(ms).abs() <= 14 * 60);
        }
    }
}
