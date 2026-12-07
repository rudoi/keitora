//! The agent update pane on the real backend: a run starts only on a live
//! home (there only while no other Keitora app is running), only once the update pane is
//! wired in (a late-bound cell the
//! sessions fill), and only after the flow guard passed its program; the run is then
//! watched on a thread of its own until it reports back.
//!
//! [`AgentUpdatePane`] is that pane on the run's own server (it opens in the user's home), and [`watch_prompt`] watches a freshly launched Codex session for Codex's
//! own update screen.

use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use keitora_core::agent_updates::model::is_codex_update_screen;
use keitora_core::agent_updates::{
    AgentUpdates, RunPlan, RunRefusal, RunTicket, UpdatePane, UPDATE_PANE_SHELLS,
    UPDATE_PANE_SHELLS_UNIX,
};
use keitora_core::locks::lock;
use keitora_surfaces::{BackendError, Event};

use super::FlowGuard;
use crate::real::State;
use crate::sessions::pane_io::{type_and_submit, wait_runs, READ_MAX, SEEN_CAP};
use crate::sessions::{Binding, HostPane, PaneIo, SessionHost};

/// The update pane, set once the home's sessions can host one.
pub(crate) type PaneCell = Arc<OnceLock<Arc<dyn UpdatePane>>>;

/// Why a run can't start before the update pane is wired in.
pub const NO_PANE: &str = "running an agent update needs the home's herdr server";

/// A refused start, as the rail's error: no command or no home is the user's to fix
/// (`Invalid`), the guard's refusal is `Unavailable`, and a pane that failed is `Failed`.
pub(crate) fn map_refusal(r: RunRefusal) -> BackendError {
    let text = r.to_string();
    match r {
        RunRefusal::NoCommand(_) | RunRefusal::NoHome => BackendError::Invalid(text),
        RunRefusal::Refused(_) => BackendError::Unavailable(text),
        RunRefusal::Pane(_) => BackendError::Failed(text),
    }
}

/// Start `cli`'s update in the update pane: where [`State::require_update_home`] lets it
/// run, with a pane, through the flow guard; then watch it. A tracker that was never checked
/// is checked first, so the run has a command to run.
pub(crate) fn run(
    state: &State,
    updates: &Arc<AgentUpdates>,
    cell: &PaneCell,
    cli: keitora_tasks::CliKind,
) -> Result<RunPlan, BackendError> {
    state.require_update_home(cli, "running an agent update")?;
    let guard = &state.guard;
    let pane = cell
        .get()
        .cloned()
        .ok_or_else(|| BackendError::Unavailable(NO_PANE.into()))?;
    if updates.snapshot().checked_at.is_none() {
        updates.check(false);
    }
    let shells: &[_] = match cfg!(unix) {
        true => &UPDATE_PANE_SHELLS_UNIX,
        false => &UPDATE_PANE_SHELLS,
    };
    let ticket = updates
        .start_run(&*pane, cli, cfg!(windows), shells, &|c| {
            guard.update_program(cli, c)
        })
        .map_err(map_refusal)?;
    let plan = ticket.plan.clone();
    spawn_watch(Arc::downgrade(updates), pane, ticket);
    Ok(plan)
}

/// Watch `ticket`'s run in `pane` on its own thread, holding the tracker only while it
/// lives (a closed run or a dropped backend ends the watch).
fn spawn_watch(updates: Weak<AgentUpdates>, pane: Arc<dyn UpdatePane>, ticket: RunTicket) {
    let spawned = std::thread::Builder::new()
        .name("keitora-agent-update-watch".into())
        .spawn(move || {
            if let Some(updates) = updates.upgrade() {
                updates.watch_pane(&ticket, &*pane);
            }
        });
    if let Err(e) = spawned {
        eprintln!("keitora-app: couldn't watch the agent update: {e}");
    }
}

/// End the run and close the update pane, if there is one; idempotent.
pub(crate) fn close(updates: &AgentUpdates, cell: &PaneCell) -> Result<(), BackendError> {
    updates.close();
    match cell.get() {
        Some(pane) => pane.close_existing().map_err(BackendError::Failed),
        None => Ok(()),
    }
}

// ── The update pane on the home's server ─────────────────────────────────────

/// How long a new pane's shell may take to show itself, and how often it is looked for.
const SHELL_WAIT: Duration = Duration::from_secs(2);
const SHELL_POLL: Duration = Duration::from_millis(50);
/// What a shell that never showed itself is called.
const UNTOLD_SHELL: &str = "a shell that couldn't be told";

/// How long after typing the line Enter is pressed.
const SUBMIT_DELAY: Duration = Duration::from_millis(60);

/// The update pane on the run's own server, where it opens in
/// the user's home): a plain shell pane of its own (the sessions' map never holds it), with
/// its own generation. The update line is the only thing ever typed into it, and only once
/// the flow guard passed it.
pub(crate) struct AgentUpdatePane {
    host: Arc<dyn SessionHost>,
    io: Arc<dyn PaneIo>,
    guard: Arc<FlowGuard>,
    env: Vec<(String, OsString)>,
    slot: Mutex<Slot>,
}

/// The update pane's record: the pane while one is open, and the generation of the last
/// one opened.
#[derive(Default)]
struct Slot {
    pane: Option<HostPane>,
    gen: u64,
}

impl AgentUpdatePane {
    pub(crate) fn new(
        host: Arc<dyn SessionHost>,
        io: Arc<dyn PaneIo>,
        guard: Arc<FlowGuard>,
        env: Vec<(String, OsString)>,
    ) -> AgentUpdatePane {
        AgentUpdatePane {
            host,
            io,
            guard,
            env,
            slot: Mutex::default(),
        }
    }

    /// The file name of the image of `pane`'s shell, when it can be told now.
    fn shell_of(&self, pane: &HostPane) -> Result<Option<String>, String> {
        let procs = self.io.processes(pane).map_err(|e| e.to_string())?;
        Ok(procs
            .shell_pid
            .and_then(|pid| self.io.image_of(pid))
            .and_then(|i| {
                Path::new(&i.image)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            }))
    }

    /// The pane, when its generation is `gen`.
    fn pane_of(&self, gen: u64) -> Option<HostPane> {
        let slot = lock(&self.slot);
        slot.pane.clone().filter(|_| slot.gen == gen)
    }

    fn pane(&self) -> Option<HostPane> {
        lock(&self.slot).pane.clone()
    }

    /// Close the recorded pane (with `gen`, only when it is that generation's) and forget
    /// it once it closed: one that failed to close still runs, and stays recorded for the
    /// next close (or open) to retry.
    fn close_slot(&self, gen: Option<u64>) -> Result<(), String> {
        let (pane, closing) = {
            let slot = lock(&self.slot);
            match &slot.pane {
                Some(p) if gen.is_none_or(|g| g == slot.gen) => (p.clone(), slot.gen),
                _ => return Ok(()),
            }
        };
        self.host.close(&pane).map_err(|e| e.to_string())?;
        let mut slot = lock(&self.slot);
        if slot.gen == closing {
            slot.pane = None;
        }
        Ok(())
    }
}

impl UpdatePane for AgentUpdatePane {
    /// The pane is forgotten only once it closed: one that failed to close still runs, and
    /// stays recorded for the next close (or open) to retry.
    fn close_existing(&self) -> Result<(), String> {
        self.close_slot(None)
    }

    /// A pane still recorded is closed first; none opens when that close fails.
    fn open(&self, cwd: &str) -> Result<u64, String> {
        self.close_existing()?;
        let pane = self
            .host
            .create(Path::new(cwd), &self.env, None)
            .map_err(|e| e.to_string())?;
        let mut slot = lock(&self.slot);
        slot.gen += 1;
        slot.pane = Some(pane);
        Ok(slot.gen)
    }

    /// The file name of the pane's shell's image (`cmd.exe`, `zsh`). On Unix, where shells
    /// differ, one that can't be told in [`SHELL_WAIT`] is named as such, so nothing is typed.
    fn shell(&self) -> Result<Option<String>, String> {
        let Some(pane) = self.pane() else {
            return Ok(None);
        };
        if cfg!(unix) {
            let until = Instant::now() + SHELL_WAIT;
            loop {
                match self.shell_of(&pane) {
                    Ok(Some(name)) => return Ok(Some(name)),
                    _ if Instant::now() >= until => return Ok(Some(UNTOLD_SHELL.into())),
                    _ => std::thread::sleep(SHELL_POLL),
                }
            }
        }
        self.shell_of(&pane)
    }

    /// Type the update line once the guard passed it, holding its program's vetted handle
    /// (reads shared only, so it can't be swapped) through the typing, and then until the
    /// pane is seen running it, at most [`SEEN_CAP`].
    ///
    /// A CLI's own updater (`claude update`) renames or replaces its own file, which the
    /// hold forbids, so its hold ends once the line is submitted. Sharing delete instead
    /// would let a rename-then-replace swap any program while it is held, so the hold stays
    /// read-only, and only that program's last moment (Enter to `cmd` starting it) is
    /// unpinned. On Unix the hold keeps nothing in place, and the program's recheck right
    /// before the typing is all there is.
    fn type_line(&self, gen: u64, line: &str) -> Result<(), String> {
        let pane = self.pane_of(gen).ok_or("the update pane was replaced")?;
        let held = self.guard.update_line(line)?;
        held.exe.recheck()?;
        type_and_submit(&*self.io, &pane, line, SUBMIT_DELAY).map_err(|e| e.to_string())?;
        if !held.replaces_itself {
            // A program that already exited is fine: the wait only bounds the hold.
            let flavor = self.host.rules().flavor();
            wait_runs(flavor, &*self.io, &pane, held.exe.path(), SEEN_CAP);
        }
        drop(held);
        Ok(())
    }

    fn kill(&self, gen: u64) -> Result<(), String> {
        self.close_slot(Some(gen))
    }

    fn history(&self, lines: u32) -> Option<String> {
        let pane = self.pane()?;
        self.io.read(&pane, lines.clamp(1, READ_MAX)).ok()
    }
}

// ── The prompt watch ─────────────────────────────────────────────────────────

/// When a launched Codex session is read for its own update screen: the first read after
/// `first`, then one every `every`, `reads` in all.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WatchTimes {
    pub first: Duration,
    pub every: Duration,
    pub reads: u32,
}

/// 0.5 s, then every second: six reads in all (5.5 s).
pub(crate) const WATCH: WatchTimes = WatchTimes {
    first: Duration::from_millis(500),
    every: Duration::from_secs(1),
    reads: 6,
};

/// Lines read per look.
pub(crate) const WATCH_LINES: u32 = 40;

/// Watch the Codex session just launched in `binding` (`wt` of the project registered as
/// `key`, resolved as `project`) for Codex's own update screen, on a thread of its own that
/// holds the backend only weakly (never the session worker, so no launch waits on it);
/// once seen, the rail is told, once.
pub(crate) fn watch_prompt(
    state: Weak<State>,
    io: Arc<dyn PaneIo>,
    key: String,
    binding: Binding,
    project: String,
    wt: String,
) {
    let spawned = std::thread::Builder::new()
        .name("keitora-real-prompt-watch".into())
        .spawn(move || {
            watch_prompt_now(&state, &*io, &key, &binding, &project, &wt, WATCH);
        });
    if let Err(e) = spawned {
        eprintln!("keitora-app: couldn't watch for the Codex update screen: {e}");
    }
}

/// The watch's body; whether it told the rail. It stops once the backend is gone, the
/// session is no longer `binding`'s generation, it was terminated, or a read fails.
pub(crate) fn watch_prompt_now(
    state: &Weak<State>,
    io: &dyn PaneIo,
    key: &str,
    binding: &Binding,
    project: &str,
    wt: &str,
    times: WatchTimes,
) -> bool {
    for n in 0..times.reads {
        std::thread::sleep(if n == 0 { times.first } else { times.every });
        let Some(s) = state.upgrade() else {
            return false;
        };
        if s.session_gen(key, wt) != Some(binding.gen) || s.is_terminated(key, wt) {
            return false;
        }
        drop(s);
        let Ok(screen) = io.read(&binding.pane(), WATCH_LINES) else {
            return false;
        };
        if is_codex_update_screen(&screen) {
            if let Some(s) = state.upgrade() {
                s.send(Event::AgentUpdatePrompt {
                    project: project.to_string(),
                    worktree: wt.to_string(),
                    cli: keitora_surfaces::CliKind::Codex,
                });
            }
            return true;
        }
    }
    false
}
