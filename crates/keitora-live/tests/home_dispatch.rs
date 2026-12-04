//! A board dispatch types the task into a running session on a REAL server over a Test
//! home: the pinned keitora-herdr, a session launched by the real backend (our own `keitora-fake-agents` as the
//! worktree's `claude`), its agent's hook row idle (written by the fake itself, as an agent's
//! hooks write it), and `dispatch_apply` called. The
//! fake logs every byte it reads to `claude.input` (hex): the dispatch line and its Enter
//! must arrive there. Then a CLI dispatch request, written as `keitora task dispatch` writes
//! it, for another lane: the poll serves it, types it into that lane's fake, and answers the
//! row `applied`. The server's Job must be empty once it is stopped.
//!
//! Runs only with `KEITORA_TEST_HERDR_BIN` naming a built `keitora-herdr` (on Windows with
//! its `conpty\` folder beside it), and skips with a note otherwise. It installs the build's fake
//! agents and `keitora` CLI (`cargo build -p keitora-fake-agents -p keitora-cli` first). Everything it touches is in
//! a temp Test home; the server starts from an env with no inherited `HERDR_*`, ending
//! with this test (on Windows inside its own kill-on-close Job), and is stopped before the test ends (also when an assertion fails).
//! The live server is never touched, and no real agent CLI ever runs.
#![cfg(any(windows, target_os = "macos"))]

mod common;

use std::time::Duration;

use common::{herdr_bin, idle_by_itself, start, unhex, until, ENTER, KEY};
use futures::executor::block_on;
use keitora_surfaces::tasks::Priority;
use keitora_surfaces::World;
use keitora_test_home::{CliSource, FakeSource, TestHome};

const BANNER: &str = "keitora fake agent: claude ready";
/// The active project (resolved), its registry key, and its main worktree.
const PROJECT: &str = "proj-core";
const MAIN: &str = "proj";
/// The lane a CLI dispatch request goes to.
const OTHER: &str = "alpha";
/// The built-in line a dispatch of task 1 ("Write the parser", no description) types.
const LINE_1: &str = "Please pick up Keitora task #1. Run `./keitora task claim 1` to claim it, \
                      then implement it: Write the parser. . When finished, run \
                      `./keitora task done 1`.";

#[test]
fn a_board_dispatch_and_a_cli_request_type_into_the_fake_agent_on_a_real_server() {
    let Some(bin) = herdr_bin() else { return };
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let sb = TestHome::temp(&World::standard().with_tasks());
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
    let banner = until(|| {
        server
            .read(&pane, 20)
            .is_ok_and(|screen| screen.contains(BANNER))
    });
    let screen = || {
        server
            .read(&pane, 50)
            .unwrap_or_else(|e| format!("(no read: {e})"))
    };
    assert!(banner, "the fake never started:\n{}", screen());

    // The agent's own hook: idle.
    assert!(idle_by_itself(&sb, MAIN), "the fake never wrote idle");
    let out = block_on(k.tasks.dispatch_apply(MAIN, 1)).expect("the dispatch answers");
    assert!(out.dispatched, "{out:?}\n{}", screen());
    assert_eq!(out.reason, None);

    // The line and its Enter reached the agent's input, and it answered on its own row.
    let input = sb.bin().join("claude.input");
    let want: Vec<u8> = [LINE_1.as_bytes(), ENTER].concat();
    let typed = until(|| {
        std::fs::read_to_string(&input)
            .map(|log| unhex(&log).windows(want.len()).any(|w| w == want))
            .unwrap_or(false)
    });
    let log = std::fs::read_to_string(&input).unwrap_or_default();
    assert!(
        typed,
        "the dispatch never reached the fake:\n{}\n-- input:\n{}",
        screen(),
        String::from_utf8_lossy(&unhex(&log))
    );
    assert!(
        until(|| server
            .read(&pane, 50)
            .is_ok_and(|s| s.contains("When finished, run"))),
        "the fake never answered:\n{}",
        screen()
    );

    // The board shows it sent, and a re-apply types nothing more.
    let board = block_on(k.tasks.board_snapshot()).unwrap();
    assert!(
        board
            .reservations
            .iter()
            .any(|r| r.task_id == 1 && r.worktree == MAIN),
        "{:?}",
        board.reservations
    );
    let again = block_on(k.tasks.dispatch_apply(MAIN, 1)).unwrap();
    assert!(again.dispatched, "{again:?}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        unhex(&std::fs::read_to_string(&input).unwrap())
            .windows(want.len())
            .filter(|w| *w == want)
            .count(),
        1,
        "typed once"
    );

    // A CLI dispatch request, written as `keitora task dispatch` writes it, for a task to
    // the other lane: the poll serves it, types it into that lane's fake, and answers the
    // row `applied`.
    let task = block_on(
        k.tasks
            .task_new("Ship the change", "", Priority::Normal, vec![]),
    )
    .unwrap();
    block_on(k.sessions.session_launch(PROJECT, OTHER, false)).expect("the other session launches");
    let other = b
        .session_map()
        .and_then(|m| m.get(KEY, OTHER))
        .expect("the other session is bound")
        .pane_id;
    let other_screen = || {
        server
            .read(&other, 50)
            .unwrap_or_else(|e| format!("(no read: {e})"))
    };
    assert!(
        until(|| server.read(&other, 20).is_ok_and(|s| s.contains(BANNER))),
        "the other fake never started:\n{}",
        other_screen()
    );
    assert!(
        idle_by_itself(&sb, OTHER),
        "the other fake never wrote idle"
    );
    let req = sb
        .file_dispatch_request(KEY, task.id, OTHER, "bravo")
        .unwrap();
    b.poll_sessions_once();
    let row = common::store(&sb)
        .dispatch_request_get(req)
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.status.as_str(), row.reason.as_str()),
        ("applied", ""),
        "{row:?}\n{}",
        other_screen()
    );
    let id = task.id;
    let line = format!(
        "Please pick up Keitora task #{id}. Run `./keitora task claim {id}` to claim it, then \
         implement it: Ship the change. . When finished, run `./keitora task done {id}`.{}",
        std::str::from_utf8(ENTER).unwrap()
    );
    let typed = until(|| {
        std::fs::read_to_string(&input)
            .map(|log| {
                unhex(&log)
                    .windows(line.len())
                    .any(|w| w == line.as_bytes())
            })
            .unwrap_or(false)
    });
    assert!(
        typed,
        "the request never reached the fake:\n{}\n-- input:\n{}",
        other_screen(),
        String::from_utf8_lossy(&unhex(&std::fs::read_to_string(&input).unwrap_or_default()))
    );
    assert!(
        until(|| server
            .read(&other, 50)
            .is_ok_and(|s| s.contains("Ship the change"))),
        "the other fake never answered:\n{}",
        other_screen()
    );

    // Stop the server: its Job emptied and its PID gone.
    guard.1 = true;
    block_on(k.sessions.daemon_shutdown()).expect("the server stops");
    let facts = server.last_stop().expect("a stop was recorded");
    assert!(facts.job_empty, "{facts:?}");
    assert!(facts.process_gone, "{facts:?}");
    drop(b);
}
