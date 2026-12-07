//! The seam between the session actions and the server they run on.
//!
//! The home's server implements it ([`crate::LiveHost`]); tests use the fake host. Every mutating call runs the server's own ownership check inside
//! it, so a caller can't skip it: a server that isn't the home's answers
//! [`HostError::Refused`] and nothing reaches herdr.

use std::ffi::OsString;
use std::path::Path;

use keitora_core::resume::ResumeDecision;
use keitora_surfaces::BackendError;
use keitora_tasks::CliKind;

/// A pane the host created: what the backend keeps to close it later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPane {
    pub pane_id: String,
    pub terminal_id: String,
}

/// How a start found the host's server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HostStart {
    /// This start started it: it holds no pane yet.
    #[default]
    Started,
    /// An earlier run of the app started it and this one adopted it: the panes that run
    /// recorded may still be on it ([`SessionHost::adopt`]).
    Adopted,
}

/// What the host's server says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub version: Option<String>,
    /// How the last start found it.
    pub how: HostStart,
    /// The last start adopted a server started with other inputs than this app would start
    /// it with: a restart would apply them. A status read never sets it.
    pub restart_advised: bool,
}

/// Why a host call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// Refused before anything ran: the server isn't the home's, or an argument is.
    Refused(String),
    /// No server runs.
    Down(String),
    /// The call ran and failed.
    Failed(String),
}

impl std::fmt::Display for HostError {
    /// The inner text, verbatim.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostError::Refused(m) | HostError::Down(m) | HostError::Failed(m) => f.write_str(m),
        }
    }
}

impl From<HostError> for BackendError {
    fn from(e: HostError) -> BackendError {
        match e {
            HostError::Refused(m) | HostError::Down(m) => BackendError::Unavailable(m),
            HostError::Failed(m) => BackendError::Failed(m),
        }
    }
}

/// The longest conversation id a launch resumes (the home server's own limit); a longer
/// stored id continues instead.
pub use crate::server::agent::RESUME_ID_MAX;

/// What follows the agent's path on the typed line, as separate words: on the home the
/// CLI's resume words for a decision (Claude's `--resume <id>` or `--continue`, Codex's
/// `resume <id>` or `resume --last`, Antigravity's `--conversation <id>` or `-c`), or none;
/// on a live lane the real CLI's whole launch line ([`AgentArgs::launch`]). The server checks
/// them against its own exact grammar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentArgs {
    words: Vec<String>,
}

impl AgentArgs {
    /// No words: a new conversation.
    pub fn none() -> AgentArgs {
        AgentArgs::default()
    }

    /// The resume words of `cli` for `d`.
    pub fn from_decision(cli: CliKind, d: &ResumeDecision) -> AgentArgs {
        AgentArgs {
            words: keitora_core::resume::resume_words(cli, d),
        }
    }

    /// A live lane's real CLI line for `d` under the user's `autonomy`:
    /// `keitora_core::resume::build_agent_args` (the launch flags and resume
    /// words, in their order, with hook trust on, since the server refuses a Codex line
    /// without it). An id the server can't type (see [`RESUME_ID_MAX`]) continues instead,
    /// as on the home.
    pub fn launch(cli: CliKind, d: &ResumeDecision, autonomy: bool) -> AgentArgs {
        AgentArgs {
            words: keitora_core::resume::build_agent_args(
                cli,
                autonomy,
                &super::degrade(d.clone()),
            ),
        }
    }

    pub fn words(&self) -> &[String] {
        &self.words
    }
}

/// The server sessions run on: the home's own, and nothing else.
pub trait SessionHost: Send + Sync {
    /// The system rules this host's panes are judged by: its server's own.
    fn rules(&self) -> &'static dyn crate::server::platform::PlatformRules;
    /// Start the server; refused when anything already answers its pipe.
    fn start(&self) -> Result<HostStatus, HostError>;
    fn status(&self) -> Result<HostStatus, HostError>;
    /// Why the shell of this host's panes can't start an agent, when it can't; the worktree
    /// then opens a plain shell.
    fn no_agent_shell(&self) -> Option<String> {
        None
    }
    /// The `PATH` this host's server starts with, when it isn't the app's own.
    fn login_path(&self) -> Option<crate::login_env::LoginPath> {
        None
    }
    /// A new pane in `cwd` whose shell gets `env`, for the agent at `agent` (`None`: a plain
    /// shell). On a live lane the server vets `agent` and puts its folder first on the
    /// pane's `PATH`; a home only vets it (its `bin` is already first).
    fn create(
        &self,
        cwd: &Path,
        env: &[(String, OsString)],
        agent: Option<&Path>,
    ) -> Result<HostPane, HostError>;
    /// Run the agent at `exe` in `pane`, typing `args` after its path.
    fn run_agent(&self, pane: &HostPane, exe: &Path, args: AgentArgs) -> Result<(), HostError>;
    fn close(&self, pane: &HostPane) -> Result<(), HostError>;
    /// The panes this host created that still run.
    fn list(&self) -> Result<Vec<HostPane>, HostError>;
    /// The agents herdr reports on this host's panes (`agent list`), with their status and
    /// state seqs; refused by a host that can't read them (turns are then not tracked).
    fn agents(&self) -> Result<Vec<keitora_core::herdr_agents::AgentInfo>, HostError> {
        Err(HostError::Refused("this host can't list its agents".into()))
    }
    /// Take back `saved`, the panes an earlier run of the app recorded, from a server this
    /// start adopted ([`HostStart::Adopted`]): gives those it still runs, which are the
    /// host's own again. Refused by a host that can't, and on a server it started.
    fn adopt(&self, saved: &[HostPane]) -> Result<Vec<HostPane>, HostError> {
        let _ = saved;
        Err(HostError::Refused("this host takes no pane back".into()))
    }
    /// Stop the server and everything it runs.
    fn stop(&self) -> Result<(), HostError>;
    /// One message (why) once the server the last [`SessionHost::start`] started exits by
    /// itself; never for a [`SessionHost::stop`]. `None` when the host can't tell.
    fn exited(&self) -> Option<std::sync::mpsc::Receiver<String>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(cli: CliKind, d: ResumeDecision) -> Vec<String> {
        AgentArgs::from_decision(cli, &d).words().to_vec()
    }

    #[test]
    fn agent_args_are_each_clis_resume_words_and_nothing_else() {
        let resume = |cli, id: &str| ResumeDecision::Resume { cli, id: id.into() };
        assert_eq!(
            words(CliKind::Claude, resume(CliKind::Claude, "abc-1")),
            ["--resume", "abc-1"]
        );
        assert_eq!(
            words(CliKind::Claude, ResumeDecision::Continue),
            ["--continue"]
        );
        assert!(words(CliKind::Claude, ResumeDecision::Fresh).is_empty());
        assert_eq!(
            words(CliKind::Codex, resume(CliKind::Codex, "thr-1")),
            ["resume", "thr-1"]
        );
        // Never Codex's launch flags: the home grammar takes the resume words only.
        assert_eq!(
            words(CliKind::Codex, ResumeDecision::Continue),
            ["resume", "--last"]
        );
        assert!(words(CliKind::Codex, ResumeDecision::Fresh).is_empty());
        assert!(AgentArgs::none().words().is_empty());
        // An id that is a flag never reaches the line: it continues instead.
        assert_eq!(
            words(CliKind::Claude, resume(CliKind::Claude, "-x")),
            ["--continue"]
        );
    }

    fn launch(cli: CliKind, d: &ResumeDecision, autonomy: bool) -> Vec<String> {
        AgentArgs::launch(cli, d, autonomy).words().to_vec()
    }

    /// The live line is the core's launch line, with hook trust on.
    #[test]
    fn a_live_launch_line_is_the_desktop_apps_with_hook_trust() {
        let thread = ResumeDecision::Resume {
            cli: CliKind::Codex,
            id: "thr-1".into(),
        };
        assert_eq!(
            launch(CliKind::Codex, &thread, true),
            [
                "-c",
                "check_for_update_on_startup=false",
                "resume",
                "thr-1",
                "--dangerously-bypass-approvals-and-sandbox",
                "--dangerously-bypass-hook-trust",
            ]
        );
        assert_eq!(
            launch(CliKind::Claude, &ResumeDecision::Continue, true),
            ["--dangerously-skip-permissions", "--continue"]
        );
        assert!(launch(CliKind::Claude, &ResumeDecision::Fresh, false).is_empty());
    }

    /// Antigravity's lines are the core's: its resume words on the home; live, the
    /// autonomy flag first, then `--conversation <id>`, `-c` or nothing, and no hook trust.
    /// An id the server can't type starts fresh (never `-c`, which it doesn't trust).
    #[test]
    fn antigravity_lines_are_the_desktop_apps() {
        let conv = |id: &str| ResumeDecision::Resume {
            cli: CliKind::Antigravity,
            id: id.into(),
        };
        let agy = CliKind::Antigravity;
        assert_eq!(words(agy, conv("0b9e-1")), ["--conversation", "0b9e-1"]);
        assert_eq!(words(agy, ResumeDecision::Continue), ["-c"]);
        assert!(words(agy, ResumeDecision::Fresh).is_empty());
        assert!(words(agy, conv("-x")).is_empty(), "a flag id starts fresh");
        assert_eq!(
            launch(agy, &conv("0b9e-1"), true),
            ["--dangerously-skip-permissions", "--conversation", "0b9e-1"]
        );
        assert_eq!(
            launch(agy, &conv("0b9e-1"), false),
            ["--conversation", "0b9e-1"]
        );
        assert_eq!(
            launch(agy, &ResumeDecision::Continue, true),
            ["--dangerously-skip-permissions", "-c"]
        );
        assert!(launch(agy, &ResumeDecision::Fresh, false).is_empty());
        let long = "a".repeat(RESUME_ID_MAX + 1);
        assert_eq!(
            launch(agy, &conv(&long), true),
            ["--dangerously-skip-permissions"],
            "an untypeable id starts fresh"
        );
        // Claude's untypeable id still continues.
        assert_eq!(
            launch(
                CliKind::Claude,
                &ResumeDecision::Resume {
                    cli: CliKind::Claude,
                    id: long
                },
                false
            ),
            ["--continue"]
        );
    }

    /// A live line resumes only an id the server takes: a longer or unsafe one continues.
    #[test]
    fn a_live_launch_line_continues_on_an_id_the_server_refuses() {
        let long = "a".repeat(RESUME_ID_MAX + 1);
        let max = "a".repeat(RESUME_ID_MAX);
        for cli in [CliKind::Claude, CliKind::Codex] {
            let cont = launch(cli, &ResumeDecision::Continue, false);
            for id in [long.as_str(), "-x", "a&b"] {
                let d = ResumeDecision::Resume { cli, id: id.into() };
                assert_eq!(launch(cli, &d, false), cont, "{cli:?} {id:?}");
            }
            let d = ResumeDecision::Resume {
                cli,
                id: max.clone(),
            };
            assert!(
                launch(cli, &d, false).contains(&max),
                "the cap itself resumes"
            );
        }
    }
}
