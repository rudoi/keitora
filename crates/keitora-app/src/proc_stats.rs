//! Process counters for the perf reports and the startup phases (Windows and a Mac; `None`
//! elsewhere): the process's age, its CPU time and its memory.
//!
//! A Mac's numbers come from other system counters than Windows', so the two can't be
//! compared with each other (the perf baselines are Windows').

use std::time::Duration;

/// Memory, in bytes.
#[cfg(feature = "perf")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Only the Windows and Mac counters build one; elsewhere `memory()` is always `None`.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub struct Memory {
    pub working_set: u64,
    pub private_working_set: u64,
    /// Commit charge (`PrivateUsage`).
    pub private_bytes: u64,
}

#[cfg(windows)]
fn ticks(ft: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// 100 ns ticks to a duration. Only the Windows counters report ticks.
#[cfg(any(windows, feature = "perf"))]
pub fn from_ticks(t: u64) -> Duration {
    Duration::from_nanos(t.saturating_mul(100))
}

/// (creation time, kernel + user CPU time), in 100 ns ticks.
#[cfg(windows)]
fn times() -> Option<(u64, u64)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let z = || FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (z(), z(), z(), z());
    // SAFETY: the pseudo handle needs no closing; the four out-pointers are live.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    (ok != 0).then(|| (ticks(created), ticks(kernel) + ticks(user)))
}

/// CPU time this process has used, kernel and user.
#[cfg(all(windows, feature = "perf"))]
pub fn cpu_time() -> Option<Duration> {
    times().map(|(_, cpu)| from_ticks(cpu))
}

/// Wall time since this process was created.
#[cfg(windows)]
pub fn since_start() -> Option<Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    let (created, _) = times()?;
    let mut now = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: writes one FILETIME to a live pointer.
    unsafe { GetSystemTimePreciseAsFileTime(&mut now) };
    Some(from_ticks(ticks(now).saturating_sub(created)))
}

/// The process's memory counters.
#[cfg(all(windows, feature = "perf"))]
pub fn memory() -> Option<Memory> {
    memory_counters(None).map(|c| Memory {
        working_set: c.WorkingSetSize as u64,
        private_working_set: c.PrivateWorkingSetSize as u64,
        private_bytes: c.PrivateUsage as u64,
    })
}

/// The raw memory counters of process `pid` (`None` is this process), or `None` when the
/// process can't be opened or queried. The one place the app asks Windows for them.
#[cfg(all(windows, feature = "perf"))]
pub(crate) fn memory_counters(
    pid: Option<u32>,
) -> Option<windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    };
    let query = |handle: HANDLE| {
        let mut c = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
            ..Default::default()
        };
        // SAFETY: `handle` is a live process handle and `c` is a live
        // PROCESS_MEMORY_COUNTERS_EX2 whose `cb` says so.
        let ok = unsafe {
            GetProcessMemoryInfo(
                handle,
                (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX2).cast::<PROCESS_MEMORY_COUNTERS>(),
                c.cb,
            )
        };
        (ok != 0).then_some(c)
    };
    match pid {
        // SAFETY: the pseudo handle needs no closing.
        None => query(unsafe { GetCurrentProcess() }),
        Some(pid) => {
            // SAFETY: a read-only open of another process; the handle is closed below.
            let handle =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid) };
            if handle.is_null() {
                return None;
            }
            let c = query(handle);
            // SAFETY: `handle` came from OpenProcess and is closed once.
            unsafe { CloseHandle(handle) };
            c
        }
    }
}

/// CPU time this process has used, user and system.
#[cfg(all(target_os = "macos", feature = "perf"))]
pub fn cpu_time() -> Option<Duration> {
    // SAFETY: an all-zero rusage is valid plain data, and the call fills it.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: a live out-pointer.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) } != 0 {
        return None;
    }
    let tv = |t: libc::timeval| {
        Duration::from_secs(t.tv_sec.max(0) as u64) + Duration::from_micros(t.tv_usec.max(0) as u64)
    };
    Some(tv(u.ru_utime) + tv(u.ru_stime))
}

/// Wall time since this process started.
#[cfg(target_os = "macos")]
pub fn since_start() -> Option<Duration> {
    // SAFETY: an all-zero record is valid plain data.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let pid = std::process::id() as libc::c_int;
    // SAFETY: the buffer is `size` bytes and lives through the call.
    let n =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    if n != size {
        return None;
    }
    let started = std::time::UNIX_EPOCH
        + Duration::from_secs(info.pbi_start_tvsec)
        + Duration::from_micros(info.pbi_start_tvusec);
    std::time::SystemTime::now().duration_since(started).ok()
}

/// Memory: the resident size as the working set, and the physical footprint (what the
/// system charges the process) for the other two.
#[cfg(all(target_os = "macos", feature = "perf"))]
pub fn memory() -> Option<Memory> {
    // SAFETY: an all-zero record is valid plain data.
    let mut ri: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: the record is the V2 one the flavour asks for, and lives through the call.
    let r = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V2,
            (&raw mut ri).cast(),
        )
    };
    (r == 0).then_some(Memory {
        working_set: ri.ri_resident_size,
        private_working_set: ri.ri_phys_footprint,
        private_bytes: ri.ri_phys_footprint,
    })
}

#[cfg(all(not(any(windows, target_os = "macos")), feature = "perf"))]
pub fn cpu_time() -> Option<Duration> {
    None
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn since_start() -> Option<Duration> {
    None
}

#[cfg(all(not(any(windows, target_os = "macos")), feature = "perf"))]
pub fn memory() -> Option<Memory> {
    None
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn the_age_grows_and_is_under_an_hour() {
        let a = since_start().unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let b = since_start().unwrap();
        assert!(b > a && b < Duration::from_secs(3600), "{a:?} {b:?}");
    }

    #[cfg(feature = "perf")]
    #[test]
    fn cpu_time_never_drops_and_memory_is_above_zero() {
        let a = cpu_time().unwrap();
        let mut x = 0u64;
        for i in 0..2_000_000u64 {
            x = x.wrapping_add(i * i);
        }
        std::hint::black_box(x);
        assert!(cpu_time().unwrap() >= a);
        let m = memory().unwrap();
        assert!(m.working_set > 0 && m.private_bytes > 0, "{m:?}");
    }
}
