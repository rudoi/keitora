//! The rail dock's read-out of the home's terminal server, told by the session poll.
//!
//! The rail reads the server's status and stats once, when it opens; after that it
//! hears them only as events. Each poll pass reads the running server's process (CPU,
//! memory, uptime; at most once per [`MIN_SAMPLE`], since a pass also follows every task
//! write and a CPU rate over a few milliseconds is noise) and tells the status when it
//! changed (the session count included, which the quit question reads) or once a
//! [`HEARTBEAT`] has passed, and the stats on every pass while the server runs, and once
//! more when it stops.

use std::time::{Duration, Instant};

use keitora_core::perf::gauge::ProcessReading;
use keitora_surfaces::{DaemonInfo, DaemonStats};

/// How long an unchanged status goes untold: a rail that missed one hears it again.
pub(crate) const HEARTBEAT: Duration = Duration::from_secs(30);

/// The shortest time between two readings of the same server process.
pub(crate) const MIN_SAMPLE: Duration = Duration::from_secs(1);

/// The dock's memory between passes.
#[derive(Default)]
pub(crate) struct Dock {
    /// The running server's last reading, by its PID, and when it was taken.
    reading: Option<(u32, ProcessReading, Instant)>,
    /// The status told last, and when.
    told: Option<(DaemonInfo, Instant)>,
    /// The stats told last said the server runs.
    running_told: bool,
}

/// What a pass tells the rail.
#[derive(Debug, PartialEq)]
pub(crate) struct Told {
    pub(crate) status: Option<DaemonInfo>,
    pub(crate) stats: Option<DaemonStats>,
}

impl Dock {
    /// Whether the server running as `pid` (`None`: none runs) is due a new reading at
    /// `now`: another server, or [`MIN_SAMPLE`] since the last.
    pub(crate) fn sample_due(&self, pid: Option<u32>, now: Instant) -> bool {
        match (&self.reading, pid) {
            (Some((p, _, at)), Some(pid)) => *p != pid || now.duration_since(*at) >= MIN_SAMPLE,
            (None, None) => false,
            _ => true,
        }
    }

    /// Keep `reading` of the server running as `pid` (none when it no longer runs).
    pub(crate) fn record(
        &mut self,
        pid: Option<u32>,
        reading: Option<ProcessReading>,
        now: Instant,
    ) {
        self.reading = pid.zip(reading).map(|(p, r)| (p, r, now));
    }

    /// `base` (the server's status as the sessions know it) with the last reading of its
    /// process laid over it, when that reading is of the same PID.
    pub(crate) fn stats(&self, mut base: DaemonStats) -> DaemonStats {
        if let Some((_, r, _)) = self
            .reading
            .filter(|(p, _, _)| base.running && base.pid == Some(*p))
        {
            base.cpu_percent = r.cpu_percent.map(f64::from);
            base.mem_bytes = Some(r.mem_bytes);
            base.uptime_secs = Some(r.uptime_secs);
        }
        base
    }

    /// What this pass tells: `info` when it differs from the status told last or a
    /// [`HEARTBEAT`] has passed since; `stats` while the server runs, and once when it
    /// stops.
    pub(crate) fn due(&mut self, info: DaemonInfo, stats: DaemonStats, now: Instant) -> Told {
        let status = match &self.told {
            Some((last, at)) if *last == info && now.duration_since(*at) < HEARTBEAT => None,
            _ => {
                self.told = Some((info.clone(), now));
                Some(info)
            }
        };
        // While it runs, and the pass it stops.
        let due = stats.running || self.running_told;
        self.running_told = stats.running;
        Told {
            status,
            stats: due.then_some(stats),
        }
    }
}

#[cfg(test)]
mod tests {
    use keitora_surfaces::DaemonState;

    use super::*;

    const READING: ProcessReading = ProcessReading {
        cpu_percent: Some(2.5),
        mem_bytes: 4096,
        uptime_secs: 90,
    };

    fn connected(count: u32) -> DaemonInfo {
        DaemonInfo {
            state: DaemonState::Connected,
            pid: Some(7),
            session_count: count,
            restartable: true,
            ..DaemonInfo::never_started()
        }
    }

    fn running() -> DaemonStats {
        DaemonStats {
            running: true,
            pid: Some(7),
            uptime_secs: Some(5),
            ..DaemonStats::stopped()
        }
    }

    #[test]
    fn the_stats_carry_the_servers_process_reading() {
        let t0 = Instant::now();
        let mut dock = Dock::default();
        dock.record(Some(7), Some(READING), t0);
        let stats = dock.stats(running());
        assert_eq!(stats.cpu_percent, Some(2.5));
        assert_eq!(stats.mem_bytes, Some(4096));
        assert_eq!(stats.uptime_secs, Some(90), "the process's own uptime");
        // A first reading has no rate yet: no CPU figure, not 0.
        dock.record(
            Some(7),
            Some(ProcessReading {
                cpu_percent: None,
                ..READING
            }),
            t0,
        );
        assert_eq!(dock.stats(running()).cpu_percent, None);
        // Another server's stats never take this one's reading.
        let other = DaemonStats {
            pid: Some(9),
            ..running()
        };
        assert_eq!(dock.stats(other.clone()), other);
        // No server: nothing kept, nothing laid over.
        dock.record(None, None, t0);
        assert_eq!(dock.stats(running()), running());
        assert_eq!(dock.stats(DaemonStats::stopped()), DaemonStats::stopped());
    }

    #[test]
    fn a_server_is_read_at_most_once_per_min_sample() {
        let t0 = Instant::now();
        let mut dock = Dock::default();
        assert!(!dock.sample_due(None, t0), "nothing to read or forget");
        assert!(dock.sample_due(Some(7), t0));
        dock.record(Some(7), Some(READING), t0);
        // A pass right after a task write keeps the last reading.
        assert!(!dock.sample_due(Some(7), t0 + Duration::from_millis(5)));
        assert!(dock.sample_due(Some(7), t0 + MIN_SAMPLE));
        // Another server, or none, at once.
        assert!(dock.sample_due(Some(9), t0 + Duration::from_millis(5)));
        assert!(dock.sample_due(None, t0 + Duration::from_millis(5)));
    }

    #[test]
    fn the_status_is_told_on_a_change_and_on_the_heartbeat() {
        let mut dock = Dock::default();
        let t0 = Instant::now();
        assert_eq!(
            dock.due(connected(0), running(), t0).status,
            Some(connected(0))
        );
        assert_eq!(dock.due(connected(0), running(), t0 + PERIOD).status, None);
        // A launched session changes the count the quit question reads.
        assert_eq!(
            dock.due(connected(1), running(), t0 + PERIOD * 2).status,
            Some(connected(1))
        );
        assert_eq!(
            dock.due(connected(1), running(), t0 + PERIOD * 3).status,
            None
        );
        assert_eq!(
            dock.due(connected(1), running(), t0 + PERIOD * 2 + HEARTBEAT)
                .status,
            Some(connected(1)),
            "told again once the heartbeat passed"
        );
    }

    #[test]
    fn the_stats_are_told_while_running_and_once_when_stopped() {
        let mut dock = Dock::default();
        let down = DaemonInfo::never_started();
        let t0 = Instant::now();
        assert_eq!(
            dock.due(down.clone(), DaemonStats::stopped(), t0).stats,
            None
        );
        for i in 1..3 {
            assert_eq!(
                dock.due(connected(0), running(), t0 + PERIOD * i).stats,
                Some(running())
            );
        }
        assert_eq!(
            dock.due(down.clone(), DaemonStats::stopped(), t0 + PERIOD * 3)
                .stats,
            Some(DaemonStats::stopped()),
            "the stop is told"
        );
        assert_eq!(
            dock.due(down, DaemonStats::stopped(), t0 + PERIOD * 4)
                .stats,
            None
        );
    }

    const PERIOD: Duration = crate::poll::PERIOD;
}
