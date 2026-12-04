//! Process counters for the perf reports and the startup phases (Windows; `None`
//! elsewhere): the process's age, its CPU time and its memory.

use std::time::Duration;

/// Memory, in bytes.
#[cfg(feature = "perf")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Only the Windows counters build one; elsewhere `memory()` is always `None`.
#[cfg_attr(not(windows), allow(dead_code))]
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
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    // SAFETY: `c` is a live PROCESS_MEMORY_COUNTERS_EX2 and `cb` says so.
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX2).cast::<PROCESS_MEMORY_COUNTERS>(),
            c.cb,
        )
    };
    (ok != 0).then_some(Memory {
        working_set: c.WorkingSetSize as u64,
        private_working_set: c.PrivateWorkingSetSize as u64,
        private_bytes: c.PrivateUsage as u64,
    })
}

#[cfg(all(not(windows), feature = "perf"))]
pub fn cpu_time() -> Option<Duration> {
    None
}

#[cfg(not(windows))]
pub fn since_start() -> Option<Duration> {
    None
}

#[cfg(all(not(windows), feature = "perf"))]
pub fn memory() -> Option<Memory> {
    None
}
