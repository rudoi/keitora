//! The app's dialogs, on gpui-component's `Dialog` (which brings the focus trap, focus
//! restore, the backdrop, Escape → cancel and Enter → confirm in key context `Dialog`).
//!
//! Every dialog opens through its window's [`Host`], never with `window.open_dialog`
//! directly, because gpui-component's `close_dialog` closes the *newest* dialog and has no
//! close-by-id. The host keeps one app dialog open per window and queues the rest (React's
//! confirm provider queues the same way); each open dialog has a [`Token`], and a late
//! completion (a create finishing after the user moved on) closes only its own dialog.
//! [`Host::preempt`] (the quit dialog) cancels what is open and what waits, then opens.
//!
//! Openers rarely hold a `Window` (the rail's actions run from clicks on other entities and
//! from backend events), so the host keeps the window's handle and always opens and closes
//! **deferred**, outside whatever entity update asked.
//!
//! A dialog's answer is a oneshot: its sender lives in the dialog's state, so a dialog
//! that goes away without answering (preempted, dropped from the queue, its window closed)
//! reads as cancelled. See `docs/dialogs.md` for how to write one.
//!
//! **Keyboard:** each dialog keeps its [`Keys`] (its surface and its buttons' stops) for as
//! long as it is open. Focus starts on the surface (or a form's first field); Tab and
//! Shift+Tab cycle among the enabled buttons inside the dialog's trap; Enter on the surface
//! is the dialog's default and Enter on a focused button presses that button alone
//! ([`bind_keys`]).

pub mod add_project;
pub mod agent_update;
pub mod confirm;
pub mod copy;
pub mod create_worktree;
pub mod deps_upgrade;
pub mod frame;
pub mod path_picker;
pub mod quit;
pub mod task_form;
pub mod worktree_picker;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use futures::channel::oneshot;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, FocusHandle, Global, KeyBinding, NoAction, SharedString, Window, WindowId,
};

use crate::a11y::Stops;

/// React's backdrop (`bg-black/55`); gpui-component's theme dims far less.
pub const BACKDROP_ALPHA: f32 = 0.55;

/// React's dialog backdrop, which `theme::apply` sets on gpui-component's theme with every
/// look it draws.
pub fn backdrop() -> gpui_kit::Hsla {
    gpui_kit::hsla(0., 0., 0., BACKDROP_ALPHA)
}

/// The key context of a dialog's button that is a keyboard stop ([`frame::Button::stop`]).
/// (Spelled out in [`bind_keys`]'s context.)
pub const BUTTON_CONTEXT: &str = "DialogButton";

/// Enter on a focused button presses that button only: gpui-component's `Dialog` binds
/// Enter to its confirm, which would run the dialog's default as well. `NoAction` in the
/// button's deeper context suppresses that binding there, and GPUI's keyboard click (on the
/// key-up) presses the button, once. Space needs nothing: the dialog doesn't bind it.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "enter",
        NoAction,
        Some("Dialog > DialogButton"),
    )]);
}

/// An open dialog's keyboard, made in its `open` and kept by its builder (and the flow
/// views that draw its buttons) across rebuilds: the surface gpui-component focused when it
/// opened, and one stop per button, made the first time the button is drawn (a button that
/// shows up in a later step gets its handle then). Cheap to clone; every clone is the same.
#[derive(Clone, Default)]
pub struct Keys(Rc<RefCell<KeyState>>);

#[derive(Default)]
struct KeyState {
    stops: Stops,
    surface: Option<FocusHandle>,
}

impl Keys {
    pub fn new() -> Self {
        Self::default()
    }

    /// Open the dialog with these keys: `build` runs after [`Keys::keep`] on every build,
    /// and the surface is taken right after the dialog opens. Every dialog opens through
    /// here, so neither half of the wiring can be left out.
    pub fn open_dialog(
        &self,
        window: &mut Window,
        cx: &mut App,
        build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    ) {
        let keys = self.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            keys.keep(window, cx);
            build(dialog, window, cx)
        });
        self.take_surface(window, cx);
    }

    /// Keep the surface: `window.open_dialog` focuses it at once. (A handle given to
    /// `Dialog::focus_handle` would not hold: gpui-component's root sets its own on every
    /// build.)
    fn take_surface(&self, window: &Window, cx: &App) {
        self.0.borrow_mut().surface = window.focused(cx);
    }

    /// The dialog's surface, once taken.
    #[cfg(test)]
    pub fn surface(&self) -> Option<FocusHandle> {
        self.0.borrow().surface.clone()
    }

    /// The stop for button `id`.
    pub fn of(&self, id: impl Into<SharedString>, cx: &App) -> FocusHandle {
        self.0.borrow_mut().stops.of(id, cx)
    }

    /// From the dialog's builder: when a button has the keyboard and this frame doesn't draw
    /// it (its step moved on), hand the keyboard to the surface once the frame is done, so
    /// Escape, Enter and Tab keep working. A disabled button is still drawn, so it keeps it.
    fn keep(&self, window: &Window, cx: &mut App) {
        let (surface, focused) = {
            let s = self.0.borrow();
            (s.surface.clone(), s.stops.focused(window))
        };
        let (Some(surface), Some(focused)) = (surface, focused) else {
            return;
        };
        window.defer(cx, move |window, cx| {
            if focused.is_focused(window) && !surface.contains_focused(window, cx) {
                window.focus(&surface, cx);
            }
        });
    }
}

/// Which dialog is which within a host: the one open, or one waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Token(u64);

/// Opens a dialog in its window (a `window.open_dialog` call wired to `ctl`), once the
/// host gets to it.
pub type Opener = Box<dyn FnOnce(Ctl, &mut Window, &mut App)>;

/// What a waiting dialog drops when it is cancelled before it opens, and what an open one
/// releases when it is preempted: its answer's sender.
type Release = Box<dyn FnOnce()>;

struct Open {
    token: Token,
    /// Its `open_dialog` ran (it is on screen, so a preempt must close it).
    shown: bool,
    release: Option<Release>,
}

struct Waiting {
    token: Token,
    open: Opener,
}

/// Told when the window's last dialog has gone (`Host::on_idle`).
type OnIdle = Rc<dyn Fn(&mut Window, &mut App)>;

struct State {
    window: AnyWindowHandle,
    open: Option<Open>,
    queue: VecDeque<Waiting>,
    next: u64,
    idle: Vec<OnIdle>,
}

/// One window's dialogs. Cheap to clone; every clone is the same host.
#[derive(Clone)]
pub struct Host(Rc<RefCell<State>>);

struct Hosts(HashMap<WindowId, Host>);

impl Global for Hosts {}

impl Host {
    /// `window`'s host, made on first use. A closing window cancels its dialogs.
    pub fn for_window(window: &Window, cx: &mut App) -> Host {
        let handle = window.window_handle();
        let id = handle.window_id();
        if let Some(h) = cx.try_global::<Hosts>().and_then(|h| h.0.get(&id)) {
            return h.clone();
        }
        let host = Host(Rc::new(RefCell::new(State {
            window: handle,
            open: None,
            queue: VecDeque::new(),
            next: 0,
            idle: Vec::new(),
        })));
        if !cx.has_global::<Hosts>() {
            cx.set_global(Hosts(HashMap::new()));
        }
        cx.global_mut::<Hosts>().0.insert(id, host.clone());
        cx.on_window_closed(move |cx, closed| {
            if closed != id {
                return;
            }
            if let Some(host) = cx.global_mut::<Hosts>().0.remove(&id) {
                host.cancel_all();
            }
        })
        .detach();
        host
    }

    /// The front window's host when it has one, else the oldest window's: where a dialog
    /// no view asked for (a driver's swap) opens. `None` before any window made one.
    pub fn active_or_any(cx: &App) -> Option<Host> {
        let hosts = &cx.try_global::<Hosts>()?.0;
        cx.active_window()
            .and_then(|w| hosts.get(&w.window_id()))
            .or_else(|| {
                hosts
                    .iter()
                    .min_by_key(|(id, _)| id.as_u64())
                    .map(|(_, h)| h)
            })
            .cloned()
    }

    /// Whether one of the app's dialogs is open (or about to open) in `window`.
    pub fn is_open_in(window: &Window, cx: &App) -> bool {
        let id = window.window_handle().window_id();
        cx.try_global::<Hosts>()
            .and_then(|h| h.0.get(&id))
            .is_some_and(|h| h.current().is_some())
    }

    /// Open a dialog when the ones before it have closed.
    pub fn open(&self, open: Opener, cx: &mut App) -> Token {
        let token = self.queue(open);
        self.pump(cx);
        token
    }

    /// Open a dialog now: the open one is cancelled and closed, the waiting ones are
    /// dropped (all read as cancelled).
    pub fn preempt(&self, open: Opener, cx: &mut App) -> Token {
        let shown = self.cancel_all();
        if shown {
            self.close_in_window(cx);
        }
        self.open(open, cx)
    }

    /// Run `f` in the window whenever its last dialog has gone, after gpui-component has
    /// put the focus back (the focus shell hands the keyboard to what it showed meanwhile).
    pub fn on_idle(&self, f: impl Fn(&mut Window, &mut App) + 'static) {
        self.0.borrow_mut().idle.push(Rc::new(f));
    }

    /// Whether `token`'s dialog is open or still waiting its turn.
    pub fn holds(&self, token: Token) -> bool {
        let s = self.0.borrow();
        s.open.as_ref().is_some_and(|o| o.token == token)
            || s.queue.iter().any(|w| w.token == token)
    }

    /// The dialog open now, if any.
    pub fn current(&self) -> Option<Token> {
        self.0.borrow().open.as_ref().map(|o| o.token)
    }

    /// Dialogs waiting behind the open one.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.0.borrow().queue.len()
    }

    fn queue(&self, open: Opener) -> Token {
        let mut s = self.0.borrow_mut();
        let token = Token(s.next);
        s.next += 1;
        s.queue.push_back(Waiting { token, open });
        token
    }

    /// Cancel the open dialog and drop the waiting ones; whether one was on screen.
    fn cancel_all(&self) -> bool {
        let (open, queue) = {
            let mut s = self.0.borrow_mut();
            (s.open.take(), std::mem::take(&mut s.queue))
        };
        drop(queue);
        let Some(mut open) = open else {
            return false;
        };
        if let Some(release) = open.release.take() {
            release();
        }
        open.shown
    }

    /// Open the next waiting dialog if none is open.
    fn pump(&self, cx: &mut App) {
        let (next, window) = {
            let mut s = self.0.borrow_mut();
            if s.open.is_some() {
                return;
            }
            let Some(next) = s.queue.pop_front() else {
                return;
            };
            s.open = Some(Open {
                token: next.token,
                shown: false,
                release: None,
            });
            (next, s.window)
        };
        let host = self.clone();
        cx.defer(move |cx| {
            // Preempted, or its window closed, before it got here.
            if host.current() != Some(next.token) {
                return;
            }
            let ctl = Ctl {
                host: host.clone(),
                token: next.token,
            };
            let opened = window.update(cx, |_, window, cx| (next.open)(ctl, window, cx));
            let failed = {
                let mut s = host.0.borrow_mut();
                match (opened, s.open.as_mut()) {
                    (Ok(()), Some(o)) if o.token == next.token => {
                        o.shown = true;
                        false
                    }
                    (Err(_), Some(o)) if o.token == next.token => {
                        s.open = None;
                        true
                    }
                    _ => false,
                }
            };
            // It couldn't open: the ones behind it still get their turn.
            if failed {
                host.pump(cx);
            }
        });
    }

    /// Close the newest dialog in the window (the host's, as it opens only one).
    fn close_in_window(&self, cx: &mut App) {
        let window = self.0.borrow().window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| window.close_dialog(cx));
        });
    }

    /// `token`'s dialog has gone: forget it (an answer it never gave reads as
    /// cancelled) and open the next one.
    fn finished(&self, token: Token, close: bool, cx: &mut App) {
        let open = {
            let mut s = self.0.borrow_mut();
            match s.open.as_ref() {
                Some(o) if o.token == token => s.open.take(),
                _ => None,
            }
        };
        let Some(mut open) = open else {
            return;
        };
        if let Some(release) = open.release.take() {
            release();
        }
        if close && open.shown {
            self.close_in_window(cx);
        }
        self.pump(cx);
        self.notify_idle(cx);
    }

    /// Tell the idle listeners, after the close and focus restore already queued, when no
    /// dialog is open or waiting.
    fn notify_idle(&self, cx: &mut App) {
        let host = self.clone();
        cx.defer(move |cx| {
            let (window, idle) = {
                let s = host.0.borrow();
                if s.open.is_some() || !s.queue.is_empty() {
                    return;
                }
                (s.window, s.idle.clone())
            };
            let _ = window.update(cx, |_, window, cx| {
                for f in &idle {
                    f(window, cx);
                }
            });
        });
    }
}

/// An open dialog's handle on its host.
#[derive(Clone)]
pub struct Ctl {
    host: Host,
    token: Token,
}

impl Ctl {
    /// Whether this dialog is still the open one.
    pub fn is_current(&self) -> bool {
        self.host.current() == Some(self.token)
    }

    /// What the dialog releases when it is preempted: its answer's sender.
    pub fn on_release(&self, release: impl FnOnce() + 'static) {
        let mut s = self.host.0.borrow_mut();
        match s.open.as_mut() {
            Some(o) if o.token == self.token => o.release = Some(Box::new(release)),
            // Already gone: release now.
            _ => {
                drop(s);
                release();
            }
        }
    }

    /// Close this dialog (when it is still the open one) and open the next.
    pub fn close(&self, cx: &mut App) {
        self.host.finished(self.token, true, cx);
    }

    /// gpui-component closed this dialog (Escape, the backdrop, Enter): open the next.
    pub fn closed(&self, cx: &mut App) {
        self.host.finished(self.token, false, cx);
    }

    /// Build the window's dialogs again (a form's state changed outside a click).
    pub fn refresh(&self, cx: &mut App) {
        let window = self.host.0.borrow().window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.refresh());
        });
    }
}

/// A dialog's answer, sent once. Dropping it unsent reads as cancelled.
pub struct Reply<T>(Rc<RefCell<Option<oneshot::Sender<T>>>>);

impl<T> Clone for Reply<T> {
    fn clone(&self) -> Self {
        Reply(self.0.clone())
    }
}

impl<T: 'static> Reply<T> {
    /// A reply and the receiver its answer arrives on.
    pub fn new() -> (Reply<T>, oneshot::Receiver<T>) {
        let (tx, rx) = oneshot::channel();
        (Reply(Rc::new(RefCell::new(Some(tx)))), rx)
    }

    /// Answer, unless it already has.
    pub fn send(&self, value: T) {
        if let Some(tx) = self.0.borrow_mut().take() {
            let _ = tx.send(value);
        }
    }

    /// Drop the sender: the receiver reads cancelled.
    pub fn drop_sender(&self) {
        self.0.borrow_mut().take();
    }

    /// Release the sender when `ctl`'s dialog is preempted.
    pub fn release_with(&self, ctl: &Ctl) {
        let me = self.clone();
        ctl.on_release(move || me.drop_sender());
    }

    /// A click that answers `value` and closes `ctl`'s dialog.
    pub fn answer(&self, ctl: &Ctl, value: T) -> impl Fn(&mut Window, &mut App) + 'static
    where
        T: Clone,
    {
        let (reply, ctl) = (self.clone(), ctl.clone());
        move |_, cx| {
            reply.send(value.clone());
            ctl.close(cx);
        }
    }
}
