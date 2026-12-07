//! The window's close guard (`host.rs`'s `CloseRequested` handler and
//! `QuitConfirmModal.tsx`): closing while the daemon holds live sessions asks whether to
//! quit and leave them running (the home's server outlives the app, and the next start takes
//! its panes back), stop the server with them and quit (the next start resumes them), or stay.
//! With none (or no daemon read yet) the window just closes; a plain close is the
//! non-destructive choice, since the sessions keep running either way.
//!
//! The question is the quit dialog (`dialog::quit`); before it, the updater's hold
//! (`updates::close_hold`): a close while an update is being applied is dropped. A window that
//! does go cancels an update still downloading.
//!
//! Every guard shares the app's [`QuitLatch`]: once a quit is decided (the question's
//! answer, or [`quit_for_update`]), closes go through without asking.

pub mod guard;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use crate::shell::close::guard::{should_prevent_close, QuitChoice};
use gpui_kit::{AnyWindowHandle, App, Entity, Global, Window};
use keitora_surfaces::Sessions;

use crate::dialog;
use crate::focus::FocusShell;

/// The app's `quitting` latch, shared by every window's close guard: once set, a close
/// goes through without asking.
#[derive(Clone, Default)]
pub struct QuitLatch(Rc<Cell<bool>>);

impl Global for QuitLatch {}

impl QuitLatch {
    /// The app's latch.
    pub fn of(cx: &mut App) -> QuitLatch {
        cx.default_global::<QuitLatch>().clone()
    }

    pub fn get(&self) -> bool {
        self.0.get()
    }

    fn set(&self) {
        self.0.set(true);
    }
}

/// The windows a [`CloseGuard`] guards, so a quit for an update can close each the way its
/// close button does.
#[derive(Default)]
struct Guarded(RefCell<Vec<(AnyWindowHandle, Weak<CloseGuard>)>>);

impl Global for Guarded {}

/// Quit so a staged update can install. The release updater's [`UpdateQuit`] first stops the
/// app's managed server where the update needs it (on macOS, unless the staged bundle carries
/// the build it runs; never on Windows, whose installer decides) and commits the install (an
/// error stops here, and nothing installs);
/// then, through the `quitting` latch (no prompt), every guarded window closes the way its
/// close button does, saving its placement. The app quits with its last window and `main`
/// starts the installer.
///
/// [`UpdateQuit`]: crate::updates::UpdateQuit
pub fn quit_for_update(cx: &mut App) -> Result<(), String> {
    let releasing = match cx.try_global::<crate::updates::UpdateQuit>() {
        Some(q) => {
            q.commit()?;
            true
        }
        None => false,
    };
    QuitLatch::of(cx).set();
    let guarded: Vec<_> = cx
        .default_global::<Guarded>()
        .0
        .borrow_mut()
        .drain(..)
        .collect();
    for (handle, guard) in guarded {
        let Some(guard) = guard.upgrade() else {
            continue;
        };
        let _ = handle.update(cx, |_, window, cx| {
            if !post_close(window) {
                guard.close(window, cx);
                window.remove_window();
            }
        });
    }
    // macOS keeps an app without windows running, and its loop never returns to `main`: swap
    // the bundle and reopen it now that the windows have saved and gone, then quit.
    if releasing && cfg!(target_os = "macos") {
        // The reopened app must find the name free.
        let _ = crate::relaunch::release_start_quit(
            cx,
            super::instance::release,
            |cx| {
                if let Some(q) = cx.try_global::<crate::updates::UpdateQuit>() {
                    q.run_now();
                }
                Ok(())
            },
            |cx| cx.quit(),
        );
    }
    Ok(())
}

/// What runs as the window goes (saving its placement), before the panes close.
type OnClose = Box<dyn Fn(&mut Window, &mut App)>;

/// One window's close guard.
pub struct CloseGuard {
    shell: Entity<FocusShell>,
    sessions: Arc<dyn Sessions>,
    on_close: OnClose,
    /// The quit was decided: the next close goes through (the app's latch).
    quitting: QuitLatch,
    /// A question (or a stop) is in flight: further closes wait for it.
    busy: Cell<bool>,
}

impl CloseGuard {
    /// Guard `window`, whose root is `shell`.
    pub fn install(
        shell: Entity<FocusShell>,
        sessions: Arc<dyn Sessions>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let guard = Rc::new(CloseGuard {
            shell,
            sessions,
            on_close: Box::new(on_close),
            quitting: QuitLatch::of(cx),
            busy: Cell::new(false),
        });
        let mut guarded = cx.default_global::<Guarded>().0.borrow_mut();
        guarded.retain(|(_, g)| g.strong_count() > 0);
        guarded.push((window.window_handle(), Rc::downgrade(&guard)));
        drop(guarded);
        window.on_window_should_close(cx, move |window, cx| guard.request(window, cx));
    }

    /// The window asks to close: true lets it.
    fn request(self: &Rc<Self>, window: &mut Window, cx: &mut App) -> bool {
        if self.quitting.get() {
            self.close(window, cx);
            return true;
        }
        if self.busy.get() || crate::updates::close_hold(cx) {
            return false;
        }
        let live = self
            .shell
            .read(cx)
            .model()
            .read(cx)
            .store()
            .dock()
            .session_count;
        if !should_prevent_close(false, live) {
            self.close(window, cx);
            return true;
        }
        self.busy.set(true);
        let host = dialog::Host::for_window(window, cx);
        let answer = dialog::quit::ask(&host, live, cx);
        let handle = window.window_handle();
        let me = Rc::clone(self);
        cx.spawn(async move |cx| {
            let choice = answer.await;
            if choice == QuitChoice::Stop {
                // The server goes with its sessions, which stay recorded as live: the next
                // start resumes them on a new one. A failed stop still quits.
                if let Err(e) = me.sessions.daemon_shutdown().await {
                    eprintln!("keitora-app: could not stop the terminal server: {e}");
                }
            }
            me.busy.set(false);
            if choice == QuitChoice::Cancel {
                return;
            }
            // Close again, now let through (`request` closes the panes and saves).
            me.quitting.set();
            let _ = handle.update(cx, |_, window, cx| {
                if !post_close(window) {
                    me.close(window, cx);
                    window.remove_window();
                }
            });
        })
        .detach();
        false
    }

    /// The window goes: save what it saves, then close the panes (and every Scratch
    /// pane).
    fn close(&self, window: &mut Window, cx: &mut App) {
        crate::updates::cancel_download(cx);
        (self.on_close)(window, cx);
        self.shell.update(cx, |s, cx| s.shutdown(cx));
    }
}

/// The app menu's Quit (`only` none: every guarded window) and Close Window (`only`: the
/// window in front). Each is asked as its close button asks it (the stop-sessions question
/// included), and one it lets go closes; the last window closing quits the app
/// (`quit_with_last_window`). A Quit with no guarded window quits at once. Run outside any
/// window's update: a menu action's handler defers to it.
#[cfg(any(test, target_os = "macos"))]
pub fn request_close(cx: &mut App, only: Option<AnyWindowHandle>) {
    let guarded: Vec<(AnyWindowHandle, Rc<CloseGuard>)> = cx
        .default_global::<Guarded>()
        .0
        .borrow()
        .iter()
        .filter(|(h, _)| only.is_none_or(|o| o == *h))
        .filter_map(|(h, g)| g.upgrade().map(|g| (*h, g)))
        .collect();
    if guarded.is_empty() {
        if only.is_none() {
            cx.quit();
        }
        return;
    }
    for (handle, guard) in guarded {
        let _ = handle.update(cx, |_, window, cx| {
            if guard.request(window, cx) {
                window.remove_window();
            }
        });
    }
}

/// Close `window` the way its close button does, through the close request (which now
/// lets it go); false where that isn't possible (no Win32 window). On Windows,
/// removing the window from inside a native prompt's answer crashed the process on exit;
/// a posted `WM_CLOSE` takes the same path as the user's click.
#[cfg(windows)]
fn post_close(window: &Window) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
    crate::win32::hwnd(window)
        .is_some_and(|h| unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) } != 0)
}

#[cfg(not(windows))]
fn post_close(_window: &Window) -> bool {
    false
}

/// Quit once the last window has closed. macOS keeps an app running with no windows, and this
/// app has one, so there it quits with it: a Dock click then launches it again, instead of
/// reopening nothing. Deferred, so an update's close-then-swap (which quits on its own once its
/// windows have gone) finishes first. `quit` is `App::quit` outside tests.
pub fn quit_with_last_window(cx: &mut App, quit: impl Fn(&mut App) + 'static) {
    let quit = Rc::new(quit);
    cx.on_window_closed(move |cx, _| {
        let quit = Rc::clone(&quit);
        cx.defer(move |cx| {
            if cx.windows().is_empty() {
                quit(cx);
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod last_window_tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, WindowOptions};
    use gpui_kit::prelude::*;

    use super::*;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::div()
        }
    }

    #[gpui::test]
    fn the_app_quits_once_its_last_window_closes(cx: &mut TestAppContext) {
        let quits = Rc::new(Cell::new(0));
        let counted = Rc::clone(&quits);
        cx.update(|cx| quit_with_last_window(cx, move |_| counted.set(counted.get() + 1)));
        let open = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Blank))
                    .unwrap()
            })
        };
        let (a, b) = (open(cx), open(cx));
        a.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(quits.get(), 0, "a window is still open");
        b.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(quits.get(), 1);
    }

    /// With no release updater, a quit for an update has nothing to commit: it sets the
    /// latch, so every close from then on goes through without asking.
    #[gpui::test]
    fn quitting_for_an_update_sets_the_quit_latch(cx: &mut TestAppContext) {
        assert!(!cx.update(|cx| QuitLatch::of(cx).get()));
        assert_eq!(cx.update(quit_for_update), Ok(()));
        assert!(cx.update(|cx| QuitLatch::of(cx).get()));
    }
}
