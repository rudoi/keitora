//! How the real backend hands a folder to the OS: the file manager, or a shell rooted
//! there. A seam, so tests record the calls instead of opening windows.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use keitora_core::locks::lock;

/// Opens folders for the user.
pub trait Opener: Send + Sync {
    /// Show `path` in the OS file manager.
    fn open_path(&self, path: &Path) -> Result<(), String>;
    /// Start a shell window rooted at `dir`, with `env` added to its environment.
    fn open_shell(&self, dir: &Path, env: &[(&'static str, OsString)]) -> Result<(), String>;
}

/// The OS file manager and shell; a shell is started without the app's own server
/// variables ([`server_vars`]) among the names it would inherit.
pub struct OsOpener {
    inherited: Vec<String>,
}

impl OsOpener {
    /// For an app whose children inherit `env`.
    pub fn new(env: &keitora_core::run::SpawnEnv) -> OsOpener {
        OsOpener {
            inherited: env
                .names()
                .filter_map(|k| k.to_str().map(str::to_string))
                .collect(),
        }
    }
}

impl Opener for OsOpener {
    fn open_path(&self, path: &Path) -> Result<(), String> {
        let program = if cfg!(windows) {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        Command::new(program)
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not open folder: {e}"))
    }

    fn open_shell(&self, dir: &Path, env: &[(&'static str, OsString)]) -> Result<(), String> {
        if cfg!(target_os = "macos") && !env.is_empty() {
            // Terminal.app is started by the OS and wouldn't get the home's folders.
            return Err("A shell on the home's folders isn't available on macOS yet".into());
        }
        let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
        let remove = server_vars(&self.inherited);
        let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
        keitora_core::projects::open::spawn_shell_with(dir, &env, &remove)
            .map_err(|e| format!("Could not start a shell: {e}"))
    }
}

/// The inherited variables a shell started from the app must not keep: the app's own
/// herdr connection (`HERDR_*`) and the pane identity a herdr pane gives its process.
/// A `keitora` run in that shell would otherwise reach the server the app was started
/// from.
pub fn server_vars(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| {
            n.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("HERDR_"))
                || ["KEITORA_PANE", "KEITORA_PROJECT"]
                    .iter()
                    .any(|k| n.eq_ignore_ascii_case(k))
        })
        .cloned()
        .collect()
}

/// What a [`RecordingOpener`] was asked to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Opened {
    Path(PathBuf),
    Shell {
        dir: PathBuf,
        env: Vec<(&'static str, OsString)>,
    },
}

/// Records every call and opens nothing.
#[derive(Default)]
pub struct RecordingOpener(Mutex<Vec<Opened>>);

impl RecordingOpener {
    pub fn calls(&self) -> Vec<Opened> {
        lock(&self.0).clone()
    }

    fn record(&self, opened: Opened) -> Result<(), String> {
        lock(&self.0).push(opened);
        Ok(())
    }
}

impl Opener for RecordingOpener {
    fn open_path(&self, path: &Path) -> Result<(), String> {
        self.record(Opened::Path(path.to_path_buf()))
    }

    fn open_shell(&self, dir: &Path, env: &[(&'static str, OsString)]) -> Result<(), String> {
        self.record(Opened::Shell {
            dir: dir.to_path_buf(),
            env: env.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::server_vars;

    #[test]
    fn a_shell_drops_the_apps_server_connection_and_pane_identity() {
        let names: Vec<String> = [
            "HERDR_SOCKET_PATH",
            "herdr_session",
            "HERDR_PANE_ID",
            "KEITORA_PANE",
            "KEITORA_PROJECT",
            "KEITORA_HOME",
            "PATH",
            "HERDRX",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            server_vars(&names),
            [
                "HERDR_SOCKET_PATH",
                "herdr_session",
                "HERDR_PANE_ID",
                "KEITORA_PANE",
                "KEITORA_PROJECT"
            ]
        );
    }
}
