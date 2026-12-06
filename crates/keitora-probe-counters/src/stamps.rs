//! A named-moment hook: code at interesting points calls [`stamp`] with a fixed name, and
//! whoever is measuring installs a sink with [`set_sink`] to receive them. With the `enabled`
//! feature off both functions do nothing.
//!
//! Tests observe stamps through [`observe`] / [`with_recorder`] (the `record` feature, meant
//! for dev-dependencies): a per-thread override that [`stamp`] consults before the sink.
//! [`with_shared_recorder`] collects from every thread instead, for tests whose work runs on
//! threads of its own.
//!
//! A stamp can carry a key ([`stamp_keyed`]), for moments that several lanes reach at once; a
//! keyed sink ([`set_keyed_sink`]) receives the name and the key, and without one the plain
//! sink gets the name alone.

use std::sync::atomic::{AtomicPtr, Ordering};

/// The signature of a stamp sink.
pub type Sink = fn(&'static str);

/// The signature of a keyed stamp sink: the moment's name and the key it belongs to.
pub type KeyedSink = fn(&'static str, &str);

/// One slot holding an optional sink, as a pointer-sized atomic. The process-wide slot and the
/// tests' local ones are the same type, so tests never touch the global.
#[doc(hidden)]
pub struct SinkCell {
    // A `fn(&'static str)` stored as a data pointer; null means no sink.
    ptr: AtomicPtr<()>,
}

impl SinkCell {
    /// An empty cell.
    pub const fn new() -> Self {
        Self {
            ptr: AtomicPtr::new(std::ptr::null_mut()),
        }
    }

    /// Replace the sink; `None` removes it.
    pub fn set(&self, sink: Option<Sink>) {
        let raw = sink.map_or(std::ptr::null_mut(), |f| f as *mut ());
        self.ptr.store(raw, Ordering::Relaxed);
    }

    /// Deliver `name` to the sink, if one is set.
    pub fn stamp(&self, name: &'static str) {
        let raw = self.ptr.load(Ordering::Relaxed);
        if !raw.is_null() {
            // SAFETY: the only non-null values ever stored are `Sink` function pointers cast
            // to `*mut ()` by `set`, and function pointers round-trip through a data pointer.
            let sink: Sink = unsafe { std::mem::transmute::<*mut (), Sink>(raw) };
            sink(name);
        }
    }
}

impl Default for SinkCell {
    fn default() -> Self {
        Self::new()
    }
}

/// [`SinkCell`] for a [`KeyedSink`].
#[doc(hidden)]
pub struct KeyedSinkCell {
    ptr: AtomicPtr<()>,
}

impl KeyedSinkCell {
    /// An empty cell.
    pub const fn new() -> Self {
        Self {
            ptr: AtomicPtr::new(std::ptr::null_mut()),
        }
    }

    /// Replace the sink; `None` removes it.
    pub fn set(&self, sink: Option<KeyedSink>) {
        let raw = sink.map_or(std::ptr::null_mut(), |f| f as *mut ());
        self.ptr.store(raw, Ordering::Relaxed);
    }

    /// Deliver `name` and `key` to the sink; whether there was one.
    pub fn stamp(&self, name: &'static str, key: &str) -> bool {
        let raw = self.ptr.load(Ordering::Relaxed);
        if raw.is_null() {
            return false;
        }
        // SAFETY: the only non-null values ever stored are `KeyedSink` function pointers cast
        // to `*mut ()` by `set`, and function pointers round-trip through a data pointer.
        let sink: KeyedSink = unsafe { std::mem::transmute::<*mut (), KeyedSink>(raw) };
        sink(name, key);
        true
    }
}

impl Default for KeyedSinkCell {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "enabled")]
static SINK: SinkCell = SinkCell::new();

#[cfg(feature = "enabled")]
static KEYED_SINK: KeyedSinkCell = KeyedSinkCell::new();

/// Install the process-wide sink, replacing any earlier one; `None` removes it. A no-op
/// unless the `enabled` feature is on.
#[inline(always)]
pub fn set_sink(sink: Option<Sink>) {
    #[cfg(feature = "enabled")]
    SINK.set(sink);
    #[cfg(not(feature = "enabled"))]
    let _ = sink;
}

/// Install the process-wide keyed sink, replacing any earlier one; `None` removes it. A no-op
/// unless the `enabled` feature is on.
#[inline(always)]
pub fn set_keyed_sink(sink: Option<KeyedSink>) {
    #[cfg(feature = "enabled")]
    KEYED_SINK.set(sink);
    #[cfg(not(feature = "enabled"))]
    let _ = sink;
}

/// Whether [`stamp`] can reach anyone: the `enabled` or the `record` feature is on. Code
/// doing extra work just to decide whether to stamp guards it with this.
pub const ACTIVE: bool = cfg!(any(feature = "enabled", feature = "record"));

/// Report that the named moment has been reached: goes to this thread's [`observe`]r when
/// one is installed, else calls the sink when one is set (a relaxed load and a return
/// otherwise). A no-op unless the `enabled` or `record` feature is on.
#[inline(always)]
pub fn stamp(name: &'static str) {
    #[cfg(feature = "record")]
    let observed = record::deliver(name, None);
    #[cfg(not(feature = "record"))]
    let observed = false;
    #[cfg(feature = "enabled")]
    if !observed {
        SINK.stamp(name);
    }
    let _ = (name, observed);
}

/// [`stamp`] with a key (a `project/worktree`, say) for moments several lanes reach at once.
/// Goes to the keyed sink when one is set, else to the plain sink by name alone. This thread's
/// [`observe`]r gets the name only. A no-op unless the `enabled` or `record` feature is on.
#[inline(always)]
pub fn stamp_keyed(name: &'static str, key: &str) {
    #[cfg(feature = "record")]
    let observed = record::deliver(name, Some(key));
    #[cfg(not(feature = "record"))]
    let observed = false;
    #[cfg(feature = "enabled")]
    if !observed && !KEYED_SINK.stamp(name, key) {
        SINK.stamp(name);
    }
    let _ = (name, key, observed);
}

#[cfg(feature = "record")]
mod record {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, MutexGuard};

    type Observer = Box<dyn FnMut(&'static str)>;

    thread_local! {
        static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
    }

    /// One collected stamp: the name and the key, when it had one.
    pub type Collected = (&'static str, Option<String>);

    static SHARED_ON: AtomicBool = AtomicBool::new(false);
    static SHARED: Mutex<Vec<Collected>> = Mutex::new(Vec::new());
    /// Serialises the shared recorders: only one runs at a time.
    static SHARED_LOCK: Mutex<()> = Mutex::new(());

    fn shared() -> MutexGuard<'static, Vec<Collected>> {
        SHARED.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hand `name` to this thread's observer (name only), else to the shared recorder when one
    /// is installed; whether either took it.
    pub(super) fn deliver(name: &'static str, key: Option<&str>) -> bool {
        let observed = OBSERVER.with(|o| match o.borrow_mut().as_mut() {
            Some(f) => {
                f(name);
                true
            }
            None => false,
        });
        if observed {
            return true;
        }
        if SHARED_ON.load(Ordering::Acquire) {
            shared().push((name, key.map(str::to_string)));
            return true;
        }
        false
    }

    /// Uninstalls the shared recorder and empties it when the body returns or unwinds.
    struct SharedOff;

    impl Drop for SharedOff {
        fn drop(&mut self) {
            SHARED_ON.store(false, Ordering::Release);
            shared().clear();
        }
    }

    /// Holds off every shared recorder: for a test that stamps from threads without an
    /// observer and must not leak into (or be swallowed by) one.
    #[cfg(test)]
    pub(super) fn serial() -> MutexGuard<'static, ()> {
        SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn shared_recorder<R>(body: impl FnOnce() -> R) -> (R, Vec<Collected>) {
        let _serial = SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        shared().clear();
        let off = SharedOff;
        SHARED_ON.store(true, Ordering::Release);
        let out = body();
        SHARED_ON.store(false, Ordering::Release);
        let seen = std::mem::take(&mut *shared());
        drop(off);
        (out, seen)
    }

    /// Puts the previous observer back when the body returns or unwinds.
    struct Restore(Option<Observer>);

    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            OBSERVER.with(|o| *o.borrow_mut() = prev);
        }
    }

    pub(super) fn observe<R>(f: Observer, body: impl FnOnce() -> R) -> R {
        let prev = OBSERVER.with(|o| o.borrow_mut().replace(f));
        let _restore = Restore(prev);
        body()
    }
}

/// Run `body` with every [`stamp`] taken on this thread going to `f` instead of the sink.
/// Stamps taken on other threads are not seen.
#[cfg(feature = "record")]
pub fn observe<R>(f: impl FnMut(&'static str) + 'static, body: impl FnOnce() -> R) -> R {
    record::observe(Box::new(f), body)
}

/// Run `body` and return its result with the names it stamped on this thread, in order.
#[cfg(feature = "record")]
pub fn with_recorder<R>(body: impl FnOnce() -> R) -> (R, Vec<&'static str>) {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = std::rc::Rc::clone(&seen);
    let out = observe(move |n| sink.borrow_mut().push(n), body);
    let names = seen.borrow().clone();
    (out, names)
}

/// Run `body` and return its result with every stamp taken on any thread meanwhile, in the
/// order they arrived, as `(name, key)` (`None` for a plain stamp). A thread with its own
/// [`observe`]r keeps its stamps to itself. Calls are serialised by a lock, and the recorder
/// is removed and emptied when `body` returns or unwinds.
#[cfg(feature = "record")]
pub fn with_shared_recorder<R>(
    body: impl FnOnce() -> R,
) -> (R, Vec<(&'static str, Option<String>)>) {
    record::shared_recorder(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Each test gets its own cell; the sinks record into a per-test static through a fn item,
    // so the recorders are separate statics.
    static LOG_A: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static LOG_B: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static LOG_C: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static LOG_D: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    static LOG_E: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn into_a(n: &'static str) {
        LOG_A.lock().unwrap().push(n);
    }
    fn into_b(n: &'static str) {
        LOG_B.lock().unwrap().push(n);
    }
    fn into_c(n: &'static str) {
        LOG_C.lock().unwrap().push(n);
    }
    fn into_d(n: &'static str) {
        LOG_D.lock().unwrap().push(n);
    }
    fn into_e(n: &'static str) {
        LOG_E.lock().unwrap().push(n);
    }

    #[test]
    fn stamp_without_sink_does_nothing() {
        let cell = SinkCell::new();
        // A sink on another cell is never reached through this one.
        let other = SinkCell::new();
        other.set(Some(into_a));
        cell.stamp("boot");
        assert!(LOG_A.lock().unwrap().is_empty());
    }

    #[test]
    fn set_sink_then_stamp_delivers_the_name() {
        let cell = SinkCell::new();
        cell.set(Some(into_b));
        cell.stamp("boot");
        cell.stamp("ready");
        assert_eq!(*LOG_B.lock().unwrap(), ["boot", "ready"]);
    }

    #[test]
    fn set_sink_replaces_the_previous_sink() {
        let cell = SinkCell::new();
        cell.set(Some(into_c));
        cell.stamp("first");
        cell.set(Some(into_d));
        cell.stamp("second");
        assert_eq!(*LOG_C.lock().unwrap(), ["first"]);
        assert_eq!(*LOG_D.lock().unwrap(), ["second"]);
    }

    #[cfg(feature = "record")]
    #[test]
    fn the_recorder_sees_this_threads_stamps_and_then_steps_aside() {
        let _serial = record::serial();
        let ((), seen) = with_recorder(|| {
            stamp("one");
            std::thread::spawn(|| stamp("elsewhere")).join().unwrap();
            let ((), inner) = with_recorder(|| stamp("nested"));
            assert_eq!(inner, ["nested"]);
            stamp("two");
        });
        assert_eq!(seen, ["one", "two"]);
        // Outside the recorder nothing is captured.
        let ((), after) = with_recorder(|| ());
        stamp("loose");
        assert!(after.is_empty());
    }

    #[test]
    fn none_removes_the_sink() {
        let cell = SinkCell::new();
        cell.set(Some(into_e));
        cell.stamp("kept");
        cell.set(None);
        cell.stamp("dropped");
        assert_eq!(*LOG_E.lock().unwrap(), ["kept"]);
    }

    // The cell test records into its own log: the process-wide keyed sink (installed by the
    // fallback test, and fed by any test that stamps meanwhile) writes `KEYED_LOG`.
    static CELL_LOG: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());
    #[cfg(feature = "enabled")]
    static KEYED_LOG: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());
    #[cfg(feature = "enabled")]
    static PLAIN_LOG: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn into_cell(n: &'static str, k: &str) {
        CELL_LOG.lock().unwrap().push((n, k.to_string()));
    }
    #[cfg(feature = "enabled")]
    fn into_keyed(n: &'static str, k: &str) {
        KEYED_LOG.lock().unwrap().push((n, k.to_string()));
    }
    #[cfg(feature = "enabled")]
    fn into_plain(n: &'static str) {
        PLAIN_LOG.lock().unwrap().push(n);
    }

    #[test]
    fn a_keyed_cell_delivers_the_name_and_key() {
        let cell = KeyedSinkCell::new();
        assert!(!cell.stamp("early", "proj/alpha"), "no sink yet");
        cell.set(Some(into_cell));
        assert!(cell.stamp("resume_one_start", "proj/alpha"));
        assert_eq!(
            *CELL_LOG.lock().unwrap(),
            [("resume_one_start", "proj/alpha".to_string())]
        );
        cell.set(None);
        assert!(!cell.stamp("late", "proj/alpha"));
        assert_eq!(CELL_LOG.lock().unwrap().len(), 1);
    }

    #[cfg(feature = "enabled")]
    #[test]
    fn a_keyed_stamp_falls_back_to_the_plain_sink_by_name() {
        // The only test that installs the process-wide sinks.
        #[cfg(feature = "record")]
        let _serial = record::serial();
        set_sink(Some(into_plain));
        set_keyed_sink(None);
        stamp_keyed("fallback", "proj/alpha");
        assert_eq!(*PLAIN_LOG.lock().unwrap(), ["fallback"]);
        set_keyed_sink(Some(into_keyed));
        stamp_keyed("keyed", "proj/bravo");
        assert_eq!(PLAIN_LOG.lock().unwrap().len(), 1, "the keyed sink took it");
        assert!(KEYED_LOG
            .lock()
            .unwrap()
            .contains(&("keyed", "proj/bravo".to_string())));
        set_sink(None);
        set_keyed_sink(None);
    }

    #[cfg(feature = "record")]
    #[test]
    fn the_thread_observer_sees_a_keyed_stamp_by_name_only() {
        let ((), seen) = with_recorder(|| {
            stamp_keyed("one", "proj/alpha");
            stamp("two");
        });
        assert_eq!(seen, ["one", "two"]);
    }

    #[cfg(feature = "record")]
    #[test]
    fn the_shared_recorder_collects_other_threads_and_returns_the_value() {
        let (value, seen) = with_shared_recorder(|| {
            stamp("main");
            std::thread::spawn(|| stamp_keyed("worker", "proj/alpha"))
                .join()
                .unwrap();
            7
        });
        assert_eq!(value, 7);
        assert_eq!(
            seen,
            [("main", None), ("worker", Some("proj/alpha".to_string()))]
        );
    }

    #[cfg(feature = "record")]
    #[test]
    fn a_second_shared_recorder_sees_none_of_the_first_also_after_a_panic() {
        let (_, first) = with_shared_recorder(|| stamp("first"));
        assert_eq!(first, [("first", None)]);
        let (_, second) = with_shared_recorder(|| ());
        assert!(second.is_empty());

        let unwound = std::panic::catch_unwind(|| {
            with_shared_recorder(|| {
                stamp("doomed");
                panic!("boom");
            })
        });
        assert!(unwound.is_err());
        // Outside a recorder nothing is kept, and the next one starts empty.
        stamp("loose");
        let (_, third) = with_shared_recorder(|| ());
        assert!(third.is_empty());
    }
}
