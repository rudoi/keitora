//! The Perf contract: the sampler runs while a lease is held, and stops and forgets its
//! snapshot when the last one goes.

use super::*;

/// The most steps a perf case waits for the sampler (30 s of a live world's steps).
const PERF_STEPS: u32 = 3_000;

/// Step the world until `done` holds; panics with `what` if it never does.
fn perf_until(s: &Subject, what: &str, done: impl Fn(&Subject) -> bool) {
    for _ in 0..PERF_STEPS {
        if done(s) {
            return;
        }
        (s.run_until)(Until::Steps(1));
    }
    assert!(done(s), "{what}");
}

fn sampled(s: &Subject) -> bool {
    block_on(s.keitora.perf.perf_snapshot()).unwrap().is_some()
}

/// Before anything watches, there is no sample.
pub fn no_snapshot_exists_before_a_watch(make: Make) {
    let s = make(&World::standard());
    (s.run_until)(Until::Steps(4));
    assert_eq!(block_on(s.keitora.perf.perf_snapshot()).unwrap(), None);
}

/// A watch starts the sampler: a sample of the machine arrives, and the rail is told.
pub fn a_perf_watch_starts_sampling_and_tells(make: Make) {
    let s = make(&World::standard());
    let mut rx = s.keitora.subscribe();
    let lease = s.keitora.perf.perf_watch();
    perf_until(&s, "a sample", sampled);
    let snap = block_on(s.keitora.perf.perf_snapshot()).unwrap().unwrap();
    assert!(snap.machine.mem_total > 0, "{:?}", snap.machine);
    assert!(drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::PerfSnapshot)));
    drop(lease);
}

/// Dropping the last watch stops the sampler and clears its snapshot.
pub fn dropping_the_last_watch_stops_sampling_and_clears_the_snapshot(make: Make) {
    let s = make(&World::standard());
    let lease = s.keitora.perf.perf_watch();
    perf_until(&s, "a sample", sampled);
    drop(lease);
    perf_until(&s, "the snapshot cleared", |s| !sampled(s));
}

/// With two watches the sampler runs until both are dropped.
pub fn a_second_watch_keeps_sampling_until_both_drop(make: Make) {
    let s = make(&World::standard());
    let first = s.keitora.perf.perf_watch();
    let second = s.keitora.perf.perf_watch();
    perf_until(&s, "a sample", sampled);
    drop(first);
    (s.run_until)(Until::Steps(8));
    assert!(sampled(&s), "one watch still holds the sampler");
    drop(second);
    perf_until(&s, "the snapshot cleared", |s| !sampled(s));
}

/// One `#[test]` per perf contract, over the subjects `$make` (`fn(&World) -> Subject`)
/// builds.
#[macro_export]
macro_rules! perf_contract {
    ($make:expr) => {
        mod perf_contract {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contract as c;

            fn make(world: &c::World) -> c::Subject {
                ($make)(world)
            }

            #[test]
            fn no_snapshot_exists_before_a_watch() {
                c::perf::no_snapshot_exists_before_a_watch(&make);
            }
            #[test]
            fn a_perf_watch_starts_sampling_and_tells() {
                c::perf::a_perf_watch_starts_sampling_and_tells(&make);
            }
            #[test]
            fn dropping_the_last_watch_stops_sampling_and_clears_the_snapshot() {
                c::perf::dropping_the_last_watch_stops_sampling_and_clears_the_snapshot(&make);
            }
            #[test]
            fn a_second_watch_keeps_sampling_until_both_drop() {
                c::perf::a_second_watch_keeps_sampling_until_both_drop(&make);
            }
        }
    };
}
