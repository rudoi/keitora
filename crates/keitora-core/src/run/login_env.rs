//! The user's login shell, and the `PATH` it sets up. An app opened from the Dock gets a
//! short `PATH`, so a Mac server and the run's tool discovery take the login shell's: asked
//! once, off the main thread, and only for so long.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use super::tools::is_executable_file;

/// How long the login shell may take to say its `PATH`.
pub const PROBE_LIMIT: Duration = Duration::from_secs(3);
/// The most of the shell's output that is read.
pub const OUTPUT_MAX: usize = 1024 * 1024;
/// The last choice of shell.
const LAST_SHELL: &str = "/bin/zsh";
/// The marks the shell prints around its `PATH`, so anything its startup files print is
/// told apart from it.
#[cfg(any(test, unix))]
const BEGIN: &str = "__KEITORA_PATH_BEGIN__";
#[cfg(any(test, unix))]
const END: &str = "__KEITORA_PATH_END__";

/// Whether `s` is an absolute Unix path with no `.` or `..` part and no control character.
pub fn is_plain_abs(s: &str) -> bool {
    s.starts_with('/')
        && !s.split('/').any(|part| part == "." || part == "..")
        && !s.chars().any(char::is_control)
}

/// Whether `p`, judged on its text, can be a pane's shell: a plain absolute path with no
/// `'` (the config quotes it in them), and not a shell that only refuses a login.
pub fn is_shell_path(p: &OsStr) -> bool {
    p.to_str().is_some_and(|s| {
        let name = s.rsplit('/').next().unwrap_or_default();
        is_plain_abs(s)
            && !s.contains('\'')
            && !name.is_empty()
            && name != "false"
            && name != "nologin"
    })
}

/// Whether `shell` can be the panes' shell: its text ([`is_shell_path`]), and it can be run.
pub fn usable(shell: &Path) -> bool {
    is_shell_path(shell.as_os_str()) && is_executable_file(shell)
}

/// The panes' shell: the account's own, then `SHELL`, then `/bin/zsh`; the first that is
/// `usable`.
pub fn login_shell(
    account: Option<PathBuf>,
    shell_var: Option<&OsStr>,
    usable: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    account
        .into_iter()
        .chain(shell_var.map(PathBuf::from))
        .chain([PathBuf::from(LAST_SHELL)])
        .find(|s| usable(s))
        .ok_or_else(|| "no shell on this machine can run in a terminal".to_string())
}

/// The login shell a run asks for its `PATH` ([`login_shell`]: `account`, then the `SHELL`
/// in `pairs`, then zsh; the first [`usable`] one) and `pairs` with `SHELL` set to it: the
/// environment the shell is asked with, and the one a Mac server starts from.
pub fn login_shell_env(
    account: Option<PathBuf>,
    pairs: &[(OsString, OsString)],
) -> Result<(PathBuf, Vec<(OsString, OsString)>), String> {
    let shell_var = pairs
        .iter()
        .find(|(k, _)| k == "SHELL")
        .map(|(_, v)| v.as_os_str());
    let shell = login_shell(account, shell_var, usable)?;
    let mut vars = pairs.to_vec();
    vars.retain(|(k, _)| k != "SHELL");
    vars.push(("SHELL".into(), shell.clone().into_os_string()));
    Ok((shell, vars))
}

/// The shell of this user's account.
#[cfg(unix)]
pub fn account_shell() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut entry: libc::passwd = {
        // SAFETY: an all-zero record is valid plain data, filled by the call below.
        unsafe { std::mem::zeroed() }
    };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: takes nothing and can't fail.
    let uid = unsafe { libc::geteuid() };
    // SAFETY: valid out-pointers and a buffer as long as the call is told.
    let r = unsafe { libc::getpwuid_r(uid, &mut entry, buf.as_mut_ptr(), buf.len(), &mut found) };
    if r != 0 || found.is_null() || entry.pw_shell.is_null() {
        return None;
    }
    // SAFETY: the call set it to a NUL-terminated string in `buf`, which still lives.
    let shell = unsafe { std::ffi::CStr::from_ptr(entry.pw_shell) };
    (!shell.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(shell.to_bytes())))
}

/// What is between the marks in `out`, trimmed; `None` when it isn't there, whole.
#[cfg(any(test, unix))]
fn marked(out: &[u8]) -> Option<&[u8]> {
    let find = |hay: &[u8], what: &str| hay.windows(what.len()).position(|w| w == what.as_bytes());
    let at = find(out, BEGIN)? + BEGIN.len();
    let rest = &out[at..];
    Some(rest[..find(rest, END)?].trim_ascii()).filter(|p| !p.is_empty())
}

/// The `PATH` the login shell `shell` sets up, asked with the environment `env` less its
/// `HERDR_*` and `KEITORA_*` variables, within `limit`.
#[cfg(unix)]
pub fn shell_path(
    shell: &Path,
    limit: Duration,
    env: &[(OsString, OsString)],
) -> Result<OsString, String> {
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::time::Instant;

    let ours = |k: &OsStr| {
        let k = k.to_string_lossy().to_ascii_uppercase();
        k.starts_with("HERDR_") || k.starts_with("KEITORA_")
    };
    let script = format!("printf %s {BEGIN}; /usr/bin/printenv PATH; printf %s {END}");
    let mut cmd = Command::new(shell);
    cmd.args(["-l", "-i", "-c", &script])
        .env_clear()
        .envs(env.iter().filter(|(k, _)| !ours(k)).cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: one call that is safe between fork and exec.
    unsafe {
        cmd.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let until = Instant::now() + limit;
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take();
    let (tx, rx) = channel::<Vec<u8>>();
    // Left behind when a background program keeps the pipe open: it ends with that program.
    let reader = std::thread::Builder::new()
        .name("login-path-read".into())
        .spawn(move || {
            let Some(mut out) = stdout else { return };
            let mut left = OUTPUT_MAX;
            let mut buf = [0u8; 8192];
            while left > 0 {
                let most = buf.len().min(left);
                match out.read(&mut buf[..most]) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        left -= n;
                        if tx.send(buf[..n].to_vec()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
    let mut out = Vec::new();
    let mut exited = None;
    let result = loop {
        if reader.is_err() {
            break Err("no thread to read its answer".to_string());
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(part) => out.extend_from_slice(&part),
            Err(RecvTimeoutError::Timeout) => {}
            // No more output is coming.
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(5)),
        }
        if exited.is_none() {
            exited = child.try_wait().ok().flatten().map(|_| Instant::now());
        }
        let now = Instant::now();
        // What it wrote last may still be on its way for a moment after it exits.
        let drained = exited.is_some_and(|at| now >= at + Duration::from_millis(200));
        match marked(&out) {
            Some(path) if exited.is_some() => break Ok(path.to_vec()),
            Some(path) if now >= until => break Ok(path.to_vec()),
            None if drained => break Err("it printed no PATH".to_string()),
            None if now >= until => break Err(format!("it took longer than {limit:?}")),
            _ => {}
        }
    };
    if exited.is_none() {
        // Our own child, not reaped yet.
        let _ = child.kill();
        let _ = child.wait();
    }
    result.map(OsString::from_vec)
}

/// The exact `PATH` a server and its panes start with, worked out once, on the first call
/// (which may take as long as [`PROBE_LIMIT`]).
#[derive(Clone)]
pub struct LoginPath {
    probe: Arc<dyn Fn() -> Result<OsString, String> + Send + Sync>,
    /// The app's own `PATH`.
    own: Option<OsString>,
    found: Arc<OnceLock<OsString>>,
}

impl LoginPath {
    /// What `probe` answers, before the app's `own` `PATH`.
    pub fn new(
        probe: impl Fn() -> Result<OsString, String> + Send + Sync + 'static,
        own: Option<OsString>,
    ) -> LoginPath {
        LoginPath {
            probe: Arc::new(probe),
            own,
            found: Arc::default(),
        }
    }

    /// The app's `own` `PATH` as it is; nothing is asked.
    pub fn own(own: Option<OsString>) -> LoginPath {
        let path = own.clone();
        LoginPath {
            found: Arc::new(OnceLock::from(path.unwrap_or_default())),
            ..LoginPath::new(|| Err("never asked".into()), own)
        }
    }

    /// The `PATH`.
    pub fn get(&self) -> &OsStr {
        self.found.get_or_init(|| {
            let own = self.own.as_deref().unwrap_or_default();
            match (self.probe)() {
                Ok(probed) => joined(&[&probed, own]),
                Err(why) => {
                    log::warn!(
                        target: "keitora::server",
                        "the login shell's PATH is not known ({why}); using the app's own"
                    );
                    // Where a Mac's tools usually are, for when the login shell can't be asked.
                    let usual = keitora_tasks::USUAL_TOOL_DIRS.join(":");
                    joined(&[own, OsStr::new(&usual)])
                }
            }
        })
    }
}

impl std::fmt::Debug for LoginPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginPath(..)")
    }
}

/// The entries of `paths` in order, without empty, relative or repeated ones.
fn joined(paths: &[&OsStr]) -> OsString {
    let mut out: Vec<&OsStr> = Vec::new();
    for entry in paths.iter().flat_map(|p| entries(p)) {
        if entry.as_encoded_bytes().starts_with(b"/") && !out.contains(&entry) {
            out.push(entry);
        }
    }
    out.join(OsStr::new(":"))
}

/// The entries of one `PATH`.
fn entries(path: &OsStr) -> impl Iterator<Item = &OsStr> {
    path.as_encoded_bytes().split(|b| *b == b':').map(|e| {
        // SAFETY: split at an ASCII byte, which no encoded character holds a part of.
        unsafe { OsStr::from_encoded_bytes_unchecked(e) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_accounts_shell_comes_first_then_the_variable_then_zsh() {
        let pick = |account: Option<&str>, var: Option<&str>, ok: &[&str]| {
            login_shell(account.map(PathBuf::from), var.map(OsStr::new), |s| {
                ok.iter().any(|o| Path::new(o) == s)
            })
            .map(|s| s.to_string_lossy().into_owned())
        };
        let all = ["/a/fish", "/b/bash", "/bin/zsh"];
        assert_eq!(
            pick(Some("/a/fish"), Some("/b/bash"), &all).unwrap(),
            "/a/fish"
        );
        assert_eq!(pick(None, Some("/b/bash"), &all).unwrap(), "/b/bash");
        assert_eq!(pick(None, None, &all).unwrap(), "/bin/zsh");
        assert_eq!(
            pick(Some("/a/fish"), Some("/b/bash"), &["/b/bash", "/bin/zsh"]).unwrap(),
            "/b/bash"
        );
        assert_eq!(
            pick(Some("/a/fish"), Some("/b/bash"), &["/bin/zsh"]).unwrap(),
            "/bin/zsh"
        );
        assert!(pick(Some("/a/fish"), None, &[]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_asked_environment_names_the_chosen_shell_once() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let account = tmp.path().join("fish");
        std::fs::write(&account, "").unwrap();
        std::fs::set_permissions(&account, PermissionsExt::from_mode(0o755)).unwrap();
        let pairs: Vec<(OsString, OsString)> = vec![
            ("SHELL".into(), "/no/such/shell".into()),
            ("PATH".into(), "/t/bin".into()),
        ];
        let (shell, vars) = login_shell_env(Some(account.clone()), &pairs).unwrap();
        assert_eq!(shell, account);
        let shells: Vec<_> = vars.iter().filter(|(k, _)| k == "SHELL").collect();
        assert_eq!(shells, [&("SHELL".into(), account.into_os_string())]);
        assert!(vars.contains(&("PATH".into(), "/t/bin".into())));
    }

    #[test]
    fn a_shell_that_cant_be_run_or_only_refuses_is_not_usable() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in ["zsh", "/usr/bin/false", "/no/such/shell", "/bin/../bin/zsh"] {
            assert!(!usable(Path::new(bad)), "{bad}");
        }
        assert!(!usable(tmp.path()));
    }

    #[test]
    fn the_path_is_what_stands_between_the_marks() {
        let at =
            |text: &str| marked(text.as_bytes()).map(|p| String::from_utf8_lossy(p).into_owned());
        assert_eq!(
            at(&format!("noise {BEGIN}/a:/b\n{END} more")).unwrap(),
            "/a:/b"
        );
        for bad in [
            String::new(),
            format!("{BEGIN}/a"),
            format!("/a{END}"),
            format!("{END}/a{BEGIN}"),
            format!("{BEGIN}\n{END}"),
        ] {
            assert_eq!(at(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_login_shells_entries_come_first_and_each_one_once() {
        let p = LoginPath::new(
            || Ok("/x:/y::rel:/x".into()),
            Some("/y:/usr/bin:./bin".into()),
        );
        assert_eq!(p.get(), "/x:/y:/usr/bin");
    }

    #[test]
    fn without_an_answer_the_apps_own_path_and_the_usual_folders_are_used() {
        let p = LoginPath::new(|| Err("no".into()), Some("/usr/bin:/usr/local/bin".into()));
        assert_eq!(p.get(), "/usr/bin:/usr/local/bin:/opt/homebrew/bin");
        let p = LoginPath::new(|| Err("no".into()), None);
        assert_eq!(p.get(), "/opt/homebrew/bin:/usr/local/bin");
    }

    #[test]
    fn the_shell_is_asked_once_and_only_when_needed() {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let p = LoginPath::new(
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok("/x".into())
            },
            None,
        );
        let copy = p.clone();
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        assert_eq!(
            (p.get(), copy.get(), p.get()),
            ("/x".as_ref(), "/x".as_ref(), "/x".as_ref())
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(LoginPath::own(Some("/a::rel".into())).get(), "/a::rel");
        assert_eq!(format!("{p:?}"), "LoginPath(..)");
    }

    /// Shells in a temporary folder; no real startup file is read.
    #[cfg(target_os = "macos")]
    mod on_a_mac {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;

        fn script(dir: &Path, text: &str) -> PathBuf {
            let p = dir.join("shell");
            std::fs::write(&p, format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();
            p
        }

        fn env(home: &Path) -> Vec<(OsString, OsString)> {
            [
                ("HOME", home),
                ("ZDOTDIR", home),
                ("XDG_CONFIG_HOME", home),
                ("XDG_DATA_HOME", home),
                ("PATH", Path::new("/usr/bin:/bin")),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect()
        }

        fn ask(text: &str) -> (Result<OsString, String>, Duration) {
            let tmp = tempfile::tempdir().unwrap();
            let shell = script(tmp.path(), text);
            let at = Instant::now();
            let r = shell_path(&shell, PROBE_LIMIT, &env(tmp.path()));
            (r, at.elapsed())
        }

        /// The probe's own script, run by a plain shell whose `PATH` is `/from/shell`.
        const RUN: &str = "PATH=/from/shell:/usr/bin /bin/sh -c \"$4\"";

        #[test]
        fn a_shell_that_prints_its_path_is_believed_whatever_it_prints_around_it() {
            assert_eq!(ask(RUN).0.unwrap(), "/from/shell:/usr/bin");
            let noisy = format!("echo welcome; {RUN}; echo bye");
            assert_eq!(ask(&noisy).0.unwrap(), "/from/shell:/usr/bin");
        }

        #[test]
        fn it_gets_the_login_interactive_arguments_and_no_herdr_or_keitora_variable() {
            let tmp = tempfile::tempdir().unwrap();
            let out = tmp.path().join("seen");
            let shell = script(
                tmp.path(),
                &format!(
                    "echo \"$1 $2 $3\" > '{0}'; env >> '{0}'; {RUN}",
                    out.display()
                ),
            );
            let mut vars = env(tmp.path());
            vars.extend([
                ("HERDR_PANE_ID".into(), "w1:p1".into()),
                ("KEITORA_PANE".into(), "1".into()),
                ("LANG".into(), "C".into()),
            ]);
            shell_path(&shell, PROBE_LIMIT, &vars).unwrap();
            let seen = std::fs::read_to_string(out).unwrap();
            assert!(seen.starts_with("-l -i -c\n"), "{seen}");
            assert!(seen.contains("LANG=C"));
            assert!(
                !seen.contains("HERDR_") && !seen.contains("KEITORA_PANE"),
                "{seen}"
            );
        }

        #[test]
        fn a_shell_that_hangs_is_ended_in_time() {
            let (r, took) = ask("exec /bin/sleep 20");
            assert!(r.is_err());
            assert!(took < Duration::from_secs(4), "{took:?}");
            // One that answers first and then hangs still counts.
            let (r, took) = ask(&format!("{RUN}; exec /bin/sleep 20"));
            assert_eq!(r.unwrap(), "/from/shell:/usr/bin");
            assert!(took < Duration::from_secs(4), "{took:?}");
        }

        #[test]
        fn a_background_child_holding_the_pipe_doesnt_hold_the_answer() {
            let (r, took) = ask(&format!("/bin/sleep 6 & {RUN}"));
            assert_eq!(r.unwrap(), "/from/shell:/usr/bin");
            assert!(took < Duration::from_secs(4), "{took:?}");
            let (r, took) = ask("/bin/sleep 6 & exit 0");
            assert!(r.is_err());
            assert!(took < Duration::from_secs(4), "{took:?}");
        }

        #[test]
        fn a_shell_that_floods_or_fails_gives_no_path() {
            let flood = format!("/usr/bin/head -c 2097152 /dev/zero; {RUN}");
            let (r, took) = ask(&flood);
            assert!(r.is_err());
            assert!(took < Duration::from_secs(4), "{took:?}");
            assert!(ask("exit 3").0.is_err());
            let tmp = tempfile::tempdir().unwrap();
            assert!(shell_path(&tmp.path().join("no"), PROBE_LIMIT, &[]).is_err());
        }

        #[test]
        fn real_shells_say_the_path_their_startup_files_set() {
            for (shell, file, text) in [
                ("/bin/zsh", ".zprofile", "export PATH=/from/zsh:$PATH"),
                ("/bin/bash", ".bash_profile", "export PATH=/from/bash:$PATH"),
                (
                    "/opt/homebrew/bin/fish",
                    "fish/config.fish",
                    "set -gx PATH /from/fish $PATH",
                ),
            ] {
                if !Path::new(shell).is_file() {
                    eprintln!("skipped: no {shell}");
                    continue;
                }
                let tmp = tempfile::tempdir().unwrap();
                let f = tmp.path().join(file);
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, format!("echo hello\n{text}\n")).unwrap();
                let got = shell_path(Path::new(shell), PROBE_LIMIT, &env(tmp.path()))
                    .unwrap_or_else(|e| panic!("{shell}: {e}"));
                let name = shell.rsplit('/').next().unwrap();
                let got = got.to_string_lossy().into_owned();
                assert!(
                    got.split(':').any(|e| e == format!("/from/{name}")),
                    "{got}"
                );
            }
        }

        #[test]
        fn this_account_has_a_usable_shell() {
            let shell = login_shell(account_shell(), None, usable).unwrap();
            assert!(usable(&shell));
        }
    }
}
