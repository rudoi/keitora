//! The one executor service the mock needs: "wake me after a while". The app adapts its
//! executor's timer to this trait; tests drive a `ManualTimer` by hand.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::oneshot;
use futures::future::{self, BoxFuture, FutureExt};

/// Something that can resolve a future after a delay.
pub trait Timer: Send + Sync {
    /// A future that resolves once `d` has passed on this timer's clock.
    fn after(&self, d: Duration) -> BoxFuture<'static, ()>;
}

struct Waiter {
    deadline: Duration,
    /// Breaks deadline ties in registration order.
    seq: u64,
    tx: oneshot::Sender<()>,
}

#[derive(Default)]
struct ManualState {
    now: Duration,
    seq: u64,
    waiters: Vec<Waiter>,
}

/// A timer whose clock only moves when `advance` is called. Deterministic: waiters fire in
/// deadline order, ties in registration order.
#[derive(Default, Clone)]
pub struct ManualTimer {
    state: Arc<Mutex<ManualState>>,
}

impl ManualTimer {
    pub fn new() -> Self {
        ManualTimer::default()
    }

    /// Time elapsed on this timer's clock.
    pub fn now(&self) -> Duration {
        self.lock().now
    }

    /// Futures still waiting to fire.
    pub fn pending(&self) -> usize {
        self.lock().waiters.len()
    }

    /// Move the clock forward by `d`, waking every waiter whose deadline has passed.
    pub fn advance(&self, d: Duration) {
        let fired = {
            let mut st = self.lock();
            st.now += d;
            let now = st.now;
            let (mut due, keep): (Vec<_>, Vec<_>) =
                st.waiters.drain(..).partition(|w| w.deadline <= now);
            st.waiters = keep;
            due.sort_by_key(|w| (w.deadline, w.seq));
            due
        };
        for w in fired {
            // A dropped future is fine: nobody is waiting any more.
            let _ = w.tx.send(());
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ManualState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Timer for ManualTimer {
    fn after(&self, d: Duration) -> BoxFuture<'static, ()> {
        if d.is_zero() {
            return future::ready(()).boxed();
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut st = self.lock();
            let deadline = st.now + d;
            let seq = st.seq;
            st.seq += 1;
            st.waiters.push(Waiter { deadline, seq, tx });
        }
        async move {
            let _ = rx.await;
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::LocalPool;
    use futures::task::LocalSpawnExt;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn waiters_fire_once_their_deadline_passes() {
        let timer = ManualTimer::new();
        let mut pool = LocalPool::new();
        let fired = Rc::new(RefCell::new(Vec::new()));
        for (name, ms) in [("late", 300u64), ("early", 100), ("mid", 200)] {
            let f = timer.after(Duration::from_millis(ms));
            let fired = fired.clone();
            pool.spawner()
                .spawn_local(async move {
                    f.await;
                    fired.borrow_mut().push(name);
                })
                .unwrap();
        }
        pool.run_until_stalled();
        assert!(fired.borrow().is_empty());
        assert_eq!(timer.pending(), 3);

        timer.advance(Duration::from_millis(150));
        pool.run_until_stalled();
        assert_eq!(*fired.borrow(), vec!["early"]);

        timer.advance(Duration::from_millis(200));
        pool.run_until_stalled();
        assert_eq!(*fired.borrow(), vec!["early", "mid", "late"]);
        assert_eq!(timer.now(), Duration::from_millis(350));
        assert_eq!(timer.pending(), 0);
    }

    #[test]
    fn a_zero_delay_is_ready_at_once() {
        let timer = ManualTimer::new();
        futures::executor::block_on(timer.after(Duration::ZERO));
        assert_eq!(timer.pending(), 0);
    }
}
