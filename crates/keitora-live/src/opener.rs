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
    /// Where a Mac's Terminal finds the script that sets a shell's variables.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    scratch: Option<PathBuf>,
}

impl OsOpener {
    /// For an app whose children inherit `env`; `scratch` is a folder of the run's own, made
    /// when it is first needed.
    pub fn new(env: &keitora_core::run::SpawnEnv, scratch: Option<PathBuf>) -> OsOpener {
        OsOpener {
            scratch,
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
        #[cfg(target_os = "macos")]
        if !env.is_empty() {
            // Terminal is started by the OS and inherits nothing: a script sets the variables.
            let Some(scratch) = &self.scratch else {
                return Err("A shell on the home's folders isn't available on macOS yet".into());
            };
            let failed = |e: String| format!("Could not start a shell: {e}");
            let script = mac::shell_script(dir, env).map_err(failed)?;
            let file = mac::write_script(scratch, &script).map_err(failed)?;
            return mac::open_in_terminal(&file).map_err(|e| {
                let _ = std::fs::remove_file(&file);
                failed(e)
            });
        }
        let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
        let remove = server_vars(&self.inherited);
        let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
        keitora_core::projects::open::spawn_shell_with(dir, &env, &remove)
            .map_err(|e| format!("Could not start a shell: {e}"))
    }
}

/// A shell window on a Mac: a script that Terminal runs, which deletes itself first.
#[cfg(unix)]
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
mod mac {
    use std::ffi::OsString;
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, SystemTime};

    /// What a script's file name ends in, which Terminal opens.
    const EXT: &str = "command";
    /// A script this old was never run.
    const STALE: Duration = Duration::from_secs(24 * 60 * 60);

    /// `s` as one word of a POSIX shell.
    fn sq(s: &str) -> String {
        format!("'{}'", s.replace('\'', r"'\''"))
    }

    /// `what`'s text, when it holds no control character.
    fn plain<'a>(what: &str, text: Option<&'a str>) -> Result<&'a str, String> {
        text.filter(|t| !t.chars().any(char::is_control))
            .ok_or_else(|| format!("{what} holds a character a shell can't be given"))
    }

    /// The script that starts the user's login shell in `dir` with `env` set.
    pub(super) fn shell_script(
        dir: &Path,
        env: &[(&'static str, OsString)],
    ) -> Result<String, String> {
        let at = plain("the folder", dir.to_str())?;
        if !dir.is_absolute() {
            return Err(format!("{at} is not an absolute folder"));
        }
        let mut script = format!("#!/bin/sh\nrm -f -- \"$0\"\ncd -- {} || exit 1\n", sq(at));
        for (name, value) in env {
            let first = |c: char| c.is_ascii_alphabetic() || c == '_';
            let rest = |c: char| c.is_ascii_alphanumeric() || c == '_';
            if !name.starts_with(first) || !name.chars().all(rest) {
                return Err(format!("{name:?} can't name a variable"));
            }
            let value = plain(name, value.to_str())?;
            script.push_str(&format!("export {name}={}\n", sq(value)));
        }
        script.push_str("case \"$SHELL\" in /*) ;; *) SHELL=/bin/zsh ;; esac\n");
        script.push_str("exec \"$SHELL\" -l\n");
        Ok(script)
    }

    /// `script` in a new file of its own in `dir` (made when missing), both this user's alone;
    /// scripts that were never run are swept.
    pub(super) fn write_script(dir: &Path, script: &str) -> Result<PathBuf, String> {
        let at = |e: std::io::Error| format!("{}: {e}", dir.display());
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                return Err(format!("{} is not a plain folder", dir.display()));
            }
            Ok(_) => std::fs::set_permissions(dir, PermissionsExt::from_mode(0o700)).map_err(at)?,
            Err(_) => std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(at)?,
        }
        sweep(dir);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let file = dir.join(format!("{}-{nanos}.{EXT}", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&file)
            .map_err(at)?
            .write_all(script.as_bytes())
            .map_err(|e| {
                let _ = std::fs::remove_file(&file);
                at(e)
            })?;
        Ok(file)
    }

    /// Remove the scripts in `dir` nothing ran for a day.
    fn sweep(dir: &Path) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let stale = entry.metadata().is_ok_and(|m| {
                m.is_file()
                    && m.modified()
                        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > STALE))
            });
            if stale && path.extension().is_some_and(|e| e == EXT) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Have Terminal run `file`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn open_in_terminal(file: &Path) -> Result<(), String> {
        let ended = Command::new("/usr/bin/open")
            .args(["-a", "Terminal"])
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        match ended.success() {
            true => Ok(()),
            false => Err("Terminal couldn't be opened".into()),
        }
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

    #[cfg(unix)]
    mod mac_shell {
        use super::super::mac::{shell_script, write_script};
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::os::unix::fs::{symlink, PermissionsExt};
        use std::path::Path;
        use std::process::Command;
        use std::time::{Duration, SystemTime};

        const ODD: &str = "it's $HOME `x` !! \"q\" \\ é";

        fn script(dir: &str, env: &[(&'static str, &str)]) -> Result<String, String> {
            let env: Vec<_> = env.iter().map(|(k, v)| (*k, OsString::from(v))).collect();
            shell_script(Path::new(dir), &env)
        }

        #[test]
        fn the_script_quotes_every_value() {
            assert_eq!(
                script(
                    "/t/it's a",
                    &[("KEITORA_HOME", "/t/$HOME `x` !"), ("_A1", "")]
                )
                .unwrap(),
                "#!/bin/sh\nrm -f -- \"$0\"\ncd -- '/t/it'\\''s a' || exit 1\n\
                 export KEITORA_HOME='/t/$HOME `x` !'\nexport _A1=''\n\
                 case \"$SHELL\" in /*) ;; *) SHELL=/bin/zsh ;; esac\nexec \"$SHELL\" -l\n"
            );
        }

        #[test]
        fn what_a_shell_cannot_be_given_is_refused() {
            for name in ["A-B", "1A", "A;B", "", "A B", "é"] {
                assert!(script("/t", &[(name, "v")]).is_err(), "{name:?}");
            }
            for bad in ["a\nb", "a\rb", "a\0b", "a\u{1b}b"] {
                assert!(script("/t", &[("A", bad)]).is_err(), "{bad:?}");
                assert!(script(&format!("/t/{bad}"), &[]).is_err(), "{bad:?}");
            }
            assert!(script("t", &[]).is_err(), "relative");
            let raw = OsString::from_vec(vec![b'/', 0xff]);
            assert!(shell_script(Path::new(&raw), &[]).is_err());
            assert!(shell_script(Path::new("/t"), &[("A", raw)]).is_err());
        }

        #[test]
        fn the_script_runs_in_its_folder_with_its_values_and_deletes_itself() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("it's $HOME");
            std::fs::create_dir(&dir).unwrap();
            let text = script(dir.to_str().unwrap(), &[("KEITORA_HOME", ODD)]).unwrap();
            let text = text.replace(
                "exec \"$SHELL\" -l",
                "printf '%s\\n' \"$KEITORA_HOME\"; pwd -P",
            );
            let file = write_script(&tmp.path().join("s"), &text).unwrap();
            let checked = Command::new("/bin/sh").arg("-n").arg(&file).status();
            assert!(checked.unwrap().success());
            let out = Command::new(&file).output().unwrap();
            let real = std::fs::canonicalize(&dir).unwrap();
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                format!("{ODD}\n{}\n", real.display())
            );
            assert!(!file.exists());
        }

        #[test]
        fn a_script_s_file_is_private_and_only_stale_ones_are_swept() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("data").join("open-shell");
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            let first = write_script(&dir, "x").unwrap();
            assert_eq!((mode(&dir), mode(&first)), (0o700, 0o700));
            let other = dir.join("notes.txt");
            std::fs::write(&other, "x").unwrap();
            let second = write_script(&dir, "x").unwrap();
            assert_ne!(first, second);
            assert!(first.exists(), "fresh");
            let old = SystemTime::now() - Duration::from_secs(25 * 60 * 60);
            for p in [&first, &other] {
                let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
                f.set_modified(old).unwrap();
            }
            write_script(&dir, "x").unwrap();
            assert!(!first.exists() && second.exists() && other.exists());
            let link = tmp.path().join("link");
            symlink(&dir, &link).unwrap();
            assert!(write_script(&link, "x").is_err());
        }
    }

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
