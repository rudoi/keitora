//! The high-resolution key injector: when each typed key is due, a thread
//! that wakes on time for it, and where each key lands within the Windows
//! clock tick.
//!
//! Keys are due on a 50 ms base plus a seeded random 0–16 ms offset each, so
//! their arrival walks across the 15.625 ms system tick instead of locking to
//! one point in it, as keys on a tick-bound UI timer would. The thread waits on
//! a high-resolution waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`),
//! which is not rounded up to the tick, and stamps each key with an [`Instant`]
//! and a QPC reading the moment it wakes.
//!
//! The waiting is behind [`InjectClock`], so the schedule and the loop are
//! tested with a fake clock.

use std::time::{Duration, Instant};

use super::typing::XorShift;

/// The base gap between keys: 20 keys a second, as the typing workload has.
pub const BASE_INTERVAL: Duration = Duration::from_millis(50);
/// The largest random offset added to a key's base time, in microseconds.
pub const MAX_OFFSET_US: u64 = 16_000;
/// The default Windows clock tick, 1/64 s.
pub const SYSTEM_TICK: Duration = Duration::from_micros(15_625);
/// Tick-phase bins in results (quartiles of the tick).
pub const PHASE_BINS: usize = 4;

/// When each of `n` keys is due, after the injector starts: key `i` at
/// `i * 50 ms` plus a seeded offset in `0..=16 ms`. The offset never reaches
/// the next key's base time, so the schedule is strictly increasing.
pub fn schedule(seed: u64, n: usize) -> Vec<Duration> {
    let mut rng = XorShift::new(seed);
    (0..n)
        .map(|i| {
            let base = BASE_INTERVAL * u32::try_from(i).unwrap_or(u32::MAX);
            base + Duration::from_micros(rng.below(MAX_OFFSET_US + 1))
        })
        .collect()
}

/// Where a QPC reading falls within the 15.625 ms tick, in `[0, 1)`:
/// `(t mod tick) / tick`. The tick is 1/64 s, so this is exact for any
/// counter frequency. The phase origin is the counter's zero, not a measured
/// tick edge: bins show how latency moves with phase, up to a fixed rotation.
pub fn tick_phase(qpc: u64, freq: u64) -> f64 {
    if freq == 0 {
        return 0.0;
    }
    let freq = u128::from(freq);
    let rem = (u128::from(qpc) * 64) % freq;
    rem as f64 / freq as f64
}

/// The bin (`0..bins`) a phase in `[0, 1)` falls into.
pub fn phase_bin(phase: f64, bins: usize) -> usize {
    let bins = bins.max(1);
    let b = (phase.clamp(0.0, 1.0) * bins as f64).floor() as usize;
    b.min(bins - 1)
}

/// The name of a tick-phase bin in results: `tick_q1` … `tick_q4`.
pub fn bin_name(bin: usize) -> String {
    format!("tick_q{}", bin + 1)
}

/// A moment, on both clocks the measurements use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub at: Instant,
    pub qpc: u64,
}

/// A clock the injector can read and wait on.
pub trait InjectClock {
    /// Counter ticks per second.
    fn freq(&self) -> u64;
    /// Read both clocks.
    fn now(&self) -> Stamp;
    /// Block until the counter reaches `qpc` (or a little after).
    fn wait_until(&mut self, qpc: u64) -> Result<(), String>;
}

/// One key, as the injector thread released it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Injected {
    /// The key's index in the run.
    pub index: usize,
    /// When the thread woke for it (the key's `t0`).
    pub at: Instant,
    pub qpc: u64,
    /// [`tick_phase`] of `qpc`.
    pub phase: f64,
    /// How late the wake was against the schedule, in milliseconds.
    pub late_ms: f64,
}

fn ticks(d: Duration, freq: u64) -> u64 {
    let t = d.as_nanos() * u128::from(freq) / 1_000_000_000;
    u64::try_from(t).unwrap_or(u64::MAX)
}

/// Release the keys of `due` (offsets from now) one by one. `emit` gets each
/// key as soon as the clock wakes for it and returns `false` to stop early.
/// Returns how many keys were released.
pub fn run<C: InjectClock>(
    clock: &mut C,
    due: &[Duration],
    mut emit: impl FnMut(Injected) -> bool,
) -> Result<usize, String> {
    let freq = clock.freq();
    let start = clock.now().qpc;
    for (index, d) in due.iter().enumerate() {
        let target = start.saturating_add(ticks(*d, freq));
        clock.wait_until(target)?;
        let s = clock.now();
        let late = s.qpc.saturating_sub(target);
        let key = Injected {
            index,
            at: s.at,
            qpc: s.qpc,
            phase: tick_phase(s.qpc, freq),
            late_ms: late as f64 * 1000.0 / freq.max(1) as f64,
        };
        if !emit(key) {
            return Ok(index + 1);
        }
    }
    Ok(due.len())
}

// ---- the real clock -----------------------------------------------------------

#[cfg(windows)]
mod sys {
    use super::{InjectClock, Stamp};
    use std::sync::OnceLock;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    use windows_sys::Win32::System::Threading::{
        CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
    };

    pub fn qpc() -> u64 {
        let mut v = 0i64;
        // SAFETY: a valid out-pointer; QPC cannot fail on XP and later.
        unsafe { QueryPerformanceCounter(&mut v) };
        u64::try_from(v).unwrap_or(0)
    }

    pub fn freq() -> u64 {
        static FREQ: OnceLock<u64> = OnceLock::new();
        *FREQ.get_or_init(|| {
            let mut v = 0i64;
            // SAFETY: a valid out-pointer.
            unsafe { QueryPerformanceFrequency(&mut v) };
            u64::try_from(v).unwrap_or(0).max(1)
        })
    }

    /// The system timer resolution as `(current, finest, coarsest)` in
    /// milliseconds, from `NtQueryTimerResolution`.
    pub fn timer_resolution() -> Option<(f64, f64, f64)> {
        use windows_sys::Wdk::System::SystemInformation::NtQueryTimerResolution;
        let (mut coarsest, mut finest, mut current) = (0u32, 0u32, 0u32);
        // SAFETY: three valid out-pointers.
        let st = unsafe { NtQueryTimerResolution(&mut coarsest, &mut finest, &mut current) };
        let ms = |v: u32| f64::from(v) / 10_000.0;
        (st >= 0).then(|| (ms(current), ms(finest), ms(coarsest)))
    }

    /// A high-resolution waitable timer, owned by the injector thread.
    pub struct HiResClock {
        timer: HANDLE,
    }

    impl HiResClock {
        pub fn new() -> Result<Self, String> {
            // SAFETY: no attributes, no name; the flag asks for a timer that is
            // not rounded to the clock tick (Windows 10 1803 and later).
            let timer = unsafe {
                CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            if timer.is_null() {
                return Err(format!(
                    "CreateWaitableTimerExW(HIGH_RESOLUTION) failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(Self { timer })
        }
    }

    impl Drop for HiResClock {
        fn drop(&mut self) {
            // SAFETY: our own handle, closed once.
            unsafe { CloseHandle(self.timer) };
        }
    }

    impl InjectClock for HiResClock {
        fn freq(&self) -> u64 {
            freq()
        }

        fn now(&self) -> Stamp {
            let at = Instant::now();
            Stamp { at, qpc: qpc() }
        }

        fn wait_until(&mut self, target: u64) -> Result<(), String> {
            loop {
                let now = qpc();
                if now >= target {
                    return Ok(());
                }
                // Relative due time, negative, in 100 ns units (at least one).
                let hundred_ns =
                    (u128::from(target - now) * 10_000_000 / u128::from(freq())).max(1);
                let due = -i64::try_from(hundred_ns).unwrap_or(i64::MAX);
                // SAFETY: our timer handle and a valid due-time pointer; no APC.
                let ok =
                    unsafe { SetWaitableTimer(self.timer, &due, 0, None, std::ptr::null(), 0) };
                if ok == 0 {
                    return Err(format!(
                        "SetWaitableTimer failed: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                // SAFETY: our own handle.
                if unsafe { WaitForSingleObject(self.timer, INFINITE) } != WAIT_OBJECT_0 {
                    return Err(format!(
                        "waiting on the timer failed: {}",
                        std::io::Error::last_os_error()
                    ));
                }
            }
        }
    }

    // SAFETY: a waitable timer handle may be used from any thread.
    unsafe impl Send for HiResClock {}
}

#[cfg(not(windows))]
mod sys {
    use super::{InjectClock, Stamp};
    use std::sync::OnceLock;
    use std::time::Instant;

    fn base() -> Instant {
        static BASE: OnceLock<Instant> = OnceLock::new();
        *BASE.get_or_init(Instant::now)
    }

    /// Nanoseconds since the first call: a stand-in counter off Windows.
    pub fn qpc() -> u64 {
        u64::try_from(base().elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    pub fn freq() -> u64 {
        1_000_000_000
    }

    pub fn timer_resolution() -> Option<(f64, f64, f64)> {
        None
    }

    /// `thread::sleep` in place of a waitable timer.
    pub struct HiResClock;

    impl HiResClock {
        pub fn new() -> Result<Self, String> {
            Ok(Self)
        }
    }

    impl InjectClock for HiResClock {
        fn freq(&self) -> u64 {
            freq()
        }

        fn now(&self) -> Stamp {
            let at = Instant::now();
            Stamp { at, qpc: qpc() }
        }

        fn wait_until(&mut self, target: u64) -> Result<(), String> {
            let now = qpc();
            if target > now {
                std::thread::sleep(std::time::Duration::from_nanos(target - now));
            }
            Ok(())
        }
    }
}

pub use sys::{timer_resolution, HiResClock};

/// The performance counter's ticks per second (what [`Stamp::qpc`] counts).
pub fn qpc_freq() -> u64 {
    sys::freq()
}

/// Read both clocks now.
pub fn now() -> Stamp {
    let at = Instant::now();
    Stamp {
        at,
        qpc: sys::qpc(),
    }
}

/// [`tick_phase`] of a stamp taken with [`now`].
pub fn phase_of(s: Stamp) -> f64 {
    tick_phase(s.qpc, sys::freq())
}

/// Start the injector thread over `due`; it creates its timer on the thread
/// and hands each key to `emit` (which returns `false` to stop). The thread's
/// result is the number of keys released, or why the timer failed.
pub fn spawn(
    due: Vec<Duration>,
    emit: impl FnMut(Injected) -> bool + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<Result<usize, String>>> {
    std::thread::Builder::new()
        .name("injector".into())
        .spawn(move || {
            let mut clock = HiResClock::new()?;
            run(&mut clock, &due, emit)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A counter at 10 MHz that jumps to each target plus a fixed lateness.
    struct FakeClock {
        base: Instant,
        qpc: u64,
        late: u64,
        waits: Vec<u64>,
    }

    impl FakeClock {
        fn new(start: u64, late: u64) -> Self {
            Self {
                base: Instant::now(),
                qpc: start,
                late,
                waits: Vec::new(),
            }
        }
    }

    impl InjectClock for FakeClock {
        fn freq(&self) -> u64 {
            10_000_000
        }
        fn now(&self) -> Stamp {
            Stamp {
                at: self.base + Duration::from_nanos(self.qpc * 100),
                qpc: self.qpc,
            }
        }
        fn wait_until(&mut self, qpc: u64) -> Result<(), String> {
            self.waits.push(qpc);
            self.qpc = self.qpc.max(qpc) + self.late;
            Ok(())
        }
    }

    #[test]
    fn schedule_is_seeded_increasing_and_within_its_window() {
        let s = schedule(7, 500);
        assert_eq!(s.len(), 500);
        assert_eq!(s, schedule(7, 500));
        assert_ne!(s, schedule(8, 500));
        for (i, d) in s.iter().enumerate() {
            let base = BASE_INTERVAL * i as u32;
            assert!(*d >= base && *d <= base + Duration::from_micros(MAX_OFFSET_US));
        }
        assert!(s.windows(2).all(|w| w[0] < w[1]));
        // The offsets are spread, not one fixed value.
        let offsets: std::collections::BTreeSet<u128> = s
            .iter()
            .enumerate()
            .map(|(i, d)| (*d - BASE_INTERVAL * i as u32).as_micros() / 1000)
            .collect();
        assert!(offsets.len() > 10, "{offsets:?}");
        assert!(schedule(1, 0).is_empty());
    }

    #[test]
    fn scheduled_keys_cover_every_phase_bin() {
        // From a counter at 0 the due times themselves land in every quartile
        // of the tick, roughly evenly.
        let mut counts = [0usize; PHASE_BINS];
        for d in schedule(3, 500) {
            let qpc = u64::try_from(d.as_nanos() / 100).unwrap();
            counts[phase_bin(tick_phase(qpc, 10_000_000), PHASE_BINS)] += 1;
        }
        assert!(counts.iter().all(|&c| c > 80), "{counts:?}");
    }

    #[test]
    fn tick_phase_is_the_position_in_a_sixty_fourth_of_a_second() {
        let f = 10_000_000; // one count = 100 ns; a tick = 156 250 counts
        assert_eq!(tick_phase(0, f), 0.0);
        assert_eq!(tick_phase(78_125, f), 0.5);
        assert_eq!(tick_phase(156_250, f), 0.0);
        assert_eq!(tick_phase(156_250 * 1000 + 39_062, f), 39_062.0 / 156_250.0);
        assert!(tick_phase(156_249, f) > 0.99);
        // A frequency that is not a multiple of 64 still gives [0, 1).
        let odd = 3_579_545;
        for q in [0, 1, 55_930, 55_931, 1 << 40] {
            let p = tick_phase(q, odd);
            assert!((0.0..1.0).contains(&p), "{q} {p}");
        }
        assert_eq!(tick_phase(5, 0), 0.0);
    }

    #[test]
    fn phase_bins_are_quartiles() {
        assert_eq!(phase_bin(0.0, 4), 0);
        assert_eq!(phase_bin(0.2499, 4), 0);
        assert_eq!(phase_bin(0.25, 4), 1);
        assert_eq!(phase_bin(0.5, 4), 2);
        assert_eq!(phase_bin(0.9999, 4), 3);
        assert_eq!(phase_bin(1.0, 4), 3);
        assert_eq!(phase_bin(-1.0, 4), 0);
        assert_eq!(phase_bin(0.7, 0), 0);
        assert_eq!(bin_name(0), "tick_q1");
        assert_eq!(bin_name(3), "tick_q4");
    }

    #[test]
    fn run_releases_each_key_when_due_with_its_phase_and_lateness() {
        // Start a quarter tick in; wake 0.5 ms late every time.
        let mut clock = FakeClock::new(39_062, 5_000);
        let due = vec![
            Duration::ZERO,
            Duration::from_micros(50_000 + 7_812),
            Duration::from_micros(100_000 + 16_000),
        ];
        let mut got = Vec::new();
        let n = run(&mut clock, &due, |k| {
            got.push(k);
            true
        })
        .unwrap();
        assert_eq!(n, 3);
        assert_eq!(
            clock.waits,
            vec![39_062, 39_062 + 578_120, 39_062 + 1_160_000]
        );
        let idx: Vec<usize> = got.iter().map(|k| k.index).collect();
        assert_eq!(idx, vec![0, 1, 2]);
        for (k, w) in got.iter().zip(&clock.waits) {
            assert_eq!(k.qpc, w + 5_000);
            assert!((k.late_ms - 0.5).abs() < 1e-9);
            assert_eq!(k.phase, tick_phase(k.qpc, 10_000_000));
        }
        // t0 is the wake stamp on the injector's own clock.
        assert_eq!(got[1].at - got[0].at, Duration::from_nanos(578_120 * 100));
    }

    #[test]
    fn run_never_waits_backwards_and_can_stop_early() {
        // A clock that is always 60 ms late: later keys are already overdue,
        // the waits still target the schedule, and lateness is reported.
        let mut clock = FakeClock::new(0, 600_000);
        let due = schedule(1, 5);
        let mut seen = 0;
        let n = run(&mut clock, &due, |k| {
            assert!(k.late_ms >= 60.0 - 1e-9);
            seen += 1;
            seen < 2
        })
        .unwrap();
        assert_eq!((n, seen), (2, 2));
        assert!(clock.waits.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn the_real_clock_reads_and_waits() {
        let s = now();
        let p = phase_of(s);
        assert!((0.0..1.0).contains(&p));
        let handle = spawn(vec![Duration::ZERO, Duration::from_millis(2)], |_| true).unwrap();
        assert_eq!(handle.join().unwrap(), Ok(2));
    }
}
