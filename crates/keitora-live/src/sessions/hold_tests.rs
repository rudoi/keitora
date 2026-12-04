use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use keitora_surfaces::transfer::TransferMode;
use keitora_surfaces::{AgentUpdates as _, CliKind as ModelCli, Sessions as _};

use super::super::fake::{self, FakeHost};
use super::super::tests::{backend_tuned, seed_flags, test_home, waiting_tuning, P, W};
use super::*;
use crate::real::Live;
use keitora_test_home::TestHome;

const LIVE: Flag = Flag {
    live: true,
    terminated: false,
};

fn held(sb: &TestHome, host: &Arc<FakeHost>) -> Live {
    let tuning = SessionTuning {
        hold: true,
        ..fake::quick_tuning(Arc::default())
    };
    backend_tuned(sb, host, tuning)
}

/// Wait until the release ran and recovery settled.
fn settle(b: &Live) {
    block_on(b.wait_for_sessions()).unwrap();
}

fn creates(host: &FakeHost) -> usize {
    let calls = host.calls();
    calls.iter().filter(|c| c.starts_with("create ")).count()
}

fn moving<T: std::fmt::Debug>(r: Result<T, BackendError>) {
    assert_eq!(r.unwrap_err(), BackendError::Unavailable(MOVING.into()));
}

#[test]
fn a_held_boot_starts_the_server_and_resumes_nothing_until_released_once() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let host = Arc::new(FakeHost::default());
    let b = held(&sb, &host);
    assert_eq!(host.calls(), ["start"]);
    drop(b.move_hold().unwrap());
    settle(&b);
    assert_eq!(creates(&host), 1);
    assert!(b.session_map().unwrap().get("proj", W).is_some());
    let before = host.attempts();
    drop(b.move_hold().unwrap());
    settle(&b);
    assert_eq!(host.attempts(), before, "a second release does nothing");
    block_on(b.session_restart(P, W, false)).unwrap();
}

#[test]
fn every_user_action_is_refused_while_held() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let host = Arc::new(FakeHost::default());
    let b = held(&sb, &host);
    let before = std::fs::read(sb.herdr_home().join("sessions.json")).unwrap();
    moving(block_on(b.session_launch(P, W, false)));
    moving(block_on(b.session_restart(P, W, false)));
    moving(block_on(b.daemon_restart()));
    moving(block_on(b.agent_update_run(ModelCli::Codex)).map(drop));
    moving(block_on(b.agent_update_stop(ModelCli::Codex)).map(drop));
    moving(block_on(b.moved_choose(P, W, moved::MovedChoice::Shell)));
    for mode in [TransferMode::Transfer, TransferMode::Switch] {
        moving(block_on(b.transfer(P, W, ModelCli::Codex, mode, None)).map(drop));
    }
    // A drive's relaunch, and a launch queued before the hold was asked about.
    let se = b.sessions_for_test().unwrap();
    moving(se.launch_agent(b.state(), P, W, true, false));
    block_on(b.recovery_resume_now()).unwrap();
    block_on(b.recovery_focus(P, W)).unwrap();
    assert!(!block_on(b.recovery_start_fresh(P, W)).unwrap());
    let (generation, phase) = (se.generation(), se.gate_phase());
    assert_eq!((se.user_restart(), phase), (generation, Phase::Paused));
    assert_eq!(se.gate_view().phase, Phase::Paused);
    // Quitting: no saved flag changes.
    se.check_quit(b.state());
    block_on(b.stop_all_sessions()).unwrap();
    assert_eq!(host.attempts(), ["start"]);
    let after = std::fs::read(sb.herdr_home().join("sessions.json")).unwrap();
    assert_eq!(after, before);
}

#[test]
fn a_server_lost_while_held_is_started_again_at_the_release() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let host = Arc::new(FakeHost::default());
    let b = held(&sb, &host);
    let generation = b.sessions_for_test().unwrap().generation();
    host.crash("gone");
    let until = Instant::now() + Duration::from_secs(10);
    while b.sessions_for_test().unwrap().connected() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    while b.sessions_for_test().unwrap().generation() == generation {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(host.calls(), ["start"], "nothing restarts it while held");
    drop(b.move_hold().unwrap());
    settle(&b);
    let starts = host.calls().iter().filter(|c| *c == "start").count();
    assert_eq!((starts, creates(&host)), (2, 1));
}

#[test]
fn a_server_the_user_stopped_while_held_stays_stopped() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let host = Arc::new(FakeHost::default());
    let b = held(&sb, &host);
    block_on(b.daemon_shutdown()).unwrap();
    drop(b.move_hold().unwrap());
    block_on(b.session_job(|_, _| Ok(()))).unwrap();
    assert!(!b.sessions_for_test().unwrap().held());
    let starts = host.calls().iter().filter(|c| *c == "start").count();
    assert_eq!((starts, creates(&host)), (1, 0));
}

#[test]
fn a_panic_in_the_holder_releases() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let host = Arc::new(FakeHost::default());
    let b = held(&sb, &host);
    let hold = b.move_hold().unwrap();
    let holder = std::thread::spawn(move || {
        let _hold = hold;
        panic!("a bug in the move");
    });
    assert!(holder.join().is_err());
    settle(&b);
    assert_eq!(creates(&host), 1);
}

#[test]
fn without_a_hold_nothing_changes() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let host = Arc::new(FakeHost::default());
    let b = backend_tuned(&sb, &host, waiting_tuning());
    assert!(!b.sessions_for_test().unwrap().held());
    assert_eq!(creates(&host), 1);
}
