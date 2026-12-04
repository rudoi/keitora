//! The Mac rules: plain Unix paths compared byte for byte, Unix sockets, the user's shell.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{OwnershipProof, PlatformRules};
use crate::server::agent::{is_unix_run_line, unix_agent_shell, unix_run_line, AgentShell, Flavor};
use crate::server::herdr::lookup;
use crate::server::isolation::client_socket_for;

/// The longest socket path macOS takes, in bytes.
pub const SOCKET_MAX: usize = 103;

/// See the module doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacRules;

/// The path of the link the server keeps for SSH agents: the API socket's, with `.agent`.
fn agent_socket_for(api: &Path) -> PathBuf {
    let mut p = api.as_os_str().to_os_string();
    p.push(".agent");
    p.into()
}

/// Whether `s` is an absolute Unix path with no `.` or `..` part and no control character.
pub(crate) fn is_plain_abs(s: &str) -> bool {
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

/// Whether `p` is a file this user may run (off Unix: a file).
pub fn is_executable(p: &Path) -> bool {
    keitora_tasks::is_executable_file(p)
}

/// The shell `vars` name, once `runs` says it can be run.
fn shell_from(
    vars: &[(OsString, OsString)],
    runs: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let shell = lookup(vars, "SHELL").ok_or("SHELL is not set: no shell for the panes")?;
    let path = PathBuf::from(shell);
    if !is_shell_path(shell) || !runs(&path) {
        return Err(format!("{} can't be the panes' shell", path.display()));
    }
    Ok(path)
}

/// `s` with no trailing `/`, keeping the root.
fn trimmed(s: &str) -> &str {
    match s.trim_end_matches('/') {
        "" if !s.is_empty() => "/",
        t => t,
    }
}

impl PlatformRules for MacRules {
    fn proof(&self) -> OwnershipProof {
        OwnershipProof::SocketPeers
    }

    fn flavor(&self) -> Flavor {
        Flavor::Unix
    }

    fn endpoint(&self, socket: &Path) -> Result<String, String> {
        match socket.to_str() {
            Some(s) if !s.is_empty() && !s.contains('\0') => Ok(s.to_string()),
            _ => Err(format!("{} can't be a socket's path", socket.display())),
        }
    }

    fn same_endpoint(&self, a: &str, b: &str) -> bool {
        keitora_tasks::path_key::same_path(Path::new(a), Path::new(b))
    }

    fn check_endpoints(&self, api: &Path, client: &Path) -> Result<(), String> {
        self.endpoint(api)?;
        self.endpoint(client)?;
        if client != client_socket_for(api) {
            return Err(format!(
                "the client socket {} isn't the one the server makes beside {}",
                client.display(),
                api.display()
            ));
        }
        let longest = [api, client, &agent_socket_for(api)]
            .map(|p| p.as_os_str().len())
            .into_iter()
            .max()
            .unwrap_or_default();
        if longest > SOCKET_MAX {
            return Err(format!(
                "the terminal server's socket path is {longest} bytes; macOS allows \
                 {SOCKET_MAX}: use a shorter data folder"
            ));
        }
        Ok(())
    }

    fn default_api_socket(&self, home: &Path) -> PathBuf {
        home.join("k.sock")
    }

    fn is_home(&self, p: &Path) -> bool {
        p.to_str().is_some_and(is_plain_abs)
    }

    fn is_lane(&self, p: &Path) -> bool {
        p.to_str().is_some_and(is_plain_abs)
    }

    fn same_path(&self, a: &str, b: &str) -> bool {
        !a.is_empty() && trimmed(a) == trimmed(b)
    }

    fn overlap_folds_case(&self) -> bool {
        true
    }

    fn same_image(&self, a: &str, b: &str) -> bool {
        !a.is_empty() && a == b
    }

    fn profile_vars(&self) -> &'static [&'static str] {
        &["HOME"]
    }

    fn shell(&self, vars: &[(OsString, OsString)]) -> Result<PathBuf, String> {
        shell_from(vars, is_executable)
    }

    /// bash reads typed bytes past ASCII as keys unless its locale is UTF-8, so a path that
    /// holds one is refused there.
    fn agent_shell(&self, shell: &Path, path: Option<&str>, utf8: bool) -> Result<(), String> {
        let kind = unix_agent_shell(shell)?;
        match path {
            Some(p) if kind == AgentShell::Bash && !utf8 && !p.is_ascii() => Err(format!(
                "{p} can't be typed into bash: set LANG to a UTF-8 locale, or use zsh or fish"
            )),
            _ => Ok(()),
        }
    }

    fn run_line(&self, path: &str, tail: &[&str]) -> Result<String, String> {
        unix_run_line(path, tail)
    }

    fn is_run_line(&self, typed: &str) -> bool {
        is_unix_run_line(typed)
    }

    fn server_config(&self, shell: &Path) -> String {
        format!(
            "onboarding = false\n\n[update]\nversion_check = false\nmanifest_check = false\n\n\
             [terminal]\ndefault_shell = '{}'\nshell_mode = \"login\"\n\n\
             [session]\nresume_agents_on_restore = false\n",
            shell.display()
        )
    }

    fn stop_deadline(&self) -> Duration {
        Duration::from_secs(16)
    }

    fn stop_wait(&self) -> Duration {
        Duration::from_secs(5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path of `len` bytes ending in `name`, its folder made of `fill`.
    fn path_of(len: usize, name: &str, fill: &str) -> PathBuf {
        let pad = len - name.len() - 2;
        let mut dir = fill.repeat(pad / fill.len());
        dir.push_str(&"a".repeat(pad - dir.len()));
        let p = format!("/{dir}/{name}");
        assert_eq!(p.len(), len);
        PathBuf::from(p)
    }

    #[test]
    fn the_config_runs_the_users_shell_as_a_login_shell() {
        assert_eq!(
            MacRules.server_config(Path::new("/bin/zsh")),
            "onboarding = false\n\n[update]\nversion_check = false\nmanifest_check = false\n\n\
             [terminal]\ndefault_shell = '/bin/zsh'\nshell_mode = \"login\"\n\n\
             [session]\nresume_agents_on_restore = false\n"
        );
    }

    #[test]
    fn a_socket_is_its_own_endpoint() {
        let r = MacRules;
        assert_eq!(r.proof(), OwnershipProof::SocketPeers);
        assert_eq!(r.endpoint(Path::new("/t/k.sock")).unwrap(), "/t/k.sock");
        assert!(r.endpoint(Path::new("/t/k\0.sock")).is_err());
        assert!(r.endpoint(Path::new("")).is_err());
        assert!(r.same_endpoint("/no-such/k.sock", "/no-such/k.sock"));
        assert!(!r.same_endpoint("/no-such/k.sock", "/no-such/j.sock"));
        assert_eq!(
            r.default_api_socket(Path::new("/t")),
            Path::new("/t").join("k.sock")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_path_that_is_not_utf_8_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let p = Path::new(OsStr::from_bytes(b"/t/\xff.sock"));
        assert!(MacRules.endpoint(p).is_err());
        assert!(!MacRules.is_home(p));
        assert!(!MacRules.is_lane(p));
        assert!(!is_shell_path(p.as_os_str()));
    }

    #[cfg(unix)]
    #[test]
    fn one_socket_reached_through_a_link_is_the_same_endpoint() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(MacRules.same_endpoint(
            real.join("k.sock").to_str().unwrap(),
            link.join("k.sock").to_str().unwrap()
        ));
    }

    /// The longest of the three paths decides, in bytes. With the default name that is the
    /// client's; with a longer stem the agent link is never longer than it.
    #[test]
    fn every_socket_path_has_at_most_103_bytes() {
        for fill in ["a", "é"] {
            for (client_len, ok) in [(102, true), (103, true), (104, false)] {
                let client = path_of(client_len, "k-client.sock", fill);
                let api = client.with_file_name("k.sock");
                let r = MacRules.check_endpoints(&api, &client_socket_for(&api));
                assert_eq!(r.is_ok(), ok, "{fill} client {client_len}: {r:?}");
                if let Err(e) = r {
                    assert_eq!(
                        e,
                        "the terminal server's socket path is 104 bytes; macOS allows 103: \
                         use a shorter data folder"
                    );
                }
            }
            // With no `.sock` ending the agent link is the longest of the three: the API
            // path, then `.agent`, against `-client.sock` on a shorter stem.
            for (agent_len, ok) in [(102, true), (103, true), (104, false)] {
                let agent = path_of(agent_len, "a.longending.agent", fill);
                let api = agent.with_file_name("a.longending");
                assert_eq!(agent_socket_for(&api), agent);
                let client = client_socket_for(&api);
                assert!(client.as_os_str().len() < agent_len);
                let r = MacRules.check_endpoints(&api, &client);
                assert_eq!(r.is_ok(), ok, "{fill} agent {agent_len}: {r:?}");
            }
            // The API path: past the limit it is refused too (its link is longer still).
            for len in [102, 103, 104] {
                let api = path_of(len, "a.sock", fill);
                assert!(MacRules
                    .check_endpoints(&api, &client_socket_for(&api))
                    .is_err());
            }
        }
    }

    #[test]
    fn the_client_socket_keeps_the_name_the_server_derives() {
        let api = Path::new("/t").join("k.sock");
        assert!(MacRules
            .check_endpoints(&api, &Path::new("/t").join("k-client.sock"))
            .is_ok());
        for bad in ["/t/other.sock", "/u/k-client.sock", "/t/k.sock"] {
            assert!(
                MacRules.check_endpoints(&api, Path::new(bad)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn homes_and_lanes_are_plain_absolute_paths_compared_exactly() {
        let r = MacRules;
        for ok in [
            "/Users/x/proj",
            "/Users/x/My Project",
            "/Users/x/it's",
            r"/a\b",
            "/é",
        ] {
            assert!(r.is_home(Path::new(ok)) && r.is_lane(Path::new(ok)), "{ok}");
        }
        for bad in [
            "", "relative", "~/proj", "/a/../b", "/a/./b", "/a\nb", "/a/..", r"D:\t",
        ] {
            assert!(!r.is_home(Path::new(bad)), "{bad:?}");
            assert!(!r.is_lane(Path::new(bad)), "{bad:?}");
        }
        assert!(r.same_path("/a/b", "/a/b/"));
        assert!(r.same_path("/", "//"));
        for (a, b) in [
            ("/a/b", "/a/B"),
            ("/a/b", "/a/c"),
            ("", ""),
            ("/", ""),
            ("/a", r"\a"),
        ] {
            assert!(!r.same_path(a, b), "{a:?} {b:?}");
        }
    }

    #[test]
    fn an_overlap_check_folds_case() {
        assert!(MacRules.overlap_folds_case());
    }

    #[test]
    fn programs_compare_byte_for_byte_and_an_unreadable_one_matches_nothing() {
        let r = MacRules;
        assert!(r.same_image("/a/keitora-herdr", "/a/keitora-herdr"));
        for (a, b) in [
            ("/a/keitora-herdr", "/a/Keitora-herdr"),
            ("/a/keitora-herdr", "/a/keitora-herdr/"),
            ("", ""),
            ("", "/a"),
            ("/a", ""),
        ] {
            assert!(!r.same_image(a, b), "{a:?} {b:?}");
        }
    }

    #[test]
    fn the_shell_is_a_usable_shell_variable() {
        assert_eq!(MacRules.profile_vars(), ["HOME"]);
        let vars = |s: &str| vec![(OsString::from("SHELL"), OsString::from(s))];
        assert_eq!(
            shell_from(&vars("/bin/zsh"), |_| true).unwrap(),
            Path::new("/bin/zsh")
        );
        assert!(shell_from(&[], |_| true).unwrap_err().contains("SHELL"));
        assert!(shell_from(&vars("/bin/zsh"), |_| false).is_err());
        for bad in [
            "zsh",
            "/bin/../zsh",
            "/bin/it's",
            "/bin/z\nsh",
            "/usr/bin/false",
            "/sbin/nologin",
            "/bin/",
        ] {
            assert!(shell_from(&vars(bad), |_| true).is_err(), "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_file_with_a_run_bit_is_executable() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("sh");
        assert!(!is_executable(&f), "missing");
        std::fs::write(&f, "").unwrap();
        std::fs::set_permissions(&f, PermissionsExt::from_mode(0o644)).unwrap();
        assert!(!is_executable(&f));
        std::fs::set_permissions(&f, PermissionsExt::from_mode(0o755)).unwrap();
        assert!(is_executable(&f));
        assert!(!is_executable(tmp.path()), "a folder");
        let vars = [("SHELL".into(), f.clone().into_os_string())];
        assert_eq!(MacRules.shell(&vars).unwrap(), f);
    }

    #[test]
    fn an_agent_starts_only_in_a_shell_that_takes_its_path_as_typed() {
        let r = MacRules;
        let takes =
            |shell: &str, path: Option<&str>, utf8| r.agent_shell(Path::new(shell), path, utf8);
        for shell in ["/bin/zsh", "/bin/bash", "/opt/homebrew/bin/fish"] {
            assert!(takes(shell, None, false).is_ok());
            assert!(takes(shell, Some("/a b/$x/claude"), false).is_ok());
            assert!(takes(shell, Some("/é/claude"), true).is_ok());
        }
        assert!(takes("/bin/zsh", Some("/é/claude"), false).is_ok());
        assert!(takes("/opt/homebrew/bin/fish", Some("/é/claude"), false).is_ok());
        let m = takes("/bin/bash", Some("/é/claude"), false).unwrap_err();
        assert!(m.starts_with("/é/claude can't be typed into bash"), "{m}");
        assert!(takes("/bin/sh", None, true).is_err());
    }

    #[test]
    fn a_run_line_is_read_back_as_itself() {
        let line = MacRules.run_line("/a b/codex", &["resume", "--last"]);
        assert_eq!(line.as_deref(), Ok("exec '/a b/codex' resume --last"));
        assert!(
            !MacRules.is_run_line(&line.unwrap()),
            "not a live line of Codex's"
        );
        let line = MacRules.run_line("/a b/claude", &["--continue"]).unwrap();
        assert!(MacRules.is_run_line(&line));
        assert!(MacRules.run_line("/it's/claude", &[]).is_err());
    }

    #[test]
    fn a_stop_outlasts_the_servers_own_wait() {
        assert_eq!(MacRules.stop_deadline(), Duration::from_secs(16));
        assert_eq!(MacRules.stop_wait(), Duration::from_secs(5));
    }
}
