//! The macOS app menu, the platform's default menu bar (`Menu::default` with "Check for
//! Updates…" after About): App (About, Check for Updates…, Services, Hide, Hide Others, Quit),
//! File (Close Window), Edit (Undo, Redo, Cut, Copy, Paste, Select All), View (Enter Full
//! Screen) and Window (Minimize, Zoom, Close Window). About opens the system's own About panel,
//! which reads the name, version and icon from the app's Info.plist.
//!
//! The menu is built on every platform (so its tests run anywhere) and installed only on
//! macOS. Quit and Close Window ask the window's close guard, so the stop-sessions question
//! still asks; Edit's items are the text inputs' own actions, enabled in a text field; the
//! rest are GPUI's app and window calls.

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{actions, App, Menu, MenuItem, OsAction, SystemMenuType};

actions!(
    keitora_menu,
    [
        About,
        CheckForUpdates,
        Hide,
        HideOthers,
        Quit,
        CloseWindow,
        ToggleFullScreen,
        Minimize,
        Zoom
    ]
);

/// The menu bar, for the app named `app`.
pub fn menus(app: &str) -> Vec<Menu> {
    vec![
        Menu::new(app.to_string()).items([
            MenuItem::action(format!("About {app}"), About),
            MenuItem::separator(),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(format!("Hide {app}"), Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {app}"), Quit),
        ]),
        Menu::new("File").items([MenuItem::action("Close Window", CloseWindow)]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([MenuItem::action("Enter Full Screen", ToggleFullScreen)]),
        // A top-level menu named "Window" is the app's Windows menu on macOS.
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
    ]
}

/// The shortcuts `install` binds, by the item they belong to (a menu item's key equivalent is
/// its action's binding): the tests keep the two in step.
#[cfg(test)]
pub const SHORTCUTS: [(&str, &str); 6] = [
    ("cmd-q", "Quit"),
    ("cmd-h", "Hide"),
    ("alt-cmd-h", "Hide Others"),
    ("cmd-m", "Minimize"),
    ("cmd-w", "Close Window"),
    ("ctrl-cmd-f", "Enter Full Screen"),
];

/// Register the menu's actions app-wide (a menu item is enabled only while its action has a
/// handler). An action dispatched to the window in front runs while that window is being
/// updated, so anything that updates a window is deferred until it is done.
pub fn handle(cx: &mut App) {
    cx.on_action(|_: &About, cx| cx.defer(|_| about_panel()));
    cx.on_action(|_: &CheckForUpdates, cx| {
        let Some(store) = crate::updates::store_opt(cx) else {
            return;
        };
        // As Settings' Check now: not while unsupported, installing or already checking.
        if store.read(cx).can_check() {
            store.update(cx, |s, cx| s.check(cx));
        }
    });
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.defer(|cx| crate::shell::close::request_close(cx, None)));
    cx.on_action(|_: &CloseWindow, cx| {
        cx.defer(|cx| {
            if let Some(front) = cx.active_window() {
                crate::shell::close::request_close(cx, Some(front));
            }
        })
    });
    cx.on_action(|_: &ToggleFullScreen, cx| on_active(cx, |w| w.toggle_fullscreen()));
    cx.on_action(|_: &Minimize, cx| on_active(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| on_active(cx, |w| w.zoom_window()));
}

/// The system's standard About panel (macOS); nothing elsewhere.
fn about_panel() {
    #[cfg(target_os = "macos")]
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None);
    }
}

/// Run `f` on the window in front, once the action's own update of it is done.
fn on_active(cx: &mut App, f: impl FnOnce(&mut gpui_kit::Window) + 'static) {
    cx.defer(|cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, w, _| f(w));
        }
    });
}

/// Install the menu bar and its shortcuts (macOS).
#[cfg(target_os = "macos")]
pub fn install(cx: &mut App) {
    use gpui_kit::KeyBinding;
    handle(cx);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]);
    cx.set_menus(menus(crate::shell::identity::APP_NAME));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(m: &Menu) -> Vec<String> {
        m.items
            .iter()
            .map(|i| match i {
                MenuItem::Separator => "—".to_string(),
                MenuItem::Submenu(s) => s.name.to_string(),
                MenuItem::SystemMenu(s) => s.name.to_string(),
                MenuItem::Action { name, .. } => name.to_string(),
            })
            .collect()
    }

    #[test]
    fn the_menu_bar_is_the_default_one_with_about_first() {
        let m = menus("Keitora");
        let tops: Vec<String> = m.iter().map(|m| m.name.to_string()).collect();
        assert_eq!(tops, ["Keitora", "File", "Edit", "View", "Window"]);
        assert_eq!(
            names(&m[0]),
            [
                "About Keitora",
                "—",
                "Check for Updates…",
                "—",
                "Services",
                "—",
                "Hide Keitora",
                "Hide Others",
                "—",
                "Quit Keitora"
            ]
        );
        assert_eq!(names(&m[1]), ["Close Window"]);
        assert_eq!(
            names(&m[2]),
            ["Undo", "Redo", "—", "Cut", "Copy", "Paste", "Select All"]
        );
        assert_eq!(names(&m[3]), ["Enter Full Screen"]);
        assert_eq!(names(&m[4]), ["Minimize", "Zoom", "—", "Close Window"]);
    }

    #[test]
    fn every_shortcut_belongs_to_a_menu_item() {
        let all: Vec<String> = menus("App").iter().flat_map(names).collect();
        for (_, item) in SHORTCUTS {
            assert!(
                all.iter()
                    .any(|n| n == item || n.starts_with(&format!("{item} "))),
                "{item}"
            );
        }
    }
}

#[cfg(test)]
mod handler_tests {
    use gpui::TestAppContext;
    use keitora_demo::{Action, Demo};

    use super::*;

    // Check for Updates… runs the updates store's manual check against the backend.
    #[gpui::test]
    fn check_for_updates_asks_the_backend(cx: &mut TestAppContext) {
        let mock = Demo::new(
            keitora_demo::Scenario::named("normal").unwrap(),
            std::sync::Arc::new(keitora_surfaces::ManualTimer::new()),
        );
        cx.update(|cx| {
            gpui_kit::init(cx);
            let updater: std::sync::Arc<dyn keitora_surfaces::Updates> =
                std::sync::Arc::new(mock.clone());
            crate::updates::init(updater, cx);
            handle(cx);
            cx.dispatch_action(&CheckForUpdates);
        });
        cx.run_until_parked();
        assert!(mock
            .action_log()
            .iter()
            .any(|l| matches!(l.action, Action::UpdateCheck)));
    }
}
