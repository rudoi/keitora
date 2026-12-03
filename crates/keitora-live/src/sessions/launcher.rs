//! Who launches agents on the live home's lanes.
//!
//! With the user's "Launch agents on live lanes" switch on (real projects only), Restart,
//! Fresh, boot resume and recovery start an agent in a live lane through the same resume
//! logic as a home lane. Which executable that agent is, and whether one can be started
//! at all, is this seam's answer: [`LiveAgentLauncher::exe_for`] is asked before anything
//! is written or opened, so its refusal leaves no trace.
//!
//! With the switch on, the production launcher is [`RealCliLauncher`]: the user's own CLI,
//! from the path saved in Settings or found by discovery, vetted here before the terminal
//! server vets it again. With it off, [`Unlaunchable`] stands in (recovery never queues a
//! live lane and a live Restart or Fresh is refused). Tests inject [`FakeLauncher`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::server::agent::vet_live_agent;
use keitora_surfaces::BackendError;
use keitora_tasks::CliKind;

use super::LiveLane;

/// Why an agent can't be launched on a live lane in this run.
pub const LIVE_LAUNCH_REFUSAL: &str = "agents don't launch on live lanes in this run";

/// Launches agents on live lanes: whether it can, and the vetted executable for one.
pub trait LiveAgentLauncher: Send + Sync {
    /// Whether agents can be launched on live lanes at all now.
    fn can_launch(&self) -> bool;
    /// The vetted agent executable for `cli` on this live lane, given the path the user
    /// saved for it (`configured`, the project's over the registry's), or the refusal.
    fn exe_for(
        &self,
        cli: CliKind,
        lane: &LiveLane,
        configured: Option<&str>,
    ) -> Result<PathBuf, BackendError>;
}

/// The launcher while agents don't run on live lanes: it never can.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unlaunchable;

impl LiveAgentLauncher for Unlaunchable {
    fn can_launch(&self) -> bool {
        false
    }

    fn exe_for(
        &self,
        _cli: CliKind,
        _lane: &LiveLane,
        _configured: Option<&str>,
    ) -> Result<PathBuf, BackendError> {
        Err(BackendError::Unavailable(LIVE_LAUNCH_REFUSAL.into()))
    }
}

/// Finds a CLI on the machine when no path is saved for it.
pub type DiscoverExe = Arc<dyn Fn(CliKind) -> Option<PathBuf> + Send + Sync>;

/// The user's own agent CLI (Claude, Codex or Antigravity): the saved path when it is
/// absolute and passes the vet, else discovery's. Either way it must be a file named for the
/// CLI (`claude.exe`, `codex.cmd`, `codex.bat`, `agy.exe`, ...) outside every folder of `forbidden` (the run's data folder, the app's
/// own, the Keitora homes), which hold no user CLI ([`vet_live_agent`]). A saved path that
/// fails the vet (an extensionless npm shim, a `.ps1`, a file since removed) falls back to
/// discovery; when that finds nothing that passes, the saved path's refusal is the answer.
/// The terminal server vets it again, against the same folders, before any pane runs it.
#[derive(Clone)]
pub struct RealCliLauncher {
    discover: DiscoverExe,
    forbidden: Vec<PathBuf>,
}

impl std::fmt::Debug for RealCliLauncher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealCliLauncher")
            .field("forbidden", &self.forbidden)
            .finish_non_exhaustive()
    }
}

impl RealCliLauncher {
    pub fn new(discover: DiscoverExe, forbidden: Vec<PathBuf>) -> RealCliLauncher {
        RealCliLauncher {
            discover,
            forbidden,
        }
    }

    /// The folders no live agent may lie in.
    pub fn forbidden(&self) -> &[PathBuf] {
        &self.forbidden
    }

    /// `exe` when it passes the vet for the CLI named `name`, else the refusal.
    fn vet(&self, name: &str, exe: PathBuf) -> Result<PathBuf, String> {
        match vet_live_agent(&[name], &exe, &self.forbidden) {
            Ok(_) => Ok(exe),
            Err(why) => Err(format!("{name} can't launch: {why}")),
        }
    }
}

impl LiveAgentLauncher for RealCliLauncher {
    /// A launcher that is switched on can try: a missing CLI surfaces per lane, as the
    /// launch's own refusal.
    fn can_launch(&self) -> bool {
        true
    }

    fn exe_for(
        &self,
        cli: CliKind,
        _lane: &LiveLane,
        configured: Option<&str>,
    ) -> Result<PathBuf, BackendError> {
        let name = cli.spec().binary;
        let saved = configured
            .map(str::trim)
            .filter(|p| !p.is_empty() && Path::new(p).is_absolute())
            .map(|p| self.vet(name, PathBuf::from(p)));
        let saved_refusal = match saved {
            Some(Ok(exe)) => return Ok(exe),
            Some(Err(why)) => Some(why),
            None => None,
        };
        let found = (self.discover)(cli).map(|exe| self.vet(name, exe));
        let why = match (found, saved_refusal) {
            (Some(Ok(exe)), _) => return Ok(exe),
            (_, Some(why)) => why,
            (Some(Err(why)), None) => why,
            (None, None) => format!("{name} wasn't found: set its path in Settings"),
        };
        Err(BackendError::Unavailable(why))
    }
}

/// A launcher for tests: it can launch, and answers `<dir>\<cli>.exe` (a path no real CLI
/// lives at), recording every lane it was asked for.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
pub struct FakeLauncher {
    dir: PathBuf,
    /// The executables' extension (`exe`, or `cmd` for npm-style shims).
    ext: &'static str,
    asked: std::sync::Mutex<Vec<(CliKind, LiveLane)>>,
}

#[cfg(any(test, feature = "test-support"))]
impl FakeLauncher {
    /// A launcher answering `<dir>\<cli>.exe`.
    pub fn new(dir: PathBuf) -> FakeLauncher {
        FakeLauncher {
            dir,
            ext: "exe",
            asked: std::sync::Mutex::default(),
        }
    }

    /// A launcher answering `<dir>\<cli>.cmd` (a batch shim, as npm installs a CLI).
    pub fn with_cmd_shims(dir: PathBuf) -> FakeLauncher {
        FakeLauncher {
            ext: "cmd",
            ..FakeLauncher::new(dir)
        }
    }

    /// Every `exe_for` so far, in order.
    pub fn asked(&self) -> Vec<(CliKind, LiveLane)> {
        keitora_core::locks::lock(&self.asked).clone()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl LiveAgentLauncher for FakeLauncher {
    fn can_launch(&self) -> bool {
        true
    }

    fn exe_for(
        &self,
        cli: CliKind,
        lane: &LiveLane,
        _configured: Option<&str>,
    ) -> Result<PathBuf, BackendError> {
        keitora_core::locks::lock(&self.asked).push((cli, lane.clone()));
        Ok(self.dir.join(format!("{}.{}", cli.spec().binary, self.ext)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane() -> LiveLane {
        LiveLane {
            key: "proj".into(),
            worktree: "alpha".into(),
            dir: PathBuf::from(r"D:\repos\proj-wt\alpha"),
        }
    }

    #[test]
    fn the_switched_off_launcher_never_launches_and_says_why() {
        let l = Unlaunchable;
        assert!(!l.can_launch());
        for cli in CliKind::ALL {
            match l.exe_for(cli, &lane(), Some(r"C:\tools\claude.exe")) {
                Err(BackendError::Unavailable(m)) => assert_eq!(m, LIVE_LAUNCH_REFUSAL),
                other => panic!("{cli:?}: {other:?}"),
            }
        }
        assert!(
            !LIVE_LAUNCH_REFUSAL.contains('#'),
            "no task number in the user's text"
        );
    }

    #[test]
    fn the_test_launcher_answers_a_fake_exe_per_cli_and_records_the_lane() {
        let bin = PathBuf::from(r"D:\scratch\live-bin");
        let l = FakeLauncher::new(bin.clone());
        assert!(l.can_launch());
        let exe = l.exe_for(CliKind::Codex, &lane(), None).unwrap();
        assert_eq!(exe, bin.join("codex.exe"));
        assert_eq!(l.asked(), [(CliKind::Codex, lane())]);
    }

    /// A temp tree: `saved\` and `found\` (each with empty, never-run `claude.exe`,
    /// `codex.cmd`, `codex.bat`, `agy.exe` and `agy.cmd`, and files no launch takes: an
    /// extensionless npm shim `claude` or `agy` and a `claude.ps1` or `agy.ps1`), and
    /// `data\` (the run's own folder, with them too).
    // Only the Windows tests (a live agent's path is a Windows drive path) use it.
    #[cfg(windows)]
    struct Tree {
        tmp: tempfile::TempDir,
    }

    #[cfg(windows)]
    impl Tree {
        fn new() -> Tree {
            let tmp = tempfile::TempDir::new().unwrap();
            for dir in ["saved", "found", "data"] {
                std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
                for f in [
                    "claude.exe",
                    "codex.cmd",
                    "codex.bat",
                    "agy.exe",
                    "agy.cmd",
                    "claude",
                    "claude.ps1",
                    "agy",
                    "agy.ps1",
                ] {
                    std::fs::write(tmp.path().join(dir).join(f), "").unwrap();
                }
            }
            Tree { tmp }
        }

        fn at(&self, rel: &str) -> PathBuf {
            self.tmp.path().join(rel)
        }

        fn s(&self, rel: &str) -> String {
            self.at(rel).display().to_string()
        }

        /// A launcher whose discovery answers `found\<cli>` (`.exe` for Claude and
        /// Antigravity, `.cmd` for Codex), with `data\` forbidden.
        #[cfg(windows)]
        fn launcher(&self) -> RealCliLauncher {
            let found = self.at("found");
            RealCliLauncher::new(
                Arc::new(move |cli| {
                    Some(match cli {
                        CliKind::Claude => found.join("claude.exe"),
                        CliKind::Codex => found.join("codex.cmd"),
                        CliKind::Antigravity => found.join("agy.exe"),
                    })
                }),
                vec![self.at("data")],
            )
        }
    }

    fn refused(r: Result<PathBuf, BackendError>) -> String {
        match r {
            Err(BackendError::Unavailable(m)) => m,
            other => panic!("not refused: {other:?}"),
        }
    }

    // A live agent's path is a Windows drive path.
    #[cfg(windows)]
    #[test]
    fn a_saved_absolute_path_wins_over_discovery() {
        let t = Tree::new();
        let l = t.launcher();
        assert!(l.can_launch());
        let saved = t.s("saved/claude.exe");
        assert_eq!(
            l.exe_for(CliKind::Claude, &lane(), Some(&saved)).unwrap(),
            t.at("saved/claude.exe")
        );
        assert_eq!(
            l.exe_for(CliKind::Claude, &lane(), None).unwrap(),
            t.at("found/claude.exe"),
            "nothing saved: discovery"
        );
    }

    // A live agent's path is a Windows drive path.
    #[cfg(windows)]
    #[test]
    fn a_blank_bare_or_relative_saved_path_falls_back_to_discovery() {
        let t = Tree::new();
        let l = t.launcher();
        for saved in [
            "",
            "  ",
            "claude",
            "claude.exe",
            r"tools\claude.exe",
            "~/claude.exe",
        ] {
            assert_eq!(
                l.exe_for(CliKind::Claude, &lane(), Some(saved)).unwrap(),
                t.at("found/claude.exe"),
                "{saved:?}"
            );
        }
    }

    // A live agent's path is a Windows drive path.
    #[cfg(windows)]
    #[test]
    fn a_cmd_shim_is_accepted() {
        let t = Tree::new();
        let l = t.launcher();
        assert_eq!(
            l.exe_for(CliKind::Codex, &lane(), None).unwrap(),
            t.at("found/codex.cmd")
        );
        let saved = t.s("saved/codex.cmd");
        assert_eq!(
            l.exe_for(CliKind::Codex, &lane(), Some(&saved)).unwrap(),
            t.at("saved/codex.cmd")
        );
    }

    /// A `.bat` shim is a shim too, saved or found.
    #[cfg(windows)]
    #[test]
    fn a_bat_shim_is_accepted() {
        let t = Tree::new();
        let saved = t.s("saved/codex.bat");
        assert_eq!(
            t.launcher()
                .exe_for(CliKind::Codex, &lane(), Some(&saved))
                .unwrap(),
            t.at("saved/codex.bat")
        );
        let found = t.at("found/codex.bat");
        let found_too = found.clone();
        let l = RealCliLauncher::new(Arc::new(move |_| Some(found.clone())), Vec::new());
        assert_eq!(l.exe_for(CliKind::Codex, &lane(), None).unwrap(), found_too);
    }

    /// A saved path that fails the vet falls back to discovery: an extensionless npm shim, a
    /// `.ps1`, a missing file, a file in a forbidden folder. With nothing found, or nothing
    /// that passes, the saved path's own refusal is the answer.
    #[cfg(windows)]
    #[test]
    fn a_saved_path_that_fails_the_vet_falls_back_to_discovery() {
        let t = Tree::new();
        let bad = [
            "saved/claude",
            "saved/claude.ps1",
            "saved/gone/claude.exe",
            "data/claude.exe",
        ];
        for rel in bad {
            let saved = t.s(rel);
            assert_eq!(
                t.launcher()
                    .exe_for(CliKind::Claude, &lane(), Some(&saved))
                    .unwrap(),
                t.at("found/claude.exe"),
                "{rel}"
            );
            let nothing = RealCliLauncher::new(Arc::new(|_| None), vec![t.at("data")]);
            let m = refused(nothing.exe_for(CliKind::Claude, &lane(), Some(&saved)));
            assert!(m.starts_with("claude can't launch: "), "{rel}: {m}");
            assert!(m.contains(&saved), "{rel}: names the saved path: {m}");
            let ps1 = t.at("found/claude.ps1");
            let bad_find =
                RealCliLauncher::new(Arc::new(move |_| Some(ps1.clone())), vec![t.at("data")]);
            let m2 = refused(bad_find.exe_for(CliKind::Claude, &lane(), Some(&saved)));
            assert_eq!(m2, m, "{rel}: the saved path's refusal, not discovery's");
        }
    }

    #[test]
    fn nothing_saved_and_nothing_found_is_refused_naming_the_cli() {
        let l = RealCliLauncher::new(Arc::new(|_| None), Vec::new());
        let m = refused(l.exe_for(CliKind::Codex, &lane(), None));
        assert_eq!(m, "codex wasn't found: set its path in Settings");
    }

    /// A launcher that finds nothing, forbidding `forbidden`.
    #[cfg(windows)]
    fn finding_nothing(forbidden: Vec<PathBuf>) -> RealCliLauncher {
        RealCliLauncher::new(Arc::new(|_| None), forbidden)
    }

    /// Every path the terminal server would refuse as an agent path is refused here first,
    /// in the launcher's words, though the file exists and is named for the CLI: a verbatim
    /// `\\?\` path, and a folder holding a character cmd would read.
    #[cfg(windows)]
    #[test]
    fn a_path_the_server_would_refuse_is_refused_by_the_launcher_first() {
        let t = Tree::new();
        let l = finding_nothing(Vec::new());
        let saved = t.at("saved").join("claude.exe");
        let mut bad = vec![format!(r"\\?\{}", saved.display())];
        for dir in ["a&b", "p%q", "x!y", "f(1)"] {
            std::fs::create_dir_all(t.at(dir)).unwrap();
            std::fs::write(t.at(dir).join("claude.exe"), "").unwrap();
            bad.push(t.at(dir).join("claude.exe").display().to_string());
        }
        for saved in bad {
            assert!(Path::new(&saved).is_file(), "{saved}");
            let m = refused(l.exe_for(CliKind::Claude, &lane(), Some(&saved)));
            assert!(m.starts_with("claude can't launch: "), "{m}");
        }
    }

    /// A forbidden folder is no way in under another spelling: through a junction to it,
    /// a path to the agent is refused, and so is the agent's own path when the junction is
    /// what is forbidden; a change of case is the same folder too.
    #[cfg(windows)]
    #[test]
    fn a_forbidden_folder_is_refused_however_it_is_spelled() {
        let t = Tree::new();
        let link = t.at("link");
        junction::create(t.at("data"), &link).unwrap();
        let through = link.join("claude.exe").display().to_string();
        let m = refused(finding_nothing(vec![t.at("data")]).exe_for(
            CliKind::Claude,
            &lane(),
            Some(&through),
        ));
        assert!(m.contains("holds no user CLI"), "{m}");
        let direct = t.s("data/claude.exe");
        let m =
            refused(finding_nothing(vec![link]).exe_for(CliKind::Claude, &lane(), Some(&direct)));
        assert!(m.contains("holds no user CLI"), "{m}");
        let upper = PathBuf::from(t.s("data").to_uppercase());
        let m =
            refused(finding_nothing(vec![upper]).exe_for(CliKind::Claude, &lane(), Some(&direct)));
        assert!(m.contains("holds no user CLI"), "{m}");
    }

    /// Antigravity launches on a live lane like the others: the saved path when it passes
    /// the vet, else discovery's; a `.cmd` shim is taken too.
    #[cfg(windows)]
    #[test]
    fn antigravity_launches_from_a_saved_or_found_path() {
        let t = Tree::new();
        let l = t.launcher();
        assert_eq!(
            l.exe_for(CliKind::Antigravity, &lane(), None).unwrap(),
            t.at("found/agy.exe"),
            "nothing saved: discovery"
        );
        for saved in ["saved/agy.exe", "saved/agy.cmd"] {
            assert_eq!(
                l.exe_for(CliKind::Antigravity, &lane(), Some(&t.s(saved)))
                    .unwrap(),
                t.at(saved),
                "{saved}"
            );
        }
    }

    /// A bad Antigravity executable is refused in the vet's words, naming `agy`: another
    /// CLI's file, an extensionless shim, a `.ps1`, a missing file, one in a forbidden
    /// folder. Discovery that finds a bad one is refused the same way, and finding nothing
    /// names `agy` too.
    #[cfg(windows)]
    #[test]
    fn a_bad_antigravity_exe_is_refused() {
        let t = Tree::new();
        let nothing = finding_nothing(vec![t.at("data")]);
        for rel in [
            "saved/claude.exe",
            "saved/agy",
            "saved/agy.ps1",
            "saved/gone/agy.exe",
            "data/agy.exe",
        ] {
            let saved = t.s(rel);
            let m = refused(nothing.exe_for(CliKind::Antigravity, &lane(), Some(&saved)));
            assert!(m.starts_with("agy can't launch: "), "{rel}: {m}");
            assert!(m.contains(&saved), "{rel}: names the saved path: {m}");
        }
        let other = t.s("saved/claude.exe");
        let m = refused(nothing.exe_for(CliKind::Antigravity, &lane(), Some(&other)));
        assert!(m.ends_with("is not agy"), "{m}");
        let wrong = t.at("found/claude.exe");
        let bad_find =
            RealCliLauncher::new(Arc::new(move |_| Some(wrong.clone())), vec![t.at("data")]);
        let m = refused(bad_find.exe_for(CliKind::Antigravity, &lane(), None));
        assert!(
            m.starts_with("agy can't launch: ") && m.ends_with("is not agy"),
            "{m}"
        );
        let m = refused(nothing.exe_for(CliKind::Antigravity, &lane(), None));
        assert_eq!(m, "agy wasn't found: set its path in Settings");
    }
}
