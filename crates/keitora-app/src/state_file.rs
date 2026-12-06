//! The app's only state file, `state.json` in its data folder (`shell::identity`): which rail
//! groups are open (`"expanded": [...]`; `null` until something was stored, which is the
//! first-run signal that seeds the active project open), the terminal font size
//! (`"termFontSize"`), the theme mode (`"theme"`, React's stored values), the board's "show done" (`"boardShowDone"`), whether the task
//! inspector is collapsed when nothing is selected (`"inspectorCollapsed"`), the window's saved
//! placement (`"window"`), the diff view's mode and whitespace toggles (`"diffSbs"`,
//! `"diffHideWs"`), and two read-only settings set by hand until there is a settings page:
//! the terminal's history window (`"terminal.snapshot_history_rows"`) and whether the app
//! checks for its own updates in the background (`"updates.auto_check"`). Nothing else goes
//! here: the project order belongs to the backend. Each save rewrites only its own key and
//! keeps the others.
//!
//! The path is injected, so tests write to a temp dir and never touch the real file.

use std::path::{Path, PathBuf};

use crate::rail::expand::is_stored_expanded;
use crate::shell::window_state::rules::SavedWindow;
use crate::theme::mode::ThemeMode;
use keitora_terminal::archive_setting::{
    snapshot_history_rows_from_stored, SNAPSHOT_HISTORY_ROWS_KEY,
};
use keitora_terminal::font_size::font_size_from_stored;

pub const FILE_NAME: &str = "state.json";
/// The state file of a real-backend run on the live home, apart from the mock runs'.
pub const LIVE_FILE_NAME: &str = "state-live.json";
/// The terminal font size's key (the earlier TypeScript app's `localStorage` name).
pub const FONT_SIZE_KEY: &str = "termFontSize";
/// The theme mode (the earlier TypeScript app's `keitora.theme`).
pub const THEME_KEY: &str = "theme";
/// The board's "show done" toggle (the earlier TypeScript app's `keitora.board.showDone`).
pub const SHOW_DONE_KEY: &str = "boardShowDone";
/// The task inspector collapsed (React's `keitora:inspectorCollapsed`).
pub const INSPECTOR_COLLAPSED_KEY: &str = "inspectorCollapsed";
/// The window's saved state (`crate::shell::window_state::rules::SavedWindow`).
pub const WINDOW_KEY: &str = "window";
/// The diff view's side-by-side toggle (React's `keitora:diffSbs`).
pub const DIFF_SBS_KEY: &str = "diffSbs";
/// The diff view's "Hide whitespace" (React's `keitora:diffHideWs`).
pub const DIFF_HIDE_WS_KEY: &str = "diffHideWs";
/// Background update checks (the settings page's "check for updates automatically").
pub const AUTO_CHECK_KEY: &str = "updates.auto_check";
/// F6 and Shift+F6 go to a focused pane's program instead of moving between regions.
pub const SEND_F6_KEY: &str = "terminal.send_f6";

/// What the app draws with, as stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Appearance {
    pub font_size: f32,
    /// `None` when nothing valid is stored.
    pub theme: Option<ThemeMode>,
    /// "Send F6 to terminal"; off when nothing valid is stored.
    pub send_f6: bool,
}

/// The bool stored at `key` of the parsed file, else `default` (no file, no key, or not a
/// bool).
fn bool_at(v: Option<&serde_json::Value>, key: &str, default: bool) -> bool {
    v.and_then(|v| v.get(key))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(default)
}

/// Where the expanded groups are kept; `None` keeps them in memory only.
#[derive(Clone, Debug, Default)]
pub struct StateFile {
    path: Option<PathBuf>,
}

impl StateFile {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        StateFile {
            path: Some(path.into()),
        }
    }

    /// No file: nothing is loaded or saved.
    pub fn memory() -> Self {
        StateFile { path: None }
    }

    /// The stored open groups, or `None` when nothing valid was stored yet (no file, an
    /// unreadable one, or a value that is not a list of keys).
    pub fn load(&self) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(self.path.as_ref()?).ok()?;
        parse(&text)
    }

    /// Store the open groups. `None` (never stored) writes nothing.
    pub fn save(&self, expanded: &Option<Vec<String>>) -> std::io::Result<()> {
        let Some(keys) = expanded.as_ref() else {
            return Ok(());
        };
        self.save_key("expanded", serde_json::json!(keys))
    }

    /// The whole file, parsed; `None` when there is none or it isn't JSON.
    fn read_value(&self) -> Option<serde_json::Value> {
        let text = std::fs::read_to_string(self.path.as_ref()?).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The terminal font size, the theme mode and "Send F6 to terminal", in one read of the
    /// file.
    pub fn load_appearance(&self) -> Appearance {
        let v = self.read_value();
        let get = |k: &str| v.as_ref().and_then(|v| v.get(k));
        Appearance {
            font_size: font_size_from_stored(get(FONT_SIZE_KEY)),
            theme: get(THEME_KEY)
                .and_then(serde_json::Value::as_str)
                .and_then(ThemeMode::parse),
            send_f6: bool_at(v.as_ref(), SEND_F6_KEY, false),
        }
    }

    /// Store "Send F6 to terminal" (the drawer's switch).
    pub fn save_send_f6(&self, on: bool) -> std::io::Result<()> {
        self.save_key(SEND_F6_KEY, serde_json::json!(on))
    }

    /// Store the theme mode.
    pub fn save_theme(&self, mode: ThemeMode) -> std::io::Result<()> {
        self.save_key(THEME_KEY, serde_json::json!(mode.as_str()))
    }

    /// Whether anything is saved: false for a run that keeps its state in memory.
    pub fn persists(&self) -> bool {
        self.path.is_some()
    }

    /// The stored terminal font size, clamped; the default when nothing valid is stored.
    #[cfg(test)]
    pub fn load_font_size(&self) -> f32 {
        let v = self.read_value();
        font_size_from_stored(v.as_ref().and_then(|v| v.get(FONT_SIZE_KEY)))
    }

    /// Store the terminal font size.
    pub fn save_font_size(&self, size: f32) -> std::io::Result<()> {
        self.save_key(FONT_SIZE_KEY, serde_json::json!(size))
    }

    /// The terminal's history window (`terminal.snapshot_history_rows`): rows of
    /// history a pane's stream asks for beyond its screen, clamped to `0..=10_000`;
    /// 500 when nothing valid is stored.
    pub fn load_snapshot_history_rows(&self) -> u16 {
        let v = self.read_value();
        snapshot_history_rows_from_stored(v.as_ref().and_then(|v| v.get(SNAPSHOT_HISTORY_ROWS_KEY)))
    }

    /// Whether the app checks for its own updates in the background; on when nothing valid
    /// is stored. Read before each scheduled check, so a change applies without a restart.
    pub fn load_auto_check(&self) -> bool {
        self.load_bool(AUTO_CHECK_KEY, true)
    }

    /// Store whether the app checks for its own updates (the settings drawer's toggle).
    pub fn save_auto_check(&self, on: bool) -> std::io::Result<()> {
        self.save_key(AUTO_CHECK_KEY, serde_json::json!(on))
    }

    /// The board's stored "show done"; off when nothing valid is stored.
    pub fn load_show_done(&self) -> bool {
        self.load_bool(SHOW_DONE_KEY, false)
    }

    /// Store the board's "show done".
    pub fn save_show_done(&self, on: bool) -> std::io::Result<()> {
        self.save_key(SHOW_DONE_KEY, serde_json::json!(on))
    }

    /// Whether the task inspector is collapsed when no task is selected.
    pub fn load_inspector_collapsed(&self) -> bool {
        self.load_bool(INSPECTOR_COLLAPSED_KEY, false)
    }

    /// Store the inspector's collapse preference.
    pub fn save_inspector_collapsed(&self, on: bool) -> std::io::Result<()> {
        self.save_key(INSPECTOR_COLLAPSED_KEY, serde_json::json!(on))
    }

    /// The window's saved position, size, maximised state and monitor; `None` when
    /// nothing valid is stored.
    pub fn load_window(&self) -> Option<SavedWindow> {
        SavedWindow::from_json(self.read_value()?.get(WINDOW_KEY)?)
    }

    /// Store the window's state.
    pub fn save_window(&self, w: &SavedWindow) -> std::io::Result<()> {
        let v = serde_json::to_value(w).map_err(std::io::Error::other)?;
        self.save_key(WINDOW_KEY, v)
    }

    /// The diff view's side-by-side mode; on when nothing valid is stored (React's default).
    pub fn load_diff_sbs(&self) -> bool {
        self.load_bool(DIFF_SBS_KEY, true)
    }

    pub fn save_diff_sbs(&self, on: bool) -> std::io::Result<()> {
        self.save_key(DIFF_SBS_KEY, serde_json::json!(on))
    }

    /// The diff view's "Hide whitespace"; on when nothing valid is stored.
    pub fn load_diff_hide_ws(&self) -> bool {
        self.load_bool(DIFF_HIDE_WS_KEY, true)
    }

    pub fn save_diff_hide_ws(&self, on: bool) -> std::io::Result<()> {
        self.save_key(DIFF_HIDE_WS_KEY, serde_json::json!(on))
    }

    fn load_bool(&self, key: &str, default: bool) -> bool {
        bool_at(self.read_value().as_ref(), key, default)
    }

    /// Set each of `values` only where the file doesn't hold that key yet, keeping the
    /// others, in one read and at most one write. An existing file that isn't a JSON
    /// object is never rewritten: that is an error. Returns how many keys it wrote.
    pub fn put_absent(&self, values: &[(&str, serde_json::Value)]) -> std::io::Result<usize> {
        let Some(path) = self.path.as_ref() else {
            return Ok(0);
        };
        let invalid = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
        let mut obj = match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(serde_json::Value::Object(m)) => m,
                Ok(_) => return Err(invalid("not a JSON object".into())),
                Err(e) => return Err(invalid(e.to_string())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
            Err(e) => return Err(e),
        };
        let mut wrote = 0;
        for (k, v) in values {
            if !obj.contains_key(*k) {
                obj.insert((*k).to_string(), v.clone());
                wrote += 1;
            }
        }
        if wrote > 0 {
            write_object(path, obj)?;
        }
        Ok(wrote)
    }

    /// Set one key of the file, keeping the others (an unreadable file starts over).
    fn save_key(&self, key: &str, value: serde_json::Value) -> std::io::Result<()> {
        let Some(path) = self.path.as_ref() else {
            return Ok(());
        };
        let mut obj = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| match v {
                serde_json::Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        obj.insert(key.to_string(), value);
        write_object(path, obj)
    }
}

/// Write `obj` as the file at `path`: beside it, then renamed, so a crash never leaves half
/// a file.
fn write_object(
    path: &Path,
    obj: serde_json::Map<String, serde_json::Value>,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(obj))
        .map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// The open groups from the file's text, when it holds a valid list.
pub fn parse(text: &str) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let expanded = v.get("expanded");
    if !is_stored_expanded(expanded) {
        return None;
    }
    serde_json::from_value(expanded?.clone()).ok()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh, empty temp directory for one test, removed on drop.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(tag: &str) -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "keitora-app-test-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        pub fn file(&self) -> PathBuf {
            self.0.join("app").join(FILE_NAME)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn keys(v: &[&str]) -> Option<Vec<String>> {
        Some(v.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn a_missing_file_is_never_stored() {
        let dir = TempDir::new("missing");
        assert_eq!(StateFile::at(dir.file()).load(), None);
        assert_eq!(StateFile::memory().load(), None);
    }

    #[test]
    fn save_then_load_round_trips_and_creates_the_folder() {
        let dir = TempDir::new("roundtrip");
        let f = StateFile::at(dir.file());
        f.save(&keys(&["my-game", "proj"])).unwrap();
        assert_eq!(f.load(), keys(&["my-game", "proj"]));
        f.save(&keys(&[])).unwrap();
        assert_eq!(f.load(), keys(&[]));
        assert!(!dir.file().with_extension("json.tmp").exists());
    }

    #[test]
    fn never_stored_writes_nothing() {
        let dir = TempDir::new("none");
        StateFile::at(dir.file()).save(&None).unwrap();
        assert!(!dir.file().exists());
        StateFile::memory().save(&keys(&["a"])).unwrap();
    }

    #[test]
    fn show_done_round_trips_beside_the_other_keys() {
        let dir = TempDir::new("show-done");
        let f = StateFile::at(dir.file());
        assert!(!f.load_show_done(), "off before anything is stored");
        f.save(&keys(&["proj"])).unwrap();
        f.save_show_done(true).unwrap();
        assert!(f.load_show_done());
        assert_eq!(f.load(), keys(&["proj"]), "saving it keeps the groups");
        std::fs::write(dir.file(), r#"{"boardShowDone": "yes"}"#).unwrap();
        assert!(!f.load_show_done(), "a non-boolean reads as off");
        StateFile::memory().save_show_done(true).unwrap();
        assert!(!StateFile::memory().load_show_done());
    }

    // The history window is read from its own key, clamped, and defaults to 500
    // without a file, without the key, or with garbage.
    #[test]
    fn the_history_window_is_read_clamped_with_a_default() {
        let dir = TempDir::new("history-rows");
        let f = StateFile::at(dir.file());
        assert_eq!(f.load_snapshot_history_rows(), 500, "no file");
        f.save_font_size(14.0).unwrap();
        assert_eq!(f.load_snapshot_history_rows(), 500, "no key");
        std::fs::write(dir.file(), r#"{"terminal.snapshot_history_rows": 2000}"#).unwrap();
        assert_eq!(f.load_snapshot_history_rows(), 2000);
        std::fs::write(dir.file(), r#"{"terminal.snapshot_history_rows": 50000}"#).unwrap();
        assert_eq!(f.load_snapshot_history_rows(), 10_000);
        std::fs::write(dir.file(), r#"{"terminal.snapshot_history_rows": -3}"#).unwrap();
        assert_eq!(f.load_snapshot_history_rows(), 0);
        std::fs::write(dir.file(), "not json").unwrap();
        assert_eq!(f.load_snapshot_history_rows(), 500);
        assert_eq!(StateFile::memory().load_snapshot_history_rows(), 500);
    }

    #[test]
    fn background_update_checks_are_on_unless_turned_off() {
        let dir = TempDir::new("auto-check");
        let f = StateFile::at(dir.file());
        assert!(f.load_auto_check(), "no file");
        std::fs::create_dir_all(dir.file().parent().unwrap()).unwrap();
        std::fs::write(dir.file(), r#"{"updates.auto_check": false}"#).unwrap();
        assert!(!f.load_auto_check());
        std::fs::write(dir.file(), r#"{"updates.auto_check": "no"}"#).unwrap();
        assert!(f.load_auto_check(), "not a bool");
        assert!(StateFile::memory().load_auto_check());
    }

    #[test]
    fn the_auto_check_toggle_writes_its_key_and_keeps_the_rest() {
        let dir = TempDir::new("auto-check-save");
        let f = StateFile::at(dir.file());
        f.save_font_size(15.0).unwrap();
        f.save_auto_check(false).unwrap();
        assert!(!f.load_auto_check());
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.file()).unwrap()).unwrap();
        assert_eq!(v[AUTO_CHECK_KEY], serde_json::json!(false));
        assert_eq!(v[FONT_SIZE_KEY], serde_json::json!(15.0));
        f.save_auto_check(true).unwrap();
        assert!(f.load_auto_check());
    }

    #[test]
    fn send_f6_is_off_unless_turned_on() {
        let dir = TempDir::new("send-f6");
        let f = StateFile::at(dir.file());
        assert!(!f.load_appearance().send_f6, "no file");
        f.save_font_size(15.0).unwrap();
        f.save_send_f6(true).unwrap();
        let a = f.load_appearance();
        assert!(a.send_f6);
        assert_eq!(a.font_size, 15.0, "the size is kept");
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.file()).unwrap()).unwrap();
        assert_eq!(v[SEND_F6_KEY], serde_json::json!(true));
        assert_eq!(v[FONT_SIZE_KEY], serde_json::json!(15.0));
        std::fs::write(dir.file(), r#"{"terminal.send_f6": "yes"}"#).unwrap();
        assert!(!f.load_appearance().send_f6, "not a bool");
        f.save_send_f6(false).unwrap();
        assert!(!f.load_appearance().send_f6);
        StateFile::memory().save_send_f6(true).unwrap();
        assert!(!StateFile::memory().load_appearance().send_f6);
    }

    #[test]
    fn the_font_size_and_the_groups_share_the_file() {
        let dir = TempDir::new("font");
        let f = StateFile::at(dir.file());
        assert_eq!(
            f.load_font_size(),
            13.0,
            "the default before anything is stored"
        );
        f.save(&keys(&["proj"])).unwrap();
        f.save_font_size(17.0).unwrap();
        assert_eq!(f.load_font_size(), 17.0);
        assert_eq!(
            f.load(),
            keys(&["proj"]),
            "saving the size keeps the groups"
        );
        f.save(&keys(&["my-game"])).unwrap();
        assert_eq!(f.load_font_size(), 17.0, "saving the groups keeps the size");
        // A stored size out of range is clamped; garbage reads as the default.
        std::fs::write(dir.file(), r#"{"termFontSize": 99}"#).unwrap();
        assert_eq!(f.load_font_size(), 32.0);
        std::fs::write(dir.file(), "not json").unwrap();
        assert_eq!(f.load_font_size(), 13.0);
        f.save_font_size(9.0).unwrap();
        assert_eq!(f.load_font_size(), 9.0, "an unreadable file starts over");
        StateFile::memory().save_font_size(20.0).unwrap();
        assert_eq!(StateFile::memory().load_font_size(), 13.0);
    }

    #[test]
    fn the_theme_round_trips_beside_the_font_size() {
        let dir = TempDir::new("theme");
        let f = StateFile::at(dir.file());
        assert!(f.persists() && !StateFile::memory().persists());
        assert_eq!(
            f.load_appearance(),
            Appearance {
                font_size: 13.0,
                theme: None,
                send_f6: false,
            }
        );
        f.save_font_size(15.0).unwrap();
        for mode in crate::theme::mode::THEME_MODES {
            f.save_theme(mode).unwrap();
            assert_eq!(f.load_appearance().theme, Some(mode));
        }
        assert_eq!(f.load_appearance().font_size, 15.0, "the size is kept");
        let text = std::fs::read_to_string(dir.file()).unwrap();
        assert!(text.contains(r#""theme": "tokyonight""#), "{text}");
        std::fs::write(dir.file(), r#"{"theme": "solarised", "termFontSize": 9}"#).unwrap();
        assert_eq!(
            f.load_appearance(),
            Appearance {
                font_size: 9.0,
                theme: None,
                send_f6: false,
            }
        );
        StateFile::memory().save_theme(ThemeMode::Light).unwrap();
        assert_eq!(StateFile::memory().load_appearance().theme, None);
    }

    #[test]
    fn invalid_contents_read_as_never_stored() {
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"expanded": "a"}"#), None);
        assert_eq!(parse(r#"{"expanded": ["a", 1]}"#), None);
        assert_eq!(parse(r#"{"expanded": null}"#), None);
        assert_eq!(parse(r#"{}"#), None);
        assert_eq!(parse(r#"{"expanded": ["a"]}"#), keys(&["a"]));
    }

    #[test]
    fn put_absent_writes_only_missing_keys_and_never_restarts_a_bad_file() {
        let dir = TempDir::new("put-absent");
        let path = dir.0.join(FILE_NAME);
        let f = StateFile::at(&path);
        use serde_json::json;
        assert_eq!(f.put_absent(&[("theme", json!("nord"))]).unwrap(), 1);
        let more = [("theme", json!("light")), ("diffSbs", json!(false))];
        assert_eq!(f.put_absent(&more).unwrap(), 1);
        assert_eq!(f.put_absent(&more).unwrap(), 0);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v, json!({"theme": "nord", "diffSbs": false}));
        for bad in ["[1]", "{ not json"] {
            std::fs::write(&path, bad).unwrap();
            assert!(f.put_absent(&[("theme", json!("x"))]).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
        assert_eq!(
            StateFile::memory()
                .put_absent(&[("theme", json!("x"))])
                .unwrap(),
            0
        );
    }

    #[test]
    fn the_window_state_round_trips_beside_the_other_keys() {
        let dir = TempDir::new("window");
        let f = StateFile::at(dir.file());
        assert_eq!(f.load_window(), None);
        f.save_font_size(15.0).unwrap();
        let w = SavedWindow {
            x: 40.,
            y: 60.,
            width: 1100.,
            height: 760.,
            maximized: true,
            display: Some("d1".into()),
        };
        f.save_window(&w).unwrap();
        assert_eq!(f.load_window(), Some(w));
        assert_eq!(f.load_font_size(), 15.0);
        assert_eq!(StateFile::memory().load_window(), None);
        std::fs::write(dir.file(), r#"{"window": {"x": "left"}}"#).unwrap();
        assert_eq!(f.load_window(), None);
    }
}
