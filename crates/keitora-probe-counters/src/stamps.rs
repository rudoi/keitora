//! A named-moment hook: code at interesting points calls [`stamp`] with a fixed name, and
//! whoever is measuring installs a sink with [`set_sink`] to receive them. With the `enabled`
//! feature off both functions do nothing.
//!
//! Tests observe stamps through [`observe`] / [`with_recorder`] (the `record` feature, meant
//! for dev-dependencies): a per-thread override that [`stamp`] consults before the sink.

use std::sync::atomic::{AtomicPtr, Ordering};

/// The signature of a stamp sink.
pub type Sink = fn(&'static str);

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

#[cfg(feature = "enabled")]
static SINK: SinkCell = SinkCell::new();

/// Install the process-wide sink, replacing any earlier one; `None` removes it. A no-op
/// unless the `enabled` feature is on.
#[inline(always)]
pub fn set_sink(sink: Option<Sink>) {
    #[cfg(feature = "enabled")]
    SINK.set(sink);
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
    let observed = record::deliver(name);
    #[cfg(not(feature = "record"))]
    let observed = false;
    #[cfg(feature = "enabled")]
    if !observed {
        SINK.stamp(name);
    }
    let _ = (name, observed);
}

#[cfg(feature = "record")]
mod record {
    use std::cell::RefCell;

    type Observer = Box<dyn FnMut(&'static str)>;

    thread_local! {
        static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
    }

    /// Hand `name` to this thread's observer; whether there was one.
    pub(super) fn deliver(name: &'static str) -> bool {
        OBSERVER.with(|o| match o.borrow_mut().as_mut() {
            Some(f) => {
                f(name);
                true
            }
            None => false,
        })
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
}
