//! The settings drawer in the shell: opened from the rail's footer and a lane's health
//! glyph (no stub reaches the backend), closed by Escape, the backdrop and ✕ with the
//! keyboard given back, the keyboard kept in the drawer across a dialog and a backend
//! event, the theme select and the font row, the Health section, and what a keystroke in
//! the drawer re-renders.

use crate::settings::health_rows::status_json;
use crate::theme::mode::ThemeMode;
use keitora_surfaces::SettingsSection;
use keitora_surfaces::{HealthFinding, Severity};
use keitora_terminal::themes::ThemeKey;

use super::*;
use crate::settings::health::AGE_TICK;
use crate::settings::{Load, SettingsDrawer, PANEL_W};
use crate::store::Update;
use crate::theme::RailTheme;

impl Rig {
    pub(super) fn drawer(&self, cx: &mut TestAppContext) -> Option<Entity<SettingsDrawer>> {
        cx.read(|cx| self.shell.read(cx).settings_drawer().cloned())
    }

    pub(super) fn drawer_open(&self, cx: &mut TestAppContext) -> bool {
        self.drawer(cx).is_some()
    }

    pub(super) fn drawer_focused(&self, cx: &mut TestAppContext) -> bool {
        let Some(d) = self.drawer(cx) else {
            return false;
        };
        self.win(cx, |w, cx| d.read(cx).focus_handle().is_focused(w))
    }

    /// The keyboard is somewhere in the drawer (its select, say).
    pub(super) fn drawer_has_keyboard(&self, cx: &mut TestAppContext) -> bool {
        let Some(d) = self.drawer(cx) else {
            return false;
        };
        self.win(cx, |w, cx| {
            d.read(cx).focus_handle().contains_focused(w, cx)
        })
    }

    pub(super) fn open_settings(&self, cx: &mut TestAppContext, section: SettingsSection) {
        let shell = self.shell.clone();
        self.act(cx, |w, cx| {
            shell.update(cx, |s, cx| s.open_settings(section, w, cx))
        });
        assert!(self.drawer_open(cx));
    }

    pub(super) fn set_health(&self, cx: &mut TestAppContext, findings: Vec<HealthFinding>) {
        self.model
            .update(cx, |r, cx| r.apply(vec![Update::Health(findings)], cx));
        self.settle(cx);
    }

    pub(super) fn group_render_total(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| {
            let rail = self.rail.read(cx);
            rail.model()
                .read(cx)
                .store()
                .props()
                .iter()
                .filter_map(|p| rail.group(&p.group.key))
                .map(|g| g.read(cx).renders())
                .sum()
        })
    }

    /// A frame of the dirty views only (`render_frame` would refresh every view).
    pub(super) fn dirty_frame(&self, cx: &mut TestAppContext) {
        self.win(cx, |w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }
}

/// A window tall enough for the whole drawer, so every section's controls can be clicked.
pub(super) const TALL: f32 = 6000.;

/// The shell in a [`TALL`] window.
pub(super) fn open_tall(cx: &mut TestAppContext, state: StateFile) -> Rig {
    let r = open_terminals_sized(cx, "normal", state, size(px(1000.), px(TALL)), |t| {
        Terminals::Mock(t.clone())
    });
    r.settle(cx);
    r
}

fn finding(project: &str, worktree: &str, check: &str, severity: Severity) -> HealthFinding {
    HealthFinding {
        project: project.into(),
        worktree: worktree.into(),
        check_id: check.into(),
        severity,
        message: format!("{check} is off"),
        detail: serde_json::Value::Null,
        first_seen: 0,
        last_seen: 0,
        occurrences: 2,
        cleared_at: None,
        remedy: String::new(),
        remedy_at: None,
    }
}

/// The footer's settings button opens the drawer at General and a lane's health glyph at
/// Health; neither is a stub any more. Opened again while open, only the section moves.
#[gpui::test]
fn opens_from_the_footer_and_the_health_glyph(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.click(cx, ids::FOOTER_SETTINGS);
    assert!(r.drawer_open(cx));
    assert!(r.drawer_focused(cx), "the drawer takes the keyboard");
    assert!(r.exists(cx, ids::SETTINGS_PANEL));
    let drawer = r.drawer(cx).unwrap();
    assert_eq!(
        cx.read(|cx| drawer.read(cx).section()),
        SettingsSection::General
    );
    r.set_health(cx, vec![finding("my-game", "main", "slow", Severity::Warn)]);
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx));
    r.click(cx, ids::lane_health("my-game", "main"));
    let again = r.drawer(cx).expect("the glyph opens the drawer");
    assert_eq!(
        cx.read(|cx| again.read(cx).section()),
        SettingsSection::Health
    );
    // Opened again while open (the backdrop covers the rail): the same drawer, at General.
    r.open_settings(cx, SettingsSection::General);
    let same = r.drawer(cx).unwrap();
    assert_eq!(same.entity_id(), again.entity_id());
    assert_eq!(
        cx.read(|cx| same.read(cx).section()),
        SettingsSection::General
    );
}

/// Escape, a click on the backdrop and ✕ close the drawer and give the keyboard back to
/// what had it; a click in the panel keeps it open.
#[gpui::test]
fn closes_on_escape_backdrop_and_x_and_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    for close in ["escape", "backdrop", "x"] {
        r.focus_rail(cx);
        r.open_settings(cx, SettingsSection::General);
        assert!(r.drawer_focused(cx), "{close}: focused");
        match close {
            "escape" => r.press(cx, "escape"),
            "backdrop" => {
                // Right of the panel.
                let b = r.bounds_of(cx, ids::SETTINGS_BACKDROP);
                let at = b.origin + point(px(PANEL_W + 100.), px(200.));
                r.click_point(cx, at);
            }
            _ => r.click(cx, ids::SETTINGS_CLOSE),
        }
        assert!(!r.drawer_open(cx), "{close}: closed");
        assert!(
            r.rail_focused(cx),
            "{close}: the rail has the keyboard again"
        );
    }
    // From a pane, back to the pane.
    r.click(cx, ids::STAGE_PANE);
    assert!(r.pane_has_focus(cx));
    r.open_settings(cx, SettingsSection::General);
    r.click(cx, ids::SETTINGS_PANEL);
    assert!(r.drawer_open(cx), "a click in the panel keeps it open");
    r.press(cx, "escape");
    assert!(r.pane_has_focus(cx));
}

/// The drawer is cached at the window's size inside its deferred layer: the backdrop
/// covers the window, the panel is 420 px at the left edge, full height, and nothing
/// under the backdrop takes a click.
#[gpui::test]
fn the_cached_deferred_drawer_covers_the_window(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_settings(cx, SettingsSection::General);
    let window = r.win(cx, |w, _| w.viewport_size());
    let backdrop = r.bounds_of(cx, ids::SETTINGS_BACKDROP);
    assert_eq!(backdrop.origin, Point::default());
    assert_eq!(backdrop.size, window);
    let panel = r.bounds_of(cx, ids::SETTINGS_PANEL);
    assert_eq!(panel.origin, Point::default());
    assert_eq!(panel.size.width, px(PANEL_W));
    assert_eq!(panel.size.height, window.height);
    // A click over the stage closes the drawer and reaches no pane.
    let pane = r.bounds_of(cx, ids::STAGE_PANE);
    let before = r.n_calls(MAIN);
    r.click_point(cx, pane.center());
    assert!(!r.drawer_open(cx));
    assert_eq!(r.n_calls(MAIN), before);
}

/// Drawer → dialog → a backend event shows another lane → the dialog closes: the drawer
/// has the keyboard, not the pane; closing the drawer hands it to the lane shown meanwhile.
#[gpui::test]
fn a_dialog_over_the_drawer_gives_the_keyboard_back_to_the_drawer(cx: &mut TestAppContext) {
    use crate::dialog::confirm::{confirm, ConfirmOptions};
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.open_settings(cx, SettingsSection::General);
    let host = r.win(cx, |w, cx| crate::dialog::Host::for_window(w, cx));
    cx.update(|cx| {
        let ask = confirm(&host, ConfirmOptions::new("Sure?", "b", "Yes"), cx);
        cx.spawn(async move |_| {
            ask.await;
        })
        .detach();
    });
    r.settle(cx);
    assert!(
        r.exists(cx, ids::CONFIRM_OK),
        "the dialog paints over the drawer"
    );
    r.model
        .update(cx, |v, cx| v.jump_to("my-game", "alpha", cx));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
    r.press(cx, "escape");
    assert!(!r.exists(cx, ids::CONFIRM_OK));
    r.settle(cx);
    assert!(r.drawer_open(cx), "Escape closed the dialog only");
    assert!(r.drawer_focused(cx), "the drawer has the keyboard again");
    assert!(!r.pane_has_focus(cx));
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx));
    assert!(r.pane_has_focus(cx), "the lane shown meanwhile has it");
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
}

/// A backend event while the drawer is open (no dialog) leaves it the keyboard, and the
/// lane it showed gets the keyboard on close.
#[gpui::test]
fn a_backend_event_never_moves_the_keyboard_out_of_the_drawer(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_settings(cx, SettingsSection::General);
    r.model
        .update(cx, |v, cx| v.jump_to("my-game", "alpha", cx));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
    assert!(r.drawer_focused(cx));
    r.press(cx, "escape");
    assert!(r.pane_has_focus(cx));
}

/// The help opened over the drawer gives the keyboard back to the drawer, even when a
/// lane was shown under both meanwhile.
#[gpui::test]
fn the_help_over_the_drawer_gives_the_keyboard_back_to_it(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_settings(cx, SettingsSection::General);
    r.open_help(cx);
    assert!(r.help_focused(cx));
    r.model
        .update(cx, |v, cx| v.jump_to("my-game", "alpha", cx));
    r.settle(cx);
    r.press(cx, "escape");
    assert!(!r.help_open(cx));
    assert!(r.drawer_focused(cx));
    r.press(cx, "escape");
    assert!(r.pane_has_focus(cx));
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
}

/// Picking a theme applies it at once (the app's look and the panes' palette) and the
/// shell saves the mode.
#[gpui::test]
fn the_theme_select_applies_and_persists(cx: &mut TestAppContext) {
    let dir = TempDir::new("settings-theme");
    let state = StateFile::at(dir.file());
    let r = open_tall(cx, state.clone());
    r.settle(cx);
    cx.update(|cx| crate::theme::apply(ThemeMode::Dark, true, cx));
    r.settle(cx);
    r.open_settings(cx, SettingsSection::General);
    let drawer = r.drawer(cx).unwrap();
    let appearance = cx.read(|cx| drawer.read(cx).appearance().clone());
    assert_eq!(
        cx.read(|cx| appearance.read(cx).selected_label(cx)),
        Some("Dark")
    );
    assert!(r.texts(cx).iter().any(
        |t| t == "System follows your OS light/dark setting. The named palettes are all dark."
    ));
    // Dark → Light.
    r.click(cx, ids::SETTINGS_THEME);
    r.press(cx, "down");
    r.press(cx, "enter");
    assert!(
        r.drawer_open(cx),
        "Enter in the list never closes the drawer"
    );
    assert_eq!(
        cx.read(|cx| appearance.read(cx).selected_label(cx)),
        Some("Light")
    );
    assert_eq!(cx.read(|cx| RailTheme::of(cx).key), ThemeKey::Light);
    assert_eq!(cx.read(|cx| r.shell.read(cx).terminal_theme().key), "light");
    assert_eq!(state.load_appearance().theme, Some(ThemeMode::Light));
}

/// The font row goes through the shell's zoom: every pane, the HUD, the row; the chords
/// move the row too while the drawer is open.
#[gpui::test]
fn the_font_row_zooms_through_the_shell(cx: &mut TestAppContext) {
    let r = open_tall(cx, StateFile::memory());
    r.open_settings(cx, SettingsSection::General);
    let drawer = r.drawer(cx).unwrap();
    let appearance = cx.read(|cx| drawer.read(cx).appearance().clone());
    let sizes = |r: &Rig, cx: &mut TestAppContext| {
        (
            cx.read(|cx| r.shell.read(cx).font_size()),
            cx.read(|cx| appearance.read(cx).font_size()),
        )
    };
    r.click(cx, ids::SETTINGS_FONT_UP);
    assert_eq!(sizes(&r, cx), (14., 14.));
    assert_eq!(cx.read(|cx| r.shell.read(cx).hud()), Some(14.));
    assert!(r.texts(cx).iter().any(|t| t == "14 px"));
    r.click(cx, ids::SETTINGS_FONT_DOWN);
    r.click(cx, ids::SETTINGS_FONT_DOWN);
    assert_eq!(sizes(&r, cx), (12., 12.));
    r.click(cx, ids::SETTINGS_FONT_RESET);
    assert_eq!(sizes(&r, cx), (13., 13.));
    // A zoom chord typed in the drawer reaches the shell, and the row follows.
    r.press(cx, &chord("="));
    assert_eq!(sizes(&r, cx), (14., 14.));
    assert!(r.drawer_focused(cx));
}

/// Health groups the active findings by project then worktree (app-level first), keeps
/// the cleared ones under a collapsed group, follows the store while open, and copies
/// what `keitora status --json` prints.
#[gpui::test]
fn health_groups_follows_the_store_and_copies(cx: &mut TestAppContext) {
    // Tall enough for the whole section.
    let r = open_terminals_sized(
        cx,
        "normal",
        StateFile::memory(),
        size(px(1000.), px(TALL)),
        |t| Terminals::Mock(t.clone()),
    );
    r.settle(cx);
    r.activate(cx);
    let mut cleared = finding("my-game", "alpha", "old_check", Severity::Info);
    cleared.cleared_at = Some(1);
    let findings = vec![
        finding("", "", "app_check", Severity::Info),
        finding("my-game", "", "project_check", Severity::Error),
        finding("my-game", "main", "lane_check", Severity::Warn),
        cleared,
    ];
    r.set_health(cx, findings.clone());
    r.open_settings(cx, SettingsSection::Health);
    let texts = r.texts(cx);
    for want in [
        "health",
        "app",
        "my-game",
        "project",
        "@main",
        "app_check",
        "lane_check is off",
        "recently cleared (1)",
        "copy as JSON",
    ] {
        assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "no issues"));
    assert!(
        !texts.iter().any(|t| t == "old_check"),
        "cleared starts closed"
    );
    r.click(cx, ids::SETTINGS_HEALTH_CLEARED);
    assert!(r.texts(cx).iter().any(|t| t == "old_check"));
    // Copy.
    r.click(cx, ids::SETTINGS_HEALTH_COPY);
    assert_eq!(r.clipboard(cx), Some(status_json(&findings)));
    assert_eq!(
        r.notice(cx).map(|t| t.body),
        Some("Copied health findings".to_string())
    );
    // The store changes while open: the section follows.
    r.set_health(cx, vec![]);
    let texts = r.texts(cx);
    assert!(texts.iter().any(|t| t == "no issues"), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "app_check"));
}

/// A failed settings read shows in place of the form; Appearance and Health still draw.
#[gpui::test]
fn a_failed_read_leaves_appearance_and_health(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.fail_next_settings_read();
    r.open_settings(cx, SettingsSection::General);
    let drawer = r.drawer(cx).unwrap();
    let error = "failed: injected failure: GetSettings";
    assert_eq!(
        cx.read(|cx| drawer.read(cx).seeded(cx).0),
        Load::Failed(error.into())
    );
    let texts = r.texts(cx);
    for want in [error, "Appearance", "health"] {
        assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
    }
}

/// `Loading…` until the read lands; a good read is kept with the active project it was
/// seeded from.
#[gpui::test]
fn the_read_remembers_the_project_it_seeded_from(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.hold_settings_reads();
    r.open_settings(cx, SettingsSection::General);
    assert!(r.texts(cx).iter().any(|t| t == "Loading…"));
    assert!(r.texts(cx).iter().any(|t| t == "Appearance"));
    r.mock.release_settings_reads();
    r.settle(cx);
    let drawer = r.drawer(cx).unwrap();
    let (loaded, key) = cx.read(|cx| {
        let (load, key) = drawer.read(cx).seeded(cx);
        (matches!(load, Load::Loaded(_)), key)
    });
    assert!(loaded);
    assert_eq!(key.as_deref(), Some("my-game"));
    assert!(!r.texts(cx).iter().any(|t| t == "Loading…"));
}

/// Keys typed in the drawer and a section's own change (the age tick) re-render the
/// drawer only: no rail group, no pane. Terminal output re-renders no drawer section.
#[gpui::test]
fn the_drawer_renders_alone(cx: &mut TestAppContext) {
    // No pulses: a pulse frame re-renders its group on its own.
    cx.update(|cx| cx.set_reduce_motion(true));
    let r = open(cx, "normal");
    r.open_settings(cx, SettingsSection::General);
    r.settle(cx);
    r.dirty_frame(cx);
    let drawer = r.drawer(cx).unwrap();
    let health = cx.read(|cx| drawer.read(cx).health().clone());
    let pane = r.visible(cx).unwrap();
    let typed = |r: &Rig, cx: &mut TestAppContext, keys: &[&'static str]| {
        for key in keys {
            let k = gpui::Keystroke::parse(key).unwrap();
            r.win(cx, |w, cx| {
                w.dispatch_keystroke(k, cx);
            });
            r.dirty_frame(cx);
        }
    };
    // Tab and Shift+Tab cycle inside the drawer (a focus move refreshes the whole window,
    // as anywhere, so they are not counted).
    typed(&r, cx, &["tab", "tab", "shift-tab", "tab"]);
    assert!(r.drawer_has_keyboard(cx), "Tab never leaves the drawer");
    // The window's first key after a focus move refreshes it whatever has the keyboard
    // (a pane too); count from after it.
    typed(&r, cx, &["a"]);
    let (groups, panes) = (
        r.group_render_total(cx),
        cx.read(|cx| pane.read(cx).renders()),
    );
    let (drawn, health_drawn) = (
        cx.read(|cx| drawer.read(cx).renders()),
        cx.read(|cx| health.read(cx).renders()),
    );
    typed(&r, cx, &["a", "b", "c", "backspace"]);
    // A section's own change (as a tick or a toggle makes).
    health.update(cx, |_, cx| cx.notify());
    r.dirty_frame(cx);
    assert!(
        cx.read(|cx| health.read(cx).renders()) > health_drawn,
        "the section drew"
    );
    assert!(cx.read(|cx| drawer.read(cx).renders()) > drawn);
    assert_eq!(r.group_render_total(cx), groups, "no group re-rendered");
    assert_eq!(
        cx.read(|cx| pane.read(cx).renders()),
        panes,
        "no pane re-rendered"
    );
    // Terminal output: the pane draws, the drawer doesn't.
    let (drawn, health_drawn) = (
        cx.read(|cx| drawer.read(cx).renders()),
        cx.read(|cx| health.read(cx).renders()),
    );
    r.term.push_output(MAIN, &["while the drawer is open"]);
    r.catch_up(cx);
    r.dirty_frame(cx);
    assert!(
        cx.read(|cx| pane.read(cx).renders()) > panes,
        "the pane drew"
    );
    assert_eq!(cx.read(|cx| drawer.read(cx).renders()), drawn);
    assert_eq!(cx.read(|cx| health.read(cx).renders()), health_drawn);
    // Typing into a real drawer text field (counted after the focus move's refresh and
    // the first key after it): the field changes, no group or pane draws.
    r.click(cx, ids::SETTINGS_LOG_DAYS);
    r.press(cx, &chord("a"));
    typed(&r, cx, &["1"]);
    let (groups, panes) = (
        r.group_render_total(cx),
        cx.read(|cx| pane.read(cx).renders()),
    );
    typed(&r, cx, &["2", "3", "backspace"]);
    let form = cx.read(|cx| drawer.read(cx).form().clone());
    let log = cx.read(|cx| form.read(cx).project.log_days.read(cx).value().to_string());
    assert_eq!(log, "12");
    assert_eq!(r.group_render_total(cx), groups, "no group re-rendered");
    assert_eq!(
        cx.read(|cx| pane.read(cx).renders()),
        panes,
        "no pane re-rendered"
    );
}

/// Opened at Health in a short window, the body scrolls Health's title to its top; at
/// General it stays at the top.
#[gpui::test]
fn opening_at_health_scrolls_it_into_view(cx: &mut TestAppContext) {
    let r = open_terminals_sized(
        cx,
        "normal",
        StateFile::memory(),
        size(px(1000.), px(360.)),
        |t| Terminals::Mock(t.clone()),
    );
    r.settle(cx);
    r.open_settings(cx, SettingsSection::General);
    let drawer = r.drawer(cx).unwrap();
    let offset = |cx: &mut TestAppContext| cx.read(|cx| drawer.read(cx).scroll_handle().offset());
    assert_eq!(offset(cx).y, px(0.));
    r.open_settings(cx, SettingsSection::Health);
    assert!(offset(cx).y < px(0.), "scrolled down to Health");
    // Its divider at the body's top (`scrollIntoView({ block: "start" })`), the title
    // under the line and its 24 px.
    let body = r.bounds_of(cx, ids::SETTINGS_BODY);
    let health = r.bounds_of(cx, ids::SETTINGS_HEALTH);
    assert!(
        (health.origin.y - body.origin.y - px(25.)).abs() < px(1.),
        "Health's divider at the body's top: {health:?} in {body:?}"
    );
}

/// Opened at Health, the body holds Health at its top through later renders until the
/// user scrolls; then a render leaves the body where the user put it.
#[gpui::test]
fn the_opened_section_holds_until_the_user_scrolls(cx: &mut TestAppContext) {
    let r = open_terminals_sized(
        cx,
        "normal",
        StateFile::memory(),
        size(px(1000.), px(360.)),
        |t| Terminals::Mock(t.clone()),
    );
    r.settle(cx);
    r.open_settings(cx, SettingsSection::Health);
    let drawer = r.drawer(cx).unwrap();
    let offset = |cx: &mut TestAppContext| cx.read(|cx| drawer.read(cx).scroll_handle().offset());
    let held = offset(cx);
    assert!(held.y < px(0.), "scrolled down to Health");
    // Moved away by hand, a render brings Health back.
    cx.read(|cx| {
        (drawer.read(cx).scroll_handle()).set_offset(point(px(0.), px(0.)));
    });
    cx.update(|cx| drawer.update(cx, |_, cx| cx.notify()));
    r.settle(cx);
    assert_eq!(offset(cx), held);
    // The wheel lets go: the next render keeps the user's position.
    let at = r.bounds_of(cx, ids::SETTINGS_BODY).center();
    r.win(cx, |w, cx| {
        w.dispatch_event(
            ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), px(40.))),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    });
    r.settle(cx);
    let scrolled = offset(cx);
    assert_ne!(scrolled, held, "the wheel moved the body");
    cx.update(|cx| drawer.update(cx, |_, cx| cx.notify()));
    r.settle(cx);
    assert_eq!(offset(cx), scrolled);
}

/// With nothing listed, the 30 s tick re-renders nothing.
#[gpui::test]
fn the_tick_is_quiet_with_nothing_listed(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.set_health(cx, vec![]);
    r.open_settings(cx, SettingsSection::Health);
    let drawer = r.drawer(cx).unwrap();
    let health = cx.read(|cx| drawer.read(cx).health().clone());
    r.dirty_frame(cx);
    let before = cx.read(|cx| health.read(cx).renders());
    cx.executor().advance_clock(AGE_TICK);
    cx.run_until_parked();
    r.dirty_frame(cx);
    assert_eq!(cx.read(|cx| health.read(cx).renders()), before);
}

/// While open, the ages re-render every 30 s on their own.
#[gpui::test]
fn the_ages_tick_while_open(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_settings(cx, SettingsSection::Health);
    let drawer = r.drawer(cx).unwrap();
    let health = cx.read(|cx| drawer.read(cx).health().clone());
    let before = cx.read(|cx| health.read(cx).renders());
    cx.executor().advance_clock(AGE_TICK);
    cx.run_until_parked();
    r.dirty_frame(cx);
    assert!(cx.read(|cx| health.read(cx).renders()) > before);
}
