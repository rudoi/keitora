//! Dependencies in the shell: the deps controller (one snapshot, the rail's store), the
//! upgrade dialog with its questions as steps inside one frame, an install started with no
//! dialog open asking through the confirm in turn, the drawer's Dependencies section, and
//! the rail's deps line handing its buttons to the controller.

use crate::settings::deps_copy::{overwrite_question, upgrade_confirm_copy};
use keitora_surfaces::SettingsSection;
use keitora_surfaces::{
    DepsFailureKind, DepsNextStep, DepsProgressEvent, DepsRunState, DepsStage, DepsStatus,
    DepsTier, FloorState, UpgradePrompt, UpgradePromptKind, UpgradeRoute,
};

use super::*;
use crate::deps_ctl::{fixtures, DepsController};
use crate::deps_intents::DETAILS_COPIED;
use crate::dialog::deps_upgrade::{Step, LIVE_NOTE};
use crate::dialog::path_picker::PathPicker;
use crate::store::Update;

/// A herdr Keitora didn't install, which the vendor script would overwrite.
const TARGET: &str = "C:/Users/x/bin/herdr.exe";

impl Rig {
    fn deps(&self, cx: &mut TestAppContext) -> Entity<DepsController> {
        cx.read(|cx| self.shell.read(cx).deps().clone())
    }

    /// The same snapshot in the mock (what its calls act on) and in the store (what every
    /// surface reads), as a `deps://status` event would bring it.
    fn set_deps(&self, cx: &mut TestAppContext, s: DepsStatus) {
        self.mock.set_deps(s.clone());
        self.model
            .update(cx, |r, cx| r.apply(vec![Update::Deps(s)], cx));
        cx.run_until_parked();
        self.settle(cx);
    }

    fn upgrade_open(&self, cx: &mut TestAppContext) -> bool {
        let d = self.deps(cx);
        cx.read(|cx| d.read(cx).dialog().is_some())
    }

    fn upgrade_step(&self, cx: &mut TestAppContext) -> Option<Step> {
        let d = self.deps(cx);
        cx.read(|cx| d.read(cx).dialog().map(|f| f.read(cx).step()))
    }

    /// Dialogs waiting behind the open one.
    fn waiting(&self, cx: &mut TestAppContext) -> usize {
        self.win(cx, |w, cx| crate::dialog::Host::for_window(w, cx).waiting())
    }

    fn title(&self, cx: &mut TestAppContext) -> Option<String> {
        if !self.exists(cx, ids::DIALOG_TITLE) {
            return None;
        }
        let texts = self.texts(cx);
        // The frame marks its title first among the dialog's texts; the dialog paints
        // after everything else.
        let candidates = [
            "Upgrade herdr?",
            "herdr needs an upgrade",
            "herdr is newer than Keitora",
            "Replace existing herdr?",
            "Restart herdr to finish?",
        ];
        texts
            .iter()
            .rev()
            .find(|t| candidates.contains(&t.as_str()))
            .cloned()
    }

    fn has(&self, cx: &mut TestAppContext, want: &str) -> bool {
        self.texts(cx).iter().any(|t| t == want)
    }

    fn deps_actions(&self) -> Vec<Action> {
        self.actions()
            .into_iter()
            .filter(|a| {
                matches!(
                    a,
                    Action::DepsInstall { .. }
                        | Action::DepsRecheck
                        | Action::DepsSnoozeUpgrade
                        | Action::DepsSetHerdrBin { .. }
                        | Action::DepsRestartToFinish
                )
            })
            .collect()
    }
}

fn open_deps(cx: &mut TestAppContext) -> Rig {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.activate(cx);
    r.mock.clear_log();
    r
}

/// The drawer open at Dependencies in a tall window.
fn open_section(cx: &mut TestAppContext, s: DepsStatus) -> Rig {
    let r = super::settings::open_tall(cx, StateFile::memory());
    cx.update(|cx| cx.set_reduce_motion(true));
    r.activate(cx);
    r.set_deps(cx, s);
    r.mock.clear_log();
    r.open_settings(cx, SettingsSection::Deps);
    r.settle(cx);
    r
}

fn install(tier: Option<DepsTier>, confirm_overwrite: bool) -> Action {
    Action::DepsInstall {
        tier,
        confirm_overwrite,
    }
}

/// A missing herdr whose install would overwrite one Keitora didn't install, with a
/// session running.
fn missing_over_target(live: usize) -> DepsStatus {
    DepsStatus {
        herdr_installed: false,
        floor: FloorState::Unknown,
        platform: Some("windows-x86_64".into()),
        overwrite_target: Some(TARGET.into()),
        route: Some(UpgradeRoute::ScriptThenDirect),
        live_sessions: live,
        ..Default::default()
    }
}

// ── The dialog and the controller ────────────────────────────────────────────

/// A backend prompt opens the dialog once: Later snoozes it (the mock clears the soft
/// prompt), and the same prompt arriving again doesn't reopen it on its own.
#[gpui::test]
fn a_prompt_opens_the_dialog_once_and_later_snoozes(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    r.set_deps(cx, fixtures::too_old(0));
    assert!(r.upgrade_open(cx));
    assert_eq!(r.title(cx).as_deref(), Some("Upgrade herdr?"));
    assert!(r.has(
        cx,
        "herdr 0.9.2 is older than Keitora needs (0.9.5+). Upgrade now?"
    ));
    assert!(r.has(cx, "Later"));
    r.click(cx, ids::DEPS_UPGRADE_LATER);
    assert!(!r.upgrade_open(cx));
    assert!(!r.exists(cx, ids::DIALOG_TITLE));
    assert_eq!(r.deps_actions(), [Action::DepsSnoozeUpgrade]);
    // The snooze cleared the prompt in the store too.
    assert!(cx.read(|cx| r.model.read(cx).store().deps().unwrap().prompt.is_none()));
    // The same prompt again (a re-read before the snooze landed, say): not reopened.
    r.set_deps(cx, fixtures::too_old(0));
    assert!(!r.upgrade_open(cx));
}

/// A hard prompt has no Later; Escape hides it without a snooze, and only an Upgrade
/// button brings it back.
#[gpui::test]
fn a_hard_prompt_hides_until_an_upgrade_button_asks(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    let hard = DepsStatus {
        floor: FloorState::ProtocolMismatch {
            found: 3,
            want: 4,
            newer: false,
        },
        prompt: Some(UpgradePrompt {
            kind: UpgradePromptKind::ProtocolMismatch,
            found: "3".into(),
            hard: true,
        }),
        ..fixtures::too_old(0)
    };
    r.set_deps(cx, hard.clone());
    assert_eq!(r.title(cx).as_deref(), Some("herdr needs an upgrade"));
    assert!(
        !r.exists(cx, ids::DEPS_UPGRADE_LATER),
        "a hard prompt has no Later"
    );
    r.press(cx, "escape");
    assert!(!r.upgrade_open(cx));
    assert!(r.deps_actions().is_empty(), "no snooze for a hard prompt");
    r.set_deps(cx, hard);
    assert!(!r.upgrade_open(cx), "hidden until asked");
    // The deps line's Upgrade (the controller's, not a stub) opens it again.
    assert!(r.exists(cx, ids::DEPS_ACTION));
    r.click(cx, ids::DEPS_ACTION);
    assert!(r.upgrade_open(cx));
    assert!(r.deps_actions().is_empty(), "no stub reaches the backend");
}

/// The rail's deps line: Upgrade opens the dialog (forced, for a snoozed prompt), and its
/// Install asks nothing when nothing needs asking.
#[gpui::test]
fn the_rail_deps_line_opens_the_dialog(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    let snoozed = DepsStatus {
        prompt: None,
        ..fixtures::too_old(0)
    };
    r.set_deps(cx, snoozed);
    assert!(!r.upgrade_open(cx));
    r.click(cx, ids::DEPS_ACTION);
    assert!(r.upgrade_open(cx));
    assert_eq!(r.title(cx).as_deref(), Some("Upgrade herdr?"));
    // Upgrade with no session and no overwrite: installs on the backend's tier, and the
    // dialog closes once herdr is fine.
    r.click(cx, ids::DEPS_UPGRADE_PRIMARY);
    assert_eq!(r.deps_actions(), [install(None, false)]);
    assert!(!r.upgrade_open(cx));
    assert!(!r.exists(cx, ids::DIALOG_TITLE));
}

/// Under live sessions and over a foreign herdr, the dialog asks both questions as steps
/// inside its own frame, never queueing a second dialog; Cancel and Escape step back.
#[gpui::test]
fn the_dialog_asks_inside_one_frame(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    let s = DepsStatus {
        overwrite_target: Some(TARGET.into()),
        route: Some(UpgradeRoute::ScriptThenDirect),
        ..fixtures::too_old(2)
    };
    r.set_deps(cx, s);
    assert!(r.has(cx, LIVE_NOTE));
    r.click(cx, ids::DEPS_UPGRADE_PRIMARY);
    assert_eq!(r.upgrade_step(cx), Some(Step::ConfirmRestart(None)));
    assert!(r.has(cx, &upgrade_confirm_copy(2).description));
    assert_eq!(r.waiting(cx), 0, "no second dialog");
    // Escape in a question goes back, keeping the dialog.
    r.press(cx, "escape");
    assert_eq!(r.upgrade_step(cx), Some(Step::Main));
    assert!(r.upgrade_open(cx));
    r.click(cx, ids::DEPS_UPGRADE_PRIMARY);
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(r.upgrade_step(cx), Some(Step::ConfirmOverwrite(None)));
    assert_eq!(r.title(cx).as_deref(), Some("Replace existing herdr?"));
    assert!(r.has(cx, &overwrite_question(TARGET).body));
    assert!(r.has(cx, "Keep it, install a copy"));
    assert_eq!(r.waiting(cx), 0, "no second dialog");
    // Cancel goes back with nothing installed.
    r.click(cx, ids::CONFIRM_CANCEL);
    assert_eq!(r.upgrade_step(cx), Some(Step::Main));
    assert!(r.deps_actions().is_empty());
    // Keep it: a separate managed copy.
    r.click(cx, ids::DEPS_UPGRADE_PRIMARY);
    r.click(cx, ids::CONFIRM_OK);
    r.click(cx, ids::CONFIRM_ALT);
    assert_eq!(r.deps_actions(), [install(Some(DepsTier::Direct), false)]);
}

/// Replace in the dialog lets the script overwrite the foreign herdr.
#[gpui::test]
fn replace_in_the_dialog_confirms_the_overwrite(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    let s = DepsStatus {
        overwrite_target: Some(TARGET.into()),
        route: Some(UpgradeRoute::ScriptThenDirect),
        ..fixtures::too_old(0)
    };
    r.set_deps(cx, s);
    r.click(cx, ids::DEPS_UPGRADE_PRIMARY);
    assert_eq!(r.upgrade_step(cx), Some(Step::ConfirmOverwrite(None)));
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(r.deps_actions(), [install(None, true)]);
}

/// A run in the dialog: the progress line (and Hide), then a failure with Copy details
/// and Try direct download, which asks nothing more on the direct tier.
#[gpui::test]
fn the_dialog_shows_progress_then_failure(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    let base = fixtures::too_old(0);
    r.set_deps(cx, base.clone());
    let running = DepsStatus {
        run: DepsRunState::Running {
            run_id: 7,
            tier: "direct".into(),
            stage: DepsStage::Downloading,
            upgrade: true,
        },
        ..base.clone()
    };
    r.set_deps(cx, running);
    r.model.update(cx, |v, cx| {
        v.apply(
            vec![Update::DepsProgress(DepsProgressEvent {
                run_id: 7,
                stage: DepsStage::Downloading,
                downloaded: 30,
                total: Some(120),
                line: None,
            })],
            cx,
        )
    });
    r.settle(cx);
    assert!(r.has(cx, "Downloading 25%…"));
    assert!(r.has(cx, "Hide"));
    let failed = DepsStatus {
        run: DepsRunState::Failed {
            run_id: 7,
            kind: DepsFailureKind::Network,
            message: "proxy said no".into(),
            next: DepsNextStep::TryDirect,
        },
        ..base
    };
    r.set_deps(cx, failed);
    assert!(r.upgrade_open(cx), "a failure keeps the dialog up");
    assert!(r.has(
        cx,
        "The download failed. A proxy, firewall or TLS problem may be blocking it."
    ));
    assert!(r.has(cx, "proxy said no"));
    assert!(r.has(cx, "Try direct download"));
    r.click(cx, ids::DEPS_UPGRADE_COPY);
    assert_eq!(
        r.notice(cx).map(|t| t.body).as_deref(),
        Some(DETAILS_COPIED)
    );
    assert!(r
        .clipboard(cx)
        .is_some_and(|t| t.starts_with("Keitora dependencies")));
    r.click(cx, ids::DEPS_UPGRADE_PRIMARY);
    assert_eq!(r.deps_actions(), [install(Some(DepsTier::Direct), false)]);
}

/// A progress step redraws the dialog's running line, never its surface (no window
/// refresh), and a repeat of it is no news to the controller's readers.
#[gpui::test]
fn progress_redraws_the_body_not_the_surface(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    let base = fixtures::too_old(0);
    r.set_deps(cx, base.clone());
    r.set_deps(
        cx,
        DepsStatus {
            run: DepsRunState::Running {
                run_id: 7,
                tier: "direct".into(),
                stage: DepsStage::Downloading,
                upgrade: true,
            },
            ..base
        },
    );
    let d = r.deps(cx);
    let flow = cx
        .read(|cx| d.read(cx).dialog().cloned())
        .expect("the dialog");
    let refreshes = cx.read(|cx| flow.read(cx).refreshes());
    let heard = Rc::new(std::cell::Cell::new(0));
    let _sub = cx.update(|cx| {
        let heard = heard.clone();
        cx.observe(&d, move |_, _| heard.set(heard.get() + 1))
    });
    let progress = |downloaded| {
        vec![Update::DepsProgress(DepsProgressEvent {
            run_id: 7,
            stage: DepsStage::Downloading,
            downloaded,
            total: Some(120),
            line: None,
        })]
    };
    for downloaded in [30, 60] {
        r.model
            .update(cx, |v, cx| v.apply(progress(downloaded), cx));
        r.settle(cx);
    }
    assert!(r.has(cx, "Downloading 50%…"));
    assert_eq!(cx.read(|cx| flow.read(cx).refreshes()), refreshes);
    let n = heard.get();
    assert!(n > 0, "the running line is news");
    r.model.update(cx, |v, cx| v.apply(progress(60), cx));
    r.settle(cx);
    assert_eq!(heard.get(), n, "the same progress again is not");
}

/// Hide mid-run keeps the prompt hidden without a snooze.
#[gpui::test]
fn hide_mid_run_hides_without_a_snooze(cx: &mut TestAppContext) {
    let r = open_deps(cx);
    let running = DepsStatus {
        run: DepsRunState::Running {
            run_id: 2,
            tier: "direct".into(),
            stage: DepsStage::Checking,
            upgrade: true,
        },
        ..fixtures::too_old(0)
    };
    r.set_deps(cx, running.clone());
    r.click(cx, ids::DEPS_UPGRADE_LATER);
    assert!(!r.upgrade_open(cx));
    assert!(r.deps_actions().is_empty());
    r.set_deps(cx, running);
    assert!(!r.upgrade_open(cx));
}

// ── An install with no dialog open ───────────────────────────────────────────

/// The section's Install over a foreign herdr asks "Replace existing herdr?" through the
/// confirm (with its second choice), then the live-session confirm, one after the other.
#[gpui::test]
fn an_install_with_no_dialog_asks_in_turn(cx: &mut TestAppContext) {
    let r = open_section(cx, missing_over_target(1));
    assert!(!r.upgrade_open(cx));
    r.click(cx, ids::settings_deps_action("herdr"));
    assert!(r.has(cx, "Replace existing herdr?"));
    assert!(r.exists(cx, ids::CONFIRM_ALT));
    assert_eq!(r.waiting(cx), 0);
    r.click(cx, ids::CONFIRM_OK);
    assert!(r.has(cx, &upgrade_confirm_copy(1).description));
    assert!(
        r.deps_actions().is_empty(),
        "nothing before the last answer"
    );
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(r.deps_actions(), [install(None, true)]);
    assert!(!r.exists(cx, ids::DIALOG_TITLE));
}

/// Keep installs the managed copy; Cancel (either question) installs nothing.
#[gpui::test]
fn an_install_with_no_dialog_keeps_or_cancels(cx: &mut TestAppContext) {
    let r = open_section(cx, missing_over_target(0));
    r.click(cx, ids::settings_deps_action("herdr"));
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(!r.exists(cx, ids::DIALOG_TITLE));
    assert!(r.deps_actions().is_empty());
    r.click(cx, ids::settings_deps_action("herdr"));
    r.click(cx, ids::CONFIRM_ALT);
    assert_eq!(r.deps_actions(), [install(Some(DepsTier::Direct), false)]);
    // The live-session question's Cancel stops it too.
    let r2 = open_section(
        cx,
        DepsStatus {
            overwrite_target: None,
            ..missing_over_target(2)
        },
    );
    r2.click(cx, ids::settings_deps_action("herdr"));
    assert!(r2.has(cx, &upgrade_confirm_copy(2).description));
    r2.click(cx, ids::CONFIRM_CANCEL);
    assert!(r2.deps_actions().is_empty());
}

/// A refused install toasts.
#[gpui::test]
fn a_refused_install_toasts(cx: &mut TestAppContext) {
    let r = open_section(
        cx,
        DepsStatus {
            route: Some(UpgradeRoute::External {
                instruction: "brew upgrade herdr".into(),
            }),
            overwrite_target: None,
            ..missing_over_target(0)
        },
    );
    r.click(cx, ids::settings_deps_action("herdr"));
    assert_eq!(
        r.notice(cx).map(|t| t.body).as_deref(),
        Some("Could not start the install: brew upgrade herdr")
    );
}

// ── The section ──────────────────────────────────────────────────────────────

/// The rows from the doctor (titles, details, path, the hint for a missing CLI), the
/// Browse… beside herdr, the herdr path line and Re-check; the section sits after the
/// providers and before Health.
#[gpui::test]
fn the_section_draws_the_doctor_rows(cx: &mut TestAppContext) {
    let r = super::settings::open_tall(cx, StateFile::memory());
    r.open_settings(cx, SettingsSection::General);
    r.settle(cx);
    for want in [
        "Dependencies",
        "herdr",
        "git",
        "2.43.0",
        "C:/Program Files/Git/cmd/git.exe",
        "Claude",
        "Antigravity",
        "not found",
        "irm https://example.com/agy/install.ps1 | iex",
        "herdr path",
        "Found automatically",
        "Re-check",
        "Browse…",
    ] {
        assert!(r.has(cx, want), "{want} in {:?}", r.texts(cx));
    }
    assert!(!r.has(cx, "Clear (use discovery)"));
    let top = |r: &Rig, cx: &mut TestAppContext, id: &'static str| r.bounds_of(cx, id).origin.y;
    let providers = r
        .bounds_of(cx, ids::settings_provider("antigravity"))
        .origin
        .y;
    let deps = top(&r, cx, ids::SETTINGS_DEPS);
    let health = top(&r, cx, ids::SETTINGS_HEALTH);
    assert!(
        providers < deps && deps < health,
        "{providers} {deps} {health}"
    );
}

/// Browse pins the picked herdr (the rows follow the pin), Clear drops it, and a refusal
/// toasts; Re-check re-reads.
#[gpui::test]
fn browse_pins_clear_unpins_and_recheck_rereads(cx: &mut TestAppContext) {
    let r = open_section(
        cx,
        DepsStatus {
            herdr_installed: true,
            floor: FloorState::Ok,
            platform: Some("windows-x86_64".into()),
            ..Default::default()
        },
    );
    const PICKED: &str = "C:/Users/x/tools/herdr.exe";
    cx.update(|cx| PathPicker::set(cx, || Some(PICKED.into())));
    r.click(cx, ids::SETTINGS_DEPS_BROWSE);
    assert_eq!(
        r.deps_actions(),
        [Action::DepsSetHerdrBin {
            path: Some(PICKED.into())
        }]
    );
    // The pin line and the herdr row's path (a re-read doctor row) both show it.
    let shown = r.texts(cx).iter().filter(|t| *t == PICKED).count();
    assert_eq!(shown, 2, "{:?}", r.texts(cx));
    assert!(r.has(cx, "Clear (use discovery)"));
    r.mock.clear_log();
    r.click(cx, ids::SETTINGS_DEPS_CLEAR);
    assert_eq!(r.deps_actions(), [Action::DepsSetHerdrBin { path: None }]);
    assert!(r.has(cx, "Found automatically"));
    // A cancelled prompt does nothing; a refused path toasts.
    r.mock.clear_log();
    cx.update(|cx| PathPicker::set(cx, || None));
    r.click(cx, ids::SETTINGS_DEPS_BROWSE);
    assert!(r.deps_actions().is_empty());
    cx.update(|cx| PathPicker::set(cx, || Some("  ".into())));
    r.click(cx, ids::SETTINGS_DEPS_BROWSE);
    assert_eq!(
        r.notice(cx).map(|t| t.body).as_deref(),
        Some("Could not use that herdr: no herdr path given")
    );
    r.mock.clear_log();
    r.click(cx, ids::SETTINGS_DEPS_RECHECK);
    assert_eq!(r.deps_actions(), [Action::DepsRecheck]);
    assert!(r.has(cx, "Re-check"), "done checking");
}

/// The herdr row's Upgrade opens the dialog over the drawer; Restart to finish asks the
/// rail's restart confirm under live sessions.
#[gpui::test]
fn the_row_actions_upgrade_and_restart(cx: &mut TestAppContext) {
    let snoozed = DepsStatus {
        prompt: None,
        ..fixtures::too_old(0)
    };
    let r = open_section(cx, snoozed);
    assert!(r.has(cx, "0.9.2, needs 0.9.5+"));
    r.click(cx, ids::settings_deps_action("herdr"));
    assert!(r.upgrade_open(cx));
    assert!(r.drawer_open(cx), "the dialog sits over the drawer");
    r.click(cx, ids::DEPS_UPGRADE_LATER);
    assert!(!r.upgrade_open(cx));
    r.mock.clear_log();
    r.set_deps(
        cx,
        DepsStatus {
            floor: FloorState::RestartToFinish {
                binary: "0.9.6".into(),
                server: "0.9.2".into(),
            },
            prompt: None,
            ..fixtures::too_old(0)
        },
    );
    assert!(r.has(cx, "0.9.6 installed, 0.9.2 running"));
    let sessions = cx.read(|cx| r.model.read(cx).store().dock().session_count);
    assert!(sessions > 0, "the fixture has live sessions");
    r.click(cx, ids::settings_deps_action("herdr"));
    assert!(r.has(cx, "Restart herdr to finish?"));
    assert!(r.deps_actions().is_empty(), "it asks first");
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(r.deps_actions(), [Action::DepsRestartToFinish]);
}

/// The section's running line follows the store's progress; its failure offers Try
/// direct download and Copy details; the manual commands show with the guide link.
#[gpui::test]
fn the_section_shows_progress_failure_and_manual_commands(cx: &mut TestAppContext) {
    let r = open_section(cx, fixtures::section());
    assert!(r.has(
        cx,
        "The download failed. A proxy, firewall or TLS problem may be blocking it."
    ));
    assert!(r.has(cx, "PowerShell"));
    assert!(r.has(cx, "irm https://example.com/herdr/install.ps1 | iex"));
    assert!(r.has(cx, "Install guide"));
    assert!(r.has(cx, "C:/Users/x/.keitora/herdr/0.9.2/herdr.exe"));
    r.click(cx, ids::SETTINGS_DEPS_COPY);
    assert_eq!(
        r.notice(cx).map(|t| t.body).as_deref(),
        Some(DETAILS_COPIED)
    );
    r.click(cx, ids::SETTINGS_DEPS_TRY_DIRECT);
    assert_eq!(r.deps_actions(), [install(Some(DepsTier::Direct), false)]);
    // A run: the line shows its stage, and the row's buttons wait.
    r.set_deps(
        cx,
        DepsStatus {
            run: DepsRunState::Running {
                run_id: 9,
                tier: "direct".into(),
                stage: DepsStage::Verifying,
                upgrade: true,
            },
            ..fixtures::section()
        },
    );
    assert!(r.has(cx, "Verifying…"));
    r.mock.clear_log();
    r.click(cx, ids::settings_deps_action("herdr"));
    assert!(r.deps_actions().is_empty(), "disabled while busy");
    assert!(!r.upgrade_open(cx));
}

/// The rows follow the snapshot only while the section shows: once the drawer closes, a
/// run state change reads no doctor rows.
#[gpui::test]
fn the_rows_stop_following_once_the_drawer_closes(cx: &mut TestAppContext) {
    let r = open_section(cx, fixtures::section());
    let running = DepsStatus {
        run: DepsRunState::Running {
            run_id: 4,
            tier: "direct".into(),
            stage: DepsStage::Verifying,
            upgrade: true,
        },
        ..fixtures::section()
    };
    let before = r.mock.doctor_reads();
    r.set_deps(cx, running.clone());
    assert_eq!(r.mock.doctor_reads(), before + 1, "open: the rows follow");
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx));
    cx.run_until_parked();
    let closed = r.mock.doctor_reads();
    r.set_deps(cx, fixtures::section());
    assert_eq!(r.mock.doctor_reads(), closed, "closed: no doctor reads");
}

// ── Accessibility ────────────────────────────────────────────────────────────

/// The dialog's and the section's running lines are statuses named by their progress (a
/// polite live region each), and the section's guide link and row actions are named stops.
#[gpui::test]
fn running_lines_are_statuses_and_controls_named_stops(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open_deps(cx);
    let base = fixtures::too_old(0);
    r.set_deps(cx, base.clone());
    r.set_deps(
        cx,
        DepsStatus {
            run: DepsRunState::Running {
                run_id: 7,
                tier: "direct".into(),
                stage: DepsStage::Downloading,
                upgrade: true,
            },
            ..base
        },
    );
    r.model.update(cx, |v, cx| {
        v.apply(
            vec![Update::DepsProgress(DepsProgressEvent {
                run_id: 7,
                stage: DepsStage::Downloading,
                downloaded: 30,
                total: Some(120),
                line: None,
            })],
            cx,
        )
    });
    r.settle(cx);
    let line = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find(ids::DEPS_UPGRADE_RUNNING)
    });
    assert_eq!(
        (line.role(), line.label()),
        (Some(Role::Status), Some("Downloading 25%…"))
    );

    let r = open_section(cx, fixtures::section());
    let (guide, action) = r.win(cx, |w, cx| {
        w.render_frame(cx);
        (
            w.find(ids::SETTINGS_DEPS_GUIDE),
            w.find(ids::settings_deps_action("herdr")),
        )
    });
    assert_eq!(
        (guide.role(), guide.label(), guide.focused()),
        (Some(Role::Link), Some("Install guide"), Some(false))
    );
    assert_eq!(action.role(), Some(Role::Button));
    assert!(
        action.label().is_some_and(|l| l.ends_with(" herdr")),
        "the action names its tool: {:?}",
        action.label()
    );
    assert_eq!(action.focused(), Some(false), "a stop");
    r.set_deps(
        cx,
        DepsStatus {
            run: DepsRunState::Running {
                run_id: 9,
                tier: "direct".into(),
                stage: DepsStage::Verifying,
                upgrade: true,
            },
            ..fixtures::section()
        },
    );
    let line = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find(ids::SETTINGS_DEPS_RUNNING)
    });
    assert_eq!(
        (line.role(), line.label()),
        (Some(Role::Status), Some("Verifying…"))
    );
    let action = r.win(cx, |w, cx| {
        w.render_frame(cx);
        w.find(ids::settings_deps_action("herdr"))
    });
    assert_eq!(action.disabled(), Some(true), "busy: disabled, still named");
}
