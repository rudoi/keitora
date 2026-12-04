//! A lane driven as `keitora send` and `keitora wait` drive it, on a REAL server over a
//! Test home: the pinned keitora-herdr, and a session launched by the real backend (our own
//! `keitora-fake-agents` as the worktree's `claude`, which writes its own hook rows). A drive request for a line, then
//! one for a multi-line block (pasted), each served by the poll; each delivery's turn is then
//! answered by the fake's own Stop reply, the condition `keitora wait` finishes on (the
//! app's `status.db` never reads fresh, so a wait reads the reply turn). The block must
//! reach the fake as one bracketed paste, and the second send must not wait out the settle
//! hold.
//!
//! Runs only with `KEITORA_TEST_HERDR_BIN` naming a built `keitora-herdr` (on Windows with
//! its `conpty\` folder beside it), and skips with a note otherwise. It installs the build's fake
//! agents and `keitora` CLI (`cargo build -p keitora-fake-agents -p keitora-cli` first). Everything it touches is in
//! a temp Test home; the server starts from an env with no inherited `HERDR_*`, ending
//! with this test (on Windows inside its own kill-on-close Job), and is stopped before the test ends (also when an assertion fails).
//! The live server is never touched, and no real agent CLI ever runs.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use std::time::{Duration, Instant};

use common::{herdr_bin, idle_by_itself, start, store, unhex, until, KEY};
use futures::executor::block_on;
use keitora_surfaces::World;
use keitora_test_home::{CliSource, FakeSource, TestHome};

const BANNER: &str = "keitora fake agent: claude ready";
/// The active project (resolved) and its main worktree, the driven lane.
const PROJECT: &str = "proj-core";
const MAIN: &str = "proj";
/// The driver.
const OTHER: &str = "alpha";

#[test]
fn a_drive_send_then_wait_runs_end_to_end_on_a_real_server() {
    let Some(bin) = herdr_bin() else { return };
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let sb = TestHome::temp(&World::standard());
    sb.install_fake_agents(FakeSource::Built).unwrap();
    // The CLI the hooks the launch writes run: without it the launch is refused.
    sb.install_keitora_cli(CliSource::Built).unwrap();
    let (server, mut guard, b) = start(bin, &sb);
    let k = b.keitora(std::sync::Arc::new(keitora_surfaces::UpdatesOff::new(
        "0.0.0",
    )));
    block_on(k.sessions.session_launch(PROJECT, MAIN, false)).expect("the session launches");
    let pane = b
        .session_map()
        .and_then(|m| m.get(KEY, MAIN))
        .expect("the session is bound")
        .pane_id;
    let screen = || {
        server
            .read(&pane, 50)
            .unwrap_or_else(|e| format!("(no read: {e})"))
    };
    assert!(
        until(|| server.read(&pane, 20).is_ok_and(|s| s.contains(BANNER))),
        "the fake never started:\n{}",
        screen()
    );
    assert!(idle_by_itself(&sb, MAIN), "the fake never wrote idle");
    // `keitora drive`: OTHER drives MAIN.
    sb.bind_drive(KEY, OTHER, MAIN, 0).unwrap();
    // The app's status file never reads fresh, so a wait reads the reply turn.
    let status = sb.home().join("status.db");
    if let Ok(Some(reader)) = keitora_tasks::StatusReader::open(&status) {
        let writer = reader.writer().unwrap();
        assert!(
            !matches!(
                keitora_tasks::freshness(writer, keitora_tasks::now_ms()),
                keitora_tasks::Freshness::Fresh(_)
            ),
            "the Test home's status file reads fresh"
        );
    }

    let started = Instant::now();
    for (text, shown) in [
        ("echo drive-one", "drive-one"),
        ("first line\nsecond line", "second line"),
    ] {
        // `keitora send`, as the CLI files it.
        #[allow(clippy::disallowed_methods)] // the Test home's own task store
        let id = keitora_tasks::LocalStore::open(&sb.task_db(KEY).to_string_lossy())
            .unwrap()
            .drive_request_add(
                "send",
                MAIN,
                OTHER,
                &serde_json::json!({ "text": text }),
                true,
            )
            .unwrap()
            .id;
        let served = until(|| {
            b.poll_sessions_once();
            store(&sb)
                .drive_request_get(id)
                .unwrap()
                .is_some_and(|r| r.status == "applied")
        });
        let row = store(&sb).drive_request_get(id).unwrap().unwrap();
        assert!(served, "{text:?}: {row:?}\n{}", screen());
        // `keitora wait`: the delivery's turn answered by the agent's Stop reply. Every home
        // runs the turn engine, so the delivery also has its engine turn.
        let delivery = store(&sb).drive_delivery_get(MAIN).unwrap().unwrap();
        let awaiting = delivery.awaiting_turn.expect("a turn is awaited");
        let answered = until(|| {
            store(&sb)
                .session_reply_get(MAIN)
                .unwrap()
                .is_some_and(|r| r.turn >= awaiting)
        });
        assert!(
            answered,
            "{text:?}: the turn was never answered\n{}",
            screen()
        );
        let delivery_id = delivery.delivery_id.expect("a delivery id");
        assert!(
            until(|| store(&sb)
                .drive_turn_for_delivery(delivery_id)
                .unwrap()
                .is_some()),
            "{text:?}: the delivery has no engine turn\n{}",
            screen()
        );
        assert!(
            until(|| server.read(&pane, 50).is_ok_and(|s| s.contains(shown))),
            "{text:?} never showed:\n{}",
            screen()
        );
    }
    // The second send went through without waiting out the 30 s settle hold.
    assert!(
        started.elapsed() < Duration::from_secs(25),
        "{:?}",
        started.elapsed()
    );
    // The block reached the fake as one bracketed paste.
    let log = std::fs::read_to_string(sb.bin().join("claude.input")).unwrap_or_default();
    let want = b"\x1b[200~first line\nsecond line\x1b[201~";
    assert!(
        unhex(&log).windows(want.len()).any(|w| w == want),
        "{:?}",
        String::from_utf8_lossy(&unhex(&log))
    );

    guard.1 = true;
    block_on(k.sessions.daemon_shutdown()).expect("the server stops");
    let facts = server.last_stop().expect("a stop was recorded");
    assert!(facts.job_empty, "{facts:?}");
    assert!(facts.process_gone, "{facts:?}");
    drop(b);
}
