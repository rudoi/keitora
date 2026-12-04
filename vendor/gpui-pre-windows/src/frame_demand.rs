// Keitora patch (patches/0001-demand-driven-vsync.patch): demand-driven
// vsync on Windows. This file is new; it is not part of upstream gpui-pre-windows.
//
// Upstream's vsync thread invalidates every window on every vblank, so an idle window
// still runs GPUI's frame callback at the display's refresh rate. With this patch a
// window asks for frames, as on macOS, and the vsync thread invalidates only the
// windows that asked, for a short linger after their last request, and parks while
// none did. A window asks through:
// - `PlatformWindow::frame_waker` and `schedule_frame` (GPUI's own re-arming),
// - every present (`WindowsWindow::draw`), so a window that keeps presenting keeps
//   getting frames and a frame that presents nothing ends the chain,
// - a re-entrant `WM_PAINT` that had to be deferred,
// - DirectManipulation (touchpad scrolling, updated only inside `WM_PAINT`): the
//   pointer hit-test, a viewport status other than ready, and every content update.
//
// `KEITORA_GPUI_VSYNC=always` restores upstream's behaviour.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

/// How long a window keeps getting frames after its last request: a backstop for any
/// frame GPUI expects one vblank later without asking again.
pub(crate) const LINGER: Duration = Duration::from_millis(250);

/// How long the parked vsync thread sleeps before it looks again, which also bounds
/// how late it notices a lost device while idle.
pub(crate) const PARK_TIMEOUT: Duration = Duration::from_secs(1);

/// The environment switch that restores upstream's every-vblank invalidation.
pub(crate) const VSYNC_ENV: &str = "KEITORA_GPUI_VSYNC";

/// The patches applied to this crate, reported by `WindowsPlatform::debug_state`.
pub(crate) const PATCHES: &[&str] = &["0001-demand-driven-vsync", "0002-early-directx-devices"];

/// Whether the vsync thread invalidates every window on every vblank (upstream).
pub(crate) fn always_from_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("always"))
}

/// The vsync mode this process runs, read once from the environment.
pub(crate) fn always() -> bool {
    static ALWAYS: OnceLock<bool> = OnceLock::new();
    *ALWAYS.get_or_init(|| always_from_env(std::env::var(VSYNC_ENV).ok().as_deref()))
}

/// The vsync mode's name, as `debug_state` reports it.
pub(crate) fn mode_name(always: bool) -> &'static str {
    if always { "always" } else { "demand" }
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn now_ms() -> u64 {
    epoch().elapsed().as_millis() as u64
}

/// The running vsync thread. Replaced on every start: the platform stops its vsync
/// thread when it goes headless and starts a new one when it gets windows again, and a
/// request must wake the new one, not the stopped one.
static VSYNC_THREAD: Mutex<Option<Thread>> = Mutex::new(None);

/// Records the vsync thread that just started, so a request can wake it from its park.
pub(crate) fn register_vsync_thread(thread: Thread) {
    *VSYNC_THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread);
}

/// The vsync thread to wake, if one has started.
fn vsync_thread() -> Option<Thread> {
    VSYNC_THREAD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

static PAINTS: AtomicU64 = AtomicU64::new(0);
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// Counts a `WM_PAINT` that ran GPUI's frame callback.
pub(crate) fn note_paint() {
    PAINTS.fetch_add(1, Ordering::Relaxed);
}

/// Counts a present (`WindowsWindow::draw`).
pub(crate) fn note_present() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// `(paints, presents)` since the process started, over every window.
pub(crate) fn counts() -> (u64, u64) {
    (
        PAINTS.load(Ordering::Relaxed),
        PRESENTS.load(Ordering::Relaxed),
    )
}

/// One window's frame demand, shared between the window (main thread) and the vsync
/// thread.
#[derive(Debug)]
pub(crate) struct FrameDemand {
    requested: AtomicBool,
    /// Milliseconds on `epoch()` of the last request.
    last_ms: AtomicU64,
}

impl Default for FrameDemand {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameDemand {
    pub(crate) fn new() -> Self {
        // A new window wants its first frame.
        Self {
            requested: AtomicBool::new(true),
            last_ms: AtomicU64::new(now_ms()),
        }
    }

    /// The window wants a frame: mark it and wake the vsync thread.
    pub(crate) fn request(&self) {
        self.last_ms.store(now_ms(), Ordering::Release);
        self.requested.store(true, Ordering::Release);
        if let Some(t) = vsync_thread() {
            t.unpark();
        }
    }

    /// Called by the vsync thread once per vblank for a shown window: whether to
    /// invalidate it. Consumes a pending request.
    pub(crate) fn take(&self) -> bool {
        let requested = self.requested.swap(false, Ordering::AcqRel);
        let last = self.last_ms.load(Ordering::Acquire);
        wants_frame(requested, last, now_ms())
    }

    /// Whether this window still wants frames (pending or within its linger), without
    /// consuming anything.
    pub(crate) fn active(&self) -> bool {
        let requested = self.requested.load(Ordering::Acquire);
        let last = self.last_ms.load(Ordering::Acquire);
        wants_frame(requested, last, now_ms())
    }
}

/// The vsync thread's decision for one window: a pending request, or a request within
/// the last `LINGER`.
pub(crate) fn wants_frame(requested: bool, last_ms: u64, now_ms: u64) -> bool {
    requested || now_ms.saturating_sub(last_ms) < LINGER.as_millis() as u64
}

/// Whether a window keeps the vsync thread awake. A hidden or minimized window never
/// does: it keeps its demand, and the OS's `WM_PAINT` on restore draws it.
pub(crate) fn keeps_awake(shown: bool, active: bool) -> bool {
    shown && active
}

/// Whether the vsync thread invalidates a window this vblank. A hidden or minimized
/// window is skipped without consuming its demand (`take` is only called when shown).
pub(crate) fn should_invalidate(shown: bool, take: impl FnOnce() -> bool) -> bool {
    shown && take()
}

/// What the vsync thread does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VsyncStep {
    /// No shown window wants frames: park until a request or `PARK_TIMEOUT`.
    Park,
    /// Woken from a park with demand: invalidate now. After an idle stretch
    /// `DwmFlush` returns early and the fallback sleeps a whole interval, so waiting
    /// would only delay the first frame.
    InvalidateNow,
    /// Wait for the next vblank, then invalidate.
    WaitForVsync,
}

/// The vsync thread's next step in demand mode.
pub(crate) fn next_step(any_window_awake: bool, after_park: bool) -> VsyncStep {
    match (any_window_awake, after_park) {
        (false, _) => VsyncStep::Park,
        (true, true) => VsyncStep::InvalidateNow,
        (true, false) => VsyncStep::WaitForVsync,
    }
}

/// Whether a DirectManipulation viewport status asks for frames: any status but ready
/// (running, inertia, ...) means the gesture still needs `WM_PAINT`s to be updated.
pub(crate) fn viewport_status_wants_frames(is_ready: bool) -> bool {
    !is_ready
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_request_always_wants_a_frame() {
        assert!(wants_frame(true, 0, 1_000_000));
    }

    #[test]
    fn a_window_lingers_after_its_last_request_then_goes_idle() {
        assert!(wants_frame(false, 1_000, 1_000));
        assert!(wants_frame(false, 1_000, 1_249));
        assert!(!wants_frame(false, 1_000, 1_250));
        assert!(!wants_frame(false, 1_000, 60_000));
    }

    #[test]
    fn a_clock_that_reads_earlier_than_the_request_still_lingers() {
        assert!(wants_frame(false, 2_000, 1_000));
    }

    #[test]
    fn take_consumes_the_request_but_keeps_the_linger() {
        let d = FrameDemand::new();
        assert!(d.take(), "a new window wants its first frame");
        assert!(!d.requested.load(Ordering::Acquire));
        // Still within the linger right after the request.
        assert!(d.active());
        d.request();
        assert!(d.requested.load(Ordering::Acquire));
        assert!(d.take());
        assert!(!d.requested.load(Ordering::Acquire));
    }

    #[test]
    fn an_old_request_with_nothing_pending_is_idle() {
        let d = FrameDemand::new();
        d.requested.store(false, Ordering::Release);
        // Backdate the request past the linger without relying on the clock.
        let now = now_ms() + LINGER.as_millis() as u64 * 4;
        assert!(!wants_frame(
            d.requested.load(Ordering::Acquire),
            d.last_ms.load(Ordering::Acquire),
            now
        ));
    }

    #[test]
    fn only_always_restores_upstream() {
        assert!(always_from_env(Some("always")));
        assert!(always_from_env(Some(" Always ")));
        assert!(!always_from_env(Some("demand")));
        assert!(!always_from_env(Some("")));
        assert!(!always_from_env(None));
    }

    #[test]
    fn the_mode_is_named_for_debug_state() {
        assert_eq!(mode_name(true), "always");
        assert_eq!(mode_name(false), "demand");
    }

    #[test]
    fn hidden_windows_never_keep_the_thread_awake() {
        assert!(keeps_awake(true, true));
        assert!(!keeps_awake(true, false));
        assert!(!keeps_awake(false, true));
        assert!(!keeps_awake(false, false));
    }

    #[test]
    fn hidden_windows_keep_their_demand() {
        let d = FrameDemand::new();
        assert!(!should_invalidate(false, || d.take()));
        assert!(
            d.requested.load(Ordering::Acquire),
            "a hidden window's request stays pending"
        );
        assert!(should_invalidate(true, || d.take()));
        assert!(!d.requested.load(Ordering::Acquire));
    }

    #[test]
    fn the_thread_parks_without_demand_and_skips_the_wait_after_a_park() {
        assert_eq!(next_step(false, false), VsyncStep::Park);
        assert_eq!(next_step(false, true), VsyncStep::Park);
        assert_eq!(next_step(true, true), VsyncStep::InvalidateNow);
        assert_eq!(next_step(true, false), VsyncStep::WaitForVsync);
    }

    #[test]
    fn a_gesture_wants_frames_until_its_viewport_is_ready() {
        assert!(viewport_status_wants_frames(false));
        assert!(!viewport_status_wants_frames(true));
    }

    #[test]
    fn counters_only_go_up() {
        let (p0, r0) = counts();
        note_paint();
        note_present();
        note_present();
        let (p1, r1) = counts();
        assert!(p1 > p0);
        assert!(r1 >= r0 + 2);
    }

    #[test]
    fn a_restarted_vsync_thread_replaces_the_old_one() {
        // The first vsync thread stops (the platform went headless).
        let old = std::thread::spawn(|| std::thread::current())
            .join()
            .unwrap();
        register_vsync_thread(old);
        // A new one starts (windowed again): a request must wake it, not the old one.
        register_vsync_thread(std::thread::current());
        assert_eq!(
            vsync_thread().map(|t| t.id()),
            Some(std::thread::current().id())
        );
        let started = Instant::now();
        FrameDemand::new().request();
        std::thread::park_timeout(Duration::from_secs(5));
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "the request woke the new vsync thread"
        );
    }

    #[test]
    fn every_applied_patch_is_listed() {
        assert_eq!(
            PATCHES,
            &["0001-demand-driven-vsync", "0002-early-directx-devices"]
        );
    }
}
