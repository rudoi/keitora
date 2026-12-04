//! The flow guard: the transfer, switch, drive and agent update run on the home's live
//! lanes ([`LiveFlows`], [`FlowGuard::require_flows`]), and on every OS but Windows not at
//! all. Codex is the user's own, vetted as a live lane's agent is
//! ([`FlowGuard::vet_live_codex`]), run under a filtered exact environment
//! ([`FlowGuard::live_child_env`]), with the registry written only through the narrow write
//! ([`FlowGuard::live_transfer_home`]). An agent CLI's update types only an absolute,
//! vetted program ([`FlowGuard::update_program`]).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;

use crate::server::agent::{agent_pane_path, is_plain_drive_dir, vet_live_agent};
use crate::server::herdr::lookup;
use keitora_core::agent_updates::model::{
    cmd_safe, npm_global_prefix, typed_update, typed_update_kind, InstallKind, UpdateCommand,
    CMD_METACHARS, SENTINEL,
};
use keitora_core::transfer::{ChildEnv, TransferHome, VettedExe};
use keitora_surfaces::BackendError;
use keitora_tasks::path_key;

/// The system variables every spawned CLI keeps from the app's own environment, in order:
/// the Run settings' one list, so a flow's spawn and a pane get the same ones.
pub use keitora_core::run::env_names::SYSTEM_VARS;

/// The answer on every OS but Windows.
pub const WINDOWS_ONLY: &str = "the live flows are Windows-only";

/// The variables a live flow's Codex keeps from the app's own environment besides
/// [`SYSTEM_VARS`], each only when the app has it: the user's profile, app data and temp
/// folders, who and where they are, the machine's standard program folders and processor
/// (what a node or Windows process expects to find), and `CODEX_HOME` when the user set one.
/// `PATH` is built (the vetted Codex's folder first); nothing else (no `HERDR_*`,
/// `KEITORA_*` or `CLAUDE_CODE_*`) is passed.
pub const LIVE_CHILD_VARS: [&str; 21] = [
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "CODEX_HOME",
    "TEMP",
    "TMP",
    "HOMEDRIVE",
    "HOMEPATH",
    "USERNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "OS",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
];

/// The programs a live agent update may type, by file stem: npm, or Claude's or
/// Antigravity's own updater.
pub const LIVE_UPDATE_STEMS: [&str; 3] = ["npm", "claude", "agy"];

/// What the transfer and switch on a real-projects home's live lanes may touch:
/// the user's registry (written only through the narrow write), their Claude projects and
/// Codex home, a scratch folder in the run's own data folder, the folders no agent CLI may
/// lie in, and the app's own values of [`LIVE_CHILD_VARS`] and `PATH`.
#[derive(Clone, Debug)]
pub struct LiveFlows {
    registry: PathBuf,
    claude_projects: Option<PathBuf>,
    user_home: Option<PathBuf>,
    codex_home: Option<PathBuf>,
    scratch: PathBuf,
    forbidden: Vec<PathBuf>,
    app_env: Vec<(String, OsString)>,
}

impl LiveFlows {
    /// See the type. `app_env` holds the app's `PATH`, [`LIVE_CHILD_VARS`] and
    /// `NPM_CONFIG_PREFIX` (others are ignored); `codex_home` is where Codex keeps its threads (`CODEX_HOME`, else
    /// `~\.codex`).
    pub(crate) fn new(
        registry: PathBuf,
        claude_projects: Option<PathBuf>,
        user_home: Option<PathBuf>,
        codex_home: Option<PathBuf>,
        scratch: PathBuf,
        forbidden: Vec<PathBuf>,
        app_env: Vec<(String, OsString)>,
    ) -> LiveFlows {
        LiveFlows {
            registry,
            claude_projects,
            user_home,
            codex_home,
            scratch,
            forbidden,
            app_env,
        }
    }

    /// The app's own value of `name`, when it has a non-empty one.
    fn app_var(&self, name: &str) -> Option<&OsStr> {
        lookup(&self.app_env, name)
    }

    /// The Claude projects folder the lanes' agents keep their transcripts in (where a
    /// transfer imports from), when known.
    pub(crate) fn claude_projects(&self) -> Option<&Path> {
        self.claude_projects.as_deref()
    }

    /// The user's own `CODEX_HOME`, when set.
    pub(crate) fn env_codex_home(&self) -> Option<String> {
        self.app_var("CODEX_HOME")
            .map(|v| v.to_string_lossy().into_owned())
    }

    /// The user's home folder.
    pub(crate) fn user_home(&self) -> Option<&Path> {
        self.user_home.as_deref()
    }

    /// The folder a live agent update's pane opens in: the user's home, when it is a plain
    /// drive folder. The live server opens no pane in any other (a UNC profile, say), so
    /// there the update is refused with this reason while the lanes run on.
    pub(crate) fn update_home(&self) -> Result<&Path, String> {
        let home = self
            .user_home
            .as_deref()
            .ok_or("an agent update on live lanes needs your home folder")?;
        if is_plain_drive_dir(home) {
            Ok(home)
        } else {
            Err(format!(
                "your home folder {} isn't on a drive (X:\\...), and an agent update's pane opens \
                 only there: update the CLI from a terminal",
                home.display()
            ))
        }
    }

    /// The npm on the app's own `PATH` that updates the npm install whose `<cli>.cmd` is
    /// `exe`: the first `npm.cmd` or `npm.exe` in a drive entry (quoted or not; never a
    /// relative one), kept only when it lies beside `exe` or installs global packages into
    /// `exe`'s folder ([`npm_global_prefix`], as that npm reads its config). `Ok(None)`: no
    /// npm found. An npm that would update another install is refused with the reason.
    pub(crate) fn path_npm_for(&self, exe: &Path) -> Result<Option<PathBuf>, String> {
        let Some(path) = self.app_var("PATH") else {
            return Ok(None);
        };
        let found = keitora_tasks::find_on_windows_path(
            &path.to_string_lossy(),
            &["npm.cmd", "npm.exe"],
            true,
            Path::is_file,
        );
        let (Some(npm), Some(cli_dir)) = (found, exe.parent()) else {
            return Ok(None);
        };
        let npm_dir = npm.parent().unwrap_or(&npm);
        if path_key::same_path(npm_dir, cli_dir) {
            return Ok(Some(npm));
        }
        let var = |k: &str| self.app_var(k).map(|v| v.to_string_lossy().into_owned());
        let home = self
            .user_home
            .as_deref()
            .map(|h| h.to_string_lossy().into_owned());
        let prefix = npm_global_prefix(&npm_dir.to_string_lossy(), home.as_deref(), &var, &|f| {
            std::fs::read_to_string(f).ok()
        });
        if path_key::same_path(Path::new(&prefix), cli_dir) {
            return Ok(Some(npm));
        }
        Err(format!(
            "the npm on your PATH ({}) installs into {prefix}, not {} where {} is: update it from \
             a terminal with the npm that installed it",
            npm.display(),
            cli_dir.display(),
            exe.display()
        ))
    }

    /// The program `program` (its text, `\`-separated) of an update with exactly `args`, as a
    /// token a live update pane may type: an absolute path vetted as a live lane's agent is
    /// ([`vet_live_agent`]: an existing `.exe`, `.cmd` or `.bat` named for one of
    /// [`LIVE_UPDATE_STEMS`], outside every folder no agent may lie in), whose stem
    /// `kind_of` takes for an update Keitora types (giving its kind), and held.
    fn vet_update(
        &self,
        program: &str,
        args: &str,
        kind_of: impl Fn(&str) -> Option<InstallKind>,
    ) -> Result<UpdateHold, String> {
        let exe = Path::new(program);
        let vetted = vet_live_agent(&LIVE_UPDATE_STEMS, exe, &self.forbidden)
            .map_err(|why| format!("the update can't run: {why}"))?;
        let Some(kind) = kind_of(&vetted.stem) else {
            return Err(format!(
                "`{} {args}` is not an update Keitora runs",
                vetted.path
            ));
        };
        Ok(UpdateHold {
            exe: hold_live(exe)?,
            // A native update is the CLI's own updater, which replaces itself.
            replaces_itself: kind == InstallKind::Native,
        })
    }
}

/// An update line's program, vetted and held (see [`FlowGuard::update_line`]).
#[derive(Debug)]
pub(crate) struct UpdateHold {
    /// The program, held open with only reads shared, so nothing renames, replaces or
    /// deletes it between its vet and the pane starting it.
    pub(crate) exe: VettedExe,
    /// The program is a CLI's own updater (`claude update`, `agy update`), which renames or
    /// replaces its own file as it runs: the hold must end as soon as the line is submitted,
    /// or the update fails on it.
    pub(crate) replaces_itself: bool,
}

/// Everything a flow may touch, decided once from the home.
pub struct FlowGuard {
    /// [`SYSTEM_VARS`] as the app has them; `Err(name)` names the first one missing.
    system: Result<Vec<(String, OsString)>, String>,
    /// What the home's live flows may touch; `None` on a home without them.
    live: Option<LiveFlows>,
}

impl FlowGuard {
    /// The guard of a home with no live flows yet; `system` is the app's own value of each
    /// of [`SYSTEM_VARS`] it has.
    pub(crate) fn new(system: Vec<(String, OsString)>) -> FlowGuard {
        let system = SYSTEM_VARS
            .iter()
            .map(|name| {
                lookup(&system, name)
                    .map(|v| (name.to_string(), v.to_os_string()))
                    .ok_or_else(|| name.to_string())
            })
            .collect();
        FlowGuard { system, live: None }
    }

    /// This guard with the home's `live` flows.
    pub(crate) fn with_live(self, live: Option<LiveFlows>) -> FlowGuard {
        FlowGuard { live, ..self }
    }

    /// The live flows `flow` (the call's own noun) runs with; `Unavailable` naming it on a
    /// home without them, and on every OS but Windows.
    pub(crate) fn require_flows(&self, flow: &str) -> Result<&LiveFlows, BackendError> {
        if !cfg!(windows) {
            return Err(BackendError::Unavailable(WINDOWS_ONLY.into()));
        }
        self.live.as_ref().ok_or_else(|| {
            BackendError::Unavailable(format!("{flow} runs only on the home's live lanes"))
        })
    }

    /// The live flows, when this guard has them.
    pub(crate) fn live_flows(&self) -> Option<&LiveFlows> {
        self.live.as_ref()
    }

    /// The live flows, or `require_flows`' refusal of `flow`.
    fn live(&self, flow: &str) -> Result<&LiveFlows, BackendError> {
        self.require_flows(flow)
    }

    /// The user's Codex at `exe` as a token a live flow may run: the live lane's agent vet
    /// ([`vet_live_agent`]: a `codex` `.exe`, `.cmd` or `.bat` file outside every folder no
    /// agent may lie in), then opened for reading with only reads shared, held with the token
    /// so it can't be replaced while the child runs.
    pub(crate) fn vet_live_codex(&self, exe: &Path) -> Result<VettedExe, BackendError> {
        let live = self.live("running Codex")?;
        let name = keitora_tasks::CliKind::Codex.spec().binary;
        vet_live_agent(&[name], exe, &live.forbidden)
            .map_err(|why| BackendError::Unavailable(format!("{name} can't run: {why}")))?;
        hold_live(exe).map_err(BackendError::Unavailable)
    }

    /// The exact environment a live flow's Codex at `exe` gets: [`SYSTEM_VARS`] from the
    /// app, `PATH` with `exe`'s folder first and then the app's own entries, and the app's
    /// [`LIVE_CHILD_VARS`] it has. Nothing else.
    pub(crate) fn live_child_env(&self, exe: Option<&Path>) -> Result<ChildEnv, BackendError> {
        let live = self.live("running Codex")?;
        let system = self.system.as_ref().map_err(|name| {
            BackendError::Unavailable(format!("the app's environment has no {name}"))
        })?;
        let mut vars = system.clone();
        let dir = exe
            .and_then(Path::parent)
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path = agent_pane_path(&dir, live.app_var("PATH"));
        vars.push(("PATH".to_string(), OsString::from(path)));
        vars.extend(
            LIVE_CHILD_VARS
                .iter()
                .filter_map(|k| Some((k.to_string(), live.app_var(k)?.to_os_string()))),
        );
        Ok(ChildEnv::Exact(vars))
    }

    /// The paths and environment a live transfer runs with: the user's registry (written only
    /// through the narrow write), their Claude projects and home, the run's own scratch
    /// folder and [`FlowGuard::live_child_env`] for the Codex at `codex`, with the Codex home
    /// Codex reports held to the one expected.
    pub(crate) fn live_transfer_home(&self, codex: &Path) -> Result<TransferHome, BackendError> {
        let live = self.live("transferring a session")?;
        let refuse = |what: &str| {
            BackendError::Unavailable(format!(
                "transferring a session on a live lane needs {what}"
            ))
        };
        let claude_projects = live
            .claude_projects
            .clone()
            .ok_or_else(|| refuse("your Claude projects folder"))?;
        let codex_home = live
            .codex_home
            .clone()
            .ok_or_else(|| refuse("your Codex home"))?;
        let env = self.live_child_env(Some(codex))?;
        Ok(TransferHome::new(
            live.registry.clone(),
            claude_projects,
            live.user_home.clone(),
            live.scratch.clone(),
            env,
        )
        .contained_by(std::sync::Arc::new(move |p: &Path| {
            path_key::same_path(p, &codex_home)
        }))
        .narrow_registry_write())
    }

    /// A live flow that runs no Codex (`flow`, the caller's noun: a switch, or typing a
    /// handoff summary): the user's registry (written only through the narrow write), the
    /// run's own scratch folder (the summary file), and nothing it runs (an empty
    /// environment). It needs neither the Codex home nor the Claude projects folder.
    pub(crate) fn live_quiet_home(&self, flow: &str) -> Result<TransferHome, BackendError> {
        let live = self.live(flow)?;
        Ok(TransferHome::new(
            live.registry.clone(),
            live.claude_projects.clone().unwrap_or_default(),
            live.user_home.clone(),
            live.scratch.clone(),
            ChildEnv::Exact(Vec::new()),
        )
        .narrow_registry_write())
    }

    /// A live flow's paths: the worktree `cwd` an absolute folder outside every folder no
    /// agent may run in, and a transcript inside the user's Claude projects folder.
    pub(crate) fn live_paths(&self, cwd: &Path, jsonl: Option<&Path>) -> Result<(), BackendError> {
        let live = self.live("transferring a session")?;
        let refuse = |why: String| Err(BackendError::Unavailable(why));
        if !cwd.is_absolute() || !cwd.is_dir() {
            return refuse(format!("{} is not a worktree folder", cwd.display()));
        }
        if let Some(f) = live.forbidden.iter().find(|f| path_key::inside(f, cwd)) {
            return refuse(format!(
                "{} lies in {}, which holds no worktree",
                cwd.display(),
                f.display()
            ));
        }
        if let Some(jsonl) = jsonl {
            let projects = live
                .claude_projects
                .as_deref()
                .ok_or_else(|| BackendError::Unavailable("no Claude projects folder".into()))?;
            if !path_key::inside(projects, jsonl) {
                return refuse(format!(
                    "{} lies outside your Claude projects folder",
                    jsonl.display()
                ));
            }
        }
        Ok(())
    }

    /// The run guard of `cli`'s agent update, in order: the program is a path (never a
    /// name looked up on `PATH`), the user's own, vetted for the update `cli` runs
    /// ([`LiveFlows::vet_update`]); and the command can be typed into `cmd.exe` as is. The
    /// vetted token is dropped here; the pane vets again when it types.
    /// A bare `npm` or `claude` would let `cmd` run one found in the pane's folder first; a live
    /// update only ever types an absolute, vetted program, and its pane sets
    /// `NoDefaultCurrentDirectoryInExePath=1` too.
    pub(crate) fn update_program(
        &self,
        cli: keitora_tasks::CliKind,
        cmd: &UpdateCommand,
    ) -> Result<(), String> {
        let live = self
            .require_flows("running an agent update")
            .map_err(|e| e.message().to_string())?;
        if !cmd.program_is_path {
            return Err(format!(
                "{} runs a program found on PATH; a live update runs only a program named by its path",
                cmd.display()
            ));
        }
        let program = cmd.program.replace('/', "\\");
        // The update `cli` installed as the command's kind types, run as `program`.
        let kind_of = |stem: &str| {
            typed_update(cli, cmd.kind)
                .filter(|t| t.program == stem && t.args == cmd.args)
                .map(|t| t.kind)
        };
        drop(live.vet_update(&program, cmd.args, kind_of)?);
        if !cmd_safe(cmd) {
            return Err("the update command can't be typed into cmd.exe".into());
        }
        Ok(())
    }

    /// The update line as typed into the `cmd.exe` update pane, checked again at type time:
    /// exactly `"<prog>"( <args>)? & call echo <sentinel>%^ERRORLEVEL%`, neither the program
    /// nor the arguments holding a cmd metacharacter or a control character, the program the
    /// user's own (its handle held by the returned token) and the arguments exactly an
    /// update's ([`LiveFlows::vet_update`]).
    pub(crate) fn update_line(&self, line: &str) -> Result<UpdateHold, String> {
        let live = self
            .require_flows("running an agent update")
            .map_err(|e| e.message().to_string())?;
        let refused = || "the update line can't be typed into cmd.exe".to_string();
        let tail = format!(" & call echo {SENTINEL}%^ERRORLEVEL%");
        let (program, rest) = line
            .strip_suffix(tail.as_str())
            .and_then(|l| l.strip_prefix('"'))
            .and_then(|l| l.split_once('"'))
            .ok_or_else(refused)?;
        let args = match rest.strip_prefix(' ') {
            None if rest.is_empty() => "",
            Some(args) if !args.is_empty() => args,
            _ => return Err(refused()),
        };
        let safe = |s: &str| {
            !s.chars()
                .any(|c| CMD_METACHARS.contains(&c) || c.is_control())
        };
        if program.is_empty() || !safe(program) || !safe(args) {
            return Err(refused());
        }
        // Any update Keitora types, run as one of [`LIVE_UPDATE_STEMS`].
        live.vet_update(program, args, |stem| typed_update_kind(stem, args))
    }
}

/// `exe` (already vetted) held open for reading, with only reads shared, as a launch token.
#[cfg(windows)]
fn hold_live(exe: &Path) -> Result<VettedExe, String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(exe)
        .map_err(|e| format!("{} can't be opened: {e}", exe.display()))?;
    // A live flow's launch token: the user's Codex, vetted as a live lane's agent and held.
    #[allow(clippy::disallowed_methods)]
    let token = VettedExe::host_trusted(exe.to_path_buf());
    Ok(token.with_hold(Arc::new(file)))
}

#[cfg(not(windows))]
fn hold_live(_: &Path) -> Result<VettedExe, String> {
    Err(WINDOWS_ONLY.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::unavailable;

    /// A folder no agent may lie in (with an npm tree), and a folder standing in for the
    /// user's machine.
    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        #[cfg_attr(not(windows), allow(dead_code))]
        outside: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::TempDir::new().unwrap();
        let base = path_key::plain(&std::fs::canonicalize(tmp.path()).unwrap());
        let root = base.join("forbidden");
        for dir in ["bin/npm", "tmp"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        Fixture {
            _tmp: tmp,
            root,
            outside,
        }
    }

    fn system() -> Vec<(String, OsString)> {
        vec![
            ("SystemRoot".into(), r"C:\Windows".into()),
            ("PATHEXT".into(), ".COM;.EXE".into()),
            ("ComSpec".into(), r"C:\Windows\System32\cmd.exe".into()),
            ("SystemDrive".into(), "C:".into()),
            ("windir".into(), r"C:\Windows".into()),
        ]
    }

    #[test]
    fn a_home_without_live_flows_refuses_every_flow_by_name() {
        let f = fixture();
        let none = FlowGuard::new(system());
        let want = if cfg!(windows) {
            "transferring a session runs only on the home's live lanes"
        } else {
            WINDOWS_ONLY
        };
        assert_eq!(
            unavailable(none.require_flows("transferring a session")),
            want
        );
        let cmd = UpdateCommand {
            program: f
                .root
                .join("bin/npm/npm.exe")
                .to_string_lossy()
                .into_owned(),
            program_is_path: true,
            args: "install -g @openai/codex@latest",
            kind: InstallKind::Npm,
        };
        assert!(none
            .update_program(keitora_tasks::CliKind::Codex, &cmd)
            .is_err());
    }

    #[cfg(windows)]
    mod windows {
        use super::*;

        /// A live guard over `f.outside` as the user's machine: its registry, Claude
        /// projects, Codex home and scratch there, `f.root` forbidden.
        fn live_guard(f: &Fixture) -> FlowGuard {
            let user = f.outside.join("user");
            let projects = user.join(".claude").join("projects");
            std::fs::create_dir_all(&projects).unwrap();
            let live = LiveFlows::new(
                f.outside.join("keitora.toml"),
                Some(projects),
                Some(user.clone()),
                Some(user.join(".codex")),
                f.outside.join("data").join("transfer"),
                vec![f.root.clone()],
                vec![("PATH".into(), r"D:\tools;D:\tools".into())],
            );
            FlowGuard::new(system()).with_live(Some(live))
        }

        /// The live flows: only on a live home; Codex is vetted as a live agent is and
        /// held; the child env is the system variables and `PATH` with Codex's folder
        /// first; the reported Codex home is held to the expected one; the registry is
        /// written narrowly.
        #[test]
        fn a_live_guard_runs_only_the_vetted_codex_and_pins_its_home() {
            let f = fixture();
            let g = live_guard(&f);
            assert!(g.require_flows("transferring a session").is_ok());

            let bin = f.outside.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let codex = bin.join("codex.cmd");
            std::fs::write(&codex, "").unwrap();
            let vetted = g.vet_live_codex(&codex).unwrap();
            assert!(vetted.is_held());
            std::fs::write(f.root.join("bin").join("codex.exe"), "").unwrap();
            let m = unavailable(g.vet_live_codex(&f.root.join("bin").join("codex.exe")));
            assert!(m.contains("which holds no user CLI"), "{m}");
            std::fs::write(bin.join("claude.exe"), "").unwrap();
            unavailable(g.vet_live_codex(&bin.join("claude.exe")));

            let ChildEnv::Exact(vars) = g.live_child_env(Some(&codex)).unwrap() else {
                panic!("exact");
            };
            let path = vars.iter().find(|(k, _)| k == "PATH").unwrap();
            assert_eq!(
                path.1,
                OsString::from(format!("{};D:\\tools", bin.display()))
            );
            assert_eq!(vars.len(), system().len() + 1, "{vars:?}");

            let home = g.live_transfer_home(&codex).unwrap();
            assert_eq!(
                home.registry_write(),
                keitora_core::transfer::RegistryWrite::Narrow
            );
            let codex_home = f.outside.join("user").join(".codex");
            std::fs::create_dir_all(&codex_home).unwrap();
            assert_eq!(home.contain(&codex_home), Ok(()));
            assert!(home.contain(&f.outside.join("elsewhere")).is_err());

            let wt = f.outside.join("wt");
            std::fs::create_dir_all(&wt).unwrap();
            assert!(g.live_paths(&wt, None).is_ok());
            unavailable(g.live_paths(&f.root.join("tmp"), None));
            unavailable(g.live_paths(&wt, Some(&f.outside.join("x.jsonl"))));
        }

        /// A live update types only an absolute, vetted program running exactly an update's
        /// arguments: npm for an npm update, Claude itself for `claude update`, Antigravity
        /// itself for `agy update` (each its own updater, released once submitted). A bare
        /// name, a program in a forbidden folder, another program, or altered arguments
        /// refuse, at the run's check and again at the typed line's.
        #[test]
        fn a_live_update_types_only_an_absolute_vetted_program_with_an_update_s_args() {
            use keitora_core::agent_updates::model::{render_run_line, ShellFamily};
            use keitora_tasks::CliKind::{Antigravity, Claude, Codex};
            const CLAUDE_NPM: &str = "install -g @anthropic-ai/claude-code@latest";
            const CODEX_NPM: &str = "install -g @openai/codex@latest";
            let f = fixture();
            let g = live_guard(&f);
            let node = f.outside.join("node");
            std::fs::create_dir_all(&node).unwrap();
            for name in ["npm.cmd", "npm.exe", "claude.exe", "codex.cmd", "agy.exe"] {
                std::fs::write(node.join(name), "").unwrap();
            }
            let cmd = |program: &Path, args: &'static str| UpdateCommand {
                program: program.to_string_lossy().replace('\\', "/"),
                program_is_path: true,
                args,
                kind: match args {
                    "update" => InstallKind::Native,
                    _ => InstallKind::Npm,
                },
            };
            let line = |c: &UpdateCommand| render_run_line(c, ShellFamily::Cmd, true);
            for (cli, program, args) in [
                (Claude, "npm.cmd", CLAUDE_NPM),
                (Claude, "npm.exe", CLAUDE_NPM),
                (Codex, "npm.cmd", CODEX_NPM),
                (Claude, "claude.exe", "update"),
                (Antigravity, "agy.exe", "update"),
            ] {
                let c = cmd(&node.join(program), args);
                g.update_program(cli, &c).unwrap();
                let held = g.update_line(&line(&c)).unwrap();
                assert!(held.exe.is_held(), "{program} {args}");
                assert_eq!(held.exe.path(), node.join(program).as_path());
                assert_eq!(
                    held.replaces_itself,
                    matches!(program, "claude.exe" | "agy.exe")
                );
            }
            // A bare name: refused before anything else, and never in the typed shape.
            let bare = UpdateCommand {
                program: "npm".into(),
                program_is_path: false,
                args: CODEX_NPM,
                kind: InstallKind::Npm,
            };
            let m = g.update_program(Codex, &bare).unwrap_err();
            assert!(
                m.contains("a live update runs only a program named by its path"),
                "{m}"
            );
            assert!(g.update_line(&line(&bare)).is_err());
            let refused = |cli, c: UpdateCommand| {
                let run = g.update_program(cli, &c).unwrap_err();
                let typed = g.update_line(&line(&c)).unwrap_err();
                format!("{run} / {typed}")
            };
            // A program in a folder no agent CLI may lie in.
            let forbidden = f.root.join("bin").join("npm").join("npm.cmd");
            std::fs::write(&forbidden, "").unwrap();
            let m = refused(Codex, cmd(&forbidden, CODEX_NPM));
            assert!(m.contains("which holds no user CLI"), "{m}");
            // Another program, or an update's arguments on the wrong one, or altered ones.
            for (cli, program, args) in [
                (Codex, "codex.cmd", "update"),
                (Claude, "claude.exe", CLAUDE_NPM),
                (Claude, "npm.cmd", "update"),
                (Antigravity, "agy.exe", "update now"),
                (Antigravity, "agy.exe", CODEX_NPM),
                (Antigravity, "npm.cmd", "update"),
                (
                    Codex,
                    "npm.cmd",
                    "install -g @openai/codex@latest --prefix D:\\x",
                ),
                (Codex, "npm.cmd", "install -g some-other-package"),
                (Codex, "npm.cmd", "install"),
            ] {
                refused(cli, cmd(&node.join(program), args));
            }
            // Codex's package for Claude's update.
            assert!(g
                .update_program(Claude, &cmd(&node.join("npm.cmd"), CODEX_NPM))
                .is_err());
            // A relative path, and a file that isn't there.
            refused(Codex, cmd(Path::new(r"node\npm.cmd"), CODEX_NPM));
            refused(
                Codex,
                cmd(&f.outside.join("gone").join("npm.cmd"), CODEX_NPM),
            );
            // A line not in the typed shape: something after the sentinel, or none.
            let ok = line(&cmd(&node.join("npm.cmd"), CODEX_NPM));
            assert!(g.update_line(&format!("{ok} & calc")).is_err());
            assert!(g.update_line(ok.split(" & ").next().unwrap()).is_err());
        }

        /// The app runs inside a live herdr pane, so its environment holds herdr's, Keitora's
        /// and Claude Code's own variables: a live flow's Codex gets none of them, only the
        /// user's own folders and the built `PATH`.
        #[test]
        fn a_live_child_env_never_carries_herdr_keitora_or_claude_code_vars() {
            let f = fixture();
            let user = f.outside.join("user");
            let app_env: Vec<(String, OsString)> = vec![
                ("PATH".into(), r"D:\tools".into()),
                ("USERPROFILE".into(), user.clone().into_os_string()),
                ("HERDR_SOCKET_PATH".into(), r"\\.\pipe\live-bogus".into()),
                ("herdr_socket_path".into(), r"\\.\pipe\live-bogus".into()),
                ("HERDR_CONFIG_PATH".into(), r"C:\live\bogus.toml".into()),
                ("KEITORA_HOME".into(), r"C:\live\home".into()),
                ("CLAUDE_CODE_SESSION_ID".into(), "live-session".into()),
            ];
            let live = LiveFlows::new(
                f.outside.join("keitora.toml"),
                None,
                Some(user.clone()),
                None,
                f.outside.join("data").join("transfer"),
                vec![f.root.clone()],
                app_env,
            );
            let g = FlowGuard::new(system()).with_live(Some(live));
            let bin = f.outside.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let codex = bin.join("codex.cmd");
            std::fs::write(&codex, "").unwrap();
            let ChildEnv::Exact(vars) = g.live_child_env(Some(&codex)).unwrap() else {
                panic!("exact");
            };
            for (k, _) in &vars {
                let up = k.to_ascii_uppercase();
                assert!(
                    !up.starts_with("HERDR_")
                        && !up.starts_with("KEITORA_")
                        && !up.starts_with("CLAUDE_CODE_"),
                    "{vars:?}"
                );
            }
            assert!(
                vars.iter()
                    .any(|(k, v)| k == "USERPROFILE" && v == user.as_os_str()),
                "{vars:?}"
            );
        }

        /// An update whose program `cmd.exe` would misread (a metacharacter in its path) is
        /// refused, though it is the user's own npm with an update's arguments.
        #[test]
        fn an_update_cmd_exe_would_misread_is_refused() {
            let f = fixture();
            let g = live_guard(&f);
            for dir in ["n%PATH%", "a&b", "x^y"] {
                let node = f.outside.join(dir);
                std::fs::create_dir_all(&node).unwrap();
                let npm = node.join("npm.cmd");
                std::fs::write(&npm, "").unwrap();
                let cmd = UpdateCommand {
                    program: npm.to_string_lossy().replace('\\', "/"),
                    program_is_path: true,
                    args: "install -g @openai/codex@latest",
                    kind: InstallKind::Npm,
                };
                let m = g
                    .update_program(keitora_tasks::CliKind::Codex, &cmd)
                    .unwrap_err();
                assert!(
                    m.ends_with("holds a character cmd would read"),
                    "{dir}: {m}"
                );
            }
        }
    }
}
