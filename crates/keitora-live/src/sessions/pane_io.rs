//! Typing into, reading and inspecting the home's session panes.
//!
//! - [`PaneIo`] is the server's pane verbs ([`crate::LiveHost`] implements it over the server's
//!   own ownership-checked calls; tests use the fake host).
//! - [`SessionPanes`] is the worktree panes as the flows see them ([`PaneControl`]): the
//!   only place a worktree session is typed into. A line is typed only into a live binding
//!   (a pane this backend's own server created; the server refuses any other) whose pane
//!   runs the worktree's registry CLI (`claude.exe`, `codex.exe`, ...) as a foreground
//!   process other than the pane's shell: an agent started in the lane's shell
//!   ([`runs_agent_cli`]). A bare shell never takes a line: the text would run there.
//!
//!   Anything else (an empty or missing list, a lookup that fails, another program)
//!   refuses and types nothing. A pasted prompt goes through the server's own agent
//!   prompt, which checks the agent again before anything is sent.
//! - [`HandoffPanes`] types one more line on every live lane:
//!   a live Codex -> Claude transfer's own summary, into the Claude it relaunched.
//! - [`SessionReader`] serves a drive `read` from a session's pane.

use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use keitora_core::agent_updates::model::ShellFamily;
use keitora_core::session::SessionKey;
use keitora_core::transfer::{PaneControl, PaneError, ResumeRecord};
use keitora_tasks::CliKind;

use super::host::{HostError, HostPane, SessionHost};
use super::map::Binding;
use super::Sessions;
use crate::flows::drive::PaneReader;
use crate::real::State;
use crate::server::agent::Flavor;

/// The most text one line typed into a pane may carry, in bytes, and the most lines a pane
/// read may ask for: the server's own limits.
pub use crate::server::lifecycle::{READ_LINES_MAX as READ_MAX, SEND_TEXT_MAX as SEND_MAX};

/// How long a typed line or a launch holds its program's vetted handle waiting to see the
/// pane run it, and how often it looks.
pub(crate) const SEEN_CAP: Duration = Duration::from_secs(5);
const SEEN_POLL: Duration = Duration::from_millis(100);

/// How long a resumed or continued agent is watched after its pane is seen running it: a
/// pane gone from the server's list within it means the agent exited at once (it found
/// nothing to come back to).
pub(crate) const EARLY_EXIT_WINDOW: Duration = if cfg!(test) {
    Duration::from_millis(200)
} else {
    Duration::from_secs(2)
};

/// A key [`PaneIo::send_keys`] presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneKey {
    Enter,
    Escape,
    CtrlC,
}

impl PaneKey {
    /// The key as herdr names it.
    pub fn wire(self) -> &'static str {
        match self {
            PaneKey::Enter => "Enter",
            PaneKey::Escape => "Escape",
            PaneKey::CtrlC => "C-c",
        }
    }
}

/// A pane's shell and its foreground processes, as the server reports them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneProcesses {
    pub shell_pid: Option<u32>,
    /// The foreground processes' pids.
    pub pids: Vec<u32>,
}

/// A running process's image (its executable's path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessImage {
    pub image: String,
}

/// The server's pane verbs, each refused for a pane the server didn't create.
pub trait PaneIo: Send + Sync {
    /// Type `text` (no control character, no leading `-`, at most [`SEND_MAX`] bytes), with
    /// no Enter.
    fn send_text(&self, pane: &HostPane, text: &str) -> Result<(), HostError>;
    fn send_keys(&self, pane: &HostPane, key: PaneKey) -> Result<(), HostError>;
    /// Type one chunk of a bracketed paste ([`paste_chunks`]), or a lone end marker that
    /// closes a paste cut short.
    fn paste_chunk(&self, pane: &HostPane, chunk: &str) -> Result<(), HostError>;
    /// Prompt the agent in the pane with `text` through the server's own agent prompt:
    /// refused unless the agent is idle and the pane's foreground program, bracketed as the
    /// agent asked for (a multi-line prompt refused while it hasn't), then Enter.
    fn agent_prompt(&self, pane: &HostPane, text: &str) -> Result<(), HostError>;
    /// The last `lines` (1 to [`READ_MAX`]) lines of the pane, as plain text.
    fn read(&self, pane: &HostPane, lines: u32) -> Result<String, HostError>;
    fn processes(&self, pane: &HostPane) -> Result<PaneProcesses, HostError>;
    /// The image of a running process; `None` when it isn't running or can't be read.
    fn image_of(&self, pid: u32) -> Option<ProcessImage>;
}

/// The home's server as the sessions see it: its session calls and its pane verbs (the
/// app passes one object as both).
#[derive(Clone)]
pub struct HostParts {
    pub host: Arc<dyn SessionHost>,
    pub io: Arc<dyn PaneIo>,
}

impl HostParts {
    /// One object as both halves.
    pub fn of<T: SessionHost + PaneIo + 'static>(t: Arc<T>) -> HostParts {
        HostParts {
            host: t.clone(),
            io: t,
        }
    }
}

/// The per-CLI program a worktree on `cli` runs from `bin`: `<binary>.exe`, on Unix `<binary>`.
#[cfg(all(test, any(windows, target_os = "macos")))]
pub(crate) fn cli_exe(bin: &Path, cli: CliKind) -> std::path::PathBuf {
    bin.join(format!(
        "{}{}",
        cli.spec().binary,
        std::env::consts::EXE_SUFFIX
    ))
}

/// Whether `image` is a shell's program, judged by its file name.
fn is_shell_image(image: &str) -> bool {
    const OTHERS: [&str; 6] = ["csh", "tcsh", "nu", "elvish", "xonsh", "login"];
    let name = image.rsplit(['\\', '/']).next().unwrap_or(image);
    ShellFamily::classify(name).is_some() || OTHERS.contains(&name.to_lowercase().as_str())
}

/// The pids of `procs` that may be the pane's agent, in order, once each: on Windows the
/// foreground pids less the pane's shell. On Unix the agent takes the shell's place (`exec`),
/// keeping its pid, so the shell's pid counts too once its image is known not to be a shell;
/// a foreground pid whose image is a shell never counts.
pub(crate) fn candidate_pids(io: &dyn PaneIo, procs: &PaneProcesses) -> Vec<u32> {
    candidate_pids_in(Flavor::host(), io, procs)
}

fn candidate_pids_in(flavor: Flavor, io: &dyn PaneIo, procs: &PaneProcesses) -> Vec<u32> {
    let shell = procs.shell_pid;
    if flavor == Flavor::Windows {
        return procs
            .pids
            .iter()
            .copied()
            .filter(|&pid| Some(pid) != shell)
            .collect();
    }
    let mut out: Vec<u32> = Vec::new();
    for pid in procs.pids.iter().copied().chain(shell) {
        let image = io.image_of(pid).map(|i| i.image);
        // A program replaced or deleted while it runs (a CLI that updated itself) has none.
        let counts = match image.as_deref() {
            Some(image) if !image.is_empty() => !is_shell_image(image),
            _ => Some(pid) != shell,
        };
        if counts && !out.contains(&pid) {
            out.push(pid);
        }
    }
    out
}

/// Whether one of `procs`' processes that may be the agent runs `exe` (canonical paths
/// compared).
fn names_image(io: &dyn PaneIo, procs: &PaneProcesses, exe: &Path) -> bool {
    let pids = match Flavor::host() {
        Flavor::Windows => procs.pids.clone(),
        Flavor::Unix => candidate_pids(io, procs),
    };
    pids.iter().any(|&pid| {
        io.image_of(pid)
            .is_some_and(|i| keitora_tasks::path_key::same_path(Path::new(&i.image), exe))
    })
}

/// Whether `procs` shows a pane running its agent `cli`: the one rule every check of a
/// running agent shares, a launch's own [`seen`] included.
///
/// - A pane launched through a batch shim (`via_shim`, [`is_shim`]): any foreground
///   process besides the pane's shell ([`runs_besides_shell`]). The CLI runs under some
///   interpreter (`node.exe`), never as its own image, so this weaker check can't tell it
///   from another program the shell started.
/// - Any other pane: one of its foreground processes, other than the shell, runs `cli`'s
///   own program (on Unix the shell's own pid too, once the agent took its place), an image whose file name is `<binary>.exe` (or `<binary>` off Windows),
///   case aside, wherever it was installed. The user's own agent CLI isn't a file this
///   build can vet, so the name is the rule; a shell, an interpreter (`node.exe` running a
///   script) or any other program is not the agent.
///
/// An empty list or a failed lookup is `false`.
pub(crate) fn runs_agent_cli(
    io: &dyn PaneIo,
    procs: &PaneProcesses,
    cli: CliKind,
    via_shim: bool,
) -> bool {
    if via_shim {
        return runs_besides_shell(io, procs);
    }
    let binary = cli.spec().binary;
    candidate_pids(io, procs).iter().any(|&pid| {
        io.image_of(pid)
            .is_some_and(|i| image_is_binary(&i.image, binary))
    })
}

/// Whether `image` (a process's executable path) is the program named `binary`.
pub(crate) fn image_is_binary(image: &str, binary: &str) -> bool {
    // A Windows image path, read on any OS (both separators).
    let name = image.rsplit(['\\', '/']).next().unwrap_or(image);
    let stem = match name.len().checked_sub(4) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".exe") => {
            &name[..cut]
        }
        _ => name,
    };
    !binary.is_empty() && stem.eq_ignore_ascii_case(binary)
}

/// What a pane's process list says of an exe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    /// One of them runs the exe.
    Runs,
    /// The list names no process at all (empty, missing, or no answer).
    NoPids,
    /// It names processes, none of them the exe.
    Others,
    /// The server's pane list was read and no longer has the pane.
    Gone,
}

/// Whether the server's pane list was read and lacks `pane`; a list that can't be read is
/// unknown (`false`).
pub(crate) fn unlisted(host: &dyn SessionHost, pane: &HostPane) -> bool {
    host.list()
        .is_ok_and(|panes| !panes.iter().any(|p| p.pane_id == pane.pane_id))
}

/// Whether `exe` is a batch shim (`.cmd` or `.bat`), as npm installs an agent CLI. On Unix
/// also a script (`#!`) and a link to a file of another name: neither runs as a process
/// named for the CLI.
pub(crate) fn is_shim(exe: &Path) -> bool {
    let batch = exe
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    batch || is_script_or_renamed(exe)
}

#[cfg(unix)]
fn is_script_or_renamed(exe: &Path) -> bool {
    use std::io::Read;
    let mut start = [0u8; 2];
    let script = std::fs::File::open(exe)
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok_and(|()| &start == b"#!");
    script || std::fs::canonicalize(exe).is_ok_and(|real| real.file_name() != exe.file_name())
}

#[cfg(not(unix))]
fn is_script_or_renamed(_: &Path) -> bool {
    false
}

/// Whether one of `procs`' processes may be the agent ([`candidate_pids`]). With no shell pid
/// none can be told from the shell: `false`.
fn runs_besides_shell(io: &dyn PaneIo, procs: &PaneProcesses) -> bool {
    procs.shell_pid.is_some() && !candidate_pids(io, procs).is_empty()
}

/// What `pane`'s process list says of `exe`, from one fetch of the list. An `.exe` runs as
/// itself, so its image must be among the processes. A batch shim never runs as itself (a
/// `cmd.exe` runs the batch, which starts the CLI under some interpreter), so it counts as
/// running once any process other than the pane's shell runs: a weaker check, which can't
/// tell the agent from another program the shell started.
fn seen(io: &dyn PaneIo, pane: &HostPane, exe: &Path) -> Seen {
    match io.processes(pane) {
        Err(_) => Seen::NoPids,
        Ok(p) if p.pids.is_empty() => Seen::NoPids,
        Ok(p) if is_shim(exe) && runs_besides_shell(io, &p) => Seen::Runs,
        Ok(p) if names_image(io, &p, exe) => Seen::Runs,
        Ok(_) => Seen::Others,
    }
}

/// Look at `pane`'s process list until it runs `exe`, at most `cap`; what it last said.
/// With a `host`, each look reads its pane list first: a pane no longer listed answers
/// [`Seen::Gone`] at once (a list that can't be read is unknown, and the process list is
/// read as without one).
pub(crate) fn wait_seen(
    io: &dyn PaneIo,
    host: Option<&dyn SessionHost>,
    pane: &HostPane,
    exe: &Path,
    cap: Duration,
) -> Seen {
    let until = Instant::now() + cap;
    loop {
        if host.is_some_and(|h| unlisted(h, pane)) {
            return Seen::Gone;
        }
        let last = seen(io, pane, exe);
        if last == Seen::Runs || Instant::now() >= until {
            return last;
        }
        std::thread::sleep(SEEN_POLL);
    }
}

/// Whether `pane` is seen running `exe` within `cap`.
pub(crate) fn wait_runs(io: &dyn PaneIo, pane: &HostPane, exe: &Path, cap: Duration) -> bool {
    wait_seen(io, None, pane, exe, cap) == Seen::Runs
}

/// Whether `pane` leaves the server's pane list within `window`, read every
/// [`SEEN_POLL`]. A list that can't be read is unknown: the watch goes on, and it is never
/// taken for an exit.
pub(crate) fn watch_window(host: &dyn SessionHost, pane: &HostPane, window: Duration) -> bool {
    let until = Instant::now() + window;
    loop {
        if unlisted(host, pane) {
            return true;
        }
        let now = Instant::now();
        if now >= until {
            return false;
        }
        std::thread::sleep(SEEN_POLL.min(until - now));
    }
}

/// Type `text` into `pane` and press Enter `delay` later. An Enter that fails presses
/// Escape (best effort) to clear the line it never sent, so a retry doesn't type it twice.
pub(crate) fn type_and_submit(
    io: &dyn PaneIo,
    pane: &HostPane,
    text: &str,
    delay: Duration,
) -> Result<(), HostError> {
    io.send_text(pane, text)?;
    submit(io, pane, delay)
}

/// Press Enter `delay` after what was typed; an Enter that fails presses Escape to clear it.
fn submit(io: &dyn PaneIo, pane: &HostPane, delay: Duration) -> Result<(), HostError> {
    std::thread::sleep(delay);
    io.send_keys(pane, PaneKey::Enter).inspect_err(|_| {
        let _ = io.send_keys(pane, PaneKey::Escape);
    })
}

/// The start of a refusal saying the agent in a worktree (the rest) isn't idle.
const NOT_IDLE: &str = "the agent isn't idle in @";
/// The start of an error saying a prompt may have reached the agent in a worktree (the
/// rest): its call timed out or ended without an answer, so it is never sent again.
const MAY_HAVE_LANDED: &str = "the prompt may have reached the agent in @";

/// What a failed agent prompt (from [`PaneControl::paste_line`] on real projects) means to
/// its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptFailure {
    /// The server found the agent busy: nothing was sent.
    NotIdle,
    /// The call timed out or ended unanswered: it may have been sent.
    MayHaveLanded,
    /// Refused or failed before anything was sent.
    Other,
}

/// What `e` (a prompt's error) means.
pub(crate) fn prompt_failure(e: &PaneError) -> PromptFailure {
    let m = e.to_string();
    if m.starts_with(NOT_IDLE) {
        PromptFailure::NotIdle
    } else if m.starts_with(MAY_HAVE_LANDED) {
        PromptFailure::MayHaveLanded
    } else {
        PromptFailure::Other
    }
}

/// What a failed agent prompt into `wt` means: the server's refusals (nothing was sent),
/// busy ([`NOT_IDLE`]), and a call that timed out or ended with no answer
/// ([`MAY_HAVE_LANDED`]).
fn prompt_error(wt: &str, e: &HostError) -> PaneError {
    let m = e.to_string();
    if matches!(e, HostError::Refused(_) | HostError::Down(_)) {
        return PaneError::Refused(format!("could not prompt the agent in @{wt}: {m}"));
    }
    if m.contains("agent_not_idle") {
        return PaneError::Refused(format!("{NOT_IDLE}{wt}"));
    }
    if m.contains("bracketed_paste_off") {
        return PaneError::Refused(format!(
            "the agent in @{wt} hasn't turned bracketed paste on, so a prompt of more than one \
             line would be submitted line by line"
        ));
    }
    if m.contains("herdr error ") {
        return PaneError::Refused(format!("the server refused the prompt for @{wt}: {m}"));
    }
    if m.contains("timed out") || m.contains("exited with") {
        return PaneError::Failed(format!("{MAY_HAVE_LANDED}{wt} ({m})"));
    }
    PaneError::Failed(format!("could not prompt the agent in @{wt}: {m}"))
}

/// Why a line wasn't typed into `wt`'s session.
fn not_running(wt: &str) -> PaneError {
    PaneError::Refused(format!("the agent in @{wt} isn't running"))
}

/// Why a line isn't typed into `wt`'s session whose agent was never confirmed running.
fn unconfirmed(wt: &str) -> PaneError {
    PaneError::Refused(format!("the agent in @{wt} can't be confirmed running"))
}

/// The handoff's text rules: no control character and no leading `-` (`Refused` with the
/// text's own reason), at most [`SEND_MAX`] bytes.
fn check_text(text: &str) -> Result<(), PaneError> {
    if text.len() > SEND_MAX {
        return Err(PaneError::Refused(
            "the handoff summary is over 8 KiB".into(),
        ));
    }
    if text.is_empty() || text.starts_with('-') || text.chars().any(char::is_control) {
        return Err(PaneError::Refused("the handoff text can't be typed".into()));
    }
    Ok(())
}

/// The home's worktree sessions as the flows' panes. Keys carry the resolved project
/// name; the sessions are keyed by registry key, so each call maps the name through the
/// registry first.
pub(crate) struct SessionPanes {
    pub(crate) sessions: Arc<Sessions>,
    pub(crate) state: Weak<State>,
}

impl SessionPanes {
    /// The backend and `key`'s registry key; `None` once the backend is gone or when the
    /// name doesn't resolve to exactly one registered project.
    fn resolve(&self, key: &SessionKey) -> Option<(Arc<State>, String)> {
        let state = self.state.upgrade()?;
        let (reg, _) = state.project_by_name(&key.project)?;
        Some((state, reg))
    }

    /// The live binding of `key`, with the backend and the registry key.
    fn binding(&self, key: &SessionKey) -> Option<(Arc<State>, String, Binding)> {
        let (state, reg) = self.resolve(key)?;
        let b = self.sessions.map().get(&reg, &key.worktree)?;
        Some((state, reg, b))
    }

    /// Whether `b`'s pane may take a line now: the worktree's registry CLI runs in it, other
    /// than its shell ([`runs_agent_cli`]). No ancestor walk: the server scopes the list to
    /// the pane.
    fn runs_agent(&self, state: &State, reg: &str, wt: &str, b: &Binding) -> bool {
        let Some(cli) = state.cli_of(reg, wt) else {
            return false;
        };
        let io = self.sessions.io();
        io.processes(&b.pane())
            .is_ok_and(|procs| runs_agent_cli(&*io, &procs, cli, b.via_shim))
    }

    /// `key`'s live binding when its pane may take a line now, or why not: none runs, its
    /// agent was never confirmed, or the pane doesn't take lines.
    fn ready_binding(&self, key: &SessionKey) -> Result<Binding, PaneError> {
        let wt = &key.worktree;
        let (state, reg, b) = self.binding(key).ok_or_else(|| not_running(wt))?;
        if b.unsendable {
            return Err(unconfirmed(wt));
        }
        if !self.runs_agent(&state, &reg, wt, &b) {
            return Err(not_running(wt));
        }
        Ok(b)
    }

    /// Prompt the agent in `key`'s lane: into a ready binding, through the server's agent
    /// prompt (which checks again that the agent is idle and the pane's foreground program,
    /// all before anything is sent). An agent that is busy after all is [`NOT_IDLE`].
    fn prompt_live_agent(&self, key: &SessionKey, text: &str) -> Result<(), PaneError> {
        let wt = &key.worktree;
        let b = self.ready_binding(key)?;
        self.sessions
            .io()
            .agent_prompt(&b.pane(), text)
            .map_err(|e| prompt_error(wt, &e))
    }
}

impl SessionPanes {
    /// Type a live transfer's handoff summary into `key`'s lane: only into the worktree's own
    /// agent CLI running there (the Claude the transfer relaunched), as every line
    /// ([`SessionPanes::runs_agent`]).
    fn write_handoff(&self, key: &SessionKey, text: &str, delay_ms: u32) -> Result<(), PaneError> {
        let wt = &key.worktree;
        let (state, reg, b) = self.binding(key).ok_or_else(|| not_running(wt))?;
        if b.unsendable {
            return Err(unconfirmed(wt));
        }
        if !self.runs_agent(&state, &reg, wt, &b) {
            return Err(not_running(wt));
        }
        check_text(text)?;
        let delay = Duration::from_millis(u64::from(delay_ms));
        type_and_submit(&*self.sessions.io(), &b.pane(), text, delay)
            .map_err(|e| PaneError::Failed(e.to_string()))
    }
}

/// The panes a live transfer's handoff summary is typed through: [`SessionPanes`] in all
/// but `write_line`, which types only as [`SessionPanes::write_handoff`] allows. The
/// backend builds one only for a handoff its own Codex -> Claude move left pending, and
/// only for that call.
pub(crate) struct HandoffPanes(SessionPanes);

impl HandoffPanes {
    pub(crate) fn new(sessions: Arc<Sessions>, state: Weak<State>) -> HandoffPanes {
        HandoffPanes(SessionPanes { sessions, state })
    }
}

impl PaneControl for HandoffPanes {
    fn is_terminated(&self, key: &SessionKey) -> bool {
        self.0.is_terminated(key)
    }

    fn live_gen(&self, key: &SessionKey) -> Result<Option<u64>, PaneError> {
        self.0.live_gen(key)
    }

    /// Never: typing the summary closes nothing.
    fn kill(&self, _: &SessionKey, _: u64) -> Result<(), PaneError> {
        Err(PaneError::Refused(
            "typing the handoff summary closes no session".into(),
        ))
    }

    fn is_live(&self, key: &SessionKey) -> bool {
        self.0.is_live(key)
    }

    fn write_line(&self, key: &SessionKey, text: &str, delay_ms: u32) -> Result<(), PaneError> {
        self.0.write_handoff(key, text, delay_ms)
    }

    /// Never: typing the summary keeps the resume rows as they are.
    fn set_resume_record(&self, _: &SessionKey, _: ResumeRecord) -> Result<(), PaneError> {
        Err(PaneError::Refused(
            "typing the handoff summary keeps the resume rows".into(),
        ))
    }
}

impl PaneControl for SessionPanes {
    /// The ready binding's pane in one `agent list` read.
    fn lane_agent(
        &self,
        key: &SessionKey,
    ) -> Result<Option<keitora_core::herdr_agents::AgentInfo>, PaneError> {
        let b = self.ready_binding(key)?;
        let pane = b.pane();
        let agents = self.sessions.host().agents().map_err(|e| {
            PaneError::Refused(format!("could not read @{}'s agent: {e}", key.worktree))
        })?;
        Ok(agents.into_iter().find(|a| a.pane_id == pane.pane_id))
    }

    fn is_terminated(&self, key: &SessionKey) -> bool {
        self.resolve(key)
            .is_some_and(|(_, reg)| self.sessions.is_terminated(&reg, &key.worktree))
    }

    fn live_gen(&self, key: &SessionKey) -> Result<Option<u64>, PaneError> {
        let (_, reg) = self
            .resolve(key)
            .ok_or_else(|| PaneError::Failed(format!("project {}", key.project)))?;
        Ok(self.sessions.map().get(&reg, &key.worktree).map(|b| b.gen))
    }

    /// Close the session's pane and clear its live flag; it is never marked terminated.
    fn kill(&self, key: &SessionKey, gen: u64) -> Result<(), PaneError> {
        let Some((state, reg, b)) = self.binding(key) else {
            return Ok(());
        };
        if b.gen != gen {
            return Ok(());
        }
        self.sessions
            .release(&state, &reg, &key.worktree)
            .map_err(|e| PaneError::Failed(e.message().to_string()))
    }

    fn is_live(&self, key: &SessionKey) -> bool {
        self.binding(key).is_some()
    }

    /// Type `text` and press Enter `delay_ms` later, only into a live binding whose pane
    /// runs the worktree's agent CLI. An Enter that fails presses Escape to clear the line.
    fn write_line(&self, key: &SessionKey, text: &str, delay_ms: u32) -> Result<(), PaneError> {
        let b = self.ready_binding(key)?;
        check_text(text)?;
        let delay = Duration::from_millis(u64::from(delay_ms));
        type_and_submit(&*self.sessions.io(), &b.pane(), text, delay)
            .map_err(|e| PaneError::Failed(e.to_string()))
    }

    /// A transfer's resume row: its Codex thread replaces whatever the row held, and a
    /// cleared record forgets the conversation (never resumed again).
    fn set_resume_record(&self, key: &SessionKey, record: ResumeRecord) -> Result<(), PaneError> {
        let store = self.sessions.resume_store();
        match record {
            ResumeRecord::Codex { thread_id } => store
                .replace(key, CliKind::Codex, &thread_id)
                .map_err(PaneError::Failed),
            ResumeRecord::Cleared => {
                store.clear(key);
                Ok(())
            }
        }
    }

    /// Prompt the agent with `text` through the server's own agent prompt (one call,
    /// checked server-side: idle, the pane's foreground program, bracketed as the agent asked
    /// for, then Enter), only into a ready binding. `delay_ms` is the server's.
    fn paste_line(&self, key: &SessionKey, text: &str, _delay_ms: u32) -> Result<(), PaneError> {
        self.prompt_live_agent(key, text)
    }
}

/// A drive `read` served from the session's pane.
pub(crate) struct SessionReader {
    pub(crate) sessions: Arc<Sessions>,
}

impl PaneReader for SessionReader {
    fn read(&self, key: &str, worktree: &str, lines: u32) -> Result<String, String> {
        let b = self
            .sessions
            .map()
            .get(key, worktree)
            .ok_or("no pane is running")?;
        self.sessions
            .io()
            .read(&b.pane(), lines.clamp(1, READ_MAX))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::fake::FakeHost;

    #[test]
    fn only_the_cli_s_own_program_counts_as_its_agent() {
        for (image, yes) in [
            (r"C:\Users\x\.local\bin\claude.exe", true),
            (r"C:\Users\x\.local\bin\CLAUDE.EXE", true),
            ("/Users/me/.local/bin/claude", true),
            (r"C:\Program Files\nodejs\node.exe", false),
            (r"C:\Windows\System32\cmd.exe", false),
            (r"C:\Users\x\bin\claude-helper.exe", false),
            (r"C:\Users\x\bin\claude.exe.bak", false),
            ("", false),
        ] {
            assert_eq!(image_is_binary(image, "claude"), yes, "{image}");
        }
        assert!(!image_is_binary("claude", ""));
    }

    #[test]
    fn the_shell_itself_and_an_empty_list_are_no_agent() {
        let io = FakeHost::default();
        io.images
            .lock()
            .unwrap()
            .insert(7, r"C:\Users\x\.local\bin\codex.exe".into());
        let shell_only = PaneProcesses {
            shell_pid: Some(7),
            pids: vec![7],
        };
        // On Unix a shell's pid that runs the agent's program is the agent
        // (`an_agent_that_took_its_panes_shells_place_is_seen`).
        // Windows only: there the shell's own pid is never the agent.
        #[cfg(windows)]
        assert!(!runs_agent_cli(&io, &shell_only, CliKind::Codex, false));
        #[cfg(unix)]
        {
            let io = host_of(&[(7, "/bin/zsh")]);
            assert!(!runs_agent_cli(&io, &shell_only, CliKind::Codex, false));
            assert!(!runs_agent_cli(&io, &shell_only, CliKind::Codex, true));
        }
        let empty = PaneProcesses {
            shell_pid: Some(1),
            pids: vec![],
        };
        assert!(!runs_agent_cli(&io, &empty, CliKind::Codex, false));
        let agent = PaneProcesses {
            shell_pid: Some(1),
            pids: vec![7],
        };
        assert!(runs_agent_cli(&io, &agent, CliKind::Codex, false));
        assert!(
            !runs_agent_cli(&io, &agent, CliKind::Claude, false),
            "another CLI's"
        );
    }

    /// A host whose processes are `images`, by pid.
    fn host_of(images: &[(u32, &str)]) -> FakeHost {
        let io = FakeHost::default();
        for (pid, image) in images {
            io.images.lock().unwrap().insert(*pid, (*image).into());
        }
        io
    }

    fn procs(shell_pid: Option<u32>, pids: &[u32]) -> PaneProcesses {
        PaneProcesses {
            shell_pid,
            pids: pids.to_vec(),
        }
    }

    #[test]
    fn on_unix_the_shells_pid_is_the_agent_once_it_took_the_shells_place() {
        let all = |images: &[(u32, &str)], p: &PaneProcesses| {
            candidate_pids_in(Flavor::Unix, &host_of(images), p)
        };
        let claude = (7, "/Users/me/bin/claude");
        assert_eq!(all(&[claude], &procs(Some(7), &[7])), [7]);
        assert_eq!(all(&[claude], &procs(Some(7), &[])), [7], "unlisted");
        for shell in [
            "/bin/zsh",
            "/bin/bash",
            "/opt/homebrew/bin/fish",
            "/bin/sh",
            "/bin/tcsh",
            "/opt/homebrew/bin/nu",
            "-zsh",
            "",
        ] {
            let none = all(&[(7, shell)], &procs(Some(7), &[7]));
            assert!(none.is_empty(), "{shell:?}: {none:?}");
        }
        assert!(all(&[], &procs(Some(7), &[7])).is_empty(), "unknown image");
        // A shell's own child shell (its startup files') is no agent; a program is.
        let zsh = (7, "/bin/zsh");
        let node = (9, "/opt/homebrew/bin/node");
        assert!(all(&[zsh, (8, "/bin/zsh")], &procs(Some(7), &[8, 7])).is_empty());
        assert_eq!(all(&[zsh, node], &procs(Some(7), &[7, 9])), [9]);
        assert_eq!(all(&[zsh], &procs(Some(7), &[9])), [9], "as before");
        assert_eq!(all(&[zsh, (9, "")], &procs(Some(7), &[9])), [9]);
        assert_eq!(all(&[claude, node], &procs(Some(7), &[9, 7])), [9, 7]);
    }

    #[test]
    fn on_windows_the_shells_pid_is_never_the_agent() {
        let io = host_of(&[(7, r"C:\x\claude.exe"), (8, r"C:\x\cmd.exe")]);
        let of = |p: &PaneProcesses| candidate_pids_in(Flavor::Windows, &io, p);
        assert!(of(&procs(Some(7), &[7])).is_empty());
        assert_eq!(of(&procs(Some(7), &[7, 8, 9])), [8, 9]);
        assert_eq!(of(&procs(None, &[7])), [7]);
    }

    /// The agent took the shell's place: seen, and it counts as running.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_agent_that_took_its_panes_shells_place_is_seen() {
        use crate::sessions::fake::Procs;
        let io = host_of(&[(7, "/Users/me/bin/claude")]);
        let p = procs(Some(7), &[7]);
        assert!(runs_agent_cli(&io, &p, CliKind::Claude, false));
        assert!(!runs_agent_cli(&io, &p, CliKind::Codex, false));
        io.start().unwrap();
        let pane = io.create(Path::new("/t/wt"), &[], None).unwrap();
        *io.procs.lock().unwrap() = Procs::Fixed(Ok(p));
        let exe = Path::new("/Users/me/bin/claude");
        assert_eq!(seen(&io, &pane, exe), Seen::Runs);
        io.images.lock().unwrap().insert(7, "/bin/zsh".into());
        assert_eq!(seen(&io, &pane, exe), Seen::Others, "still the shell");
        // A script runs as its interpreter: only a launch through one counts it.
        let io = host_of(&[(7, "/opt/homebrew/bin/node")]);
        let p = procs(Some(7), &[7]);
        assert!(runs_agent_cli(&io, &p, CliKind::Codex, true));
        assert!(!runs_agent_cli(&io, &p, CliKind::Codex, false));
        let io = host_of(&[(7, "/bin/zsh")]);
        assert!(!runs_agent_cli(
            &io,
            &procs(Some(7), &[7]),
            CliKind::Codex,
            true
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_script_or_a_link_to_another_name_is_a_shim() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let at = |p: &str| tmp.path().join(p);
        for dir in ["bin", "versions", "other"] {
            std::fs::create_dir(at(dir)).unwrap();
        }
        std::fs::write(at("bin/codex"), "#!/usr/bin/env node\n").unwrap();
        assert!(is_shim(&at("bin/codex")));
        std::fs::write(at("bin/agy"), b"\xcf\xfa\xed\xfe").unwrap();
        assert!(!is_shim(&at("bin/agy")));
        std::fs::write(at("bin/empty"), "").unwrap();
        assert!(!is_shim(&at("bin/empty")));
        std::fs::write(at("versions/2.1.139"), b"\xcf\xfa\xed\xfe").unwrap();
        symlink(at("versions/2.1.139"), at("bin/claude")).unwrap();
        assert!(is_shim(&at("bin/claude")));
        symlink(at("bin/agy"), at("other/agy")).unwrap();
        assert!(!is_shim(&at("other/agy")));
        assert!(!is_shim(&at("bin/gone")));
    }

    /// A `.cmd` or a `.bat` is a shim, whatever its case; nothing else is.
    #[test]
    fn a_batch_file_is_a_shim() {
        for (exe, yes) in [
            (r"C:\npm\claude.cmd", true),
            (r"C:\npm\codex.BAT", true),
            (r"C:\npm\codex.Cmd", true),
            (r"C:\bin\claude.exe", false),
            (r"C:\npm\claude.ps1", false),
            (r"C:\npm\claude", false),
        ] {
            assert_eq!(is_shim(Path::new(exe)), yes, "{exe}");
        }
    }

    /// A pane launched through a shim runs its agent while any process besides its shell
    /// runs (`node.exe` running the CLI's script), never with its shell alone, an empty
    /// list or no shell to tell it from; without the shim the interpreter is no agent.
    #[test]
    fn a_shim_launched_pane_runs_its_agent_through_any_process_besides_the_shell() {
        let io = FakeHost::default();
        io.images
            .lock()
            .unwrap()
            .insert(7, r"C:\Program Files\nodejs\node.exe".into());
        let node = PaneProcesses {
            shell_pid: Some(1),
            pids: vec![1, 7],
        };
        assert!(runs_agent_cli(&io, &node, CliKind::Claude, true));
        assert!(!runs_agent_cli(&io, &node, CliKind::Claude, false));
        for (shell_pid, pids) in [(Some(1), vec![1]), (Some(1), vec![]), (None, vec![7])] {
            let procs = PaneProcesses { shell_pid, pids };
            assert!(
                !runs_agent_cli(&io, &procs, CliKind::Claude, true),
                "{procs:?}"
            );
        }
    }
}
