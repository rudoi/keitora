//! Eager present: draw new terminal output as it arrives, not at the next vsync tick.
//!
//! On Windows GPUI draws a window only on `WM_PAINT`, and a vsync thread invalidates
//! every window once per refresh (after `DwmFlush` returns, partway into the
//! interval). A notify only marks the window dirty, so output that arrives just after
//! a tick waits most of an interval to be drawn, then its `Present` waits for the
//! next DWM pass. A kick (`InvalidateRect`) asks Windows for a `WM_PAINT` as soon as
//! the message queue is empty, and GPUI's own frame path draws and presents the dirty
//! window then: the frame makes the next DWM pass instead of the one after.
//!
//! The kick only queues a paint, so it never re-enters a draw, and every GPUI guard
//! (the re-entrancy check, device-loss recovery, throttling) still applies. Kicks
//! are paced by the pane's draws: output within one refresh interval of the last
//! draw waits for a single trailing kick an interval after that draw (or for the
//! vsync tick, whichever comes first), so a flood of output draws about once per
//! interval instead of at the output's rate. A minimized or hidden window is never
//! kicked.
//!
//! Only Windows needs this: elsewhere [`EagerPresent`] has no values, the default
//! mode is [`PresentMode::Vsync`], and asking for `eager` resolves to vsync drawing.

/// When a window draws a pane's new output (`--present`).
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentMode {
    /// At the next vsync tick (GPUI's own scheduling).
    Vsync,
    /// As soon as the output is applied (a kick), paced to the refresh interval.
    /// Windows only; elsewhere it resolves to vsync drawing.
    Eager,
}

impl Default for PresentMode {
    /// Eager on Windows, where it saves most of a refresh interval per keystroke;
    /// vsync elsewhere.
    fn default() -> Self {
        if cfg!(windows) {
            PresentMode::Eager
        } else {
            PresentMode::Vsync
        }
    }
}

impl PresentMode {
    #[cfg(any(test, feature = "perf"))]
    pub fn name(self) -> &'static str {
        match self {
            PresentMode::Vsync => "vsync",
            PresentMode::Eager => "eager",
        }
    }
}

#[cfg(any(windows, test))]
pub use throttle::{kick_gap, Kick, Throttle};

#[cfg(any(windows, test))]
mod throttle {
    use std::time::{Duration, Instant};

    /// The gap when the display's refresh interval is unknown (a 60 Hz frame: too
    /// long only costs latency, too short costs extra draws), and the bounds a
    /// reported interval is clamped to.
    pub const FALLBACK_GAP: Duration = Duration::from_micros(16_667);
    pub const MIN_GAP: Duration = Duration::from_millis(2);
    pub const MAX_GAP: Duration = Duration::from_millis(34);

    /// The gap between draws for a display refreshing every `interval`.
    pub fn kick_gap(interval: Option<Duration>) -> Duration {
        interval.unwrap_or(FALLBACK_GAP).clamp(MIN_GAP, MAX_GAP)
    }

    /// What to do about output that was just applied.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Kick {
        /// Kick the paint now.
        Now,
        /// Kick once after this long (the trailing kick).
        After(Duration),
        /// Nothing: a trailing kick is already on its way.
        Skip,
    }

    /// Paces kicks against the pane's actual draws.
    #[derive(Debug, Default)]
    pub struct Throttle {
        /// When the pane last drew.
        last_draw: Option<Instant>,
        /// The latest output waiting for the trailing kick.
        trailing: Option<Instant>,
    }

    impl Throttle {
        /// Output was applied at `now`: kick at once unless the pane drew within
        /// `gap`; then one trailing kick at that draw plus `gap`.
        pub fn output(&mut self, now: Instant, gap: Duration) -> Kick {
            match self.last_draw {
                Some(last) if now.saturating_duration_since(last) < gap => {
                    let pending = self.trailing.replace(now).is_some();
                    if pending {
                        Kick::Skip
                    } else {
                        Kick::After((last + gap).saturating_duration_since(now))
                    }
                }
                _ => Kick::Now,
            }
        }

        /// The pane drew at `at`.
        pub fn drawn(&mut self, at: Instant) {
            self.last_draw = Some(at);
        }

        /// The trailing kick is due: kick unless a draw since the latest output
        /// (the vsync tick's) already showed it.
        pub fn trailing_due(&mut self) -> bool {
            let Some(output) = self.trailing.take() else {
                return false;
            };
            self.last_draw.is_none_or(|d| d < output)
        }
    }
}

#[cfg(windows)]
pub use win::EagerPresent;

#[cfg(windows)]
mod win {
    use std::cell::{Cell, RefCell};
    use std::rc::{Rc, Weak};
    use std::time::{Duration, Instant};

    use gpui_kit::{App, Subscription, Window};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow, IsWindowVisible};

    use super::{kick_gap, Kick, Throttle};

    /// Kicks one window's paint.
    pub struct EagerPresent {
        /// The window; null once GPUI closed it (see [`EagerPresent::close`]).
        hwnd: Cell<HWND>,
        /// The display's refresh interval, kept current on display changes.
        gap: Cell<Duration>,
        throttle: RefCell<Throttle>,
        _display: Option<Subscription>,
        /// Output calls so far (tests count kicks per pump batch).
        #[cfg(test)]
        outputs: Cell<u32>,
    }

    impl EagerPresent {
        /// The kicker for `window`, or `None` where it has no Win32 handle (the
        /// test platform).
        pub fn for_window(window: &mut Window, cx: &mut App) -> Option<Rc<EagerPresent>> {
            let hwnd = crate::win32::hwnd(&*window)? as HWND;
            let gap = kick_gap(window.refresh_interval(cx));
            Some(Rc::new_cyclic(|me: &Weak<EagerPresent>| {
                let me = me.clone();
                // A move to another display, or its refresh rate changing.
                let display = window.observe_window_display(move |window, cx| {
                    if let Some(me) = me.upgrade() {
                        me.gap.set(kick_gap(window.refresh_interval(cx)));
                    }
                });
                EagerPresent {
                    _display: Some(display),
                    ..EagerPresent::from_hwnd(hwnd, gap)
                }
            }))
        }

        pub(super) fn from_hwnd(hwnd: HWND, gap: Duration) -> EagerPresent {
            EagerPresent {
                hwnd: Cell::new(hwnd),
                gap: Cell::new(gap),
                throttle: RefCell::new(Throttle::default()),
                _display: None,
                #[cfg(test)]
                outputs: Cell::new(0),
            }
        }

        /// A kicker with no window: it counts its output calls and kicks nothing.
        #[cfg(test)]
        pub fn detached() -> Rc<EagerPresent> {
            Rc::new(EagerPresent::from_hwnd(
                std::ptr::null_mut(),
                kick_gap(None),
            ))
        }

        /// How many times a pane reported output.
        #[cfg(test)]
        pub fn outputs(&self) -> u32 {
            self.outputs.get()
        }

        /// A shown pane applied output: kick now, or once after the gap.
        pub fn output(self: &Rc<Self>, cx: &App) {
            #[cfg(test)]
            self.outputs.set(self.outputs.get() + 1);
            let kick = self
                .throttle
                .borrow_mut()
                .output(Instant::now(), self.gap.get());
            match kick {
                Kick::Now => self.kick(),
                Kick::After(wait) => {
                    let me = self.clone();
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(wait).await;
                        if me.throttle.borrow_mut().trailing_due() {
                            me.kick();
                        }
                    })
                    .detach();
                }
                Kick::Skip => {}
            }
        }

        /// The pane drew (its render ran) at `at`.
        pub fn drawn(&self, at: Instant) {
            self.throttle.borrow_mut().drawn(at);
        }

        /// GPUI closed the window: never touch its handle again (Windows may hand
        /// the value to a new window).
        pub fn close(&self) {
            self.hwnd.set(std::ptr::null_mut());
        }

        /// The handle to kick: still open, still a window, shown and not minimized.
        pub(super) fn target(&self) -> Option<HWND> {
            let hwnd = self.hwnd.get();
            if hwnd.is_null() {
                return None;
            }
            // SAFETY: plain queries on a handle value; each fails (returns 0) for a
            // handle that is no longer a window.
            let ok =
                unsafe { IsWindow(hwnd) != 0 && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
            ok.then_some(hwnd)
        }

        fn kick(&self) {
            keitora_probe_counters::zone!("keitora.present");
            let Some(hwnd) = self.target() else {
                return;
            };
            // SAFETY: `hwnd` is GPUI's window: it is cleared when GPUI closes the
            // window (so a reused handle value is never kicked) and was just checked
            // to still be a window. InvalidateRect only queues a WM_PAINT; it reads
            // no memory through the null rect and fails harmlessly on a bad handle.
            unsafe {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
    }
}

#[cfg(not(windows))]
pub use other::EagerPresent;

#[cfg(not(windows))]
mod other {
    use std::rc::Rc;
    use std::time::Instant;

    use gpui_kit::{App, Window};

    /// No values: GPUI elsewhere schedules its own frames, so there is nothing to
    /// kick and every window draws at vsync.
    pub enum EagerPresent {}

    impl EagerPresent {
        pub fn for_window(_window: &mut Window, _cx: &mut App) -> Option<Rc<EagerPresent>> {
            None
        }

        pub fn output(self: &Rc<Self>, _cx: &App) {
            match **self {}
        }

        pub fn drawn(&self, _at: Instant) {
            match *self {}
        }

        pub fn close(&self) {
            match *self {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::throttle::{FALLBACK_GAP, MAX_GAP, MIN_GAP};
    use super::*;

    const GAP: Duration = Duration::from_millis(4);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn output_kicks_at_once_unless_the_pane_just_drew() {
        let t = Instant::now();
        let mut th = Throttle::default();
        // Never drawn, or drawn at least a gap ago: at once.
        assert_eq!(th.output(t, GAP), Kick::Now);
        th.drawn(t);
        assert_eq!(th.output(t + GAP, GAP), Kick::Now);
        // Drawn 1 ms ago: one trailing kick at that draw plus the gap.
        th.drawn(t + ms(10));
        assert_eq!(th.output(t + ms(11), GAP), Kick::After(ms(3)));
        // More output before it fires rides on the same kick.
        assert_eq!(th.output(t + ms(12), GAP), Kick::Skip);
        // Nothing drew meanwhile: the trailing kick goes, once.
        assert!(th.trailing_due());
        assert!(!th.trailing_due());
    }

    #[test]
    fn a_draw_after_the_latest_output_cancels_the_trailing_kick() {
        let t = Instant::now();
        let mut th = Throttle::default();
        th.drawn(t);
        assert_eq!(th.output(t + ms(1), GAP), Kick::After(ms(3)));
        // The vsync tick drew it first.
        th.drawn(t + ms(2));
        assert!(!th.trailing_due());
        // But a draw before the latest output doesn't: that output is still unshown.
        th.drawn(t + ms(10));
        assert_eq!(th.output(t + ms(11), GAP), Kick::After(ms(3)));
        th.drawn(t + ms(12));
        assert_eq!(th.output(t + ms(13), GAP), Kick::Skip);
        assert!(th.trailing_due());
    }

    #[test]
    fn a_clock_that_went_back_never_kicks_early() {
        let t = Instant::now();
        let mut th = Throttle::default();
        th.drawn(t + ms(1));
        assert_eq!(th.output(t, GAP), Kick::After(ms(5)));
    }

    #[test]
    fn the_gap_follows_the_display_within_bounds() {
        assert_eq!(kick_gap(None), FALLBACK_GAP);
        assert_eq!(FALLBACK_GAP, Duration::from_micros(16_667));
        let hz144 = Duration::from_micros(6_944);
        assert_eq!(kick_gap(Some(hz144)), hz144);
        assert_eq!(kick_gap(Some(Duration::from_micros(500))), MIN_GAP);
        assert_eq!(kick_gap(Some(Duration::from_secs(1))), MAX_GAP);
    }

    #[test]
    fn modes_parse_and_name_round_trip() {
        use clap::ValueEnum as _;
        for m in [PresentMode::Vsync, PresentMode::Eager] {
            assert_eq!(PresentMode::from_str(m.name(), false), Ok(m));
        }
        assert!(PresentMode::from_str("tearing", false).is_err());
    }

    #[test]
    fn eager_is_the_default_only_on_windows() {
        let want = if cfg!(windows) {
            PresentMode::Eager
        } else {
            PresentMode::Vsync
        };
        assert_eq!(PresentMode::default(), want);
    }

    #[cfg(windows)]
    #[test]
    fn a_closed_or_dead_window_is_never_kicked() {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
        // SAFETY: no arguments; returns the desktop window's handle.
        let desktop = unsafe { GetDesktopWindow() };
        let live = EagerPresent::from_hwnd(desktop, GAP);
        assert_eq!(live.target(), Some(desktop));
        // Once GPUI closed the window, its handle value is never used again.
        live.close();
        assert_eq!(live.target(), None);
        // A value that isn't a window.
        let dead = EagerPresent::from_hwnd(0x7ff0 as _, GAP);
        assert_eq!(dead.target(), None);
    }
}
