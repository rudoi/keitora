//! The pane overlays in the shell: the zero-work proofs (hidden overlays add nothing per pump
//! batch or per frame; a shown one is never re-rendered by output), the drive banner, the
//! update hint, the transfer overlay and where the keyboard goes.

use std::cell::Cell;

use super::*;
use crate::focus::pane_overlays::PaneOverlays;
use keitora_surfaces::transfer::TransferMode;
use keitora_surfaces::CliKind;

const ALPHA: &str = "my-game/alpha";

/// Counts every batch that changed a pane's model.
#[derive(Default)]
struct Applied(Cell<u32>);

impl PaneObserver for Applied {
    fn model_applied(&self, _: &keitora_terminal::model::TermModel, _: Instant, _: u64) {
        self.0.set(self.0.get() + 1);
    }
}

impl Rig {
    fn overlays(&self, cx: &mut TestAppContext) -> Option<Entity<PaneOverlays>> {
        cx.read(|cx| self.shell.read(cx).pane_overlays().cloned())
    }

    fn store_reads(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| crate::pane_overlay_store::store(cx).read(cx).reads())
    }

    fn shell_renders(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| self.shell.read(cx).renders())
    }

    fn status_events(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| self.shell.read(cx).status_events())
    }

    /// One batch: output into `lane`, read by the pane, then a frame.
    fn batch(&self, cx: &mut TestAppContext, lane: &str, n: usize) {
        self.term.push_output(lane, &[&format!("line {n}")]);
        self.catch_up(cx);
        self.frame(cx);
    }

    /// The rail's activity poll (the rig runs none): read the mock's activity rows now.
    fn poll_activity(&self, cx: &mut TestAppContext) {
        cx.update(|cx| self.rail.update(cx, |v, cx| v.poll_activity_now(cx)));
        self.settle(cx);
    }

    /// Close the attention toast, if one shows: it sits over the top right of the stage.
    fn close_attention(&self, cx: &mut TestAppContext) {
        if self.attention_toast(cx).is_some() {
            self.click(cx, ids::TOAST_ATTENTION_CLOSE);
            self.settle(cx);
        }
    }

    fn select(&self, cx: &mut TestAppContext, worktree: &str) {
        self.click(cx, ids::lane("my-game", worktree));
        self.settle(cx);
    }
}

// ── The zero-work proof ──────────────────────────────────────────────────────

// With nothing to show, nothing exists: 50 batches (each read and drawn) leave no overlay
// view, no store read and no status event, while the pane and the shell really did render
// once per batch, so the per-frame path ran.
#[gpui::test]
fn hidden_overlays_add_nothing_per_batch(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    assert!(r.overlays(cx).is_none());
    let applied = Rc::new(Applied::default());
    let hooked: Rc<dyn PaneObserver> = applied.clone();
    let main = r.pane(cx, MAIN);
    cx.update(|cx| main.update(cx, |p, _| p.observe(hooked.clone())));
    r.frame(cx);
    let reads = r.store_reads(cx);
    let shell = r.shell_renders(cx);
    let pane = r.read_pane(cx, |p| p.renders());
    let events = r.status_events(cx);
    for n in 0..50 {
        r.batch(cx, MAIN, n);
    }
    assert!(r.overlays(cx).is_none());
    assert_eq!(r.store_reads(cx), reads, "a batch read the overlay store");
    assert_eq!(r.status_events(cx), events, "a batch emitted a status");
    assert!(applied.0.get() >= 50, "batches: {}", applied.0.get());
    assert!(r.read_pane(cx, |p| p.renders()) >= pane + 50);
    assert!(
        r.shell_renders(cx) >= shell + 50,
        "the shell's render ran per frame"
    );
    cx.update(|cx| main.update(cx, |p, _| p.unobserve(&hooked)));
}

// Frames without output touch nothing either.
#[gpui::test]
fn frames_without_output_touch_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.frame(cx);
    let reads = r.store_reads(cx);
    for _ in 0..10 {
        r.frame(cx);
    }
    assert!(r.overlays(cx).is_none());
    assert_eq!(r.store_reads(cx), reads);
    r.select(cx, "alpha");
    let o = r.overlays(cx).expect("alpha is driven");
    r.frame(cx);
    let (reads, renders) = (r.store_reads(cx), cx.read(|cx| o.read(cx).renders()));
    for _ in 0..10 {
        r.frame(cx);
    }
    assert_eq!(r.store_reads(cx), reads);
    assert_eq!(cx.read(|cx| o.read(cx).renders()), renders);
}

// A shown overlay is cached: output re-renders the pane and the shell, never the overlay,
// and never reads the store.
#[gpui::test]
fn a_shown_overlay_never_re_renders_per_batch(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.select(cx, "alpha");
    let o = r.overlays(cx).expect("the drive banner shows");
    r.frame(cx);
    let reads = r.store_reads(cx);
    let renders = cx.read(|cx| o.read(cx).renders());
    let shell = r.shell_renders(cx);
    let pane = r.read_pane(cx, |p| p.renders());
    for n in 0..50 {
        r.batch(cx, ALPHA, n);
    }
    assert_eq!(cx.read(|cx| o.read(cx).renders()), renders);
    assert_eq!(r.store_reads(cx), reads);
    assert!(r.read_pane(cx, |p| p.renders()) >= pane + 50);
    assert!(r.shell_renders(cx) >= shell + 50);
}

// Hidden overlays leave the eager kicker exactly as it was: one kick per changed batch.
#[cfg(windows)]
#[gpui::test]
fn the_eager_kicker_is_unchanged_with_overlays_hidden(cx: &mut TestAppContext) {
    use crate::present::EagerPresent;
    let r = open(cx, "normal");
    let main = r.pane(cx, MAIN);
    let eager = EagerPresent::detached();
    let applied = Rc::new(Applied::default());
    let hooked: Rc<dyn PaneObserver> = applied.clone();
    cx.update(|cx| {
        main.update(cx, |p, _| {
            p.set_eager(Some(eager.clone()));
            p.observe(hooked.clone());
        })
    });
    for n in 0..20 {
        r.batch(cx, MAIN, n);
    }
    assert!(r.overlays(cx).is_none());
    assert_eq!(eager.outputs(), applied.0.get());
    cx.update(|cx| main.update(cx, |p, _| p.unobserve(&hooked)));
}

// A status event goes out only when the status changes, never per batch.
#[gpui::test]
fn status_events_fire_only_on_a_change(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let events = r.status_events(cx);
    for n in 0..20 {
        r.batch(cx, MAIN, n);
    }
    assert_eq!(r.status_events(cx), events);
    r.term.exit(MAIN);
    r.catch_up(cx);
    r.frame(cx);
    assert_eq!(r.status_events(cx), events + 1);
    assert_eq!(r.status(cx), Some(Status::Ended));
}

// ── The drive banner ─────────────────────────────────────────────────────────

// alpha is driven by bravo, deciding two prompts: both rows and the waiting colours.
#[gpui::test]
fn the_drive_banner_shows_over_a_driven_pane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(!r.exists(cx, ids::pane_drive_banner(MAIN)));
    r.select(cx, "alpha");
    assert!(r.exists(cx, ids::pane_drive_banner(ALPHA)));
    let texts = r.texts(cx);
    assert!(texts
        .contains(&"Driven by bravo — what you type here mixes with bravo's prompts.".to_string()));
    assert!(texts.contains(&"bravo is deciding: Bash cargo build -p my-game (+1 more)".to_string()));
    assert!(r.exists(cx, ids::pane_drive_button(ALPHA, "take-over")));
    assert!(r.exists(cx, ids::pane_drive_button(ALPHA, "release")));
    assert!(!r.exists(cx, ids::pane_drive_button(ALPHA, "resume")));
    // Back to main: the banner goes with its view.
    r.select(cx, "main");
    assert!(r.overlays(cx).is_none());
}

// Take over runs the lane menu's action and toasts its result; the drive stays bound, so
// the banner stays, with no prompt left to decide.
#[gpui::test]
fn take_over_hands_the_pending_prompts_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.select(cx, "alpha");
    r.click(cx, ids::pane_drive_button(ALPHA, "take-over"));
    r.settle(cx);
    r.poll_activity(cx);
    assert!(r.actions().iter().any(|a| matches!(
        a,
        Action::Drive {
            action: keitora_surfaces::drive::DriveAction::TakeOver,
            ..
        }
    )));
    assert_eq!(
        r.notice(cx).map(|t| t.body),
        Some("Took over 2 prompts in alpha.".to_string())
    );
    let texts = r.texts(cx);
    assert!(
        texts.iter().any(|t| t.starts_with("Driven by bravo")),
        "still driven: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("is deciding")),
        "{texts:?}"
    );
}

// Paused: Resume shows and resumes the driver.
#[gpui::test]
fn resume_shows_only_while_paused(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    futures::executor::block_on(r.mock.keitora().sessions.drive(
        "my-game",
        "alpha",
        keitora_surfaces::drive::DriveAction::Pause { paused: true },
    ))
    .unwrap();
    r.poll_activity(cx);
    r.select(cx, "alpha");
    assert!(r.texts(cx).contains(
        &"Driven by bravo (paused) — prompts come to you, and bravo can't send until resumed."
            .to_string()
    ));
    r.click(cx, ids::pane_drive_button(ALPHA, "resume"));
    r.settle(cx);
    r.poll_activity(cx);
    assert!(!r.exists(cx, ids::pane_drive_button(ALPHA, "resume")));
}

// The banner hides while the pane isn't running (a recorded departure).
#[gpui::test]
fn the_drive_banner_hides_while_the_pane_is_down(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.select(cx, "alpha");
    assert!(r.overlays(cx).is_some());
    r.term.exit(ALPHA);
    r.catch_up(cx);
    r.settle(cx);
    assert!(r.overlays(cx).is_none());
}

// ── The agent update hint ────────────────────────────────────────────────────

const BRAVO: &str = "my-game/bravo";

// A launch on its CLI's update screen: the hint shows over the running pane, `update
// claude` asks for the updater, and `×` dismisses it.
#[gpui::test]
fn the_prompt_hint_shows_and_its_buttons_work(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock
        .agent_update_prompt("my-game", "main", CliKind::Claude);
    r.settle(cx);
    assert!(r.exists(cx, ids::pane_update_hint(MAIN)));
    assert!(r.texts(cx).contains(
        &"Claude is asking to update — answer in the terminal, or use keitora's updater"
            .to_string()
    ));
    r.click(cx, ids::pane_hint_button(MAIN, "update"));
    r.settle(cx);
    // The update dialog for that CLI opens, as the banner's Update opens it: on Windows
    // asking to stop its live sessions first, elsewhere straight to the run (which the
    // mock, with no update command, refuses).
    let leave = if cfg!(windows) {
        ids::AGENT_UPDATE_CANCEL
    } else {
        ids::AGENT_UPDATE_CLOSE
    };
    assert!(r.exists(cx, leave), "{:?}", r.texts(cx));
    assert!(r
        .texts(cx)
        .contains(&crate::dialog::agent_update::title(CliKind::Claude)));
    r.click(cx, leave);
    r.settle(cx);
    r.click(cx, ids::pane_hint_button(MAIN, "dismiss"));
    r.settle(cx);
    assert!(!r.exists(cx, ids::pane_update_hint(MAIN)));
    assert!(r.overlays(cx).is_none(), "nothing else shows over main");
}

// The prompt goes with its session: the pane ending drops it.
#[gpui::test]
fn the_prompt_hint_goes_when_the_session_ends(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock
        .agent_update_prompt("my-game", "main", CliKind::Claude);
    r.settle(cx);
    assert!(r.exists(cx, ids::pane_update_hint(MAIN)));
    r.term.exit(MAIN);
    r.catch_up(cx);
    r.settle(cx);
    assert!(!r.exists(cx, ids::pane_update_hint(MAIN)));
    assert_eq!(
        cx.read(|cx| crate::pane_overlay_store::store(cx).read(cx).prompted(MAIN)),
        None
    );
}

// A restart asked for before the pane opened is a notice once it runs; `restart`
// restarts the session and the notice goes.
#[gpui::test]
fn a_restart_marked_before_mount_shows_the_notice(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    futures::executor::block_on(
        r.mock
            .keitora()
            .agent_updates
            .agent_update_restart(CliKind::Claude),
    )
    .unwrap();
    r.settle(cx);
    r.select(cx, "bravo");
    assert!(
        r.exists(cx, ids::pane_update_hint(BRAVO)),
        "{:?}",
        r.texts(cx)
    );
    assert!(r
        .texts(cx)
        .iter()
        .any(|t| t.starts_with("restart to use Claude")));
    let before = r
        .actions()
        .iter()
        .filter(|a| matches!(a, Action::SessionRestart { .. }))
        .count();
    r.close_attention(cx);
    r.click(cx, ids::pane_hint_button(BRAVO, "restart"));
    r.settle(cx);
    assert!(!r.exists(cx, ids::pane_update_hint(BRAVO)));
    let after = r
        .actions()
        .iter()
        .filter(|a| matches!(a, Action::SessionRestart { .. }))
        .count();
    assert_eq!(after, before + 1);
}

// The notice's `×` forgets the mark without restarting.
#[gpui::test]
fn the_notices_dismiss_forgets_the_mark(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    futures::executor::block_on(
        r.mock
            .keitora()
            .agent_updates
            .agent_update_restart(CliKind::Claude),
    )
    .unwrap();
    r.settle(cx);
    r.select(cx, "bravo");
    r.close_attention(cx);
    r.click(cx, ids::pane_hint_button(BRAVO, "dismiss"));
    r.settle(cx);
    assert!(!r.exists(cx, ids::pane_update_hint(BRAVO)));
    assert_eq!(
        cx.read(|cx| crate::pane_overlay_store::store(cx)
            .read(cx)
            .restart_mark(BRAVO)),
        None
    );
}

// A restart asked for while the pane runs restarts it at once: no notice.
#[gpui::test]
fn a_restart_on_the_shown_running_pane_needs_no_notice(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    futures::executor::block_on(
        r.mock
            .keitora()
            .agent_updates
            .agent_update_restart(CliKind::Claude),
    )
    .unwrap();
    r.settle(cx);
    assert!(!r.exists(cx, ids::pane_update_hint(MAIN)));
    assert!(r.actions().contains(&Action::SessionRestart {
        project: "my-game".into(),
        worktree: "main".into(),
        fresh: false
    }));
}

// A hidden pane's status belongs to its own session, never the shown one's.
#[gpui::test]
fn a_hidden_panes_status_leaves_the_shown_lanes_marks_alone(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.select(cx, "alpha");
    r.select(cx, "main");
    r.mock
        .agent_update_prompt("my-game", "main", CliKind::Claude);
    r.settle(cx);
    r.term.exit(ALPHA);
    r.catch_up(cx);
    r.settle(cx);
    assert!(r.exists(cx, ids::pane_update_hint(MAIN)));
}

// The banner and the hint stack over a driven pane.
#[gpui::test]
fn the_banner_and_the_hint_stack(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.select(cx, "alpha");
    r.mock
        .agent_update_prompt("my-game", "alpha", CliKind::Codex);
    r.settle(cx);
    assert!(r.exists(cx, ids::pane_drive_banner(ALPHA)));
    assert!(r.exists(cx, ids::pane_update_hint(ALPHA)));
}

// ── The transfer overlay ─────────────────────────────────────────────────────

impl Rig {
    fn begin(&self, cx: &mut TestAppContext, worktree: &str, to: CliKind, mode: TransferMode) {
        cx.update(|cx| {
            crate::pane_overlay_store::store(cx)
                .update(cx, |s, cx| s.begin("my-game", worktree, to, mode, None, cx))
        });
        self.settle(cx);
    }

    fn steps(&self, cx: &mut TestAppContext, n: u32) {
        for _ in 0..n {
            self.timer.advance(keitora_demo::SCRIPT_STEP);
            cx.run_until_parked();
        }
        self.settle(cx);
    }

    fn cancel_focused(&self, cx: &mut TestAppContext, lane: &str) -> bool {
        let o = self.overlays(cx).expect("the overlay shows");
        assert_eq!(cx.read(|cx| o.read(cx).lane().to_string()), lane);
        self.win(cx, |w, cx| o.read(cx).cancel_focused(w))
    }

    fn pane_has_keys(&self, cx: &mut TestAppContext, lane: &str) -> bool {
        let pane = self.pane(cx, lane);
        self.win(cx, |w, cx| pane.read(cx).focus_handle().is_focused(w))
    }
}

/// Steps the mock's Claude to Codex import takes.
const CODEX_STEPS: u32 = 16;

// A transfer covers the pane, says what it does, and takes the keyboard to its Cancel:
// the terminal gets nothing typed.
#[gpui::test]
fn a_transfer_covers_the_pane_and_takes_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.pane_has_keys(cx, MAIN));
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    assert!(r.exists(cx, ids::pane_transfer(MAIN)));
    let texts = r.texts(cx);
    for t in [
        "Transferring to Codex…",
        "Preparing transfer…",
        "Elapsed 0:00",
        "Input is paused while the conversation is imported.",
        "Cancel",
    ] {
        assert!(texts.contains(&t.to_string()), "{t}: {texts:?}");
    }
    assert!(r.cancel_focused(cx, MAIN));
    assert!(!r.pane_has_keys(cx, MAIN));
    let typed = r.term.inputs(MAIN);
    r.press(cx, "a");
    r.press(cx, "b");
    r.catch_up(cx);
    assert_eq!(r.term.inputs(MAIN), typed, "keys reached the terminal");
}

// Progress reaches the overlay; Cancel by click ends on the cancelled toast and gives the
// keyboard back to the pane.
#[gpui::test]
fn cancel_by_click_ends_the_transfer_and_returns_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.steps(cx, 7);
    assert!(r
        .texts(cx)
        .contains(&"Importing the conversation…".to_string()));
    assert!(r.texts(cx).contains(&"Imported 12 of 40 turns".to_string()));
    r.click(cx, ids::pane_transfer_cancel(MAIN));
    r.settle(cx);
    assert!(r.texts(cx).contains(&"Cancelling…".to_string()));
    r.steps(cx, 1);
    assert!(r.overlays(cx).is_none());
    assert_eq!(
        r.notice(cx).map(|t| t.body),
        Some("Transfer cancelled.".to_string())
    );
    assert!(r.pane_has_keys(cx, MAIN));
}

// Enter on the focused Cancel cancels too (GPUI's keyboard click).
#[gpui::test]
fn enter_on_cancel_cancels(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.steps(cx, 3);
    assert!(r.cancel_focused(cx, MAIN));
    r.press(cx, "enter");
    r.settle(cx);
    assert!(r
        .actions()
        .iter()
        .any(|a| matches!(a, Action::CancelTransfer { .. })));
}

// A transfer that succeeds restarts, toasts, and gives the keyboard back.
#[gpui::test]
fn a_successful_transfer_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    r.steps(cx, CODEX_STEPS);
    assert!(r.overlays(cx).is_none());
    assert_eq!(
        r.notice(cx).map(|t| t.body),
        Some("Transferred main to Codex.".to_string())
    );
    assert!(r.pane_has_keys(cx, MAIN));
}

// The transfer hides the drive banner; when it ends the banner is back and the keyboard
// returns to the pane, though the overlay view stayed.
#[gpui::test]
fn a_transfer_hides_the_banner_and_returns_the_keyboard_when_the_view_stays(
    cx: &mut TestAppContext,
) {
    let r = open(cx, "normal");
    r.select(cx, "alpha");
    r.begin(cx, "alpha", CliKind::Claude, TransferMode::Transfer);
    assert!(r.exists(cx, ids::pane_transfer(ALPHA)));
    assert!(!r.exists(cx, ids::pane_drive_banner(ALPHA)));
    assert!(!r.pane_has_keys(cx, ALPHA));
    r.steps(cx, 8);
    assert!(!r.exists(cx, ids::pane_transfer(ALPHA)));
    assert!(r.exists(cx, ids::pane_drive_banner(ALPHA)));
    assert!(r.pane_has_keys(cx, ALPHA));
}

// A switch shows its own line until the backend answers.
#[gpui::test]
fn a_switch_shows_switching_then_starting(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.delay(
        keitora_demo::ActionKind::SessionRestart,
        Duration::from_secs(3_600),
    );
    r.begin(cx, "main", CliKind::Antigravity, TransferMode::Switch);
    assert!(r
        .texts(cx)
        .contains(&"Switching to Antigravity…".to_string()));
    r.steps(cx, 2);
    assert!(r.texts(cx).contains(&"Starting Antigravity…".to_string()));
}

// The diff view keeps the keyboard while it covers the stage; closing it hands the
// keyboard to the transfer overlay.
#[gpui::test]
fn the_diff_view_keeps_the_keyboard_over_a_transfer(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::lane_diff("my-game", "main"));
    r.settle(cx);
    assert!(cx.read(|cx| r.shell.read(cx).diff().is_some()));
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    assert!(!r.cancel_focused(cx, MAIN));
    r.press(cx, "escape");
    r.settle(cx);
    assert!(cx.read(|cx| r.shell.read(cx).diff().is_none()));
    assert!(r.cancel_focused(cx, MAIN));
}

// No focus trap: the lane chords still work over the overlay.
#[gpui::test]
fn the_lane_chords_still_work_over_the_overlay(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    assert!(r.cancel_focused(cx, MAIN));
    r.press(cx, &chord("2"));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
    assert!(r.pane_has_keys(cx, ALPHA));
}

// A transfer on a hidden lane shows (and takes the keyboard) once that lane is shown.
#[gpui::test]
fn a_hidden_lanes_transfer_shows_when_it_is_selected(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.begin(cx, "bravo", CliKind::Codex, TransferMode::Transfer);
    assert!(r.overlays(cx).is_none());
    assert!(r.pane_has_keys(cx, MAIN));
    r.select(cx, "bravo");
    assert!(r.exists(cx, ids::pane_transfer(BRAVO)));
    assert!(r.cancel_focused(cx, BRAVO));
}

// Over a pane that isn't running, the backdrop goes opaque.
#[gpui::test]
fn the_backdrop_is_opaque_over_a_pane_that_is_down(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    let o = r.overlays(cx).unwrap();
    assert!(!cx.read(|cx| o.read(cx).spec().pane_down));
    r.term.exit(MAIN);
    r.catch_up(cx);
    r.settle(cx);
    let o = r.overlays(cx).unwrap();
    assert!(cx.read(|cx| o.read(cx).spec().pane_down));
}

// The elapsed line follows the store's clock, ticking once a second while importing.
#[gpui::test]
fn the_elapsed_line_ticks_with_the_clock(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.set_transfer_script(keitora_demo::TransferScript {
        steps: vec![],
        end: None,
        end_wait: 1,
    });
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    assert!(r.texts(cx).contains(&"Elapsed 0:00".to_string()));
    r.clock.advance(65_000);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    r.frame(cx);
    assert!(
        r.texts(cx).contains(&"Elapsed 1:05".to_string()),
        "{:?}",
        r.texts(cx)
    );
}

// ── The grid ─────────────────────────────────────────────────────────────────

impl Rig {
    fn grid(&self, cx: &mut TestAppContext) {
        let shell = self.shell.clone();
        self.act(cx, |w, cx| {
            shell.update(cx, |s, cx| s.set_view(crate::focus::View::Grid, w, cx))
        });
        self.settle(cx);
    }

    fn overlays_on(&self, cx: &mut TestAppContext, lane: &str) -> bool {
        cx.read(|cx| self.shell.read(cx).pane_overlays_on(lane).is_some())
    }
}

// In the grid every shown pane draws its own overlays, as each React pane does: the
// driven lane's banner shows though another lane is selected.
#[gpui::test]
fn every_grid_pane_draws_its_own_overlays(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.grid(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    assert!(r.overlays_on(cx, ALPHA));
    assert!(!r.overlays_on(cx, MAIN));
    assert!(r.exists(cx, ids::pane_drive_banner(ALPHA)));
    // Its buttons act on its own lane.
    r.poll_activity(cx);
    r.click(cx, ids::pane_drive_button(ALPHA, "release"));
    r.settle(cx);
    assert!(r.actions().contains(&Action::Drive {
        project: "my-game".into(),
        driven: "alpha".into(),
        action: keitora_surfaces::drive::DriveAction::Release
    }));
}

// A transfer on an unselected grid pane covers that pane only, and the keyboard stays
// where it was (the selected pane).
#[gpui::test]
fn a_transfer_on_an_unselected_grid_pane_covers_it_alone(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.grid(cx);
    r.begin(cx, "bravo", CliKind::Codex, TransferMode::Transfer);
    assert!(r.exists(cx, ids::pane_transfer(BRAVO)));
    assert!(!r.exists(cx, ids::pane_transfer(MAIN)));
    assert!(r.pane_has_keys(cx, MAIN));
}

// The keyboard on an unselected grid cell's transfer Cancel is in the stage: Shift+F6 goes
// to the rail in one press (from outside every region it would go to the stage), and F6 on
// to the top bar.
#[gpui::test]
fn the_stage_counts_the_keyboard_on_an_unselected_cells_cancel(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.grid(cx);
    r.begin(cx, "bravo", CliKind::Codex, TransferMode::Transfer);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    let cancel = cx.read(|cx| {
        let o = overlay_of(&r, cx, BRAVO);
        o.read(cx).transfer_focus().unwrap().clone()
    });
    let on_cancel = |cx: &mut TestAppContext| {
        r.act(cx, |w, cx| w.focus(&cancel, cx));
        assert!(r.win(cx, |w, _| cancel.is_focused(w)), "on the Cancel");
    };
    on_cancel(cx);
    r.press(cx, "shift-f6");
    let rail = cx.read(|cx| r.rail.read(cx).root_focus().clone());
    assert!(
        r.win(cx, |w, cx| rail.contains_focused(w, cx)),
        "Shift+F6 from the Cancel: the rail"
    );
    on_cancel(cx);
    r.press(cx, "f6");
    let grid = cx.read(|cx| r.shell.read(cx).view_stop(crate::focus::View::Grid).clone());
    assert!(
        r.win(cx, |w, _| grid.is_focused(w)),
        "F6 from the Cancel: the top bar's Grid"
    );
}

fn overlay_of(r: &Rig, cx: &gpui_kit::App, lane: &str) -> Entity<PaneOverlays> {
    r.shell.read(cx).pane_overlays_on(lane).unwrap().clone()
}

// Back in Focus only the selected pane draws overlays again.
#[gpui::test]
fn focus_draws_only_the_selected_panes_overlays(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.grid(cx);
    assert!(r.overlays_on(cx, ALPHA));
    let shell = r.shell.clone();
    r.act(cx, |w, cx| {
        shell.update(cx, |s, cx| s.set_view(crate::focus::View::Focus, w, cx))
    });
    r.settle(cx);
    assert!(!r.overlays_on(cx, ALPHA));
    assert!(r.overlays(cx).is_none());
}

// ── Accessibility ─────────────────────────────────────────────────────────────

/// The transfer overlay is a status named by what it does, its spinner a named progress
/// indicator, and its Cancel a named button that has the keyboard (it draws a visible ring
/// while it does: `focus_visible`).
#[gpui::test]
fn the_transfer_overlay_is_named_and_its_cancel_has_the_keyboard(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx, "normal");
    r.begin(cx, "main", CliKind::Codex, TransferMode::Transfer);
    let (overlay, spinner, cancel) = r.win(cx, |w, cx| {
        w.render_frame(cx);
        (
            w.find(ids::pane_transfer(MAIN)),
            w.find(ids::pane_transfer_spinner(MAIN)),
            w.find(ids::pane_transfer_cancel(MAIN)),
        )
    });
    assert_eq!(overlay.role(), Some(Role::Status));
    assert_eq!(overlay.label(), Some("Transferring to Codex…"));
    assert_eq!(spinner.role(), Some(Role::ProgressIndicator));
    assert_eq!(
        (cancel.role(), cancel.label()),
        (Some(Role::Button), Some("Cancel"))
    );
    assert_eq!(cancel.disabled(), None, "enabled");
    assert!(r.cancel_focused(cx, MAIN));
}

/// The drive banner is a named status (a polite live region in the tree), its buttons named.
#[gpui::test]
fn the_drive_banner_is_a_named_status(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx, "normal");
    r.select(cx, "alpha");
    let banner = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find(ids::pane_drive_banner(ALPHA))
    });
    assert_eq!(banner.role(), Some(Role::Status));
    assert_eq!(
        banner.label(),
        Some("Driven by bravo — what you type here mixes with bravo's prompts.")
    );
}

// The banner's Restart after an update restarts the shown running session: the backend's
// restart event marks it and the store restarts it, with no notice.
#[gpui::test]
fn restart_after_an_update_restarts_the_running_session(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.finish_agent_run(
        CliKind::Claude,
        keitora_surfaces::agent_updates::RunOutcome::Updated {
            from: Some("2.0.9".into()),
            to: "2.1.0".into(),
        },
    );
    r.settle(cx);
    r.close_attention(cx);
    r.mock.clear_log();
    r.click(cx, ids::AGENT_OUTCOME_RESTART);
    r.settle(cx);
    let actions = r.actions();
    assert!(
        actions.contains(&Action::AgentUpdateRestart {
            cli: CliKind::Claude
        }),
        "{actions:?}"
    );
    assert!(
        actions.contains(&Action::SessionRestart {
            project: "my-game".into(),
            worktree: "main".into(),
            fresh: false
        }),
        "{actions:?}"
    );
    assert!(
        !r.exists(cx, ids::pane_update_hint(MAIN)),
        "no notice on the shown one"
    );
}
