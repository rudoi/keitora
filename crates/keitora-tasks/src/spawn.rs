//! How this crate starts `git` and `gh`: without a console window on Windows, and on unix
//! with the `PATH` the host set ([`SpawnPathSlot`]), so a Dock-launched app still
//! finds Homebrew's `git-lfs` and `gh`. Nothing here reads the environment.

use std::path::Path;
use std::process::Command;

/// Extension to suppress the console window Windows allocates when a GUI process
/// (which has no console of its own) spawns a console-subsystem child — `git`, the
/// login shell, `claude`, etc. Without it a window flashes on every such call, and
/// the UI's worktree/session-status polling fires them rapidly (looks like a fork
/// bomb). Sets `CREATE_NO_WINDOW`; no-op off Windows. Apply just before
/// `output()`/`spawn()`. Implemented for both `std` and `tokio` commands.
pub(crate) trait CommandNoWindow {
    fn no_window(&mut self) -> &mut Self;
}

impl CommandNoWindow for Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }
}

impl CommandNoWindow for tokio::process::Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            // Inherent method on tokio's Command (no CommandExt import).
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            self.creation_flags(CREATE_NO_WINDOW);
        }
        self
    }
}

/// The `PATH` `git` and `gh` run with on unix: a first value (the base), which one later
/// value may replace (the upgrade). A host sets the base as soon as it knows its run's
/// folders, and upgrades it once a slower answer (the login shell's `PATH`) lands. Reading
/// it is a shared lock and a reference-count bump: `git` is started often.
#[derive(Debug, Default)]
pub struct SpawnPathSlot {
    inner: std::sync::RwLock<SlotState>,
}

#[derive(Debug, Default)]
struct SlotState {
    path: Option<std::sync::Arc<std::ffi::OsStr>>,
    upgraded: bool,
}

impl SpawnPathSlot {
    /// An empty slot: children inherit the process's `PATH`.
    pub const fn new() -> SpawnPathSlot {
        SpawnPathSlot {
            inner: std::sync::RwLock::new(SlotState {
                path: None,
                upgraded: false,
            }),
        }
    }

    /// Set the base `PATH`. The first call wins; it returns whether this one did, so only
    /// the host that set the base goes on to upgrade it.
    pub fn set_base(&self, path: std::ffi::OsString) -> bool {
        let mut state = self.write();
        if state.path.is_some() {
            return false;
        }
        state.path = Some(path.into());
        true
    }

    /// Replace the base with `path`. Only the first upgrade lands; later ones are ignored.
    pub fn upgrade(&self, path: std::ffi::OsString) {
        let mut state = self.write();
        if !state.upgraded {
            state.path = Some(path.into());
            state.upgraded = true;
        }
    }

    /// The `PATH` children get, if one was set.
    pub fn get(&self) -> Option<std::sync::Arc<std::ffi::OsStr>> {
        self.inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .path
            .clone()
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, SlotState> {
        self.inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The `PATH` `git` and `gh` run with on unix, set by the host (the app from its Run
/// settings' tools, the CLI from its own `PATH`); unset, they inherit the process's.
#[cfg(unix)]
static UNIX_SPAWN_PATH: SpawnPathSlot = SpawnPathSlot::new();

/// The slot `git` and `gh` take their unix `PATH` from, for a host that sets and upgrades
/// it ([`SpawnPathSlot`]).
#[cfg(unix)]
pub fn unix_spawn_path_slot() -> &'static SpawnPathSlot {
    &UNIX_SPAWN_PATH
}

/// Set the `PATH` `git` and `gh` run with on unix ([`SpawnPathSlot::set_base`]: the first
/// call wins). A host sets it before its first `git` call where it can (a call before that
/// runs with the inherited `PATH`, which can only miss Homebrew's folders).
#[cfg(unix)]
pub fn set_unix_spawn_path(path: std::ffi::OsString) {
    UNIX_SPAWN_PATH.set_base(path);
}

/// Order-preserving, deduplicating `:`-separated PATH join: `extra` dirs first, then the
/// entries of `current`, dropping duplicates. Pure.
pub fn prepend_path_dirs(extra: &[String], current: Option<&str>) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut parts: Vec<String> = Vec::new();
    let inherited = current
        .unwrap_or("")
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    for d in extra.iter().cloned().chain(inherited) {
        if seen.insert(d.clone()) {
            parts.push(d);
        }
    }
    parts.join(":")
}

/// Where a Mac's (and a hand-installed unix) tools usually are that a Finder- or
/// Dock-launched app's short `PATH` omits: Homebrew's folder (Apple silicon), then
/// `/usr/local/bin`.
pub const USUAL_TOOL_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// The folders a Homebrew or hand-installed unix tool lives in that a Finder- or
/// Dock-launched app's short `PATH` omits: [`USUAL_TOOL_DIRS`], and `<home>/.local/bin`
/// when the user's `home` is known. Pure.
pub fn extra_path_dirs(home: Option<&Path>) -> Vec<String> {
    let mut dirs: Vec<String> = USUAL_TOOL_DIRS.iter().map(|d| d.to_string()).collect();
    if let Some(home) = home {
        dirs.push(format!("{}/.local/bin", home.to_string_lossy()));
    }
    dirs
}

/// A `git` [`Command`] with `.no_window()` applied and, on unix, the host's `PATH`
/// ([`set_unix_spawn_path`]), so the LFS filter finds `git-lfs` even when Keitora was
/// launched from the Dock.
pub(crate) fn git_command() -> Command {
    let mut cmd = Command::new("git");
    cmd.no_window();
    #[cfg(unix)]
    if let Some(path) = UNIX_SPAWN_PATH.get() {
        cmd.env("PATH", &*path);
    }
    cmd
}

/// A `gh` command, as [`git_command`] makes `git`'s.
pub(crate) fn gh_command() -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("gh");
    cmd.no_window();
    #[cfg(unix)]
    if let Some(path) = UNIX_SPAWN_PATH.get() {
        cmd.env("PATH", &*path);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepend_path_dirs_adds_homebrew_and_dedups() {
        let extra = vec![
            "/opt/homebrew/bin".to_string(),
            "/usr/local/bin".to_string(),
        ];
        // Homebrew dir is prepended; the already-present /usr/local/bin is not duplicated.
        let out = prepend_path_dirs(&extra, Some("/usr/bin:/bin:/usr/local/bin"));
        assert_eq!(out, "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin");
    }

    #[test]
    fn prepend_path_dirs_handles_empty_current() {
        let extra = vec!["/opt/homebrew/bin".to_string()];
        assert_eq!(prepend_path_dirs(&extra, None), "/opt/homebrew/bin");
        assert_eq!(prepend_path_dirs(&extra, Some("")), "/opt/homebrew/bin");
    }

    #[test]
    fn the_extra_dirs_are_homebrew_s_usr_local_and_the_home_s_local_bin() {
        assert_eq!(
            extra_path_dirs(Some(Path::new("/home/u"))),
            ["/opt/homebrew/bin", "/usr/local/bin", "/home/u/.local/bin"]
        );
        assert_eq!(extra_path_dirs(None).len(), 2);
    }

    #[test]
    fn the_first_base_wins_and_one_upgrade_replaces_it() {
        let slot = SpawnPathSlot::new();
        assert_eq!(slot.get(), None, "unset: children inherit");
        assert!(slot.set_base("/usual:/usr/bin".into()));
        assert!(!slot.set_base("/other".into()), "a later base is ignored");
        assert_eq!(
            slot.get().as_deref(),
            Some(std::ffi::OsStr::new("/usual:/usr/bin"))
        );
        slot.upgrade("/login:/usual:/usr/bin".into());
        slot.upgrade("/later".into());
        assert_eq!(
            slot.get().as_deref(),
            Some(std::ffi::OsStr::new("/login:/usual:/usr/bin")),
            "only the first upgrade lands"
        );
        assert!(!slot.set_base("/other".into()), "nor does a base after it");
    }
}
