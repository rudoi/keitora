//! The Windows rules: drive paths compared without case, named pipes, `cmd.exe`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{app_dir, OwnershipProof, PlatformRules};
use crate::server::agent::{
    is_drive_path, is_plain_drive_dir, live_stem_in, live_tail_ok, Flavor, AGENT_EXIT_SUFFIX,
    AGENT_METACHARS,
};
use crate::server::herdr::{lookup, normalize_path};
use crate::server::isolation::{pipe_name, same_pipe};

/// The longest pipe name a home accepts.
pub const PIPE_MAX: usize = 240;

/// The server's config, rewritten on every start: no onboarding or update checks, no agent
/// resume on restore, and `cmd_exe` as every pane's shell (no profile scripts).
pub fn server_config(cmd_exe: &Path) -> String {
    format!(
        "onboarding = false\n\n[update]\nversion_check = false\nmanifest_check = false\n\n\
         [terminal]\ndefault_shell = '{}'\n\n[session]\nresume_agents_on_restore = false\n",
        cmd_exe.display()
    )
}

/// See the module doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsRules;

impl PlatformRules for WindowsRules {
    fn proof(&self) -> OwnershipProof {
        OwnershipProof::Markers
    }

    fn flavor(&self) -> Flavor {
        Flavor::Windows
    }

    fn endpoint(&self, socket: &Path) -> Result<String, String> {
        Ok(pipe_name(socket))
    }

    fn same_endpoint(&self, a: &str, b: &str) -> bool {
        same_pipe(a, b)
    }

    fn check_endpoints(&self, api: &Path, client: &Path) -> Result<(), String> {
        for name in [pipe_name(api), pipe_name(client)] {
            if name.len() > PIPE_MAX {
                return Err(format!("the pipe name {name} is too long"));
            }
        }
        Ok(())
    }

    fn default_api_socket(&self, home: &Path) -> PathBuf {
        app_dir(home).join("herdr.sock")
    }

    fn is_home(&self, p: &Path) -> bool {
        is_drive_path(&normalize_path(&p.to_string_lossy()))
    }

    fn is_lane(&self, p: &Path) -> bool {
        is_plain_drive_dir(p)
    }

    fn same_path(&self, a: &str, b: &str) -> bool {
        normalize_path(a) == normalize_path(b)
    }

    fn overlap_folds_case(&self) -> bool {
        false
    }

    fn same_image(&self, a: &str, b: &str) -> bool {
        !a.is_empty() && !b.is_empty() && normalize_path(a) == normalize_path(b)
    }

    fn profile_vars(&self) -> &'static [&'static str] {
        &["USERPROFILE"]
    }

    fn shell(&self, vars: &[(OsString, OsString)]) -> Result<PathBuf, String> {
        let system_root =
            lookup(vars, "SystemRoot").ok_or("SystemRoot is not set: no cmd.exe for the panes")?;
        let cmd_exe = PathBuf::from(system_root).join("System32").join("cmd.exe");
        let cmd_s = cmd_exe.to_string_lossy();
        if !is_drive_path(&normalize_path(&cmd_s)) || cmd_s.contains('\'') {
            return Err(format!("cmd.exe at {cmd_s} can't be the shell"));
        }
        Ok(cmd_exe)
    }

    fn agent_shell(&self, _: &Path, _: Option<&str>, _: bool) -> Result<(), String> {
        Ok(())
    }

    /// The quoted path, the words, then [`AGENT_EXIT_SUFFIX`].
    fn run_line(&self, path: &str, tail: &[&str]) -> Result<String, String> {
        let mut typed = format!("\"{path}\"");
        for word in tail {
            typed.push(' ');
            typed.push_str(word);
        }
        typed.push_str(AGENT_EXIT_SUFFIX);
        Ok(typed)
    }

    /// `"…"` around text with no cmd metacharacter or control character, then the words of a
    /// tail its agent's live grammar takes ([`live_tail_ok`]), each after one space, then
    /// exactly [`AGENT_EXIT_SUFFIX`].
    fn is_run_line(&self, typed: &str) -> bool {
        let Some((inner, rest)) = typed
            .strip_suffix(AGENT_EXIT_SUFFIX)
            .and_then(|s| s.strip_prefix('"'))
            .and_then(|s| s.split_once('"'))
        else {
            return false;
        };
        let words: Vec<&str> = match rest.strip_prefix(' ') {
            None if rest.is_empty() => Vec::new(),
            None => return false,
            Some(tail) => tail.split(' ').collect(),
        };
        let tail =
            live_stem_in(Flavor::Windows, inner).is_some_and(|stem| live_tail_ok(&stem, &words));
        tail && !inner.is_empty()
            && !inner
                .chars()
                .any(|c| AGENT_METACHARS.contains(&c) || c.is_control())
    }

    fn server_config(&self, shell: &Path) -> String {
        server_config(shell)
    }

    fn stop_deadline(&self) -> Duration {
        Duration::from_secs(3)
    }

    fn stop_wait(&self) -> Duration {
        Duration::from_secs(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn the_config_text_is_fixed() {
        assert_eq!(
            WindowsRules.server_config(Path::new(r"C:\Windows\System32\cmd.exe")),
            "onboarding = false\n\n[update]\nversion_check = false\nmanifest_check = false\n\n\
             [terminal]\ndefault_shell = 'C:\\Windows\\System32\\cmd.exe'\n\n\
             [session]\nresume_agents_on_restore = false\n"
        );
    }

    #[test]
    fn a_socket_is_served_on_its_pipe_compared_without_case() {
        let r = WindowsRules;
        assert_eq!(r.proof(), OwnershipProof::Markers);
        assert_eq!(
            r.endpoint(Path::new(r"D:\t\herdr.sock")).unwrap(),
            r"\\.\pipe\D:\t\herdr.sock"
        );
        assert!(r.same_endpoint(r"\\.\pipe\D:\A", r"\\.\PIPE\d:\a"));
        assert!(!r.same_endpoint(r"\\.\pipe\D:\A", r"\\.\pipe\D:\B"));
        let home = Path::new(r"D:\t\herdr");
        assert_eq!(
            r.default_api_socket(home),
            home.join("config").join("keitora-herdr").join("herdr.sock")
        );
    }

    #[test]
    fn a_pipe_name_past_the_limit_is_refused_for_either_socket() {
        let of = |n: usize| PathBuf::from("x".repeat(n - r"\\.\pipe\".len()));
        let ok = of(PIPE_MAX);
        assert!(WindowsRules.check_endpoints(&ok, &ok).is_ok());
        let long = of(PIPE_MAX + 1);
        assert!(WindowsRules
            .check_endpoints(&long, &ok)
            .unwrap_err()
            .contains("too long"));
        assert!(WindowsRules.check_endpoints(&ok, &long).is_err());
    }

    #[test]
    fn homes_and_lanes_are_drive_paths() {
        let r = WindowsRules;
        for ok in [r"D:\t", "d:/t", r"\\?\D:\t"] {
            assert!(r.is_home(Path::new(ok)) && r.is_lane(Path::new(ok)), "{ok}");
        }
        for bad in ["/Users/x", r"t\u", r"\\srv\share", ""] {
            assert!(!r.is_home(Path::new(bad)), "{bad}");
            assert!(!r.is_lane(Path::new(bad)), "{bad}");
        }
        assert!(!r.is_lane(Path::new(r"D:\t\..\u")));
        assert!(r.same_path(r"D:\T\", "d:/t"));
        assert!(!r.same_path(r"D:\t", r"D:\u"));
    }

    #[test]
    fn programs_compare_without_case_and_an_unreadable_one_matches_nothing() {
        let r = WindowsRules;
        assert!(r.same_image(r"C:\A\h.exe", r"\\?\c:\a\H.EXE"));
        assert!(!r.same_image(r"C:\a\h.exe", r"C:\b\h.exe"));
        assert!(!r.same_image("", ""));
    }

    #[test]
    fn the_shell_is_the_systems_cmd_exe() {
        let r = WindowsRules;
        assert_eq!(r.profile_vars(), ["USERPROFILE"]);
        assert_eq!(
            r.shell(&os(&[("SYSTEMROOT", r"C:\Windows")])).unwrap(),
            Path::new(r"C:\Windows").join("System32").join("cmd.exe")
        );
        assert!(r.shell(&os(&[])).unwrap_err().contains("SystemRoot"));
        for bad in [r"C:\it's", "relative"] {
            assert!(r.shell(&os(&[("SystemRoot", bad)])).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_run_line_is_the_quoted_path_its_words_and_exit() {
        let r = WindowsRules;
        assert_eq!(
            r.run_line(r"C:\x y\claude.exe", &["--continue"]).unwrap(),
            r#""C:\x y\claude.exe" --continue & exit"#
        );
        assert!(r.is_run_line(r#""C:\x y\claude.exe" --continue & exit"#));
        assert!(r.is_run_line(r#""C:\x\agy.cmd" & exit"#));
        for bad in [
            r#""C:\x\claude.exe""#,
            r#""C:\x\claude.exe" --help & exit"#,
            r#""C:\x%y\claude.exe" & exit"#,
            r#""C:\x\claude" & exit"#,
            "exec '/b/claude'",
        ] {
            assert!(!r.is_run_line(bad), "{bad}");
        }
        assert!(r
            .agent_shell(Path::new("cmd.exe"), Some("x"), false)
            .is_ok());
    }

    #[test]
    fn an_overlap_check_does_not_fold_case() {
        assert!(!WindowsRules.overlap_folds_case());
    }

    #[test]
    fn a_stop_gets_three_seconds_twice() {
        assert_eq!(WindowsRules.stop_deadline(), Duration::from_secs(3));
        assert_eq!(WindowsRules.stop_wait(), Duration::from_secs(3));
    }
}
