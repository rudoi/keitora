//! The app shell in the focus shell: attention routed to OS notifications and their
//! clicks, the taskbar badge's count, and the close guard.

use crate::rail::attention::{notification_tag, parse_notification_tag};
use gpui::{SystemNotificationResponse, TestAppContext};
use keitora_surfaces::AttentionKind::Waiting;

use super::*;
use crate::shell::identity::{APP_ID, APP_NAME};
use crate::shell::notify;

impl Rig {
    /// Turn OS notifications on as the app does (the test platform drops them without an
    /// app identity).
    fn enable_os(&self, cx: &mut TestAppContext) {
        let (handle, model) = (self.handle, self.model.clone());
        cx.update(|cx| {
            cx.set_app_identity(APP_ID, APP_NAME);
            notify::handle_clicks(handle, model, cx);
        });
        cx.update(|cx| {
            self.shell
                .update(cx, |s, cx| s.set_os_notifications(true, cx))
        });
    }

    /// The (worktree, title, body) of every OS notification shown so far.
    fn os_shown(&self, cx: &mut TestAppContext) -> Vec<(String, String, String)> {
        cx.shown_system_notifications()
            .into_iter()
            .map(|n| {
                let (_, wt) = parse_notification_tag(&n.tag).expect("an attention tag");
                (wt, n.title.to_string(), n.body.to_string())
            })
            .collect()
    }

    fn active_key(&self, cx: &mut TestAppContext) -> String {
        cx.read(|cx| {
            self.shell
                .read(cx)
                .target()
                .project
                .clone()
                .expect("an active project")
        })
    }
}

#[gpui::test]
fn attention_posts_an_os_notification_instead_of_a_toast(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.enable_os(cx);
    r.set_attention(cx, "bravo", Some(Waiting));
    assert_eq!(r.attention_toast(cx), None);
    let shown = r.os_shown(cx);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "bravo");
    assert_eq!(shown[0].1, "Keitora — bravo");
    assert!(!shown[0].2.is_empty());
    let tag = &cx.shown_system_notifications()[0].tag;
    assert_eq!(
        parse_notification_tag(tag).map(|(k, _)| k),
        Some(r.active_key(cx))
    );
}

#[gpui::test]
fn a_focused_window_still_posts_off_macos_and_shows_in_app_on_macos(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.enable_os(cx);
    r.activate(cx);
    r.set_attention(cx, "bravo", Some(Waiting));
    if cfg!(target_os = "macos") {
        assert!(r.attention_toast(cx).is_some());
        assert!(r.os_shown(cx).is_empty());
    } else {
        assert_eq!(r.attention_toast(cx), None);
        assert_eq!(r.os_shown(cx).len(), 1);
    }
}

#[gpui::test]
fn the_worktree_on_screen_posts_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.enable_os(cx);
    r.activate(cx);
    r.set_attention(cx, "main", Some(Waiting));
    assert!(r.os_shown(cx).is_empty());
    assert_eq!(r.attention_toast(cx), None);
}

#[gpui::test]
fn clicking_an_os_notification_shows_its_worktree(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.enable_os(cx);
    r.win(cx, |w, cx| {
        r.shell
            .update(cx, |s, cx| s.set_view(super::super::View::Board, w, cx))
    });
    r.set_attention(cx, "bravo", Some(Waiting));
    let tag = cx.shown_system_notifications()[0].tag.clone();
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: None,
    });
    r.settle(cx);
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).view(cx)),
        super::super::View::Focus
    );
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/bravo"));
    assert!(cx.read(|cx| cx.active_window().is_some_and(|w| w == r.handle)));
}

#[gpui::test]
fn a_click_on_a_stale_or_foreign_notification_only_brings_the_window_up(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.enable_os(cx);
    let before = r.visible_lane(cx);
    for tag in [
        "update-ready".to_string(),
        notification_tag("no-such-project", "bravo"),
    ] {
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: tag.into(),
            action_id: None,
        });
        r.settle(cx);
        assert_eq!(r.visible_lane(cx), before);
    }
    assert!(!r
        .mock
        .action_log()
        .iter()
        .any(|a| matches!(a.action, Action::SetActiveProject { .. })));
}

// ── Background projects ─────────────────────────────────────────────────────

impl Rig {
    /// Move a background project's worktree through `states`, reading each step.
    fn background_steps(
        &self,
        cx: &mut TestAppContext,
        key: &str,
        worktree: &str,
        states: &[keitora_surfaces::SessionState],
    ) {
        for state in states {
            self.mock.set_session(key, worktree, *state).unwrap();
            cx.run_until_parked();
            self.settle(cx);
        }
    }
}

#[gpui::test]
fn a_background_project_posts_a_notification_naming_it(cx: &mut TestAppContext) {
    use keitora_surfaces::SessionState::{Busy, Waiting as Prompt};
    let r = open(cx, "normal");
    r.enable_os(cx);
    r.background_steps(cx, "shared-tools", "alpha", &[Busy, Prompt]);
    assert_eq!(r.attention_toast(cx), None);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "once");
    assert_eq!(shown[0].title.as_ref(), "Keitora — shared-tools/alpha");
    assert_eq!(
        parse_notification_tag(&shown[0].tag),
        Some(("shared-tools".to_string(), "alpha".to_string()))
    );
}

#[gpui::test]
fn launching_a_background_lane_posts_nothing_until_its_agent_asks(cx: &mut TestAppContext) {
    use keitora_surfaces::SessionState::{Busy, Waiting as Prompt};
    let r = open(cx, "normal");
    r.enable_os(cx);
    // The last agent left it busy: the launch's idle is not a finished turn.
    r.background_steps(cx, "shared-tools", "alpha", &[Busy]);
    futures::executor::block_on(r.mock.keitora().sessions.session_launch(
        "shared-tools",
        "alpha",
        false,
    ))
    .unwrap();
    cx.run_until_parked();
    r.settle(cx);
    assert!(
        cx.shown_system_notifications().is_empty(),
        "the launch posts nothing"
    );
    r.background_steps(cx, "shared-tools", "alpha", &[Prompt]);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "the new agent's prompt posts once");
    assert_eq!(shown[0].title.as_ref(), "Keitora — shared-tools/alpha");
}

#[gpui::test]
fn a_posted_notification_is_recorded_with_its_project_kind(cx: &mut TestAppContext) {
    let news = |background| crate::store::AttentionNews {
        key: "notify-record-test".into(),
        worktree: if background { "bg" } else { "fg" }.into(),
        body: "needs input".into(),
        background,
        suppressed: false,
    };
    cx.update(|cx| {
        notify::post(cx, &news(true));
        notify::post(cx, &news(false));
    });
    let bg = crate::counters::notifications_posted(&notification_tag("notify-record-test", "bg"));
    assert_eq!(bg.len(), 1);
    assert!(bg[0].background);
    assert_eq!(bg[0].title, "Keitora — notify-record-test/bg");
    let fg = crate::counters::notifications_posted(&notification_tag("notify-record-test", "fg"));
    assert!(!fg[0].background);
}

#[gpui::test]
fn a_background_worktree_named_like_the_one_on_screen_still_posts(cx: &mut TestAppContext) {
    use keitora_surfaces::SessionState::{Busy, Waiting as Prompt};
    let r = open(cx, "normal");
    r.enable_os(cx);
    r.activate(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/main"));
    r.background_steps(cx, "shared-tools", "main", &[Busy, Prompt]);
    // A focused window on macOS shows it in-app; everywhere else it goes to the OS.
    if cfg!(target_os = "macos") {
        assert!(
            r.attention_toast(cx).is_some(),
            "another project's main isn't on screen"
        );
    } else {
        assert_eq!(
            r.os_shown(cx).len(),
            1,
            "another project's main isn't on screen"
        );
    }
}

#[gpui::test]
fn without_os_notifications_a_background_project_shows_nothing(cx: &mut TestAppContext) {
    use keitora_surfaces::SessionState::{Busy, Waiting as Prompt};
    let r = open(cx, "normal");
    r.background_steps(cx, "shared-tools", "alpha", &[Busy, Prompt]);
    assert_eq!(r.attention_toast(cx), None);
    assert!(cx.shown_system_notifications().is_empty());
}

#[gpui::test]
fn clicking_a_background_notification_switches_to_its_worktree(cx: &mut TestAppContext) {
    use keitora_surfaces::SessionState::{Busy, Waiting as Prompt};
    let r = open(cx, "normal");
    r.enable_os(cx);
    r.background_steps(cx, "shared-tools", "alpha", &[Busy, Prompt]);
    let tag = cx.shown_system_notifications()[0].tag.clone();
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: None,
    });
    for _ in 0..8 {
        r.settle(cx);
        if r.visible_lane(cx).as_deref() == Some("shared-tools/alpha") {
            break;
        }
        r.mock.tick();
        cx.run_until_parked();
    }
    assert_eq!(r.active_key(cx), "shared-tools");
    assert_eq!(r.visible_lane(cx).as_deref(), Some("shared-tools/alpha"));
    assert_eq!(
        cx.read(|cx| r.shell.read(cx).view(cx)),
        super::super::View::Focus
    );
}

// ── The taskbar badge ───────────────────────────────────────────────────────

impl Rig {
    fn enable_badge(&self, cx: &mut TestAppContext) {
        let count = cx.read(|cx| self.model.read(cx).store().badge());
        self.win(cx, |w, cx| crate::shell::badge::enable(w, count, cx));
    }

    fn badge(&self, cx: &mut TestAppContext) -> Option<usize> {
        cx.read(crate::shell::badge::count)
    }
}

#[gpui::test]
fn the_badge_counts_the_worktrees_needing_input(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.enable_badge(cx);
    // The scenario's only prompt is alpha's, brokered by its driver: nothing to count.
    assert_eq!(r.badge(cx), Some(0));
    r.set_attention(cx, "bravo", Some(Waiting));
    assert_eq!(r.badge(cx), Some(1));
    r.set_attention(cx, "charlie", Some(Finished));
    assert_eq!(r.badge(cx), Some(2));
    r.set_attention(cx, "bravo", None);
    assert_eq!(r.badge(cx), Some(1));
    r.set_attention(cx, "charlie", None);
    assert_eq!(r.badge(cx), Some(0));
}

#[gpui::test]
fn the_badge_is_off_until_enabled(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.set_attention(cx, "bravo", Some(Waiting));
    assert_eq!(r.badge(cx), None);
}

#[gpui::test]
fn a_project_switch_counts_the_new_project_only(cx: &mut TestAppContext) {
    let r = open(cx, "large");
    r.enable_badge(cx);
    r.clear_attention(cx);
    assert_eq!(r.badge(cx), Some(0));
    r.mock.set_cold_ticks(2);
    let (key, lane) = cx.read(|cx| {
        let g = r
            .rail
            .read(cx)
            .model()
            .read(cx)
            .store()
            .props()
            .iter()
            .map(|p| &p.group)
            .find(|g| !g.is_active && g.lanes.iter().any(|l| l.attn.is_some()))
            .expect("a project with attention");
        (g.key.clone(), g.lanes[0].name.clone())
    });
    r.model.update(cx, |v, cx| v.select_lane(&key, &lane, cx));
    // While the switch is cold, nothing of the old map shows.
    cx.run_until_parked();
    assert_eq!(r.badge(cx), Some(0));
    // Tick only until the switch lands: later ticks finish real turns, which are news.
    for _ in 0..8 {
        if cx.read(|cx| r.model.read(cx).store().is_here(&key)) {
            break;
        }
        r.mock.tick();
        cx.run_until_parked();
    }
    r.frame(cx);
    assert!(r.mock.active_ready());
    let now = r.active_attention(cx);
    assert!(now > 0);
    assert_eq!(r.badge(cx), Some(now));
}

// ── The close guard ─────────────────────────────────────────────────────────

use crate::shell::close::guard::QuitPrompt;
use crate::shell::close::CloseGuard;
use gpui::VisualTestContext;
use keitora_demo::ActionKind;
use std::cell::Cell;
use std::rc::Rc;

impl Rig {
    /// Guard the window as the app does; the count is how often it saved on the way out.
    fn guard(&self, cx: &mut TestAppContext) -> Rc<Cell<u32>> {
        cx.update(|cx| cx.set_reduce_motion(true));
        let saved = Rc::new(Cell::new(0));
        let (shell, sessions, s) = (
            self.shell.clone(),
            self.mock.keitora().sessions,
            saved.clone(),
        );
        self.win(cx, move |w, cx| {
            CloseGuard::install(shell, sessions, move |_, _| s.set(s.get() + 1), w, cx)
        });
        saved
    }

    /// Click the window's close button: whether it closed at once.
    fn close(&self, cx: &mut TestAppContext) -> bool {
        let closed = VisualTestContext::from_window(self.handle, cx).simulate_close();
        cx.run_until_parked();
        closed
    }

    /// Whether the quit dialog is up.
    fn asking(&self, cx: &mut TestAppContext) -> bool {
        self.exists(cx, ids::QUIT_KEEP)
    }

    /// Do something in the window and let it settle, when the window may go meanwhile.
    fn act_closing(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut gpui_kit::App),
    ) {
        cx.update_window(self.handle, |_, w, cx| {
            w.render_frame(cx);
            f(w, cx)
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn has_dialog(&self, cx: &mut TestAppContext) -> bool {
        use gpui_kit::component::WindowExt as _;
        self.win(cx, |w, cx| w.has_active_dialog(cx))
    }

    fn live(&self, cx: &mut TestAppContext) -> u32 {
        cx.read(|cx| self.model.read(cx).store().dock().session_count)
    }

    fn open_windows(&self, cx: &mut TestAppContext) -> usize {
        cx.update(|cx| cx.windows().len())
    }

    fn stops(&self) -> usize {
        self.mock
            .action_log()
            .iter()
            .filter(|a| a.action.kind() == ActionKind::DaemonShutdown)
            .count()
    }
}

#[gpui::test]
fn closing_with_no_live_sessions_just_closes(cx: &mut TestAppContext) {
    let r = open(cx, "offline");
    assert_eq!(r.live(cx), 0);
    let saved = r.guard(cx);
    assert!(r.close(cx));
    assert_eq!(saved.get(), 1);
}

#[gpui::test]
fn closing_with_live_sessions_asks_first(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let live = r.live(cx);
    assert!(live > 1);
    r.guard(cx);
    assert!(!r.close(cx));
    assert!(!cx.has_pending_prompt(), "no native prompt");
    assert!(r.asking(cx));
    let texts = r.texts(cx);
    for t in [
        "Quit Keitora?".to_string(),
        format!("The daemon is holding {live} live sessions. Choose what happens when you quit."),
        QuitPrompt::KEEP.into(),
        QuitPrompt::KEEP_NOTE.into(),
        QuitPrompt::STOP.into(),
        QuitPrompt::CANCEL.into(),
    ] {
        assert!(texts.contains(&t), "{t} in {texts:?}");
    }
}

#[gpui::test]
fn cancel_keeps_the_window_and_asks_again_next_time(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let saved = r.guard(cx);
    let windows = r.open_windows(cx);
    let dismissals: [fn(&Rig, &mut TestAppContext); 2] = [
        |r, cx| r.click(cx, ids::QUIT_CANCEL),
        |r, cx| r.press(cx, "escape"),
    ];
    for dismiss in dismissals {
        assert!(!r.close(cx));
        assert!(r.asking(cx));
        dismiss(&r, cx);
        assert!(!r.asking(cx));
        assert_eq!(r.open_windows(cx), windows);
        assert_eq!((saved.get(), r.stops()), (0, 0));
    }
    assert!(!r.close(cx));
    assert!(r.asking(cx));
}

#[gpui::test]
fn quit_anyway_closes_and_leaves_the_sessions_running(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let saved = r.guard(cx);
    let windows = r.open_windows(cx);
    assert!(!r.close(cx));
    r.act_closing(cx, |w, cx| w.click(ids::QUIT_KEEP, cx));
    assert_eq!(r.open_windows(cx), windows - 1);
    assert_eq!((saved.get(), r.stops()), (1, 0));
    assert!(
        futures::executor::block_on(r.mock.keitora().sessions.daemon_status())
            .unwrap()
            .session_count
            > 0
    );
}

#[gpui::test]
fn enter_quits_anyway(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let saved = r.guard(cx);
    let windows = r.open_windows(cx);
    assert!(!r.close(cx));
    r.act_closing(cx, |w, cx| w.press("enter", cx));
    assert_eq!(r.open_windows(cx), windows - 1);
    assert_eq!((saved.get(), r.stops()), (1, 0));
}

#[gpui::test]
fn stop_ends_the_server_with_its_sessions_then_closes(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let saved = r.guard(cx);
    let windows = r.open_windows(cx);
    assert!(!r.close(cx));
    r.act_closing(cx, |w, cx| w.click(ids::QUIT_STOP, cx));
    assert_eq!(r.stops(), 1);
    // The server goes; the sessions aren't each ended, so the next start resumes them.
    assert!(!r
        .mock
        .action_log()
        .iter()
        .any(|a| a.action.kind() == ActionKind::StopAllSessions));
    assert_eq!(
        futures::executor::block_on(r.mock.keitora().sessions.daemon_status())
            .unwrap()
            .session_count,
        0
    );
    assert_eq!(r.open_windows(cx), windows - 1);
    assert_eq!(saved.get(), 1);
}

#[gpui::test]
fn the_dialog_is_busy_while_the_sessions_stop(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    // The stop never finishes here (the mock's timer isn't advanced).
    r.mock.delay(
        ActionKind::DaemonShutdown,
        std::time::Duration::from_secs(5),
    );
    let saved = r.guard(cx);
    let windows = r.open_windows(cx);
    assert!(!r.close(cx));
    r.click(cx, ids::QUIT_STOP);
    assert_eq!(r.stops(), 1);
    // Escape, Cancel and a second Stop do nothing; the window stays until the stop ends.
    r.press(cx, "escape");
    r.click(cx, ids::QUIT_CANCEL);
    r.click(cx, ids::QUIT_STOP);
    assert!(r.asking(cx));
    assert_eq!(r.stops(), 1);
    assert_eq!((r.open_windows(cx), saved.get()), (windows, 0));
    // A further close waits too.
    assert!(!r.close(cx));
}

#[gpui::test]
fn a_failed_stop_still_quits(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.fail_next(ActionKind::DaemonShutdown);
    r.guard(cx);
    let windows = r.open_windows(cx);
    assert!(!r.close(cx));
    r.act_closing(cx, |w, cx| w.click(ids::QUIT_STOP, cx));
    assert_eq!(r.stops(), 1);
    assert_eq!(r.open_windows(cx), windows - 1);
}

#[gpui::test]
fn a_second_close_while_asking_is_ignored(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.guard(cx);
    assert!(!r.close(cx));
    assert!(!r.close(cx));
    r.click(cx, ids::QUIT_CANCEL);
    // One dialog was up, not two: it's gone, and nothing is left behind it.
    assert!(!r.asking(cx));
    assert!(!r.has_dialog(cx));
}

#[gpui::test]
fn the_quit_dialog_replaces_an_open_confirm(cx: &mut TestAppContext) {
    use crate::dialog::confirm::{confirm, Choice, ConfirmOptions};
    let r = open(cx, "normal");
    r.guard(cx);
    let host = r.win(cx, |w, cx| crate::dialog::Host::for_window(w, cx));
    let answer: Rc<Cell<Option<Choice>>> = Rc::default();
    let sink = answer.clone();
    cx.update(|cx| {
        let ask = confirm(&host, ConfirmOptions::new("Sure?", "b", "Yes"), cx);
        cx.spawn(async move |_| sink.set(Some(ask.await))).detach();
    });
    r.settle(cx);
    assert!(r.exists(cx, ids::CONFIRM_OK));
    assert!(!r.close(cx));
    assert_eq!(
        answer.get(),
        Some(Choice::Cancel),
        "the confirm reads cancelled"
    );
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    assert!(r.asking(cx));
    r.click(cx, ids::QUIT_CANCEL);
    assert!(!r.asking(cx));
    assert!(!r.has_dialog(cx), "no dialog is left behind");
}

#[gpui::test]
fn a_create_finishing_under_the_quit_dialog_leaves_it_open(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.guard(cx);
    r.mock.delay(
        ActionKind::CreateWorktree,
        std::time::Duration::from_secs(5),
    );
    r.model.update(cx, |v, cx| v.new_worktree("my-game", cx));
    r.settle(cx);
    r.act(cx, |w, cx| w.input("delta", cx));
    r.click(cx, ids::CREATE_WORKTREE_OK);
    assert!(r.exists(cx, ids::CREATE_WORKTREE_OK), "busy creating");
    // The window is closed meanwhile: the quit dialog replaces the busy one.
    assert!(!r.close(cx));
    assert!(r.asking(cx));
    assert!(!r.exists(cx, ids::CREATE_WORKTREE_OK));
    // The create finishes: the quit dialog stays, and the new lane isn't selected.
    r.timer.advance(std::time::Duration::from_secs(5));
    r.settle(cx);
    assert!(r.asking(cx));
    assert!(r.has_dialog(cx));
    assert_ne!(
        cx.read(|cx| r.model.read(cx).store().ui.selected.clone())
            .as_deref(),
        Some("delta")
    );
}

// ── Single instance ─────────────────────────────────────────────────────────

#[cfg(windows)]
#[gpui::test]
fn the_app_holds_its_instance_name_while_it_serves_hand_offs(cx: &mut TestAppContext) {
    use crate::shell::instance::{acquire, hand_off, Instance};
    let r = open(cx, "normal");
    let name = format!("keitora-app-test-serve-{}", std::process::id());
    // Windows names the mutex and pipe after the name alone.
    let unused = std::path::Path::new("unused");
    let Instance::Primary(primary) = acquire(&name, unused).unwrap() else {
        panic!("the first launch is primary");
    };
    let handle = r.handle;
    cx.update(|cx| crate::shell::serve_requests(primary, handle, cx));
    cx.run_until_parked();
    // A later launch still sees the name taken, and its hand-off is served.
    assert!(matches!(
        acquire(&name, unused).unwrap(),
        Instance::Secondary
    ));
    hand_off(&name, unused, std::time::Duration::from_secs(2)).unwrap();
    cx.run_until_parked();
    assert!(matches!(
        acquire(&name, unused).unwrap(),
        Instance::Secondary
    ));
}

/// A quit for an update closes the guarded window the way its close button does, without
/// asking (live sessions keep running), saving its placement and setting the quit latch.
#[gpui::test]
fn a_quit_for_an_update_closes_the_window_without_asking(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.live(cx) > 1);
    let saved = r.guard(cx);
    let windows = r.open_windows(cx);
    let quit = cx.update(crate::shell::close::quit_for_update);
    cx.run_until_parked();
    assert_eq!(quit, Ok(()));
    assert_eq!(r.open_windows(cx), windows - 1);
    assert!(!cx.has_pending_prompt());
    assert_eq!((saved.get(), r.stops()), (1, 0));
    assert!(cx.update(|cx| crate::shell::close::QuitLatch::of(cx).get()));
}

mod update_quit {
    use std::cell::RefCell;

    use keitora_surfaces::updates::{UpdatePhase, UpdateProgress};
    use keitora_updater::install::{InstallCommand, Pending};
    use keitora_updater::testing::RecordingRunner;

    use super::*;
    use crate::state_file::tests::TempDir;
    use crate::updates::tests::mac_staged;
    use crate::updates::{ManagedServer, StagedHerdr, UpdateQuit};

    const FP: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER_FP: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    /// A managed server running the build `running` (none: no known build) that stops (or
    /// refuses to) when the app's own decision says it must, counting the stops and noting
    /// what each update staged.
    struct Server {
        ok: bool,
        running: Option<&'static str>,
        stops: Rc<RefCell<u32>>,
        staged: Rc<RefCell<Vec<StagedHerdr>>>,
    }

    impl ManagedServer for Server {
        fn stop_for_update(&self, staged: &StagedHerdr) -> Result<(), String> {
            self.staged.borrow_mut().push(staged.clone());
            // The default home: the installer's own stop names this server.
            crate::managed_stop::stop_for(
                staged,
                true,
                || self.running.map(Into::into),
                || {
                    *self.stops.borrow_mut() += 1;
                    if self.ok {
                        Ok(())
                    } else {
                        Err("the terminal server didn't stop".into())
                    }
                },
            )
        }
    }

    /// A Windows update: the installer is staged.
    fn staged() -> Pending {
        let pending = Pending::default();
        pending.stage(InstallCommand::nsis(std::path::Path::new(
            "C:/x/updates/Keitora_0.2.0_x64-setup.exe",
        )));
        pending
    }

    /// A macOS update: a bundle staged in `dir` whose bundled herdr's fingerprint is `FP`.
    fn staged_bundle(dir: &TempDir) -> Pending {
        mac_staged(&dir.0, Some(&format!("{FP}\n0.9.5-keitora.0123456789ab\n")))
    }

    struct Quit {
        stops: Rc<RefCell<u32>>,
        staged: Rc<RefCell<Vec<StagedHerdr>>>,
        runner: Arc<RecordingRunner>,
    }

    fn set_quit(cx: &mut TestAppContext, pending: &Pending, ok: bool) -> Quit {
        set_quit_running(cx, pending, ok, None)
    }

    fn set_quit_running(
        cx: &mut TestAppContext,
        pending: &Pending,
        ok: bool,
        running: Option<&'static str>,
    ) -> Quit {
        let stops = Rc::new(RefCell::new(0));
        let staged = Rc::new(RefCell::new(Vec::new()));
        let server = Server {
            ok,
            running,
            stops: stops.clone(),
            staged: staged.clone(),
        };
        let pending = pending.clone();
        let runner = Arc::new(RecordingRunner::default());
        let quit_runner = runner.clone();
        cx.update(|cx| {
            cx.set_global(UpdateQuit {
                pending,
                server: Box::new(server),
                runner: quit_runner,
            })
        });
        Quit {
            stops,
            staged,
            runner,
        }
    }

    /// The quit went: the install was committed (macOS runs it as it quits, since its loop
    /// never returns to `main`; elsewhere it waits for `main`) and the window is gone.
    fn assert_committed_and_gone(
        cx: &mut TestAppContext,
        r: &Rig,
        pending: &Pending,
        quit: &Quit,
        windows: usize,
    ) {
        if cfg!(target_os = "macos") {
            assert_eq!(quit.runner.runs().len(), 1, "run as the app quits");
        } else {
            assert!(pending.take_committed().is_some(), "committed for main");
        }
        assert_eq!(r.open_windows(cx), windows - 1);
    }

    /// Windows: the installer decides about the server, so the app stops nothing; the install
    /// is committed and the window goes.
    #[gpui::test]
    fn a_windows_update_stops_nothing_and_commits_the_install(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        let pending = staged();
        // Whatever runs, even a server that wouldn't stop.
        let q = set_quit_running(cx, &pending, false, Some(OTHER_FP));
        let windows = r.open_windows(cx);
        let quit = cx.update(crate::shell::close::quit_for_update);
        cx.run_until_parked();
        assert_eq!(quit, Ok(()));
        assert_eq!(*q.stops.borrow(), 0);
        assert_eq!(*q.staged.borrow(), [StagedHerdr::Installer]);
        assert_committed_and_gone(cx, &r, &pending, &q, windows);
    }

    /// macOS: the staged bundle carries another build than the server runs, so the server
    /// stops first; then the install is committed and the window goes.
    #[gpui::test]
    fn a_mac_update_of_another_build_stops_the_server_then_commits(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        let tmp = TempDir::new("quit-other-build");
        let pending = staged_bundle(&tmp);
        let q = set_quit_running(cx, &pending, true, Some(OTHER_FP));
        let windows = r.open_windows(cx);
        let quit = cx.update(crate::shell::close::quit_for_update);
        cx.run_until_parked();
        assert_eq!(quit, Ok(()));
        assert_eq!(*q.stops.borrow(), 1);
        assert_eq!(*q.staged.borrow(), [StagedHerdr::Build(FP.into())]);
        assert_committed_and_gone(cx, &r, &pending, &q, windows);
    }

    /// macOS: the staged bundle carries the build the server runs, so it keeps running (the
    /// new app adopts it); the install is committed and the window goes.
    #[gpui::test]
    fn a_mac_update_of_the_same_build_keeps_the_server_and_commits(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        let tmp = TempDir::new("quit-same-build");
        let pending = staged_bundle(&tmp);
        let q = set_quit_running(cx, &pending, false, Some(FP));
        let windows = r.open_windows(cx);
        let quit = cx.update(crate::shell::close::quit_for_update);
        cx.run_until_parked();
        assert_eq!(quit, Ok(()));
        assert_eq!(*q.stops.borrow(), 0);
        assert_committed_and_gone(cx, &r, &pending, &q, windows);
    }

    /// Nothing staged: the quit is refused before any stop, and nothing is committed.
    #[gpui::test]
    fn a_quit_with_nothing_staged_stops_nothing(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        let pending = Pending::default();
        let q = set_quit(cx, &pending, true);
        let windows = r.open_windows(cx);
        let quit = cx.update(crate::shell::close::quit_for_update);
        cx.run_until_parked();
        assert_eq!(quit, Err("No update is staged.".into()));
        assert_eq!(*q.stops.borrow(), 0);
        assert!(q.staged.borrow().is_empty());
        assert_eq!(pending.take_committed(), None);
        assert_eq!(r.open_windows(cx), windows);
    }

    /// A server that won't stop fails the quit: nothing is committed, the window stays,
    /// and a later close asks as usual. (A macOS update whose server runs no known build,
    /// so the stop runs.)
    #[gpui::test]
    fn a_server_that_won_t_stop_keeps_the_app_open(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        let tmp = TempDir::new("quit-wont-stop");
        let pending = staged_bundle(&tmp);
        let q = set_quit(cx, &pending, false);
        let windows = r.open_windows(cx);
        let quit = cx.update(crate::shell::close::quit_for_update);
        cx.run_until_parked();
        assert_eq!(quit, Err("the terminal server didn't stop".into()));
        assert_eq!(*q.stops.borrow(), 1);
        assert_eq!(pending.take_committed(), None);
        assert!(pending.is_staged(), "still staged, uncommitted");
        assert_eq!(r.open_windows(cx), windows);
        assert!(!cx.update(|cx| crate::shell::close::QuitLatch::of(cx).get()));
        assert!(!r.close(cx));
        assert!(r.asking(cx));
    }

    /// The server won't stop after an apply: the install fails with its reason, the
    /// updater goes back to Ready (so Install can be retried), and the window stays. (A
    /// macOS update whose server runs no known build, so the stop runs.)
    #[gpui::test]
    fn a_failed_quit_after_an_apply_can_be_retried(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        let tmp = TempDir::new("quit-retry");
        let pending = staged_bundle(&tmp);
        let q = set_quit(cx, &pending, false);
        let full = Some(UpdateProgress {
            downloaded: 10,
            total: Some(10),
        });
        r.mock
            .set_update_available("0.6.0", "https://example.com/r");
        r.mock.set_update_phase(UpdatePhase::Ready, full);
        let windows = r.open_windows(cx);
        cx.update(|cx| crate::updates::store(cx).update(cx, |s, cx| s.install(cx)));
        cx.run_until_parked();
        let state = cx.read(|cx| crate::updates::store(cx).read(cx).state().clone());
        assert_eq!(state.phase, UpdatePhase::Ready);
        assert!(!state.installing);
        assert_eq!(
            state.error.as_deref(),
            Some("the terminal server didn't stop")
        );
        assert_eq!(*q.stops.borrow(), 1);
        assert_eq!(r.open_windows(cx), windows);
        let banner = cx
            .read(|cx| crate::updates::store(cx).read(cx).banner())
            .unwrap();
        assert_eq!(banner.button_label, "Retry");
    }

    /// A close while an update downloads asks as usual and cancels nothing until the window
    /// really goes: answering Cancel keeps the download; quitting cancels it.
    #[gpui::test]
    fn a_download_is_cancelled_only_when_the_window_goes(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        r.mock
            .set_update_available("0.6.0", "https://example.com/r");
        r.mock.set_update_phase(UpdatePhase::Downloading, None);
        cx.run_until_parked();
        let phase = |cx: &mut TestAppContext| {
            cx.read(|cx| crate::updates::store(cx).read(cx).state().phase)
        };
        assert!(!r.close(cx));
        assert!(r.asking(cx));
        r.click(cx, ids::QUIT_CANCEL);
        assert_eq!(phase(cx), UpdatePhase::Downloading, "still downloading");
        assert!(!r.close(cx));
        r.act_closing(cx, |w, cx| w.click(ids::QUIT_KEEP, cx));
        assert_eq!(
            block_on_phase(&r.mock),
            UpdatePhase::Idle,
            "cancelled as the window went"
        );
    }

    fn block_on_phase(m: &Demo) -> UpdatePhase {
        use keitora_surfaces::Updates;
        futures::executor::block_on(m.update_status())
            .unwrap()
            .phase
    }

    /// While an update is being applied a close waits; while it downloads a close goes on
    /// (to the usual question here, with live sessions).
    #[gpui::test]
    fn a_close_waits_out_an_apply_but_not_a_download(cx: &mut TestAppContext) {
        let r = open(cx, "normal");
        r.guard(cx);
        let full = Some(UpdateProgress {
            downloaded: 10,
            total: Some(10),
        });
        r.mock
            .set_update_available("0.6.0", "https://example.com/r");
        r.mock.set_update_phase(UpdatePhase::Ready, full);
        // Hold the apply, so the install is under way.
        r.mock
            .delay(ActionKind::UpdateApply, std::time::Duration::from_secs(5));
        cx.update(|cx| crate::updates::store(cx).update(cx, |s, cx| s.install(cx)));
        cx.run_until_parked();
        r.mock.set_update_phase(UpdatePhase::Applying, full);
        cx.run_until_parked();
        assert!(!r.close(cx), "held");
        assert!(!r.asking(cx), "without a question");
        // Downloading: the close goes ahead.
        r.mock.set_update_phase(UpdatePhase::Downloading, None);
        cx.run_until_parked();
        assert!(!r.close(cx));
        assert!(r.asking(cx));
    }
}

// A lane menu transfer shows its worktree in Focus, asks (a transfer to Codex can't be
// undone), then runs through the pane overlay store (one backend call, an entry for the
// worktree's session).
#[gpui::test]
fn a_lane_menu_transfer_shows_the_lane_and_runs_through_the_store(cx: &mut TestAppContext) {
    use crate::board::lane_state::WorktreeMenuItem;
    use keitora_surfaces::CliKind;
    let r = open(cx, "normal");
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    cx.update(|cx| {
        r.rail.update(cx, |rail, cx| {
            rail.pick_lane_item(
                "my-game",
                "bravo",
                WorktreeMenuItem::Transfer(CliKind::Codex),
                cx,
            )
        })
    });
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/bravo"));
    assert!(r.exists(cx, ids::CONFIRM_OK), "it asks first");
    r.click(cx, ids::CONFIRM_OK);
    r.settle(cx);
    let entry = cx.read(|cx| {
        crate::pane_overlay_store::store(cx)
            .read(cx)
            .transfer("my-game/bravo")
            .cloned()
    });
    assert_eq!(entry.map(|e| e.to), Some(CliKind::Codex));
    let transfers = r
        .actions()
        .iter()
        .filter(|a| {
            matches!(
                a,
                Action::Transfer {
                    mode: keitora_surfaces::transfer::TransferMode::Transfer,
                    ..
                }
            )
        })
        .count();
    assert_eq!(transfers, 1);
}

// The app menu's Quit and Close Window, dispatched to the window in front as a menu or its
// shortcut does: they ask the window's close guard, as its close button does.
#[gpui::test]
fn the_menus_quit_asks_while_sessions_run_and_closes_when_none_do(cx: &mut TestAppContext) {
    let dispatch = |r: &Rig, cx: &mut TestAppContext, action: Box<dyn gpui_kit::Action>| {
        r.act_closing(cx, move |w, cx| w.dispatch_action(action, cx));
    };
    let r = open(cx, "normal");
    cx.update(crate::app_menu::handle);
    r.guard(cx);
    assert!(r.live(cx) > 1);
    dispatch(&r, cx, Box::new(crate::app_menu::Quit));
    assert!(r.asking(cx), "Quit asks about the live sessions");
    r.click(cx, ids::QUIT_CANCEL);
    // Close Window acts on the window in front.
    r.win(cx, |w, _| w.activate_window());
    cx.run_until_parked();
    dispatch(&r, cx, Box::new(crate::app_menu::CloseWindow));
    assert!(r.asking(cx), "Close Window asks too");

    let idle = open(cx, "offline");
    let saved = idle.guard(cx);
    let before = idle.open_windows(cx);
    dispatch(&idle, cx, Box::new(crate::app_menu::Quit));
    assert_eq!(saved.get(), 1, "it saved on the way out");
    assert_eq!(idle.open_windows(cx), before - 1, "and its window went");
}
