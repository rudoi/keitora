//! What a transfer needs from its host, as types: the paths it reads and writes
//! ([`TransferHome`]), the environment its children get ([`ChildEnv`]), the Codex
//! executable it may run ([`VettedExe`]), how Codex is run ([`CodexLauncher`]) and
//! the worktree's terminal pane ([`PaneControl`]).

use std::any::Any;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use super::app_server::{apply_codex_env, AppServer, SpawnError};
use super::codex_env::CodexEnv;
use super::persist::{persist_worktree_cli_at, persist_worktree_cli_narrow_at};
use super::{HandoffSummary, ResumeRecord};
use crate::session::SessionKey;

/// Whether a path a child reported lies where the host allows.
pub type ContainFn = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

/// The machine paths a transfer touches, resolved by the host.
pub struct TransferHome {
    /// The user registry file (persist and project load).
    pub registry: PathBuf,
    /// The dir holding `<encoded-cwd>/<id>.jsonl`.
    pub claude_projects: PathBuf,
    /// The import check: a transcript must lie under `<user_home>/.claude/projects`.
    pub user_home: Option<PathBuf>,
    /// Schema and output files, and the handoff file.
    pub scratch: PathBuf,
    /// The environment every spawned child gets.
    pub child_env: ChildEnv,
    /// `None`: no containment.
    contain: Option<ContainFn>,
    /// How the worktree's new provider state is written to `registry`.
    registry_write: RegistryWrite,
}

/// How a transfer writes the worktree's provider state to its registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RegistryWrite {
    /// The registry is the host's own: [`persist_worktree_cli_at`].
    #[default]
    Whole,
    /// The registry is shared with another Keitora: only the worktree's `cli` and
    /// conversation ids, on a registry this build saves losslessly
    /// ([`persist_worktree_cli_narrow_at`]).
    Narrow,
}

impl TransferHome {
    /// A home without containment.
    pub fn new(
        registry: PathBuf,
        claude_projects: PathBuf,
        user_home: Option<PathBuf>,
        scratch: PathBuf,
        child_env: ChildEnv,
    ) -> TransferHome {
        TransferHome {
            registry,
            claude_projects,
            user_home,
            scratch,
            child_env,
            contain: None,
            registry_write: RegistryWrite::Whole,
        }
    }

    /// The same home, writing its registry only through the narrow write
    /// ([`RegistryWrite::Narrow`]).
    pub fn narrow_registry_write(self) -> TransferHome {
        TransferHome {
            registry_write: RegistryWrite::Narrow,
            ..self
        }
    }

    /// How this home writes its registry.
    pub fn registry_write(&self) -> RegistryWrite {
        self.registry_write
    }

    /// Persist `worktree`'s provider state of the resolved `project` to this home's
    /// registry, the way [`TransferHome::registry_write`] says.
    pub fn persist(
        &self,
        project: &keitora_tasks::ProjectConfig,
        worktree: &str,
        cli: keitora_tasks::CliKind,
        ids: keitora_tasks::ProviderIds,
    ) -> Result<(), String> {
        match self.registry_write {
            RegistryWrite::Whole => {
                persist_worktree_cli_at(&self.registry, project, worktree, cli, ids)
            }
            RegistryWrite::Narrow => {
                persist_worktree_cli_narrow_at(&self.registry, project, worktree, cli, ids)
            }
        }
    }

    /// The same home, refusing a reported path `f` rejects.
    pub fn contained_by(self, f: ContainFn) -> TransferHome {
        TransferHome {
            contain: Some(f),
            ..self
        }
    }

    /// `Ok` when there is no containment or `f(reported)` holds.
    pub fn contain(&self, reported: &Path) -> Result<(), String> {
        match &self.contain {
            Some(f) if !f(reported) => Err(format!(
                "Codex reported a home outside the allowed paths: {}",
                reported.display()
            )),
            _ => Ok(()),
        }
    }
}

/// The environment of a spawned Codex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildEnv {
    /// The host's own environment plus the resolved `PATH` and an explicit
    /// `CODEX_HOME`.
    Inherit,
    /// Exactly these variables; the resolved `PATH` and `CODEX_HOME` are ignored.
    Exact(Vec<(String, OsString)>),
}

impl ChildEnv {
    /// Set the environment on an already built command; runs last.
    pub fn apply(&self, cmd: &mut Command, env: &CodexEnv) {
        match self {
            ChildEnv::Inherit => apply_codex_env(cmd, env),
            ChildEnv::Exact(vars) => {
                cmd.env_clear();
                cmd.envs(vars.iter().map(|(k, v)| (k, v)));
            }
        }
    }
}

/// Says why a vetted executable is no longer the file that was vetted.
pub type RecheckFn = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// A Codex executable the host vetted, plus whatever keeps it vetted (an open
/// handle) for as long as the token lives, or tells that it no longer is.
#[derive(Clone)]
pub struct VettedExe {
    path: PathBuf,
    hold: Option<Arc<dyn Any + Send + Sync>>,
    recheck: Option<RecheckFn>,
}

impl VettedExe {
    /// The host trusts `path` as is (it runs the user's Codex).
    pub fn host_trusted(path: PathBuf) -> VettedExe {
        VettedExe {
            path,
            hold: None,
            recheck: None,
        }
    }

    /// Keep `hold` alive with the token.
    pub fn with_hold(self, hold: Arc<dyn Any + Send + Sync>) -> VettedExe {
        VettedExe {
            hold: Some(hold),
            ..self
        }
    }

    /// Ask `recheck` right before the executable is run, where a hold can't keep it from
    /// being replaced.
    pub fn with_recheck(self, recheck: RecheckFn) -> VettedExe {
        VettedExe {
            recheck: Some(recheck),
            ..self
        }
    }

    /// Whether the executable is still the one that was vetted, as far as its recheck can
    /// tell; `Ok` without one.
    pub fn recheck(&self) -> Result<(), String> {
        self.recheck.as_ref().map_or(Ok(()), |check| check())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether a hold is attached.
    pub fn is_held(&self) -> bool {
        self.hold.is_some()
    }
}

impl std::fmt::Debug for VettedExe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VettedExe")
            .field("path", &self.path)
            .field("held", &self.hold.is_some())
            .finish()
    }
}

/// How a transfer runs Codex.
pub trait CodexLauncher: Send + Sync {
    /// `codex --version`, parsed; `None` when unknown.
    fn version(&self, exe: &VettedExe, env: &CodexEnv, home: &TransferHome) -> Option<String>;
    /// Start `codex app-server` in `cwd`.
    fn spawn_app_server(
        &self,
        exe: &VettedExe,
        env: &CodexEnv,
        home: &TransferHome,
        cwd: &str,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<AppServer<Box<dyn std::io::Write + Send>>, SpawnError>;
    /// The headless handoff summary (`codex exec resume`), retried while the
    /// thread's writer lingers.
    fn run_summary(
        &self,
        exe: &VettedExe,
        env: &CodexEnv,
        home: &TransferHome,
        cwd: &str,
        resume: Option<&str>,
    ) -> Result<HandoffSummary, String>;
}

/// `codex --version` of `(exe, PATH)`, for [`ChildEnv::Inherit`].
pub type VersionProbe = Arc<dyn Fn(&str, Option<&str>) -> Option<String> + Send + Sync>;

/// Why a pane call failed. `Refused`: the host won't (a rule); `Failed`: it tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneError {
    Refused(String),
    Failed(String),
}

impl std::fmt::Display for PaneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PaneError::Refused(m) | PaneError::Failed(m) => f.write_str(m),
        }
    }
}

/// The worktree's terminal pane, as a transfer needs it. `key.project` is the
/// resolved project name.
pub trait PaneControl: Send + Sync {
    /// The user terminated the session (it stays down until launched).
    fn is_terminated(&self, key: &SessionKey) -> bool;
    /// The live session's generation, or `None` when nothing runs.
    fn live_gen(&self, key: &SessionKey) -> Result<Option<u64>, PaneError>;
    /// Kill generation `gen` of the session.
    fn kill(&self, key: &SessionKey, gen: u64) -> Result<(), PaneError>;
    /// Whether the session still runs.
    fn is_live(&self, key: &SessionKey) -> bool;
    /// Type `text`, wait `submit_delay_ms`, then submit.
    fn write_line(
        &self,
        key: &SessionKey,
        text: &str,
        submit_delay_ms: u32,
    ) -> Result<(), PaneError>;
    /// Overwrite the session's stored resume row.
    fn set_resume_record(&self, key: &SessionKey, rec: ResumeRecord) -> Result<(), PaneError>;
    /// Paste `text` (lines joined by `\n`, no other control character) as one bracketed
    /// block, wait `submit_delay_ms`, then submit. Refused where pasting isn't supported.
    fn paste_line(
        &self,
        _key: &SessionKey,
        _text: &str,
        _submit_delay_ms: u32,
    ) -> Result<(), PaneError> {
        Err(PaneError::Refused("pasting isn't supported here".into()))
    }
    /// The agent herdr reports in the session's pane now (`None`: none runs there): what a
    /// delivery's baseline is read from. Refused where it can't be read.
    fn lane_agent(
        &self,
        _key: &SessionKey,
    ) -> Result<Option<crate::herdr_agents::AgentInfo>, PaneError> {
        Err(PaneError::Refused("agents can't be read here".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::codex_env::{CodexHomeSource, ExeSource};

    fn env(path: Option<&str>, source: CodexHomeSource) -> CodexEnv {
        CodexEnv {
            exe: "codex".into(),
            exe_source: ExeSource::BareName,
            path: path.map(str::to_string),
            codex_home: PathBuf::from("/h/.codex"),
            codex_home_source: source,
            version: None,
        }
    }

    fn envs_of(cmd: &Command) -> Vec<(String, Option<String>)> {
        cmd.get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect()
    }

    fn home() -> TransferHome {
        TransferHome::new(
            PathBuf::from("/r/keitora.toml"),
            PathBuf::from("/u/.claude/projects"),
            Some(PathBuf::from("/u")),
            PathBuf::from("/s"),
            ChildEnv::Inherit,
        )
    }

    #[test]
    fn a_home_without_containment_accepts_any_path() {
        assert_eq!(home().contain(Path::new("/anywhere")), Ok(()));
    }

    #[test]
    fn a_contained_home_refuses_what_its_rule_rejects() {
        let h = home().contained_by(Arc::new(|p: &Path| p.starts_with("/sb")));
        assert_eq!(h.contain(Path::new("/sb/user/.codex")), Ok(()));
        let err = h.contain(Path::new("/live/.codex")).unwrap_err();
        assert!(err.contains("/live/.codex"), "{err}");
    }

    #[test]
    fn inherit_sets_path_and_only_an_explicit_codex_home() {
        let mut cmd = Command::new("x");
        ChildEnv::Inherit.apply(&mut cmd, &env(Some("/bin"), CodexHomeSource::Default));
        assert_eq!(
            envs_of(&cmd),
            vec![("PATH".to_string(), Some("/bin".to_string()))]
        );

        let mut cmd = Command::new("x");
        ChildEnv::Inherit.apply(&mut cmd, &env(None, CodexHomeSource::EnvVar));
        assert_eq!(
            envs_of(&cmd),
            vec![(
                "CODEX_HOME".to_string(),
                Some(PathBuf::from("/h/.codex").to_string_lossy().into_owned())
            )]
        );
    }

    #[test]
    fn exact_sets_only_its_own_variables() {
        let mut cmd = Command::new("x");
        cmd.env("STALE", "1");
        let exact = ChildEnv::Exact(vec![
            ("HOME".to_string(), OsString::from("/sb/user")),
            ("PATH".to_string(), OsString::from("/sb/bin")),
        ]);
        exact.apply(&mut cmd, &env(Some("/bin"), CodexHomeSource::EnvVar));
        let mut got = envs_of(&cmd);
        got.sort();
        assert_eq!(
            got,
            vec![
                ("HOME".to_string(), Some("/sb/user".to_string())),
                ("PATH".to_string(), Some("/sb/bin".to_string())),
            ]
        );
    }

    #[test]
    fn a_vetted_exe_keeps_its_hold() {
        let plain = VettedExe::host_trusted(PathBuf::from("/bin/codex"));
        assert_eq!(plain.path(), Path::new("/bin/codex"));
        assert!(!plain.is_held());
        let hold: Arc<dyn Any + Send + Sync> = Arc::new(7u8);
        let held = plain.with_hold(Arc::clone(&hold));
        assert!(held.is_held());
        assert_eq!(Arc::strong_count(&hold), 2);
        drop(held);
        assert_eq!(Arc::strong_count(&hold), 1);
    }

    #[test]
    fn a_vetted_exe_rechecks_only_when_told_how() {
        let plain = VettedExe::host_trusted(PathBuf::from("/bin/codex"));
        assert_eq!(plain.recheck(), Ok(()));
        let checked = plain.with_recheck(Arc::new(|| Err("changed".into())));
        assert_eq!(checked.clone().recheck(), Err("changed".into()));
        assert!(!checked.is_held());
        assert!(format!("{checked:?}").contains("/bin/codex"));
    }

    #[test]
    fn pane_error_displays_its_text_verbatim() {
        assert_eq!(
            PaneError::Failed("not connected".into()).to_string(),
            "not connected"
        );
        assert_eq!(PaneError::Refused("no".into()).to_string(), "no");
    }
}
