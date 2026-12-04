//! Cross-platform process metrics for the perf reports: CPU time, resident memory, the
//! memory number gated suites judge, and cumulative page faults, for the current process or
//! any other pid, with a backend per OS.
//!
//! Anything that fails (process gone, access denied, a field that does not parse) is `None`
//! (reported as unsupported); sampling never errors, panics or blocks. Every query is
//! read-only and never signals the process.

use std::time::Duration;

use serde_json::{json, Value};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Which definition of "memory" a reading uses. Baselines are per machine, so the definitions
/// may differ between OSes; a report always says which one it used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemorySource {
    /// Windows: the private part of the working set.
    PrivateWorkingSet,
    /// macOS: the physical footprint (Activity Monitor's Memory column).
    PhysFootprint,
    /// The resident set size.
    Rss,
    /// Linux: the proportional set size.
    Pss,
}

impl MemorySource {
    /// The name reports use.
    pub fn name(self) -> &'static str {
        match self {
            MemorySource::PrivateWorkingSet => "private_working_set",
            MemorySource::PhysFootprint => "phys_footprint",
            MemorySource::Rss => "rss",
            MemorySource::Pss => "pss",
        }
    }
}

/// One sample of a process. Each field is `None` when it is not measurable here
/// (unsupported OS, process gone, access denied).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessMetrics {
    /// Kernel plus user CPU time.
    pub cpu_time: Option<Duration>,
    /// The memory number gated suites judge, with the definition it uses.
    pub memory: Option<(u64, MemorySource)>,
    /// Working set or resident set, in bytes (informational).
    pub rss_bytes: Option<u64>,
    /// Cumulative page faults (minor plus major on Unix).
    pub page_faults: Option<u64>,
}

impl ProcessMetrics {
    /// Everything unsupported.
    pub const fn unsupported() -> Self {
        Self {
            cpu_time: None,
            memory: None,
            rss_bytes: None,
            page_faults: None,
        }
    }
}

/// A process sampler over the backend of the OS this was built for.
pub fn probe() -> ProcessProbe {
    ProcessProbe::new()
}

/// The name a report gives `memory`'s definition, or `"unsupported"` without one.
pub fn memory_source_name(memory: Option<(u64, MemorySource)>) -> &'static str {
    memory.map_or("unsupported", |(_, source)| source.name())
}

const MIB: f64 = 1024.0 * 1024.0;

/// The report shape: `cpu_ms`, `rss_mib`, `memory_mib` (null when unsupported),
/// `memory_source` and `page_faults`; unsupported values are the string `"unsupported"`.
pub fn process_json(m: &ProcessMetrics) -> Value {
    let or_unsupported = |v: Option<Value>| v.unwrap_or_else(|| json!("unsupported"));
    json!({
        "cpu_ms": or_unsupported(m.cpu_time.map(|d| json!(d.as_secs_f64() * 1000.0))),
        "rss_mib": or_unsupported(m.rss_bytes.map(|b| json!(b as f64 / MIB))),
        "memory_mib": m.memory.map_or(Value::Null, |(bytes, _)| json!(bytes as f64 / MIB)),
        "memory_source": memory_source_name(m.memory),
        "page_faults": or_unsupported(m.page_faults.map(|n| json!(n))),
    })
}

/// `minflt + majflt` from the text of a `/proc/<pid>/stat` line: fields 10 and 12, counted
/// after the closing parenthesis of the command name (which may itself hold spaces and
/// parentheses). `None` when the line is too short or the fields are not numbers.
pub fn parse_stat_faults(stat: &str) -> Option<u64> {
    let after_comm = &stat[stat.rfind(')')? + 1..];
    // After the comm, field 3 (`state`) comes first, so `minflt` (10) is index 7 and
    // `majflt` (12) is index 9.
    let mut fields = after_comm.split_whitespace();
    let minflt: u64 = fields.nth(7)?.parse().ok()?;
    let majflt: u64 = fields.nth(1)?.parse().ok()?;
    minflt.checked_add(majflt)
}

/// The `Pss:` value of a `smaps_rollup` file, in bytes (the file reports kB).
pub fn parse_pss_kb(smaps_rollup: &str) -> Option<u64> {
    parse_kb_line(smaps_rollup, "Pss:")
}

/// The `VmRSS:` value of a `/proc/<pid>/status` file, in bytes (the file reports kB).
pub fn parse_vmrss_kb(status: &str) -> Option<u64> {
    parse_kb_line(status, "VmRSS:")
}

fn parse_kb_line(text: &str, key: &str) -> Option<u64> {
    let rest = text
        .lines()
        .find_map(|l| l.trim_start().strip_prefix(key))?;
    let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
    kb.checked_mul(1024)
}

/// Samples processes: sysinfo for CPU time and resident memory on every OS, plus the OS's
/// own memory number and page faults.
pub struct ProcessProbe {
    system: System,
}

impl ProcessProbe {
    fn new() -> Self {
        Self {
            system: System::new(),
        }
    }

    /// Metrics of process `pid`; `None` means the current process.
    pub fn sample(&mut self, pid: Option<u32>) -> ProcessMetrics {
        let target = pid.unwrap_or_else(std::process::id);
        let pids = [Pid::from_u32(target)];
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        // A process sysinfo cannot see is not measurable by the OS calls either.
        let Some(p) = self.system.process(pids[0]) else {
            return ProcessMetrics::unsupported();
        };
        let (cpu_time, rss_bytes) = (Duration::from_millis(p.accumulated_cpu_time()), p.memory());
        let (memory, page_faults) = os::memory_and_faults(pid, rss_bytes);
        ProcessMetrics {
            cpu_time: Some(cpu_time),
            memory,
            rss_bytes: Some(rss_bytes),
            page_faults,
        }
    }
}

#[cfg(windows)]
use windows_impl as os;
#[cfg(windows)]
mod windows_impl {
    use super::MemorySource;

    /// Private working set and page faults of `pid` (`None` is the current process).
    pub fn memory_and_faults(
        pid: Option<u32>,
        _rss: u64,
    ) -> (Option<(u64, MemorySource)>, Option<u64>) {
        match crate::proc_stats::memory_counters(pid) {
            Some(c) => (
                Some((
                    c.PrivateWorkingSetSize as u64,
                    MemorySource::PrivateWorkingSet,
                )),
                Some(u64::from(c.PageFaultCount)),
            ),
            None => (None, None),
        }
    }
}

#[cfg(target_os = "macos")]
use macos_impl as os;
#[cfg(target_os = "macos")]
mod macos_impl {
    use super::MemorySource;

    /// Physical footprint and page faults of `pid` (`None` is the current process); the
    /// footprint falls back to the resident set `rss` when the call fails.
    pub fn memory_and_faults(
        pid: Option<u32>,
        rss: u64,
    ) -> (Option<(u64, MemorySource)>, Option<u64>) {
        let pid = pid.unwrap_or_else(std::process::id) as libc::c_int;
        let memory = match footprint(pid) {
            Some(bytes) => (bytes, MemorySource::PhysFootprint),
            None => (rss, MemorySource::Rss),
        };
        (Some(memory), faults(pid))
    }

    fn footprint(pid: libc::c_int) -> Option<u64> {
        // SAFETY: an all-zero rusage_info_v2 is a valid value (plain integers).
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer is a live rusage_info_v2 and the flavor says so.
        let rc = unsafe {
            libc::proc_pid_rusage(
                pid,
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast::<libc::rusage_info_t>(),
            )
        };
        (rc == 0).then_some(info.ri_phys_footprint)
    }

    fn faults(pid: libc::c_int) -> Option<u64> {
        // SAFETY: an all-zero proc_taskinfo is a valid value (plain integers).
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        // SAFETY: the buffer is a live proc_taskinfo of `size` bytes.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast::<libc::c_void>(),
                size,
            )
        };
        (written == size).then(|| u64::try_from(info.pti_faults).unwrap_or(0))
    }
}

#[cfg(target_os = "linux")]
use linux_impl as os;
#[cfg(target_os = "linux")]
mod linux_impl {
    use super::{parse_pss_kb, parse_stat_faults, parse_vmrss_kb, MemorySource};

    /// Proportional set size (or the resident set when `smaps_rollup` is unreadable) and
    /// page faults of `pid` (`None` is the current process).
    pub fn memory_and_faults(
        pid: Option<u32>,
        _rss: u64,
    ) -> (Option<(u64, MemorySource)>, Option<u64>) {
        let dir = match pid {
            Some(pid) => format!("/proc/{pid}"),
            None => "/proc/self".to_string(),
        };
        let read = |file: &str| std::fs::read_to_string(format!("{dir}/{file}")).ok();
        let memory = read("smaps_rollup")
            .and_then(|t| parse_pss_kb(&t))
            .map(|b| (b, MemorySource::Pss))
            .or_else(|| {
                read("status")
                    .and_then(|t| parse_vmrss_kb(&t))
                    .map(|b| (b, MemorySource::Rss))
            });
        let faults = read("stat").and_then(|t| parse_stat_faults(&t));
        (memory, faults)
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
use fallback_impl as os;
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod fallback_impl {
    use super::MemorySource;

    /// No OS-specific numbers here: the memory number and page faults are unsupported.
    pub fn memory_and_faults(
        _pid: Option<u32>,
        _rss: u64,
    ) -> (Option<(u64, MemorySource)>, Option<u64>) {
        (None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stat_faults_handles_comm_with_spaces_and_parens() {
        // pid (comm) state ppid pgrp session tty tpgid flags minflt cminflt majflt ...
        let line = "1 (a b) c) S 0 1 1 0 -1 4194560 120 0 5 0 7 8 0 0 20 0";
        assert_eq!(parse_stat_faults(line), Some(125));
        let plain = "42 (bash) S 1 42 42 0 -1 4194304 1000 0 30 0 1 1 0 0 20 0 1 0";
        assert_eq!(parse_stat_faults(plain), Some(1030));
    }

    #[test]
    fn parse_stat_faults_rejects_short_lines() {
        assert_eq!(parse_stat_faults(""), None);
        assert_eq!(parse_stat_faults("1 (a) S 0 1"), None);
        assert_eq!(parse_stat_faults("no parenthesis at all"), None);
        // Non-numeric fault fields.
        assert_eq!(parse_stat_faults("1 (a) S 0 1 1 0 -1 0 x 0 y 0"), None);
    }

    #[test]
    fn parse_pss_kb_reads_the_pss_line() {
        let text = "55d0a000-7ffd1000 ---p 00000000 00:00 0   [rollup]\n\
                    Rss:                2048 kB\n\
                    Pss:                1500 kB\n\
                    Pss_Anon:            900 kB\n";
        assert_eq!(parse_pss_kb(text), Some(1500 * 1024));
        assert_eq!(
            parse_vmrss_kb("Name:\tx\nVmRSS:\t   300 kB\n"),
            Some(300 * 1024)
        );
    }

    #[test]
    fn parse_pss_kb_missing_is_none() {
        assert_eq!(parse_pss_kb("Rss: 10 kB\nPss_Anon: 5 kB\n"), None);
        assert_eq!(parse_pss_kb("Pss: lots kB\n"), None);
        assert_eq!(parse_pss_kb(""), None);
        assert_eq!(parse_vmrss_kb("Name:\tx\n"), None);
    }

    #[test]
    fn reading_json_mapping() {
        let m = ProcessMetrics {
            cpu_time: Some(Duration::from_millis(1500)),
            memory: Some((3 * 1024 * 1024, MemorySource::Pss)),
            rss_bytes: Some(2 * 1024 * 1024),
            page_faults: Some(77),
        };
        let v = process_json(&m);
        assert_eq!(v["cpu_ms"], json!(1500.0));
        assert_eq!(v["rss_mib"], json!(2.0));
        assert_eq!(v["memory_mib"], json!(3.0));
        assert_eq!(v["memory_source"], json!("pss"));
        assert_eq!(v["page_faults"], json!(77));

        let u = process_json(&ProcessMetrics::unsupported());
        assert_eq!(u["cpu_ms"], json!("unsupported"));
        assert_eq!(u["rss_mib"], json!("unsupported"));
        assert_eq!(u["memory_mib"], Value::Null);
        assert_eq!(u["memory_source"], json!("unsupported"));
        assert_eq!(u["page_faults"], json!("unsupported"));

        let names: Vec<_> = [
            MemorySource::PrivateWorkingSet,
            MemorySource::PhysFootprint,
            MemorySource::Rss,
            MemorySource::Pss,
        ]
        .iter()
        .map(|s| s.name())
        .collect();
        assert_eq!(
            names,
            ["private_working_set", "phys_footprint", "rss", "pss"]
        );
        assert_eq!(memory_source_name(None), "unsupported");
        assert_eq!(memory_source_name(Some((1, MemorySource::Rss))), "rss");
    }

    #[test]
    fn sample_self_reports_rss_on_supported_oses() {
        let m = probe().sample(None);
        if cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            assert!(m.rss_bytes.is_some_and(|b| b > 0), "{m:?}");
            assert!(m.cpu_time.is_some(), "{m:?}");
        }
        // The same process by its own pid reads the same way.
        let by_pid = probe().sample(Some(std::process::id()));
        assert_eq!(m.rss_bytes.is_some(), by_pid.rss_bytes.is_some());
    }

    #[test]
    fn sample_unknown_pid_is_unsupported_not_a_panic() {
        let m = probe().sample(Some(u32::MAX));
        assert_eq!(m, ProcessMetrics::unsupported());
    }
}
