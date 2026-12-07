//! The settings drawer for assistive technology and the keyboard: a modal dialog named
//! `Settings` that takes the keyboard and gives it back, a named ✕, level-2 section
//! headings, switches and toggle buttons in their group, named inputs that say when their
//! value is invalid, read-only fields that are no stops, the health dots named by severity,
//! a polite status line, and Tab through every control in the order it is drawn, kept
//! inside the drawer.

use gpui_kit::test::TestQueryExt;
use gpui_kit::{Bounds, Pixels, Role};
use keitora_surfaces::SettingsSection;
use keitora_surfaces::{HealthFinding, Severity};

use super::*;
use crate::settings::appearance::SEND_F6;
use crate::settings::dispatch::STEP_DESCRIPTION;
use crate::settings::updates::AUTO_CHECK;
use crate::settings::{DAYS_INVALID, HOURS_INVALID};
use crate::store::Update;

/// The drawer open at General in a tall window, so every control is laid out on screen.
fn open_drawer(cx: &mut TestAppContext) -> Rig {
    let r = super::settings::open_tall(cx, StateFile::memory());
    cx.update(|cx| cx.set_reduce_motion(true));
    r.activate(cx);
    r.open_settings(cx, SettingsSection::General);
    r.settle(cx);
    r
}

/// A stop the walk reached: its accessible name (its role's, when unnamed) and bounds.
#[derive(Clone, Debug)]
struct Stop {
    name: String,
    bounds: Bounds<Pixels>,
}

impl Rig {
    fn snap(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> ElementSnapshot {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(id)
        })
    }

    fn by_label(&self, cx: &mut TestAppContext, label: &str) -> Vec<ElementSnapshot> {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find_all_by_label(label)
        })
    }

    /// The observed element that has the keyboard, if one does.
    fn focused_stop(&self, cx: &mut TestAppContext) -> Option<Stop> {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            let panel = gpui::ElementId::from(ids::SETTINGS_PANEL);
            w.elements()
                .into_iter()
                // The panel's controls (the backdrop's own handle isn't observed).
                .filter(|e| e.path().contains(&panel) && e.path().last() != Some(&panel))
                .filter(|e| e.focused() == Some(true))
                // The innermost: an input's frame and its editor both say focused.
                .min_by_key(|e| {
                    let b = e.bounds();
                    (f32::from(b.size.width) * f32::from(b.size.height)) as i64
                })
                .map(|e| Stop {
                    name: e
                        .label()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("{:?}", e.role())),
                    bounds: e.bounds(),
                })
        })
    }

    /// Replace the text of the input under `id` (a click focuses it).
    fn retype(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>, text: &str) {
        self.click(cx, id);
        self.press(cx, &chord("a"));
        self.press(cx, "backspace");
        let text = text.to_string();
        self.act(cx, move |w, cx| w.input(&text, cx));
    }
}

type ElementSnapshot = gpui_kit::test::ElementSnapshot;

/// Whether `b` comes after `a` in reading order: on a lower row, or on the same row to its
/// right.
fn reads_after(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    let next_row = b.center().y >= a.bottom();
    let same_row = b.top() < a.bottom() && b.bottom() > a.top();
    next_row || (same_row && b.left() >= a.right())
}

// ── 1. The drawer is a named modal dialog with the keyboard ─────────────────────

/// The panel is a dialog named `Settings`. Opened from the rail's settings button by the
/// keyboard, the drawer takes the keyboard; Escape gives it back to that button.
#[gpui::test]
fn the_drawer_is_a_named_dialog_that_takes_and_returns_the_keyboard(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let settings = cx.read(|cx| r.rail.read(cx).chrome_focus(cx).1[0].clone());
    r.act(cx, |w, cx| w.focus(&settings, cx));
    r.press(cx, "enter");
    assert!(r.drawer_open(cx), "Enter on the settings button opens it");
    assert!(r.drawer_focused(cx), "the drawer takes the keyboard");
    let panel = r.snap(cx, ids::SETTINGS_PANEL);
    assert_eq!(
        (panel.role(), panel.label()),
        (Some(Role::Dialog), Some("Settings"))
    );
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx));
    assert!(
        r.win(cx, |w, _| settings.is_focused(w)),
        "the keyboard is back on the settings button"
    );
}

// ── 2. The ✕ ─────────────────────────────────────────────────────────────────

/// The ✕ is a button named `Close settings`, the first keyboard stop; Enter on it closes.
#[gpui::test]
fn the_close_button_is_named_and_the_first_stop(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    let close = r.snap(cx, ids::SETTINGS_CLOSE);
    assert_eq!(
        (close.role(), close.label()),
        (Some(Role::Button), Some("Close settings"))
    );
    assert_eq!(close.focused(), Some(false));
    r.press(cx, "tab");
    assert_eq!(r.snap(cx, ids::SETTINGS_CLOSE).focused(), Some(true));
    r.press(cx, "enter");
    assert!(!r.drawer_open(cx), "Enter on the ✕ closes the drawer");
}

// ── 3. Section headings ──────────────────────────────────────────────────────

/// Every section's title is a heading named as written (its uppercase is only drawn).
#[gpui::test]
fn every_section_title_is_a_heading(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    for (section, name) in [
        (ids::SETTINGS_PROJECT, "Project · my-game"),
        (ids::SETTINGS_APPEARANCE, "Appearance"),
        (ids::SETTINGS_USER, "User"),
        (ids::SETTINGS_DAEMON, "Daemon"),
        (ids::SETTINGS_UPDATES, "Updates"),
        (ids::SETTINGS_AGENTS, "agent cli updates"),
        (ids::SETTINGS_DEPS, "Dependencies"),
        (ids::SETTINGS_HEALTH, "health"),
    ] {
        let h = r.snap(cx, ids::settings_heading(section));
        assert_eq!((h.role(), h.label()), (Some(Role::Heading), Some(name)));
    }
    let claude = r.snap(cx, ids::settings_heading(&ids::settings_provider("claude")));
    assert_eq!(claude.role(), Some(Role::Heading));
}

// ── 4. Switches and toggle buttons ───────────────────────────────────────────

/// The auto-check and autonomy toggles are switches named by their rows, their state
/// toggled; the Default CLI buttons are toggle buttons in a group named `Default CLI`, the
/// unavailable one disabled.
#[gpui::test]
fn toggles_are_switches_and_the_default_cli_a_group(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    let auto = r.snap(cx, ids::SETTINGS_UPDATES_AUTO);
    assert_eq!(
        (auto.role(), auto.label()),
        (Some(Role::Switch), Some(AUTO_CHECK))
    );
    let was = auto.checked().expect("the switch says its state");
    r.click(cx, ids::SETTINGS_UPDATES_AUTO);
    assert_eq!(r.snap(cx, ids::SETTINGS_UPDATES_AUTO).checked(), Some(!was));

    let f6 = r.snap(cx, ids::SETTINGS_SEND_F6);
    assert_eq!((f6.role(), f6.label()), (Some(Role::Switch), Some(SEND_F6)));
    assert_eq!(f6.checked(), Some(false), "off by default");
    r.click(cx, ids::SETTINGS_SEND_F6);
    assert_eq!(r.snap(cx, ids::SETTINGS_SEND_F6).checked(), Some(true));

    let autonomy = ids::settings_autonomy("claude");
    let s = r.snap(cx, autonomy.clone());
    assert_eq!(s.role(), Some(Role::Switch));
    let on = s.checked().expect("the switch says its state");
    r.click(cx, autonomy.clone());
    assert_eq!(r.snap(cx, autonomy).checked(), Some(!on));

    let group = r.snap(cx, ids::SETTINGS_DEFAULT_CLI);
    assert_eq!(
        (group.role(), group.label()),
        (Some(Role::Group), Some("Default CLI"))
    );
    let claude = r.snap(cx, ids::settings_default_cli("claude"));
    assert!(
        claude.path().starts_with(group.path()),
        "the buttons are in the group"
    );
    let pressed: Vec<_> = ["claude", "codex", "antigravity"]
        .into_iter()
        .map(|c| r.snap(cx, ids::settings_default_cli(c)).checked())
        .collect();
    assert_eq!(
        pressed.iter().filter(|p| **p == Some(true)).count(),
        1,
        "one pressed: {pressed:?}"
    );
    assert!(
        pressed.iter().all(Option::is_some),
        "each says pressed or not"
    );
    let agy = r.snap(cx, ids::settings_default_cli("antigravity"));
    assert_eq!(agy.disabled(), Some(true), "not found: disabled");
    assert_eq!(
        agy.focused(),
        Some(false),
        "a disabled control stays a stop"
    );
}

// ── 5. Number fields ─────────────────────────────────────────────────────────

/// The days and hours fields are named inputs; a value that isn't a whole number says so
/// in the field's description, and a valid one says nothing.
#[gpui::test]
fn number_fields_are_named_and_say_when_invalid(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    for (id, name) in [
        (ids::SETTINGS_ARCHIVE_DAYS, "Archive days"),
        (ids::SETTINGS_LOG_DAYS, "Log retention days"),
    ] {
        let field = &r.by_label(cx, name)[0];
        assert_eq!(field.role(), Some(Role::TextInput));
        assert_eq!(field.description(), None, "{name}: seeded valid");
        r.retype(cx, id, "1.5");
        assert_eq!(
            r.by_label(cx, name)[0].description(),
            Some(DAYS_INVALID),
            "{name}"
        );
        r.retype(cx, id, "7");
        assert_eq!(r.by_label(cx, name)[0].description(), None, "{name}");
    }
    let hours = crate::settings::agents::HOURS_LABEL;
    r.retype(cx, ids::SETTINGS_AGENTS_HOURS, "abc");
    assert_eq!(r.by_label(cx, hours)[0].description(), Some(HOURS_INVALID));
    r.retype(cx, ids::SETTINGS_AGENTS_HOURS, "12");
    assert_eq!(r.by_label(cx, hours)[0].description(), None);
    // Every other text field is named too: the paths and a dispatch step, which says how
    // to move it.
    assert_eq!(r.by_label(cx, "Worktrees directory").len(), 1);
    assert_eq!(r.by_label(cx, "Claude path (user default)").len(), 1);
    r.click(cx, ids::settings_step_add("claude"));
    let step = r.by_label(cx, "Dispatch step 1");
    assert!(!step.is_empty());
    assert_eq!(step[0].description(), Some(STEP_DESCRIPTION));
}

// ── 6. Read-only fields ──────────────────────────────────────────────────────

/// The project's name, task DB path and worktrees are read-only text fields, named and
/// carrying their value, and never keyboard stops.
#[gpui::test]
fn read_only_fields_are_labelled_and_no_stops(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    let name = r.snap(cx, ids::settings_readonly("name"));
    assert_eq!(
        (name.role(), name.label(), name.value()),
        (Some(Role::TextInput), Some("Name"), Some("my-game"))
    );
    for key in ["db", "worktrees"] {
        let f = r.snap(cx, ids::settings_readonly(key));
        assert_eq!(f.role(), Some(Role::TextInput), "{key}");
        assert!(f.value().is_some_and(|v| !v.is_empty()), "{key}");
        assert_eq!(f.focused(), None, "{key}: no focus handle at all");
    }
    assert_eq!(name.focused(), None);
}

// ── 7. Health ────────────────────────────────────────────────────────────────

fn finding(worktree: &str, check: &str, severity: Severity) -> HealthFinding {
    HealthFinding {
        project: "my-game".into(),
        worktree: worktree.into(),
        check_id: check.into(),
        severity,
        message: format!("{check} is off"),
        detail: serde_json::Value::Null,
        first_seen: 0,
        last_seen: 0,
        occurrences: 1,
        cleared_at: None,
        remedy: String::new(),
        remedy_at: None,
    }
}

/// Each finding's dot is named by its severity (React's `aria-label={f.severity}`).
#[gpui::test]
fn health_dots_are_named_by_severity(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    r.model.update(cx, |v, cx| {
        v.apply(
            vec![Update::Health(vec![
                finding("main", "slow", Severity::Warn),
                finding("alpha", "gone", Severity::Error),
                finding("bravo", "note", Severity::Info),
            ])],
            cx,
        )
    });
    r.settle(cx);
    for (wt, check, name) in [
        ("main", "slow", "warn"),
        ("alpha", "gone", "error"),
        ("bravo", "note", "info"),
    ] {
        let row = ids::health_row("my-game", wt, check);
        let dot = r.snap(cx, ids::settings_health_dot(&row));
        assert_eq!((dot.role(), dot.label()), (Some(Role::Image), Some(name)));
    }
}

// ── 8 (drawer part). The update check's status ───────────────────────────────

/// The Updates section's status line is a status named by its text.
#[gpui::test]
fn the_update_status_line_is_a_status(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    let s = r.snap(cx, ids::SETTINGS_UPDATES_STATUS);
    assert_eq!(s.role(), Some(Role::Status));
    assert!(s.label().is_some_and(|l| !l.is_empty()));
}

// ── 9. Tab order and the trap ────────────────────────────────────────────────

/// Tab from the drawer reaches every control in reading order, starting at the ✕, and
/// wraps back to it without ever leaving the drawer; Shift+Tab walks the same stops
/// backwards. The read-only fields are never reached.
#[gpui::test]
fn tab_reaches_every_control_in_reading_order_and_stays_inside(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    let mut stops: Vec<Stop> = Vec::new();
    for _ in 0..200 {
        r.press(cx, "tab");
        assert!(
            r.drawer_has_keyboard(cx),
            "Tab left the drawer after {stops:?}"
        );
        let stop = r
            .focused_stop(cx)
            .unwrap_or_else(|| panic!("Tab reached no observed control after {stops:?}"));
        if stops.first().is_some_and(|f| f.name == stop.name) {
            break;
        }
        stops.push(stop);
    }
    let names: Vec<&str> = stops.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.first(), Some(&"Close settings"), "{names:?}");
    for want in [
        "Re-discover worktrees",
        "Worktrees directory",
        "Archive days",
        "Log retention days",
        "Diff base (default)",
        "Save project",
        "Update project file",
        "Theme",
        "Decrease terminal font size",
        "Increase terminal font size",
        "Reset terminal font size",
        SEND_F6,
        "Claude",
        "Save user",
        "Active project",
        "Remove proj",
        "Add project…",
        "Claude path (user default)",
        "Restart daemon",
        AUTO_CHECK,
        "Check now",
        crate::settings::agents::HOURS_LABEL,
        "check now",
        "Re-check",
        "copy as JSON",
    ] {
        assert!(names.contains(&want), "{want} not reached: {names:?}");
    }
    for never in ["Name", "Task DB path", "Worktrees (managed from the rail)"] {
        assert!(!names.contains(&never), "{never} is no stop");
    }
    for pair in stops.windows(2) {
        assert!(
            reads_after(&pair[0].bounds, &pair[1].bounds),
            "{} → {} out of reading order ({:?} → {:?})",
            pair[0].name,
            pair[1].name,
            pair[0].bounds,
            pair[1].bounds
        );
    }
    // Backwards: from the ✕, Shift+Tab wraps to the last stop.
    r.press(cx, "shift-tab");
    let last = r.focused_stop(cx).unwrap();
    assert_eq!(Some(last.name.as_str()), names.last().copied());
    assert!(r.drawer_has_keyboard(cx));
}

/// A control that goes away with the keyboard on it (Remove turning into Confirm / Cancel)
/// hands the keyboard to the drawer, so Escape still closes it.
#[gpui::test]
fn a_control_that_goes_hands_the_keyboard_to_the_drawer(cx: &mut TestAppContext) {
    let r = open_drawer(cx);
    let remove = ids::settings_remove("proj");
    let handle = {
        let d = r.drawer(cx).unwrap();
        // Walk to Remove proj.
        let mut found = None;
        for _ in 0..200 {
            r.press(cx, "tab");
            if r.focused_stop(cx).is_some_and(|s| s.name == "Remove proj") {
                found = Some(());
                break;
            }
        }
        found.expect("Tab reaches Remove proj");
        cx.read(|cx| d.read(cx).focus_handle().clone())
    };
    assert_eq!(r.snap(cx, remove.clone()).focused(), Some(true));
    r.press(cx, "enter");
    assert!(r.exists(cx, ids::settings_remove_confirm("proj")));
    assert!(
        r.win(cx, |w, _| handle.is_focused(w)),
        "the drawer has the keyboard back"
    );
    r.press(cx, "escape");
    assert!(!r.drawer_open(cx), "Escape still closes it");
}
