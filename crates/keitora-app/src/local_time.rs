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

/// The local zone's offset from UTC in minutes east at epoch `ms` (the zone's rule in force
/// then); 0 when it can't be read.
#[cfg(unix)]
pub fn local_offset_min_at(ms: i64) -> i32 {
    static TZSET: std::sync::Once = std::sync::Once::new();
    // SAFETY: reads the zone settings once, before any `localtime_r`.
    TZSET.call_once(|| unsafe { tzset() });
    let secs = ms.div_euclid(1000) as libc::time_t;
    // SAFETY: an all-zero `tm` is valid plain data.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are live for the call.
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return 0;
    }
    (tm.tm_gmtoff / 60) as i32
}

#[cfg(unix)]
extern "C" {
    fn tzset();
}

#[cfg(not(any(windows, unix)))]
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

    /// Prints the offsets at the dates below, for [`each_zone_has_its_own_offsets`] to run
    /// in a child process with its own `TZ` (the test's own environment never changes).
    #[cfg(unix)]
    #[test]
    #[ignore = "run by each_zone_has_its_own_offsets"]
    fn print_offsets() {
        let july = T0 + 181 * 86_400_000;
        let before_1970 = -86_400_000 * 365 + 1; // 1969-01-01, winter
        println!(
            "OFFSETS {} {} {}",
            local_offset_min_at(T0),
            local_offset_min_at(july),
            local_offset_min_at(before_1970)
        );
    }

    #[cfg(unix)]
    #[test]
    fn each_zone_has_its_own_offsets() {
        let exe = std::env::current_exe().unwrap();
        for (tz, want) in [
            ("America/New_York", "-300 -240 -300"),
            ("Asia/Kolkata", "330 330 330"),
            ("UTC", "0 0 0"),
        ] {
            let out = std::process::Command::new(&exe)
                .args(["--exact", "local_time::tests::print_offsets"])
                .args(["--ignored", "--nocapture", "--test-threads=1"])
                .env_clear()
                .env("TZ", tz)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            let got = text
                .lines()
                .find_map(|l| l.split_once("OFFSETS ").map(|(_, o)| o.trim()))
                .unwrap_or_else(|| panic!("{tz}: {text}"));
            assert_eq!(got, want, "{tz}");
        }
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
