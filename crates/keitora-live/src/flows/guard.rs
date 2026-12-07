//! The flow guard: the transfer, switch, drive and agent update run on the home's live
//! lanes ([`LiveFlows`], [`FlowGuard::require_flows`]), which exist only where the home has a
//! server host (so not on Linux). Codex is the user's own, vetted as a live lane's agent is
//! ([`FlowGuard::vet_live_codex`]), run under a filtered exact environment
//! ([`FlowGuard::live_child_env`]), with the registry written only through the narrow write
//! ([`FlowGuard::live_transfer_home`]). An agent CLI's update types only an absolute,
//! vetted program ([`FlowGuard::update_program`]).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::login_env::LoginPath;
use crate::server::agent::{agent_pane_path, says_utf8, vet_live_agent, Flavor};
use crate::server::herdr::lookup;
use crate::server::platform::PlatformRules;
use keitora_core::agent_updates::model::{
    cmd_safe, posix_safe, typed_update, typed_update_kind, InstallKind, UpdateCommand,
    CMD_METACHARS, SENTINEL,
};
use keitora_core::transfer::{ChildEnv, TransferHome, VettedExe};
use keitora_surfaces::BackendError;
use keitora_tasks::path_key;

/// The system variables every spawned CLI keeps from the app's own environment, in order:
/// the Run settings' one list, so a flow's spawn and a pane get the same ones.
pub use keitora_core::run::env_names::SYSTEM_VARS;

/// The [`SYSTEM_VARS`] a live flow's Codex must get: on Unix none, which has no such variable.
#[cfg(not(unix))]
pub const LIVE_SYSTEM_VARS: [&str; 5] = SYSTEM_VARS;
/// The [`SYSTEM_VARS`] a live flow's Codex must get: on Unix none, which has no such variable.
#[cfg(unix)]
pub const LIVE_SYSTEM_VARS: [&str; 0] = [];

/// The variables a live flow's Codex keeps from the app's own environment besides
/// [`LIVE_SYSTEM_VARS`], each only when the app has it: the user's profile, app data and temp
/// folders, who and where they are, the machine's standard program folders and processor
/// (what a node or Windows process expects to find), and `CODEX_HOME` when the user set one.
/// `PATH` is built (the vetted Codex's folder first); nothing else (no `HERDR_*`,
/// `KEITORA_*` or `CLAUDE_CODE_*`) is passed.
#[cfg(not(unix))]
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

/// The variables a live flow's Codex keeps from the app's own environment, each only when the
/// app has it, by its exact name: the user's home (where Codex and npm find their own files),
/// who they are, their shell, temp folder and language, the XDG folders, `CODEX_HOME`, and
/// the standard proxy and certificate settings. `PATH` is built (the vetted Codex's folder
/// first); nothing else (no `HERDR_*`, `KEITORA_*`, `CLAUDE_CODE_*` or token) is passed.
#[cfg(unix)]
pub const LIVE_CHILD_VARS: [&str; 25] = [
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "CODEX_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

/// The variables that name npm's prefix, besides its files.
#[cfg(not(unix))]
pub(crate) const NPM_PREFIX_VARS: [&str; 1] = ["NPM_CONFIG_PREFIX"];
/// The variables that name npm's prefix, besides its files.
#[cfg(unix)]
pub(crate) const NPM_PREFIX_VARS: [&str; 2] = ["NPM_CONFIG_PREFIX", "npm_config_prefix"];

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
    /// The terminal server's login `PATH`, which takes the place of the app's own: an app
    /// opened from the Dock has a short one.
    login_path: Option<LoginPath>,
    /// Whether the run reads the machine's own login shell (never a Test home's).
    #[cfg_attr(not(unix), allow(dead_code))]
    machine: bool,
    /// The system rules the home's host judges by: where a pane may open, and how an agent's
    /// path is vetted.
    rules: &'static dyn PlatformRules,
}

impl LiveFlows {
    /// See the type. `app_env` holds the app's `PATH`, [`LIVE_CHILD_VARS`] and
    /// [`NPM_PREFIX_VARS`] (others are ignored); `codex_home` is where Codex keeps its threads (`CODEX_HOME`, else
    /// `~\.codex`); `rules` are the home's host's.
    #[allow(clippy::too_many_arguments)] // each is one fact of the home; a struct would only rename them
    pub(crate) fn new(
        registry: PathBuf,
        claude_projects: Option<PathBuf>,
        user_home: Option<PathBuf>,
        codex_home: Option<PathBuf>,
        scratch: PathBuf,
        forbidden: Vec<PathBuf>,
        app_env: Vec<(String, OsString)>,
        rules: &'static dyn PlatformRules,
    ) -> LiveFlows {
        LiveFlows {
            registry,
            claude_projects,
            user_home,
            codex_home,
            scratch,
            forbidden,
            app_env,
            login_path: None,
            machine: false,
            rules,
        }
    }

    /// These flows with the terminal server's `login_path` (`None`: the app's own `PATH`);
    /// `machine`: the run reads the machine's own login shell.
    pub(crate) fn with_login_path(self, login_path: Option<LoginPath>, machine: bool) -> LiveFlows {
        LiveFlows {
            login_path,
            machine,
            ..self
        }
    }

    /// The `PATH` a flow's programs are found on: the terminal server's login one (the first
    /// call may wait on the login shell), else the app's own.
    fn path(&self) -> Option<&OsStr> {
        match &self.login_path {
            Some(p) => Some(p.get()).filter(|p| !p.is_empty()),
            None => self.app_var("PATH"),
        }
    }

    /// The `PATH` a CLI's version is asked on, on Unix; `None` where no server says it and the
    /// run reads the machine's own login shell.
    #[cfg(unix)]
    pub(crate) fn probe_path(&self) -> Option<String> {
        if self.login_path.is_none() && self.machine {
            return None;
        }
        self.path().map(|p| p.to_string_lossy().into_owned())
    }

    /// The app's own value of `name` (on Unix, of exactly that name), when it has a
    /// non-empty one.
    fn app_var(&self, name: &str) -> Option<&OsStr> {
        if cfg!(unix) {
            let mut vars = self.app_env.iter();
            return vars
                .find(|(k, v)| k == name && !v.is_empty())
                .map(|(_, v)| v.as_os_str());
        }
        lookup(&self.app_env, name)
    }

    /// The value of `name` a live flow's Codex gets: the app's own, but on Unix the run's
    /// user home as `HOME`, so Codex looks where the run expects it to.
    fn child_var(&self, name: &str) -> Option<OsString> {
        if cfg!(unix) && name == "HOME" {
            if let Some(home) = &self.user_home {
                return Some(home.clone().into_os_string());
            }
        }
        self.app_var(name).map(OsStr::to_os_string)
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

    /// The folder a live agent update's pane opens in: the user's home, when it is a folder a
    /// pane may open in (a plain drive folder on Windows). The live server opens no pane in any other (a UNC profile, say), so
    /// there the update is refused with this reason while the lanes run on.
    pub(crate) fn update_home(&self) -> Result<&Path, String> {
        let home = self
            .user_home
            .as_deref()
            .ok_or("an agent update on live lanes needs your home folder")?;
        if self.rules.is_lane(home) {
            Ok(home)
        } else if self.rules.flavor() == Flavor::Unix {
            Err(format!(
                "your home folder {} isn't a plain absolute folder, and an agent update's pane \
                 opens only there: update the CLI from a terminal",
                home.display()
            ))
        } else {
            Err(format!(
                "your home folder {} isn't on a drive (X:\\...), and an agent update's pane opens \
                 only there: update the CLI from a terminal",
                home.display()
            ))
        }
    }

    /// The npm on the flows' `PATH` ([`LiveFlows::path`]) that updates the npm install whose `<cli>.cmd` is
    /// `exe`: the first `npm.cmd` or `npm.exe` in a drive entry (quoted or not; never a
    /// relative one), on Unix the first executable `npm` in an absolute entry; kept only when
    /// it lies beside `exe` or installs global packages into `exe`'s folder ([`npm_installs`],
    /// as that npm reads its config). `Ok(None)`: no npm found. An npm that would update another install is refused with the reason.
    pub(crate) fn path_npm_for(&self, exe: &Path) -> Result<Option<PathBuf>, String> {
        let Some(path) = self.path() else {
            return Ok(None);
        };
        let found = find_npm(path);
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
        let prefix = npm_installs(&npm_dir.to_string_lossy(), home.as_deref(), &var, &|f| {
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

    /// Whether a shell takes `program` whole when it is typed: a shell whose environment
    /// doesn't say UTF-8 may drop a letter that isn't ASCII.
    fn typed_whole(&self, program: &str) -> Result<(), String> {
        let vars: Vec<(OsString, OsString)> = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .filter_map(|k| Some((k.into(), self.app_var(k)?.to_os_string())))
            .collect();
        if program.is_ascii() || says_utf8(&vars) {
            return Ok(());
        }
        Err(format!(
            "{program} holds a letter that isn't plain ASCII, which a shell that isn't set to \
             UTF-8 may drop: update the CLI from a terminal"
        ))
    }

    /// The program `program` (its text, `\`-separated on Windows) of an update with exactly `args`, as a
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
        let vetted = vet_live_agent(
            self.rules.flavor(),
            &LIVE_UPDATE_STEMS,
            exe,
            &self.forbidden,
        )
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

/// The npm on the app's own `PATH`.
#[cfg(not(unix))]
fn find_npm(path: &OsStr) -> Option<PathBuf> {
    keitora_core::run::tools::find_on_windows_path(
        &path.to_string_lossy(),
        &["npm.cmd", "npm.exe"],
        true,
        Path::is_file,
    )
}

/// The npm on the app's own `PATH`.
#[cfg(unix)]
fn find_npm(path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("npm"))
        .find(|npm| keitora_core::run::tools::is_executable_file(npm))
}

/// Where the npm in a folder puts a global package's commands.
#[cfg(unix)]
use keitora_core::agent_updates::model::npm_global_bin_unix as npm_installs;
/// Where the npm in a folder puts a global package's commands.
#[cfg(not(unix))]
use keitora_core::agent_updates::model::npm_global_prefix as npm_installs;

/// An update line's program, vetted and held (see [`FlowGuard::update_line`]).
#[derive(Debug)]
pub(crate) struct UpdateHold {
    /// The program, held open with only reads shared, so nothing renames, replaces or
    /// deletes it between its vet and the pane starting it. On Unix nothing can be kept from
    /// doing so: its recheck says when it changed.
    pub(crate) exe: VettedExe,
    /// The program is a CLI's own updater (`claude update`, `agy update`), which renames or
    /// replaces its own file as it runs: the hold must end as soon as the line is submitted,
    /// or the update fails on it.
    pub(crate) replaces_itself: bool,
}

/// Everything a flow may touch, decided once from the home.
pub struct FlowGuard {
    /// [`LIVE_SYSTEM_VARS`] as the app has them; `Err(name)` names the first one missing.
    system: Result<Vec<(String, OsString)>, String>,
    /// What the home's live flows may touch; `None` on a home without them.
    live: Option<LiveFlows>,
}

impl FlowGuard {
    /// The guard of a home with no live flows yet; `system` is the app's own value of each
    /// of [`LIVE_SYSTEM_VARS`] it has.
    pub(crate) fn new(system: Vec<(String, OsString)>) -> FlowGuard {
        let system = LIVE_SYSTEM_VARS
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
    /// home without them (no server host, as on an OS that has none).
    pub(crate) fn require_flows(&self, flow: &str) -> Result<&LiveFlows, BackendError> {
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
        vet_live_agent(live.rules.flavor(), &[name], exe, &live.forbidden)
            .map_err(|why| BackendError::Unavailable(format!("{name} can't run: {why}")))?;
        hold_live(exe).map_err(BackendError::Unavailable)
    }

    /// The exact environment a live flow's Codex at `exe` gets: [`LIVE_SYSTEM_VARS`] from the
    /// app, `PATH` with `exe`'s folder first and then the flows' own entries, and the app's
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
        let path = agent_pane_path(live.rules.flavor(), &dir, live.path());
        vars.push(("PATH".to_string(), OsString::from(path)));
        vars.extend(
            LIVE_CHILD_VARS
                .iter()
                .filter_map(|k| Some((k.to_string(), live.child_var(k)?))),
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
    /// ([`LiveFlows::vet_update`]); and the command can be typed into `cmd.exe` (on Unix,
    /// a POSIX shell or fish) as is. The vetted token is dropped here; the pane vets again when it types.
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
        let program = match cfg!(unix) {
            true => cmd.program.clone(),
            false => cmd.program.replace('/', "\\"),
        };
        // The update `cli` installed as the command's kind types, run as `program`.
        let kind_of = |stem: &str| {
            typed_update(cli, cmd.kind)
                .filter(|t| t.program == stem && t.args == cmd.args)
                .map(|t| t.kind)
        };
        drop(live.vet_update(&program, cmd.args, kind_of)?);
        if cfg!(unix) {
            if !posix_safe(cmd) {
                return Err("the update command can't be typed into a shell".into());
            }
            return live.typed_whole(&program);
        }
        if !cmd_safe(cmd) {
            return Err("the update command can't be typed into cmd.exe".into());
        }
        Ok(())
    }

    /// The update line as typed into the `cmd.exe` update pane, checked again at type time:
    /// exactly `"<prog>"( <args>)? & call echo <sentinel>%^ERRORLEVEL%`, neither the program
    /// nor the arguments holding a cmd metacharacter or a control character, the program the
    /// user's own (its handle held by the returned token) and the arguments exactly an
    /// update's ([`LiveFlows::vet_update`]). On Unix the line is exactly
    /// `'<prog>'( <args>)?; echo "<sentinel>$?"`, or `$status` for fish.
    pub(crate) fn update_line(&self, line: &str) -> Result<UpdateHold, String> {
        let live = self
            .require_flows("running an agent update")
            .map_err(|e| e.message().to_string())?;
        if cfg!(unix) {
            let (program, args) = unix_update_parts(line)
                .ok_or_else(|| "the update line can't be typed into a shell".to_string())?;
            live.typed_whole(program)?;
            return live.vet_update(program, args, |stem| typed_update_kind(stem, args));
        }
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

/// The program and arguments of a Unix update line ([`FlowGuard::update_line`]); `None` for
/// anything else. A program holding a `'` ends there, so what follows no longer matches.
fn unix_update_parts(line: &str) -> Option<(&str, &str)> {
    let exits = ["$?", "$status"];
    let line = exits
        .iter()
        .find_map(|exit| line.strip_suffix(&format!("; echo \"{SENTINEL}{exit}\"")))?;
    let (program, rest) = line.strip_prefix('\'')?.split_once('\'')?;
    let args = match rest.strip_prefix(' ') {
        None if rest.is_empty() => "",
        Some(args) if !args.is_empty() => args,
        _ => return None,
    };
    let plain = |s: &str| !s.contains(['\'', '\\']) && !s.chars().any(char::is_control);
    (!program.is_empty() && plain(program) && plain(args)).then_some((program, args))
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

/// `exe` (already vetted) held open for reading, as a launch token. Unix has no lock on a
/// running program, so the hold keeps nothing from replacing it: the token's recheck, asked
/// right before it is run, says when `exe` no longer names the very file held, unchanged.
#[cfg(unix)]
fn hold_live(exe: &Path) -> Result<VettedExe, String> {
    use std::os::unix::fs::MetadataExt;
    type Identity = (u64, u64, u64, i64, i64);
    fn identity(m: &std::fs::Metadata) -> Identity {
        (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())
    }
    let opened = |e| format!("{} can't be opened: {e}", exe.display());
    let file = std::fs::File::open(exe).map_err(opened)?;
    let held = identity(&file.metadata().map_err(opened)?);
    let path = exe.to_path_buf();
    // A live flow's launch token: the user's Codex, vetted as a live lane's agent and held.
    #[allow(clippy::disallowed_methods)]
    let token = VettedExe::host_trusted(path.clone());
    Ok(token
        .with_hold(Arc::new(file))
        .with_recheck(Arc::new(move || match std::fs::metadata(&path) {
            Ok(now) if identity(&now) == held => Ok(()),
            _ => Err(format!("{} changed after it was checked", path.display())),
        })))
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
    fn a_guard_without_live_flows_refuses_by_name_on_every_os() {
        let f = fixture();
        let none = FlowGuard::new(system());
        assert_eq!(
            unavailable(none.require_flows("transferring a session")),
            "transferring a session runs only on the home's live lanes"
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

    /// Where an agent update's pane may open is the injected rules' call, on every OS.
    #[test]
    fn update_home_follows_the_injected_rules() {
        use crate::server::platform::{MacRules, WindowsRules};
        let at = |rules: &'static dyn PlatformRules, home: &str| {
            LiveFlows::new(
                "/t/keitora.toml".into(),
                None,
                Some(PathBuf::from(home)),
                None,
                "/t/scratch".into(),
                vec![],
                vec![],
                rules,
            )
            .update_home()
            .map(Path::to_path_buf)
        };
        let posix = "/Users/x";
        let drive = r"C:\Users\x";
        assert_eq!(at(&MacRules, posix), Ok(PathBuf::from(posix)));
        assert!(at(&WindowsRules, posix)
            .unwrap_err()
            .contains("isn't on a drive"));
        assert_eq!(at(&WindowsRules, drive), Ok(PathBuf::from(drive)));
        assert!(at(&MacRules, drive)
            .unwrap_err()
            .contains("isn't a plain absolute folder"));
    }

    /// Without a lock on the file, a held program that is replaced, changed, re-pointed or
    /// deleted is found out before it runs.
    #[cfg(unix)]
    #[test]
    fn a_held_program_that_changed_fails_its_recheck() {
        use std::os::unix::fs::symlink;
        let f = fixture();
        let exe = f.outside.join("codex");
        let write = |p: &Path, text: &str| std::fs::write(p, text).unwrap();
        let held = |p: &Path| {
            let token = hold_live(p).unwrap();
            assert!(token.is_held());
            assert_eq!(token.recheck(), Ok(()));
            token
        };
        let changed = |token: &VettedExe| {
            let why = token.recheck().unwrap_err();
            let want = format!("{} changed after it was checked", token.path().display());
            assert_eq!(why, want);
        };
        write(&exe, "one");
        let token = held(&exe);
        let other = f.outside.join("other");
        write(&other, "one");
        std::fs::rename(&other, &exe).unwrap();
        changed(&token);

        let token = held(&exe);
        write(&exe, "one two");
        changed(&token);

        let link = f.outside.join("link");
        symlink(&exe, &link).unwrap();
        let token = held(&link);
        write(&other, "one two");
        std::fs::remove_file(&link).unwrap();
        symlink(&other, &link).unwrap();
        changed(&token);

        let token = held(&exe);
        std::fs::remove_file(&exe).unwrap();
        changed(&token);
        let why = hold_live(&exe).unwrap_err();
        assert!(why.contains("can't be opened"), "{why}");
    }

    /// The Mac's own rules; `mod windows` has the same on Windows.
    #[cfg(target_os = "macos")]
    mod mac {
        use super::*;
        use keitora_core::agent_updates::model::{render_run_line, ShellFamily};
        use keitora_core::hooks::claude::write_executable;
        use keitora_tasks::CliKind::{Antigravity, Claude, Codex};

        const CLAUDE_NPM: &str = "install -g @anthropic-ai/claude-code@latest";
        const CODEX_NPM: &str = "install -g @openai/codex@latest";
        const SHELLS: [ShellFamily; 2] = [ShellFamily::Posix, ShellFamily::Fish];

        /// Live flows over `f.outside` as the user's machine, with the app's own `app_env`.
        fn flows(f: &Fixture, app_env: &[(&str, &str)]) -> LiveFlows {
            let user = f.outside.join("user");
            let projects = user.join(".claude").join("projects");
            std::fs::create_dir_all(&projects).unwrap();
            let env = app_env.iter().map(|(k, v)| (k.to_string(), v.into()));
            LiveFlows::new(
                f.outside.join("keitora.toml"),
                Some(projects),
                Some(user.clone()),
                Some(user.join(".codex")),
                f.outside.join("data").join("transfer"),
                vec![f.root.clone()],
                env.collect(),
                &crate::server::platform::MacRules,
            )
        }

        fn guard(f: &Fixture, app_env: &[(&str, &str)]) -> FlowGuard {
            FlowGuard::new(system()).with_live(Some(flows(f, app_env)))
        }

        /// An executable `name` in `dir` (made when missing).
        fn program(dir: &Path, name: &str) -> PathBuf {
            std::fs::create_dir_all(dir).unwrap();
            let p = dir.join(name);
            write_executable(&p, "#!/bin/sh\n");
            p
        }

        fn vars(g: &FlowGuard, exe: &Path) -> Vec<(String, OsString)> {
            match g.live_child_env(Some(exe)).unwrap() {
                ChildEnv::Exact(vars) => vars,
                ChildEnv::Inherit => panic!("exact"),
            }
        }

        fn cmd(program: &Path, args: &'static str) -> UpdateCommand {
            UpdateCommand {
                program: program.to_string_lossy().into_owned(),
                program_is_path: true,
                args,
                kind: match args {
                    "update" => InstallKind::Native,
                    _ => InstallKind::Npm,
                },
            }
        }

        #[test]
        fn a_live_guard_runs_only_the_vetted_codex_and_pins_its_home() {
            let f = fixture();
            let g = guard(&f, &[("PATH", "/t/tools:rel::/t/tools")]);
            assert!(g.require_flows("transferring a session").is_ok());

            let bin = f.outside.join("bin");
            let codex = program(&bin, "codex");
            let vetted = g.vet_live_codex(&codex).unwrap();
            assert!(vetted.is_held());
            assert_eq!(vetted.recheck(), Ok(()));
            program(&bin, "codex");
            std::fs::write(&codex, "another").unwrap();
            assert!(vetted.recheck().is_err(), "it changed");
            let inside = program(&f.root.join("bin"), "codex");
            let m = unavailable(g.vet_live_codex(&inside));
            assert!(m.contains("which holds no user CLI"), "{m}");
            unavailable(g.vet_live_codex(&program(&bin, "claude")));

            let vars = vars(&g, &codex);
            let path = vars.iter().find(|(k, _)| k == "PATH").unwrap();
            assert_eq!(
                path.1,
                OsString::from(format!("{}:/t/tools", bin.display()))
            );
            let home = f.outside.join("user").into_os_string();
            assert!(vars.contains(&("HOME".into(), home)), "{vars:?}");
            assert_eq!(vars.len(), 2, "{vars:?}");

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

        #[test]
        fn a_live_child_env_holds_the_listed_variables_the_app_has_and_nothing_else() {
            let f = fixture();
            let mut app: Vec<(&str, &str)> = LIVE_CHILD_VARS.iter().map(|k| (*k, "v")).collect();
            app.extend([
                ("PATH", "/t/tools"),
                ("HERDR_SOCKET_PATH", "/t/bogus.sock"),
                ("KEITORA_HOME", "/t/home"),
                ("CLAUDE_CODE_SESSION_ID", "bogus"),
                ("SSH_AUTH_SOCK", "/t/ssh"),
                ("OPENAI_API_KEY", "bogus"),
                ("NPM_CONFIG_PREFIX", "/t/npm"),
                ("lang", "wrong case"),
            ]);
            let codex = program(&f.outside.join("bin"), "codex");
            let got = vars(&guard(&f, &app), &codex);
            let names: Vec<&str> = got.iter().map(|(k, _)| k.as_str()).collect();
            let mut want = vec!["PATH"];
            want.extend(LIVE_CHILD_VARS);
            assert_eq!(names, want);
            // A name in another case is another variable; an empty one is none.
            let got = vars(
                &guard(&f, &[("lang", "x"), ("Http_Proxy", "x"), ("TMPDIR", "")]),
                &codex,
            );
            let names: Vec<&str> = got.iter().map(|(k, _)| k.as_str()).collect();
            assert_eq!(names, ["PATH", "HOME"]);
        }

        #[test]
        fn an_update_pane_opens_only_in_a_plain_home() {
            let at = |home: Option<&str>| {
                let live = LiveFlows::new(
                    "/t/keitora.toml".into(),
                    None,
                    home.map(PathBuf::from),
                    None,
                    "/t/scratch".into(),
                    vec![],
                    vec![],
                    &crate::server::platform::MacRules,
                );
                live.update_home().map(Path::to_path_buf)
            };
            assert_eq!(at(Some("/Users/me")), Ok(PathBuf::from("/Users/me")));
            for bad in ["me", "~/me", "/Users/../me", "/Users/m\ne"] {
                let why = at(Some(bad)).unwrap_err();
                assert!(why.contains("isn't a plain absolute folder"), "{why}");
            }
            assert!(at(None).is_err());
        }

        /// An app opened from the Dock has a short `PATH`: the server's login one is used,
        /// and the login shell is asked once.
        #[test]
        fn the_flows_find_programs_on_the_servers_login_path() {
            use std::sync::atomic::{AtomicUsize, Ordering};
            let f = fixture();
            let bin = f.outside.join("node").join("bin");
            let (npm, codex) = (program(&bin, "npm"), program(&bin, "codex"));
            let asked = Arc::new(AtomicUsize::new(0));
            let (n, login) = (asked.clone(), bin.clone().into_os_string());
            let path = LoginPath::new(
                move || {
                    n.fetch_add(1, Ordering::SeqCst);
                    Ok(login.clone())
                },
                Some("/t/short".into()),
            );
            let live = flows(&f, &[("PATH", "/t/short")]).with_login_path(Some(path), true);
            assert_eq!(asked.load(Ordering::SeqCst), 0, "asked when first needed");
            assert_eq!(live.path_npm_for(&codex), Ok(Some(npm)));
            let want = format!("{}:/t/short", bin.display());
            assert_eq!(live.probe_path().as_deref(), Some(want.as_str()));
            let g = FlowGuard::new(system()).with_live(Some(live));
            let vars = vars(&g, &codex);
            let got = vars.iter().find(|(k, _)| k == "PATH").unwrap();
            assert_eq!(got.1, OsString::from(want));
            assert_eq!(asked.load(Ordering::SeqCst), 1);
        }

        #[test]
        fn a_run_on_a_given_home_never_asks_the_login_shell() {
            let f = fixture();
            let own = || flows(&f, &[("PATH", "/t/own")]);
            assert_eq!(own().probe_path().as_deref(), Some("/t/own"));
            let path = LoginPath::own(Some("/t/server".into()));
            let home = own().with_login_path(Some(path), false);
            assert_eq!(home.probe_path().as_deref(), Some("/t/server"));
            // The machine's own run, its server not built: the shell is asked as before.
            assert_eq!(own().with_login_path(None, true).probe_path(), None);
        }

        /// The Mac twin of `mod windows`' test of the same name.
        #[test]
        fn a_live_update_types_only_an_absolute_vetted_program_with_an_update_s_args() {
            let f = fixture();
            let g = guard(&f, &[]);
            let node = f.outside.join("my $node `x`");
            for name in ["npm", "claude", "codex", "agy"] {
                program(&node, name);
            }
            for (cli, name, args) in [
                (Claude, "npm", CLAUDE_NPM),
                (Codex, "npm", CODEX_NPM),
                (Claude, "claude", "update"),
                (Antigravity, "agy", "update"),
            ] {
                let c = cmd(&node.join(name), args);
                g.update_program(cli, &c).unwrap();
                for family in SHELLS {
                    let held = g.update_line(&render_run_line(&c, family, false)).unwrap();
                    assert!(held.exe.is_held(), "{name} {args}");
                    assert_eq!(held.exe.recheck(), Ok(()));
                    assert_eq!(held.exe.path(), node.join(name).as_path());
                    assert_eq!(held.replaces_itself, name != "npm");
                }
            }
            let line = |c: &UpdateCommand| render_run_line(c, ShellFamily::Posix, false);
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
            let forbidden = program(&f.root.join("bin").join("npm"), "npm");
            let m = refused(Codex, cmd(&forbidden, CODEX_NPM));
            assert!(m.contains("which holds no user CLI"), "{m}");
            for (cli, name, args) in [
                (Codex, "codex", "update"),
                (Claude, "claude", CLAUDE_NPM),
                (Claude, "npm", "update"),
                (Antigravity, "agy", "update now"),
                (Antigravity, "agy", CODEX_NPM),
                (Codex, "npm", "install -g @openai/codex@latest --prefix /x"),
                (Codex, "npm", "install -g @openai/codex@latest; x"),
                (Codex, "npm", "install -g some-other-package"),
                (Codex, "npm", "install"),
            ] {
                refused(cli, cmd(&node.join(name), args));
            }
            assert!(g
                .update_program(Claude, &cmd(&node.join("npm"), CODEX_NPM))
                .is_err());
            refused(Codex, cmd(Path::new("node/npm"), CODEX_NPM));
            refused(Codex, cmd(&f.outside.join("gone").join("npm"), CODEX_NPM));
            let dull = node.join("dull");
            std::fs::create_dir(&dull).unwrap();
            std::fs::write(dull.join("npm"), "").unwrap();
            let m = refused(Codex, cmd(&dull.join("npm"), CODEX_NPM));
            assert!(m.contains("is not executable"), "{m}");
            for dir in ["it's", "a\\b"] {
                refused(Codex, cmd(&program(&f.outside.join(dir), "npm"), CODEX_NPM));
            }
            // A line not exactly in the typed shape.
            let ok = line(&cmd(&node.join("npm"), CODEX_NPM));
            g.update_line(&ok).unwrap();
            let (run, report) = ok.split_once("; ").unwrap();
            for bad in [
                format!("{ok}; x"),
                format!("{ok} "),
                format!(" {ok}"),
                format!("{ok}\n"),
                format!("x; {ok}"),
                run.to_string(),
                format!("{run} ; {report}"),
                format!("{run};{report}"),
                format!("{run}  ; {report}"),
                ok.replace("$?", "$?x"),
                ok.replace("$?", "0"),
                ok.replacen('\'', "", 1),
                ok.replace('\'', "\""),
                ok.replace("' install", "'install"),
                ok.replace("' install", "'  install"),
                String::new(),
                "'".into(),
                "''".into(),
            ] {
                assert!(g.update_line(&bad).is_err(), "{bad:?}");
            }
        }

        #[test]
        fn a_program_a_shell_could_read_wrong_without_utf8_is_refused() {
            let f = fixture();
            let npm = program(&f.outside.join("é"), "npm");
            let c = cmd(&npm, CODEX_NPM);
            let line = render_run_line(&c, ShellFamily::Posix, false);
            let none = guard(&f, &[("LANG", "C")]);
            let m = none.update_program(Codex, &c).unwrap_err();
            assert!(m.contains("isn't plain ASCII"), "{m}");
            assert!(none.update_line(&line).is_err());
            let utf8 = guard(&f, &[("LANG", "en_US.UTF-8")]);
            utf8.update_program(Codex, &c).unwrap();
            utf8.update_line(&line).unwrap();
        }

        #[test]
        fn the_npm_that_updates_a_cli_is_the_one_that_installs_where_it_lies() {
            let f = fixture();
            let cli = program(&f.outside.join("cli").join("bin"), "codex");
            let beside = cli.with_file_name("npm");
            let other = program(&f.outside.join("node").join("bin"), "npm");
            let dir = |p: &Path| p.parent().unwrap().to_string_lossy().into_owned();
            let find = |env: &[(&str, &str)]| flows(&f, env).path_npm_for(&cli);
            assert_eq!(find(&[]), Ok(None), "no PATH");
            assert_eq!(find(&[("PATH", "")]), Ok(None));
            assert_eq!(find(&[("PATH", "/t/nowhere:bin")]), Ok(None));
            // One that installs elsewhere.
            let path = format!("bin:/t/nowhere:{}", dir(&other));
            let why = find(&[("PATH", &path)]).unwrap_err();
            for part in [&other, &cli] {
                assert!(why.contains(&part.display().to_string()), "{why}");
            }
            // Its prefix is the CLI's, by variable or by the user's file.
            let prefix = f.outside.join("cli").to_string_lossy().into_owned();
            for name in ["NPM_CONFIG_PREFIX", "npm_config_prefix"] {
                let env = [("PATH", path.as_str()), (name, prefix.as_str())];
                assert_eq!(find(&env), Ok(Some(other.clone())), "{name}");
            }
            let rc = f.outside.join("user").join(".npmrc");
            std::fs::write(&rc, format!("prefix={prefix}\n")).unwrap();
            assert_eq!(find(&[("PATH", &path)]), Ok(Some(other.clone())));
            std::fs::remove_file(&rc).unwrap();
            // Beside the CLI; a file that isn't executable is no npm.
            let both = format!("{}:{}", dir(&cli), dir(&other));
            std::fs::write(&beside, "").unwrap();
            assert!(find(&[("PATH", &both)]).is_err(), "the other one is first");
            write_executable(&beside, "#!/bin/sh\n");
            assert_eq!(find(&[("PATH", &both)]), Ok(Some(beside)));
        }
    }

    // Windows only: drive paths and `cmd.exe`'s line; `mod mac` has the twins.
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
                &crate::server::platform::WindowsRules,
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
                &crate::server::platform::WindowsRules,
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
        // Windows only: cmd metacharacters.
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
