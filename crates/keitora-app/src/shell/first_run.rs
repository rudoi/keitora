//! The app's first start: carry over what the desktop (Tauri) app it replaces left behind.
//!
//! Two phases:
//! - [`at_start`], before anything is chosen: the resume rows, the webview's UI
//!   preferences and a note about the desktop app's herdr server (left running).
//! - [`Started::finish_hooks`], once the real projects' home is chosen: every worktree's
//!   agent hooks, through that home's hook policy.
//!
//! Every write is "absent only" or the hook writer's own idempotent replace, so a re-run is
//! safe and data already in the app's store wins. The desktop app's files are only read
//! (or copied into scratch and read there). A marker in the data folder makes a second
//! start a no-op; each step runs under `catch_unwind`, a failure is logged in
//! `first-run.log` and the marker, and start-up goes on as usual. All paths come from an
//! injected environment and the data folder, so tests run on temp folders. The marker, the
//! log and the resume import are `keitora_live::first_run::record`'s; this module
//! decides when they run and carries over the app's own state files.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use crate::theme::mode::ThemeMode;
use keitora_live::first_run::herdr::{decide, SocketProbe, StockHerdrProbe};
use keitora_live::first_run::local_storage::{read_webview2, webkit_dir, webview2_dir, TauriPrefs};
use keitora_live::first_run::record::{
    import_resume_rows, log_line, now_secs, read_marker, with_list, write_marker, PENDING, VERSION,
};
use keitora_live::first_run::webkit::read_webkit;
use keitora_live::hooks::HookRewrite;
use serde_json::{json, Value};

use super::brand;
use super::identity::DataDir;
use crate::state_file::{self, StateFile};

use keitora_live::first_run::record::SCRATCH;

/// The webview keys and the app's state keys they become.
const PREF_KEYS: &[(&str, &str)] = &[
    ("keitora.theme", state_file::THEME_KEY),
    ("keitora:termFontSize", state_file::FONT_SIZE_KEY),
    ("keitora.board.showDone", state_file::SHOW_DONE_KEY),
    (
        "keitora:inspectorCollapsed",
        state_file::INSPECTOR_COLLAPSED_KEY,
    ),
    ("keitora:diffSbs", state_file::DIFF_SBS_KEY),
    ("keitora:diffHideWs", state_file::DIFF_HIDE_WS_KEY),
    ("keitora:railExpanded", "expanded"),
];

/// Where the desktop app's things are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    /// The desktop app's Keitora home (`KEITORA_HOME`, else `~/.keitora`).
    pub keitora_home: Option<PathBuf>,
    /// WebView2's localStorage folder (Windows).
    pub webview2: Option<PathBuf>,
    /// WKWebView's website data folder (macOS).
    pub webkit: Option<PathBuf>,
}

impl Sources {
    /// The sources from the environment `env` (never the process's own in tests).
    pub fn resolve(env: &dyn Fn(&str) -> Option<OsString>) -> Sources {
        let abs = |k: &str| {
            env(k)
                .filter(|v| !v.to_string_lossy().trim().is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let user_home = if cfg!(windows) {
            abs("USERPROFILE").or_else(|| abs("HOME"))
        } else {
            abs("HOME")
        };
        let local = abs("LOCALAPPDATA");
        Sources {
            keitora_home: abs("KEITORA_HOME")
                .or_else(|| user_home.as_ref().map(|h| h.join(".keitora"))),
            webview2: cfg!(windows)
                .then(|| local.as_ref().map(|l| webview2_dir(l, brand::MAIN.app_id)))
                .flatten(),
            webkit: cfg!(target_os = "macos")
                .then(|| {
                    user_home
                        .as_ref()
                        .map(|h| webkit_dir(h, brand::MAIN.app_id))
                })
                .flatten(),
        }
    }
}

/// What the first phase left for the second.
#[derive(Debug)]
pub struct Started {
    data: PathBuf,
    /// Each step's outcome, as logged.
    pub steps: Vec<(String, String)>,
    /// Whether the hooks still need their rewrite.
    pub hooks_pending: bool,
}

/// The first phase, for a plain launch (`plain`) of the installed build (`installed`), with
/// the data folder `data`: a no-op (`None`) for any other launch, or once the marker says
/// everything ran.
pub fn at_start(
    data: &DataDir,
    plain: bool,
    installed: bool,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Option<Started> {
    if !plain || !installed {
        return None;
    }
    // Only the installed app's own data folder: a throwaway `KEITORA_DATA_DIR` never
    // writes the real resume store or rewrites real hooks.
    let DataDir::Local { dir } = data else {
        return None;
    };
    let sources = Sources::resolve(env);
    let probe = sources
        .keitora_home
        .as_deref()
        .map(SocketProbe::for_keitora_home);
    run(
        dir,
        &sources,
        probe.as_ref().map(|p| p as &dyn StockHerdrProbe),
    )
}

/// The first phase into the data folder `data` from `sources`, the herdr server looked at
/// through `probe`. Never panics: a panic anywhere is caught, logged and reads as `None`.
pub fn run(data: &Path, sources: &Sources, probe: Option<&dyn StockHerdrProbe>) -> Option<Started> {
    match catch_unwind(AssertUnwindSafe(|| run_inner(data, sources, probe))) {
        Ok(started) => started,
        Err(_) => {
            log_line(data, "first run: panicked; starting as usual");
            None
        }
    }
}

fn run_inner(
    data: &Path,
    sources: &Sources,
    probe: Option<&dyn StockHerdrProbe>,
) -> Option<Started> {
    match read_marker(data) {
        Some(m) if m.get("hooks").and_then(Value::as_str) == Some(PENDING) => {
            return Some(Started {
                data: data.to_path_buf(),
                steps: Vec::new(),
                hooks_pending: true,
            });
        }
        Some(_) => return None,
        None => {}
    }
    log_line(data, "first run: carrying over the desktop app's data");
    let scratch = data.join(SCRATCH);
    // A run killed part way leaves its copies behind; a stale write-ahead log beside a
    // fresh copy would be replayed over it.
    let _ = std::fs::remove_dir_all(&scratch);
    let mut steps = Vec::new();
    let mut step = |name: &str, f: &mut dyn FnMut() -> Result<String, String>| {
        let outcome = match catch_unwind(AssertUnwindSafe(f)) {
            Ok(Ok(done)) => done,
            Ok(Err(e)) => format!("failed: {e}"),
            Err(_) => "failed: panicked".to_string(),
        };
        log_line(data, &format!("{name}: {outcome}"));
        steps.push((name.to_string(), outcome));
    };
    step("resume", &mut || resume(data, sources, &scratch));
    step("prefs", &mut || prefs(data, sources, &scratch));
    step("keymap", &mut || keymap(sources));
    step("herdr", &mut || match probe {
        Some(p) => decide(p).map(|d| d.describe().to_string()),
        None => Ok("no desktop Keitora home".to_string()),
    });
    let _ = std::fs::remove_dir_all(&scratch);
    let marker = json!({
        "version": VERSION,
        "at": now_secs(),
        "steps": steps.iter().cloned().collect::<BTreeMap<_, _>>(),
        "hooks": PENDING,
    });
    if let Err(e) = write_marker(data, &marker) {
        log_line(data, &format!("marker: failed: {e}"));
    }
    Some(Started {
        data: data.to_path_buf(),
        steps,
        hooks_pending: true,
    })
}

/// Whether the second phase runs on this start's home: the real projects' home with its
/// lanes up (`real_projects`, not `lanes_pending`). An empty real home (a fresh install, or no
/// worktree on disk yet) or any other home keeps the hooks pending for a later start; a start
/// that failed opens the start-failure window and never asks.
pub fn hooks_due(real_projects: bool, lanes_pending: bool) -> bool {
    real_projects && !lanes_pending
}

impl Started {
    /// The second phase: rewrite the hooks through `rewrite` (the real projects' home's
    /// `hooks::rewrite_all`), once; recorded in the marker whatever happens, so a broken
    /// rewrite never runs again on every start. Returns the outcome.
    pub fn finish_hooks(
        &mut self,
        rewrite: impl FnOnce() -> Result<HookRewrite, String>,
    ) -> Option<String> {
        if !self.hooks_pending {
            return None;
        }
        let outcome = match catch_unwind(AssertUnwindSafe(rewrite)) {
            Ok(Ok(r)) => describe_hooks(&r),
            Ok(Err(e)) => format!("failed: {e}"),
            Err(_) => "failed: panicked".to_string(),
        };
        log_line(&self.data, &format!("hooks: {outcome}"));
        let mut marker = read_marker(&self.data).unwrap_or_else(|| json!({ "version": VERSION }));
        marker["hooks"] = json!(outcome);
        if let Err(e) = write_marker(&self.data, &marker) {
            log_line(&self.data, &format!("marker: failed: {e}"));
        }
        self.hooks_pending = false;
        self.steps.push(("hooks".into(), outcome.clone()));
        Some(outcome)
    }
}

fn describe_hooks(r: &HookRewrite) -> String {
    let mut s = format!(
        "{} worktrees, {} files written, {} missing",
        r.worktrees, r.written, r.missing
    );
    match r.agy {
        Some(true) => s.push_str(", Antigravity file written"),
        Some(false) => s.push_str(", Antigravity file already right"),
        None => {}
    }
    with_list(&mut s, "failed", &r.failed);
    s
}

fn resume(data: &Path, sources: &Sources, scratch: &Path) -> Result<String, String> {
    import_resume_rows(sources.keitora_home.as_deref(), data, scratch)
}

/// The app's state files a preference goes into: the real projects' run's and the demo
/// data's (the fallback when the real projects can't start).
fn state_files(data: &Path) -> [StateFile; 2] {
    [
        StateFile::at(data.join(state_file::LIVE_FILE_NAME)),
        StateFile::at(data.join(state_file::FILE_NAME)),
    ]
}

/// A webview value as the app's state value; `None` when it isn't a valid one.
fn pref_value(state_key: &str, raw: &str) -> Option<Value> {
    match state_key {
        k if k == state_file::THEME_KEY => ThemeMode::parse(raw).map(|m| json!(m.as_str())),
        k if k == state_file::FONT_SIZE_KEY => {
            let n: f64 = raw.trim().parse().ok().filter(|n: &f64| n.is_finite())?;
            let size = keitora_terminal::font_size::font_size_from_stored(Some(&json!(n)));
            Some(json!(size))
        }
        "expanded" => {
            let v: Value = serde_json::from_str(raw).ok()?;
            (v.is_array() && crate::rail::expand::is_stored_expanded(Some(&v))).then_some(v)
        }
        _ => match raw {
            "1" => Some(json!(true)),
            "0" => Some(json!(false)),
            _ => None,
        },
    }
}

/// Put each of `values` into `files` where absent; the outcome line.
fn put_all(files: &[StateFile], values: &[(&str, Value)]) -> Result<String, String> {
    let (mut wrote, mut kept) = (0, 0);
    let mut failed = Vec::new();
    for f in files {
        match f.put_absent(values) {
            Ok(n) => {
                wrote += n;
                kept += values.len() - n;
            }
            // An unreadable file is left alone, never started over.
            Err(e) => failed.push(e.to_string()),
        }
    }
    let mut s = format!("{wrote} written, {kept} kept");
    with_list(&mut s, "left alone", &failed);
    Ok(s)
}

fn prefs(data: &Path, sources: &Sources, scratch: &Path) -> Result<String, String> {
    let read: TauriPrefs = match (&sources.webview2, &sources.webkit) {
        (Some(dir), _) if dir.is_dir() => read_webview2(dir)?,
        (_, Some(dir)) if dir.is_dir() => read_webkit(dir, &scratch.join("webkit"))?,
        _ => return Ok("skipped: no desktop webview data".into()),
    };
    let mut values = Vec::new();
    let mut invalid = Vec::new();
    for (web, state) in PREF_KEYS {
        if let Some(raw) = read.values.get(*web) {
            match pref_value(state, raw) {
                Some(v) => values.push((*state, v)),
                None => invalid.push(*web),
            }
        }
    }
    let mut s = format!("{} read; ", values.len());
    s.push_str(&put_all(&state_files(data), &values)?);
    with_list(&mut s, "invalid, skipped", &invalid);
    with_list(&mut s, "unreadable, skipped", &read.skipped);
    Ok(s)
}

fn keymap(sources: &Sources) -> Result<String, String> {
    let exists = sources
        .keitora_home
        .as_ref()
        .is_some_and(|h| h.join("herdr").join("keymap.json").is_file());
    Ok(if exists {
        "skipped: keymap.json is the desktop herdr's pane map, not key bindings".into()
    } else {
        "nothing to carry over".into()
    })
}

#[cfg(test)]
#[path = "first_run_tests.rs"]
mod tests;
