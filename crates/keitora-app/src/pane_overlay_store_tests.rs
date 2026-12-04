//! The pane overlay store on the mock: transfers and switches end to end through the
//! script driver (progress, restart, settle, toasts), cancel, failures, the refusal, the
//! backstop, and the update-prompt and restart marks against the panes' statuses.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::focus::transfer_phase::{EntryPhase, RESTARTING_BACKSTOP};
use gpui::{size, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{px, AppContext, Entity};
use keitora_demo::{Action, ActionKind, Demo, SCRIPT_STEP};
use keitora_surfaces::clock::FixedClock;
use keitora_surfaces::drive::{DriveSwapAsk, SwapReport};
use keitora_surfaces::{keys::transfer_key, transfer::TransferMode};
use keitora_surfaces::{CliKind, ResumeOutcome};
use keitora_surfaces::{Event, ManualTimer, Timer};
use keitora_terminal::pane_status::Status;

use super::*;
use crate::focus::overlay::RESUME_NOTICE_FOR;
use crate::toast::{Region, ToastKind};

struct Rig {
    store: Entity<PaneOverlayStore>,
    mock: Demo,
    timer: ManualTimer,
    clock: Arc<FixedClock>,
    window: gpui::AnyWindowHandle,
}

/// The window's root: it draws the toast layer, so a toast's action can be clicked.
struct Host {
    toasts: Entity<crate::toast::ToastLayer>,
}

impl gpui_kit::Render for Host {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::prelude::*;
        gpui_kit::div().size_full().child(self.toasts.clone())
    }
}

fn open(cx: &mut TestAppContext) -> Rig {
    cx.update(gpui_kit::init);
    let timer = ManualTimer::new();
    let mock = Demo::named("normal", Arc::new(timer.clone())).unwrap();
    let driver: Arc<dyn Timer> = Arc::new(timer.clone());
    cx.background_executor.spawn(mock.scripts(driver)).detach();
    let keitora = mock.keitora();
    let clock = Arc::new(FixedClock::new(1_000));
    let store_clock: Arc<dyn keitora_surfaces::clock::Clock> = clock.clone();
    let store = cx.update(|cx| {
        let (handle, _) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(600.), px(400.)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let toasts = crate::toast::host(window, cx);
                crate::dialog::Host::for_window(window, cx);
                cx.new(|_| Host { toasts })
            },
        )
        .unwrap();
        (init(keitora, store_clock, cx), handle)
    });
    let (store, window) = store;
    cx.run_until_parked();
    Rig {
        store,
        mock,
        timer,
        clock,
        window,
    }
}

impl Rig {
    fn steps(&self, cx: &mut TestAppContext, n: u32) {
        for _ in 0..n {
            self.timer.advance(SCRIPT_STEP);
            cx.run_until_parked();
        }
    }

    fn entry(
        &self,
        cx: &mut TestAppContext,
        key: &str,
    ) -> Option<crate::focus::transfer_phase::TransferEntry> {
        cx.read(|cx| self.store.read(cx).transfer(key).cloned())
    }

    fn toast(&self, cx: &mut TestAppContext) -> Option<(ToastKind, String)> {
        cx.read(|cx| crate::toast::shown(cx, Region::Notices).map(|t| (t.kind, t.body)))
    }

    fn begin(&self, cx: &mut TestAppContext, worktree: &str, to: CliKind, mode: TransferMode) {
        cx.update(|cx| {
            self.store
                .update(cx, |s, cx| s.begin("my-game", worktree, to, mode, None, cx))
        });
        cx.run_until_parked();
    }

    /// Click `id` in the rig's window (a dialog's button).
    fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Whether `id` is in the rig's window.
    fn shows(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    /// The swap reports the store sent, in order.
    fn swap_reports(&self) -> Vec<SwapReport> {
        self.mock
            .action_log()
            .into_iter()
            .filter_map(|l| match l.action {
                Action::DriveSwapReport { report, .. } => Some(report),
                _ => None,
            })
            .collect()
    }

    fn kinds(&self) -> Vec<ActionKind> {
        self.mock
            .action_log()
            .iter()
            .map(|l| l.action.kind())
            .collect()
    }
}

const MAIN: &str = "my-game/main";
/// Steps the mock's Claude to Codex import takes.
const CODEX_STEPS: u32 = 16;

// A transfer walks importing → restarting → gone, restarts the session, settles and toasts.
#[gpui::test]
fn a_transfer_runs_to_its_success_toast(cx: &mut TestAppContext) {
    let r = open(cx);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    let e = r.entry(cx, MAIN).unwrap();
    assert_eq!((e.phase, e.started_at_ms), (EntryPhase::Importing, 1_000));
    r.steps(cx, 8);
    let e = r.entry(cx, MAIN).unwrap();
    assert!(e.progress.is_some(), "progress reached the entry");
    r.steps(cx, CODEX_STEPS - 8);
    assert!(
        r.entry(cx, MAIN).is_none(),
        "the restart settled at once on the mock"
    );
    assert_eq!(
        r.toast(cx),
        Some((ToastKind::Success, "Transferred main to Codex.".into()))
    );
    let log: Vec<Action> = r.mock.action_log().into_iter().map(|l| l.action).collect();
    assert!(log.contains(&Action::SessionRestart {
        project: "my-game".into(),
        worktree: "main".into(),
        fresh: false
    }));
    assert!(r.kinds().contains(&ActionKind::TransferSettled));
}

// A switch restarts fresh and toasts its own copy.
#[gpui::test]
fn a_switch_runs_to_its_toast(cx: &mut TestAppContext) {
    let r = open(cx);
    r.begin(cx, "main", CliKind::Antigravity, TransferMode::Switch);
    assert_eq!(r.entry(cx, MAIN).unwrap().phase, EntryPhase::Restarting);
    r.steps(cx, 2);
    assert!(r.entry(cx, MAIN).is_none());
    assert_eq!(
        r.toast(cx),
        Some((ToastKind::Success, "Switched main to Antigravity.".into()))
    );
    let log: Vec<Action> = r.mock.action_log().into_iter().map(|l| l.action).collect();
    assert!(log.contains(&Action::SessionRestart {
        project: "my-game".into(),
        worktree: "main".into(),
        fresh: true
    }));
}

// Cancel marks the entry cancelling, asks the backend, and ends on the cancelled toast.
#[gpui::test]
fn cancel_ends_on_the_cancelled_toast(cx: &mut TestAppContext) {
    let r = open(cx);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.steps(cx, 3);
    cx.update(|cx| r.store.update(cx, |s, cx| s.cancel(MAIN, cx)));
    cx.run_until_parked();
    assert!(r.entry(cx, MAIN).unwrap().cancelling);
    r.steps(cx, 1);
    assert!(r.entry(cx, MAIN).is_none());
    assert_eq!(
        r.toast(cx),
        Some((ToastKind::Info, "Transfer cancelled.".into()))
    );
    assert!(r.kinds().contains(&ActionKind::CancelTransfer));
}

// A failed call removes the entry and toasts the backend's message as an error.
#[gpui::test]
fn a_failure_toasts_the_error(cx: &mut TestAppContext) {
    let r = open(cx);
    r.mock.fail_next(ActionKind::Transfer);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    assert!(r.entry(cx, MAIN).is_none());
    let (kind, body) = r.toast(cx).unwrap();
    assert_eq!(kind, ToastKind::Error);
    assert!(body.contains("injected failure"), "{body}");
}

impl Rig {
    /// The bottom-right toast whole (its action included).
    fn shown(&self, cx: &mut TestAppContext) -> Option<crate::toast::Toast> {
        cx.read(|cx| crate::toast::shown(cx, Region::Notices))
    }

    /// A Claude to Codex transfer of `main` that fails at once.
    fn failed_import(&self, cx: &mut TestAppContext) {
        self.mock.fail_next(ActionKind::Transfer);
        self.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    }
}

// A failed transfer to Codex toasts its error with a "Copy diagnostics" action.
#[gpui::test]
fn a_failed_transfer_toast_offers_to_copy_diagnostics(cx: &mut TestAppContext) {
    let r = open(cx);
    r.failed_import(cx);
    let t = r.shown(cx).expect("a toast");
    assert_eq!(t.kind, ToastKind::Error);
    assert!(t.body.contains("injected failure"), "{}", t.body);
    assert_eq!(t.action.as_deref(), Some(COPY_DIAGNOSTICS));
    assert!(r.shows(cx, crate::ids::TOAST_NOTICE_ACTION));
}

// The action reads the transfer's own trail, puts it on the clipboard and says so.
#[gpui::test]
fn copying_diagnostics_writes_the_clipboard_and_says_so(cx: &mut TestAppContext) {
    let r = open(cx);
    let text = "keitora transfer diagnostics\ntransfer: my-game/main\n";
    r.mock.set_transfer_diagnostics(Some(text.into()));
    r.failed_import(cx);
    r.click(cx, crate::ids::TOAST_NOTICE_ACTION);
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some(text));
    assert_eq!(
        r.toast(cx),
        Some((ToastKind::Info, DIAGNOSTICS_COPIED.into()))
    );
    assert!(r.mock.action_log().into_iter().any(|l| l.action
        == Action::TransferDiagnostics {
            project: "my-game".into(),
            worktree: "main".into()
        }));
}

// With no trail to copy, the action leaves the clipboard alone and says none is available;
// a failed read says why.
#[gpui::test]
fn copying_missing_diagnostics_says_none_is_available(cx: &mut TestAppContext) {
    let r = open(cx);
    r.failed_import(cx);
    r.click(cx, crate::ids::TOAST_NOTICE_ACTION);
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), None);
    assert_eq!(r.toast(cx), Some((ToastKind::Info, NO_DIAGNOSTICS.into())));

    r.failed_import(cx);
    r.mock.fail_next(ActionKind::TransferDiagnostics);
    r.click(cx, crate::ids::TOAST_NOTICE_ACTION);
    let (kind, body) = r.toast(cx).unwrap();
    assert_eq!(kind, ToastKind::Error);
    assert!(
        body.starts_with("Could not copy diagnostics: injected failure"),
        "{body}"
    );
}

// A move with no import trail (a switch) toasts without an action.
#[gpui::test]
fn a_transfer_toast_without_a_trail_has_no_action(cx: &mut TestAppContext) {
    let r = open(cx);
    r.mock.fail_next(ActionKind::Transfer);
    r.begin(cx, "main", CliKind::Antigravity, TransferMode::Switch);
    let t = r.shown(cx).expect("a toast");
    assert_eq!(t.kind, ToastKind::Error);
    assert_eq!(t.action, None);
    assert!(!r.shows(cx, crate::ids::TOAST_NOTICE_ACTION));
}

// One at a time per worktree: a second begin toasts the mode's refusal.
#[gpui::test]
fn a_second_begin_is_refused_with_the_modes_text(cx: &mut TestAppContext) {
    let r = open(cx);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    assert_eq!(
        r.toast(cx),
        Some((
            ToastKind::Info,
            "A transfer is already in progress for this worktree.".into()
        ))
    );
    r.begin(cx, "main", CliKind::Antigravity, TransferMode::Switch);
    assert_eq!(
        r.toast(cx).map(|t| t.1),
        Some("A transfer or switch is already in progress for this worktree.".into())
    );
    let transfers = r
        .kinds()
        .iter()
        .filter(|k| **k == ActionKind::Transfer)
        .count();
    assert_eq!(transfers, 1);
}

// A restart that never reports gives up after the backstop with its message.
#[gpui::test]
fn the_backstop_ends_a_restart_that_never_reports(cx: &mut TestAppContext) {
    let r = open(cx);
    r.mock
        .delay(ActionKind::SessionRestart, Duration::from_secs(3_600));
    r.begin(cx, "main", CliKind::Antigravity, TransferMode::Switch);
    r.steps(cx, 2);
    assert_eq!(r.entry(cx, MAIN).unwrap().phase, EntryPhase::Restarting);
    cx.executor().advance_clock(RESTARTING_BACKSTOP);
    cx.run_until_parked();
    assert!(r.entry(cx, MAIN).is_none());
    assert_eq!(
        r.toast(cx),
        Some((
            ToastKind::Error,
            "Antigravity did not report that it started within 120 seconds. Check the main pane."
                .into()
        ))
    );
}

// The prompt mark lasts while its session does: it survives an attach, not an end.
#[gpui::test]
fn the_prompt_mark_survives_an_attach_and_drops_on_an_end(cx: &mut TestAppContext) {
    let r = open(cx);
    let key = transfer_key("my-game", "main");
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.mounted(&key, true, Status::Running, cx))
    });
    r.mock
        .agent_update_prompt("my-game", "main", CliKind::Claude);
    cx.run_until_parked();
    let prompted = |cx: &mut TestAppContext| cx.read(|cx| r.store.read(cx).prompted(&key));
    assert_eq!(prompted(cx), Some(CliKind::Claude));
    assert!(
        r.kinds().contains(&ActionKind::AgentUpdatesCheck),
        "a prompt checks quietly"
    );
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.status(&key, Status::Attaching, cx))
    });
    assert_eq!(prompted(cx), Some(CliKind::Claude));
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.status(&key, Status::Ended, cx))
    });
    assert_eq!(prompted(cx), None);
}

// A restart mark set while the pane is mounted and running restarts at once.
#[gpui::test]
fn a_restart_mark_on_a_mounted_running_pane_restarts_at_once(cx: &mut TestAppContext) {
    let r = open(cx);
    let key = transfer_key("my-game", "main");
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.mounted(&key, true, Status::Running, cx))
    });
    let restarts_before = r
        .kinds()
        .iter()
        .filter(|k| **k == ActionKind::SessionRestart)
        .count();
    futures::executor::block_on(
        r.mock
            .keitora()
            .agent_updates
            .agent_update_restart(CliKind::Claude),
    )
    .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| r.store.read(cx).restart_mark(&key)), None);
    let restarts = r
        .kinds()
        .iter()
        .filter(|k| **k == ActionKind::SessionRestart)
        .count();
    assert_eq!(restarts, restarts_before + 1);
}

// A mark found by a pane mounted later waits for it to run, then is a notice, never a kill.
#[gpui::test]
fn a_restart_mark_before_mount_becomes_a_notice(cx: &mut TestAppContext) {
    let r = open(cx);
    let key = transfer_key("my-game", "main");
    futures::executor::block_on(
        r.mock
            .keitora()
            .agent_updates
            .agent_update_restart(CliKind::Claude),
    )
    .unwrap();
    cx.run_until_parked();
    let mark = |cx: &mut TestAppContext| cx.read(|cx| r.store.read(cx).restart_mark(&key));
    assert_eq!(
        mark(cx),
        Some((CliKind::Claude, true)),
        "waits without a pane"
    );
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.mounted(&key, true, Status::Attaching, cx))
    });
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.status(&key, Status::Running, cx))
    });
    assert_eq!(
        mark(cx),
        Some((CliKind::Claude, true)),
        "a notice keeps the mark"
    );
    assert!(!r.kinds().contains(&ActionKind::SessionRestart));
    // The notice's restart takes the mark and restarts.
    cx.update(|cx| r.store.update(cx, |s, cx| s.restart_now(&key, cx)));
    cx.run_until_parked();
    assert_eq!(mark(cx), None);
    assert!(r.kinds().contains(&ActionKind::SessionRestart));
}

// The elapsed clock is the store's: `started_at_ms` comes from it.
#[gpui::test]
fn the_entry_starts_on_the_stores_clock(cx: &mut TestAppContext) {
    let r = open(cx);
    r.clock.set(5_000);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    assert_eq!(r.entry(cx, MAIN).unwrap().started_at_ms, 5_000);
    assert_eq!(cx.read(|cx| r.store.read(cx).clock().now_ms()), 5_000);
}

// Every read the shell makes is counted, so the zero-work tests can prove it made none.
#[gpui::test]
fn reads_are_counted(cx: &mut TestAppContext) {
    let r = open(cx);
    let before = cx.read(|cx| store(cx).read(cx).reads());
    cx.read(|cx| {
        let s = r.store.read(cx);
        let _ = (s.transfer(MAIN), s.prompted(MAIN), s.restart_mark(MAIN));
        let _ = s.version(CliKind::Claude);
    });
    assert_eq!(cx.read(|cx| store(cx).read(cx).reads()), before + 4);
    cx.update(|cx| store(cx).update(cx, |s, cx| s.dismiss_prompt(MAIN, cx)));
}

// A restart asked for while a transfer owns the pane waits for it, then acts once it ends.
#[gpui::test]
fn a_restart_mark_held_by_a_transfer_acts_when_the_transfer_ends(cx: &mut TestAppContext) {
    let r = open(cx);
    let key = transfer_key("my-game", "main");
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.mounted(&key, true, Status::Running, cx))
    });
    r.begin(cx, "main", CliKind::Antigravity, TransferMode::Switch);
    let restarts = |r: &Rig| {
        r.kinds()
            .iter()
            .filter(|k| **k == ActionKind::SessionRestart)
            .count()
    };
    futures::executor::block_on(
        r.mock
            .keitora()
            .agent_updates
            .agent_update_restart(CliKind::Claude),
    )
    .unwrap();
    cx.run_until_parked();
    assert!(
        cx.read(|cx| r.store.read(cx).restart_mark(&key)).is_some(),
        "held while the switch runs"
    );
    let before = restarts(&r);
    r.steps(cx, 2);
    assert!(r.entry(cx, MAIN).is_none(), "the switch ended");
    assert_eq!(cx.read(|cx| r.store.read(cx).restart_mark(&key)), None);
    // The switch's own restart, then the update's.
    assert_eq!(restarts(&r), before + 2);
}

// A restart goes to the session the event named, even when its worktree has a '/'.
#[gpui::test]
fn a_restart_uses_the_events_names(cx: &mut TestAppContext) {
    let r = open(cx);
    let key = transfer_key("proj", "feature/x");
    cx.update(|cx| {
        r.store.update(cx, |s, cx| {
            s.event(
                Event::AgentUpdateRestart(keitora_surfaces::agent_updates::AgentSessionsEvent {
                    cli: CliKind::Claude,
                    keys: vec![keitora_surfaces::agent_updates::UpdateSession {
                        project: "proj".into(),
                        worktree: "feature/x".into(),
                    }],
                }),
                cx,
            );
            s.restart_now(&key, cx);
        })
    });
    cx.run_until_parked();
    let log: Vec<Action> = r.mock.action_log().into_iter().map(|l| l.action).collect();
    assert!(log.contains(&Action::SessionRestart {
        project: "proj".into(),
        worktree: "feature/x".into(),
        fresh: false
    }));
}

// A second Cancel while one is in flight asks the backend nothing more.
#[gpui::test]
fn a_second_cancel_asks_the_backend_once(cx: &mut TestAppContext) {
    let r = open(cx);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.steps(cx, 2);
    for _ in 0..2 {
        cx.update(|cx| r.store.update(cx, |s, cx| s.cancel(MAIN, cx)));
        cx.run_until_parked();
    }
    let cancels = r
        .kinds()
        .iter()
        .filter(|k| **k == ActionKind::CancelTransfer)
        .count();
    assert_eq!(cancels, 1);
}

// ── Handoff injection waits for the restarted session to read idle ───────────

impl Rig {
    fn inject_effect(&self, cx: &mut TestAppContext) {
        cx.update(|cx| {
            self.store.update(cx, |s, cx| {
                s.run_effect(
                    TransferEffect::InjectHandoff {
                        project: "my-game".into(),
                        worktree: "main".into(),
                    },
                    cx,
                )
            })
        });
        cx.run_until_parked();
    }

    fn advance(&self, cx: &mut TestAppContext, ms: u64) {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    }

    fn session(&self, state: keitora_surfaces::SessionState) {
        self.mock.set_session("my-game", "main", state).unwrap();
    }

    fn injects(&self) -> usize {
        self.kinds()
            .iter()
            .filter(|k| **k == ActionKind::InjectHandoff)
            .count()
    }
}

// Even an already idle session is not read before the first delay.
#[gpui::test]
fn inject_waits_800ms_before_the_first_read(cx: &mut TestAppContext) {
    let r = open(cx);
    r.session(keitora_surfaces::SessionState::Idle);
    r.inject_effect(cx);
    r.advance(cx, 799);
    assert_eq!(r.injects(), 0);
    r.advance(cx, 1);
    assert_eq!(r.injects(), 1);
}

// A busy session is polled every 400 ms and injected into once, when it reads idle.
#[gpui::test]
fn inject_fires_once_the_session_reads_idle(cx: &mut TestAppContext) {
    let r = open(cx);
    r.session(keitora_surfaces::SessionState::Busy);
    r.inject_effect(cx);
    r.advance(cx, 800);
    r.advance(cx, 400);
    assert_eq!(r.injects(), 0);
    r.session(keitora_surfaces::SessionState::Idle);
    r.advance(cx, 399);
    assert_eq!(r.injects(), 0);
    r.advance(cx, 1);
    assert_eq!(r.injects(), 1);
    r.advance(cx, 5_000);
    assert_eq!(r.injects(), 1, "the loop ended");
}

// A session that never reads idle is given up on quietly after the cap.
#[gpui::test]
fn inject_gives_up_after_15s_without_injecting(cx: &mut TestAppContext) {
    let r = open(cx);
    r.session(keitora_surfaces::SessionState::Busy);
    r.inject_effect(cx);
    r.advance(cx, 15_200);
    r.session(keitora_surfaces::SessionState::Idle);
    r.advance(cx, 5_000);
    assert_eq!(r.injects(), 0);
}

// An inject the pane refused for now (`Unavailable`) is tried again on the next poll,
// once, until it is accepted.
#[gpui::test]
fn a_refused_inject_is_retried_until_it_is_accepted(cx: &mut TestAppContext) {
    let r = open(cx);
    r.session(keitora_surfaces::SessionState::Idle);
    r.mock.refuse_next(
        ActionKind::InjectHandoff,
        keitora_surfaces::BackendError::Unavailable("the agent in @main isn't running".into()),
    );
    r.inject_effect(cx);
    r.advance(cx, 800);
    assert_eq!(r.injects(), 1);
    r.advance(cx, 399);
    assert_eq!(r.injects(), 1);
    r.advance(cx, 1);
    assert_eq!(r.injects(), 2);
    r.advance(cx, 5_000);
    assert_eq!(r.injects(), 2, "accepted: the loop ended");
}

// A refusal that won't change (`Invalid`: the summary is over 8 KiB) or a failure ends the
// loop at once.
fn not_retried(cx: &mut TestAppContext, error: keitora_surfaces::BackendError) {
    let r = open(cx);
    r.session(keitora_surfaces::SessionState::Idle);
    r.mock.refuse_next(ActionKind::InjectHandoff, error);
    r.inject_effect(cx);
    r.advance(cx, 800);
    assert_eq!(r.injects(), 1);
    r.advance(cx, 5_000);
    assert_eq!(r.injects(), 1);
}

#[gpui::test]
fn an_inject_over_8_kib_is_not_retried(cx: &mut TestAppContext) {
    not_retried(
        cx,
        keitora_surfaces::BackendError::Invalid("the handoff summary is over 8 KiB".into()),
    );
}

#[gpui::test]
fn a_failed_inject_is_not_retried(cx: &mut TestAppContext) {
    not_retried(cx, keitora_surfaces::BackendError::Failed("broken".into()));
}

// A pane that keeps refusing is given up on at the cap.
#[gpui::test]
fn a_refused_inject_stops_at_the_cap(cx: &mut TestAppContext) {
    let r = open(cx);
    r.session(keitora_surfaces::SessionState::Idle);
    for _ in 0..100 {
        r.mock.refuse_next(
            ActionKind::InjectHandoff,
            keitora_surfaces::BackendError::Unavailable("not yet".into()),
        );
    }
    r.inject_effect(cx);
    r.advance(cx, 20_000);
    let tried = r.injects();
    assert!(tried > 1, "{tried}");
    r.advance(cx, 20_000);
    assert_eq!(r.injects(), tried, "stopped at the cap");
}

// Switching the active project first abandons the injection.
#[gpui::test]
fn inject_is_abandoned_when_the_active_project_changed(cx: &mut TestAppContext) {
    let r = open(cx);
    r.session(keitora_surfaces::SessionState::Busy);
    r.inject_effect(cx);
    r.advance(cx, 800);
    futures::executor::block_on(r.mock.keitora().projects.set_active_project("shared-tools"))
        .unwrap();
    r.session(keitora_surfaces::SessionState::Idle);
    r.advance(cx, 5_000);
    assert_eq!(r.injects(), 0);
}

// A switch whose restart fails leaves the failure for the pane: the target CLI, a transfer,
// fresh as the switch was; the next launch clears it.
#[gpui::test]
fn a_failed_transfer_restart_is_kept_for_the_pane(cx: &mut TestAppContext) {
    let r = open(cx);
    r.mock.refuse_next(
        ActionKind::SessionRestart,
        BackendError::Failed("agy did not start: x (tried: fresh)".into()),
    );
    r.begin(cx, "main", CliKind::Antigravity, TransferMode::Switch);
    r.steps(cx, 2);
    let failure = cx.read(|cx| r.store.read(cx).launch_failure(MAIN).cloned());
    assert_eq!(
        failure,
        Some(crate::focus::launch_failure::LaunchFailure {
            cli: CliKind::Antigravity,
            error: "agy did not start: x (tried: fresh)".into(),
            transfer: true,
            fresh: true,
        })
    );
    cx.update(|cx| r.store.update(cx, |s, cx| s.launch_started(MAIN, cx)));
    assert_eq!(
        cx.read(|cx| r.store.read(cx).launch_failure(MAIN).cloned()),
        None
    );
}

// ── Resume notices ───────────────────────────────────────────────────────────

fn notice(project: &str, worktree: &str, outcome: ResumeOutcome, fell_back: bool) -> Event {
    Event::ResumeNotice {
        project: project.into(),
        worktree: worktree.into(),
        outcome,
        fell_back,
    }
}

/// A worktree whose shell can't start its agent says so, and why.
#[gpui::test]
fn a_plain_shell_notice_is_a_toast(cx: &mut TestAppContext) {
    let r = open(cx);
    r.hear(
        cx,
        Event::PlainShellNotice {
            project: "my-game".into(),
            worktree: "main".into(),
            why: "the pane's shell dash can't start an agent".into(),
        },
    );
    assert_eq!(
        r.toast(cx),
        Some((
            ToastKind::Info,
            "@main opened a plain shell: the pane's shell dash can't start an agent".into()
        ))
    );
}

const RESUMED_LINE: &str = "\u{2014} resumed previous conversation \u{2014}";
const FELL_BACK_LINE: &str =
    "\u{2014} could not resume that session; started a new conversation \u{2014}";

impl Rig {
    fn hear(&self, cx: &mut TestAppContext, ev: Event) {
        cx.update(|cx| self.store.update(cx, |s, cx| s.hear(ev, cx)));
        cx.run_until_parked();
    }

    fn line(&self, cx: &mut TestAppContext, key: &str) -> Option<String> {
        cx.read(|cx| self.store.read(cx).resume_notice(key).map(str::to_string))
    }

    fn status(&self, cx: &mut TestAppContext, key: &str, status: Status) {
        cx.update(|cx| self.store.update(cx, |s, cx| s.status(key, status, cx)));
        cx.run_until_parked();
    }

    /// Counts the store's notifies from now on.
    fn notifies(&self, cx: &mut TestAppContext) -> Rc<Cell<u32>> {
        let n = Rc::new(Cell::new(0));
        let seen = n.clone();
        cx.update(|cx| {
            cx.observe(&self.store, move |_, _| seen.set(seen.get() + 1))
                .detach()
        });
        n
    }
}

// A notice sets its session's line, keyed by the daemon namespace the event carries; a
// plain fresh start says nothing and takes an earlier line down.
#[gpui::test]
fn a_notice_sets_the_line_and_a_plain_fresh_start_clears_it(cx: &mut TestAppContext) {
    let r = open(cx);
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Resumed, false));
    assert_eq!(r.line(cx, MAIN).as_deref(), Some(RESUMED_LINE));
    assert_eq!(r.line(cx, "my-game/alpha"), None, "only its own key");
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Fresh, false));
    assert_eq!(r.line(cx, MAIN), None);
}

// A later notice for the same key replaces the line.
#[gpui::test]
fn a_later_notice_replaces_the_line(cx: &mut TestAppContext) {
    let r = open(cx);
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Resumed, false));
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Fresh, true));
    assert_eq!(r.line(cx, MAIN).as_deref(), Some(FELL_BACK_LINE));
}

// The store notifies only when the line's text changed.
#[gpui::test]
fn the_store_notifies_only_when_the_line_changed(cx: &mut TestAppContext) {
    let r = open(cx);
    let n = r.notifies(cx);
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Resumed, false));
    assert_eq!(n.get(), 1, "a new line");
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Resumed, false));
    assert_eq!(n.get(), 1, "the same text again");
    r.hear(cx, notice("my-game", "alpha", ResumeOutcome::Fresh, false));
    assert_eq!(n.get(), 1, "nothing to take down");
    r.hear(
        cx,
        notice("my-game", "main", ResumeOutcome::Continued, false),
    );
    assert_eq!(n.get(), 2, "a new text");
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Fresh, false));
    assert_eq!(n.get(), 3, "taken down");
}

// The line goes when its time is up, and the store says so; a replacement starts the
// time over.
#[gpui::test]
fn the_line_expires_after_its_time(cx: &mut TestAppContext) {
    let r = open(cx);
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Resumed, false));
    cx.executor()
        .advance_clock(RESUME_NOTICE_FOR - Duration::from_secs(4));
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Fresh, true));
    let n = r.notifies(cx);
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    assert_eq!(
        r.line(cx, MAIN).as_deref(),
        Some(FELL_BACK_LINE),
        "the replacement started over"
    );
    cx.executor()
        .advance_clock(RESUME_NOTICE_FOR - Duration::from_secs(4));
    cx.run_until_parked();
    assert_eq!(r.line(cx, MAIN), None);
    assert_eq!(n.get(), 1, "the expiry notified");
}

// The line goes when the session it is about ends; an end the pane reports before it ran
// that session (the session the launch replaced) leaves it.
#[gpui::test]
fn the_line_goes_when_its_session_ends(cx: &mut TestAppContext) {
    let r = open(cx);
    cx.update(|cx| {
        r.store
            .update(cx, |s, cx| s.mounted(MAIN, true, Status::Running, cx))
    });
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Resumed, false));
    r.status(cx, MAIN, Status::Ended);
    assert_eq!(
        r.line(cx, MAIN).as_deref(),
        Some(RESUMED_LINE),
        "the old session's end"
    );
    r.status(cx, MAIN, Status::Attaching);
    r.status(cx, MAIN, Status::Running);
    assert_eq!(r.line(cx, MAIN).as_deref(), Some(RESUMED_LINE));
    let n = r.notifies(cx);
    r.status(cx, MAIN, Status::Terminated);
    assert_eq!(r.line(cx, MAIN), None);
    assert!(n.get() >= 1, "the end notified");
}

// A Codex transfer's restart that fell back to a fresh session ends on the fresh toast;
// a notice that did not fall back leaves the transfer alone.
#[gpui::test]
fn a_fallen_back_notice_reduces_a_codex_transfer(cx: &mut TestAppContext) {
    use crate::focus::transfer_phase::TransferResult;
    let r = open(cx);
    r.mock
        .delay(ActionKind::SessionRestart, Duration::from_secs(3_600));
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.steps(cx, CODEX_STEPS);
    let e = r.entry(cx, MAIN).unwrap();
    assert_eq!(
        (e.phase, e.result.clone()),
        (EntryPhase::Restarting, Some(TransferResult::Imported))
    );
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Resumed, false));
    assert_eq!(
        r.entry(cx, MAIN).unwrap().result,
        Some(TransferResult::Imported),
        "no fallback: untouched"
    );
    r.hear(cx, notice("my-game", "main", ResumeOutcome::Fresh, true));
    assert_eq!(
        r.entry(cx, MAIN).unwrap().result,
        Some(TransferResult::Fresh { reason_text: None })
    );
    assert_eq!(r.line(cx, MAIN).as_deref(), Some(FELL_BACK_LINE));
}

// ── Drive swaps ──────────────────────────────────────────────────────────────

fn swap_ask(id: i64, to: CliKind) -> DriveSwapAsk {
    DriveSwapAsk {
        request_id: id,
        project: "my-game".into(),
        worktree: "main".into(),
        driver: "alpha".into(),
        to,
    }
}

impl Rig {
    fn ask(&self, cx: &mut TestAppContext, ask: DriveSwapAsk) {
        self.mock.ask_drive_swap(ask);
        cx.run_until_parked();
    }
}

#[test]
fn a_swap_confirm_says_who_asked_and_what_it_costs() {
    let c = drive_swap_confirm(&swap_ask(1, CliKind::Codex));
    assert_eq!(c.title.as_ref(), "Transfer main to Codex?");
    assert!(
        c.body
            .starts_with("alpha asked to transfer main in my-game to Codex."),
        "{}",
        c.body
    );
    assert!(c.body.contains("can't be undone"), "{}", c.body);
    assert_eq!(c.confirm_label.as_ref(), "Transfer to Codex");
    let c = drive_swap_confirm(&swap_ask(1, CliKind::Claude));
    assert_eq!(c.confirm_label.as_ref(), "Transfer to Claude");
    assert!(c.body.contains("summary"), "{}", c.body);
}

// The store tells the backend it shows swaps, once it listens for them.
#[gpui::test]
fn the_store_says_it_confirms_swaps(cx: &mut TestAppContext) {
    let r = open(cx);
    assert!(r.kinds().contains(&ActionKind::DriveSwapsConfirmedHere));
}

#[gpui::test]
fn a_cancelled_swap_is_refused_and_starts_nothing(cx: &mut TestAppContext) {
    let r = open(cx);
    r.ask(cx, swap_ask(7, CliKind::Codex));
    assert!(r.shows(cx, crate::ids::CONFIRM_OK), "the confirm is up");
    r.click(cx, crate::ids::CONFIRM_CANCEL);
    assert_eq!(
        r.swap_reports(),
        [SwapReport::Refused(SWAP_CANCELLED.into())]
    );
    assert!(!r.mock.drive_swap_waiting("my-game", 7));
    assert!(r.entry(cx, MAIN).is_none());
}

#[gpui::test]
fn a_confirmed_swap_runs_the_transfer_and_reports_how_it_ended(cx: &mut TestAppContext) {
    let r = open(cx);
    r.ask(cx, swap_ask(7, CliKind::Codex));
    r.click(cx, crate::ids::CONFIRM_OK);
    assert_eq!(r.swap_reports(), [SwapReport::Accepted]);
    assert_eq!(
        r.entry(cx, MAIN).map(|e| e.phase),
        Some(EntryPhase::Importing)
    );
    r.steps(cx, CODEX_STEPS);
    assert!(r.entry(cx, MAIN).is_none());
    assert_eq!(
        r.swap_reports(),
        [
            SwapReport::Accepted,
            SwapReport::Applied("Transferred main to Codex.".into())
        ]
    );
    assert!(!r.mock.drive_swap_waiting("my-game", 7));
}

#[gpui::test]
fn a_swap_whose_transfer_fails_is_refused_with_why(cx: &mut TestAppContext) {
    let r = open(cx);
    r.mock
        .refuse_next(ActionKind::Transfer, BackendError::Failed("broken".into()));
    r.ask(cx, swap_ask(7, CliKind::Codex));
    r.click(cx, crate::ids::CONFIRM_OK);
    r.steps(cx, 2);
    let reports = r.swap_reports();
    assert_eq!(reports.len(), 2, "{reports:?}");
    assert!(
        matches!(&reports[1], SwapReport::Refused(m) if m.contains("broken")),
        "{reports:?}"
    );
}

// A confirm the backend no longer waits for starts nothing and says it expired.
#[gpui::test]
fn a_swap_confirmed_too_late_starts_nothing(cx: &mut TestAppContext) {
    let r = open(cx);
    r.ask(cx, swap_ask(7, CliKind::Codex));
    r.mock.refuse_next(
        ActionKind::DriveSwapReport,
        BackendError::Unavailable(keitora_surfaces::SWAP_NOT_WAITING.into()),
    );
    r.click(cx, crate::ids::CONFIRM_OK);
    assert!(r.entry(cx, MAIN).is_none(), "no transfer");
    assert_eq!(r.toast(cx), Some((ToastKind::Info, SWAP_EXPIRED.into())));
}

// A swap for a worktree already transferring is refused without asking; the human's own
// transfer reports nothing to the backend.
#[gpui::test]
fn a_swap_for_a_transferring_worktree_is_refused_and_own_transfers_report_nothing(
    cx: &mut TestAppContext,
) {
    let r = open(cx);
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.ask(cx, swap_ask(7, CliKind::Codex));
    assert!(!r.shows(cx, crate::ids::CONFIRM_OK), "no confirm");
    assert_eq!(
        r.swap_reports(),
        [SwapReport::Refused(
            "a transfer or switch is in progress for @main".into()
        )]
    );
    r.steps(cx, CODEX_STEPS);
    assert!(r.entry(cx, MAIN).is_none());
    assert_eq!(
        r.swap_reports().len(),
        1,
        "the own transfer reported nothing"
    );
}

/// No swap text the app shows names a mode: never the preview, a sandbox or a sign-off.
#[test]
fn user_facing_texts_name_no_mode() {
    for t in [super::SWAP_CANCELLED, super::SWAP_NO_WINDOW] {
        let lower = t.to_ascii_lowercase();
        for word in ["preview", "sandbox", "sign-off", "signoff", "sign off"] {
            assert!(!lower.contains(word), "{t:?} names {word}");
        }
    }
}
