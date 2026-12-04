//! `gauge` — one process's CPU, memory and uptime, read on demand: the rail dock's read-out
//! of the home's terminal server. Unlike the [`super::sampler`], only that process is
//! refreshed (on Windows sysinfo still walks the process snapshot to find it), so it can run
//! on every session poll.

use sysinfo::{CpuRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

use crate::session::normalize_cpu;

/// One reading of a process.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessReading {
    /// Percent of the whole machine (all cores), since the last reading of this process;
    /// `None` on the first, which is no rate yet.
    pub cpu_percent: Option<f32>,
    pub mem_bytes: u64,
    /// Seconds it has run.
    pub uptime_secs: u64,
}

/// Reads one process at a time, keeping what CPU usage is measured against.
pub struct ProcessGauge {
    sys: System,
    /// The process the last reading was of: its PID and start time.
    last: Option<(u32, u64)>,
}

impl Default for ProcessGauge {
    fn default() -> Self {
        ProcessGauge {
            // The CPU list, which sysinfo scales a process's usage by (on Windows, with none
            // every reading is 0).
            sys: System::new_with_specifics(
                RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing()),
            ),
            last: None,
        }
    }
}

impl ProcessGauge {
    /// `pid`'s reading, `None` once it no longer runs. The first reading of a process
    /// (a reused PID included) has no CPU figure: sysinfo's first one is not a rate.
    pub fn read(&mut self, pid: u32) -> Option<ProcessReading> {
        let spid = Pid::from_u32(pid);
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[spid]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let Some(p) = self.sys.process(spid) else {
            self.last = None;
            return None;
        };
        let me = (pid, p.start_time());
        let seen = self.last.replace(me) == Some(me);
        Some(ProcessReading {
            // Over the same CPU list sysinfo measured the process against.
            cpu_percent: seen.then(|| normalize_cpu(p.cpu_usage(), self.sys.cpus().len())),
            mem_bytes: p.memory(),
            uptime_secs: p.run_time(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn this_process_reads_its_memory_and_the_cpu_it_burns() {
        let mut g = ProcessGauge::default();
        let first = g.read(std::process::id()).expect("this process runs");
        assert_eq!(first.cpu_percent, None, "a first reading is no rate");
        assert!(first.mem_bytes > 0, "{first:?}");
        // Started this run: well under a day.
        assert!(first.uptime_secs < 86_400, "{first:?}");
        // Burn a core for a while: the next reading sees it.
        let until = Instant::now() + Duration::from_millis(600);
        let mut n = 0u64;
        while Instant::now() < until {
            n = std::hint::black_box(n.wrapping_add(1));
        }
        let second = g.read(std::process::id()).expect("this process runs");
        assert!(
            second.cpu_percent.is_some_and(|c| c > 0.0 && c <= 100.0),
            "{second:?}"
        );
    }

    #[test]
    fn a_process_that_does_not_run_has_no_reading() {
        let mut g = ProcessGauge::default();
        // PIDs are multiples of 4 on Windows and never this high elsewhere.
        assert_eq!(g.read(u32::MAX - 2), None);
    }
}
