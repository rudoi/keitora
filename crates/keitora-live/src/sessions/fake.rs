//! A [`SessionHost`] and [`PaneIo`] for tests (one object, as [`crate::LiveHost`] is):
//! it records every call that reached it, and can play a server that isn't the home's
//! (its ownership check refuses before anything runs). Each start reports a new server pid
//! (the first [`PID`]).
//!
//! Given a Claude projects folder ([`FakeHost::with_claude_projects`]) it plays Claude over
//! its transcripts the way the home's fake does: a fresh start writes a new transcript
//! in the pane's worktree folder, and a `--resume` of a missing one or a `--continue` with
//! none exits at once (its pane goes). Without one, every agent runs and nothing is written.
//! A test can also have an agent run in a given folder and then exit a few list reads later
//! (seen running, then gone), hold the create in a given folder, fail the pane list, refuse
//! every create, or hook a create or a list read. The controls are per lane (by the create's
//! folder), so two lanes are held or made to exit independently.
//!
//! Its pane I/O records what is typed, answers reads with a scripted text, and reports a
//! pane's processes as the server would: by default the pane's shell (`cmd.exe`) and, once
//! an agent ran in it, that agent's image (an `.exe` runs as itself). A test can script the
//! list (empty, missing, other images).

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex};

use keitora_core::locks::lock;
use keitora_core::transfer::transcript::encoded_cwd_dir_name;

use super::host::{AgentArgs, HostError, HostPane, HostStart, HostStatus, SessionHost};
use super::pane_io::{PaneIo, PaneKey, PaneProcesses, ProcessImage};
use crate::server::platform::PlatformRules;

/// A create's cwd and pane env.
pub(crate) type Created = (PathBuf, Vec<(String, OsString)>);

/// A test's hook, run once.
pub(crate) type Hook = Box<dyn FnOnce() + Send>;
/// A hook run on every call, not once. Shared, so a hook may read the host's list itself.
pub(crate) type EveryHook = std::sync::Arc<dyn Fn() + Send + Sync>;

/// The image a pane's shell reports.
pub(crate) const CMD_IMAGE: &str = if cfg!(unix) {
    "/opt/homebrew/bin/node"
} else {
    r"C:\Windows\System32\cmd.exe"
};
/// A shell's pid that is no pane's own: on Unix a pane's own becomes its agent's.
pub(crate) const BARE_SHELL: u32 = if cfg!(unix) { 900 } else { 1001 };
/// The image of a pane's bare shell.
const SHELL_IMAGE: &str = if cfg!(unix) {
    "/bin/zsh"
} else {
    r"C:\Windows\System32\cmd.exe"
};

/// What `processes` answers.
#[derive(Clone, Debug, Default)]
pub(crate) enum Procs {
    /// The pane's shell and whatever agent ran in it.
    #[default]
    Auto,
    /// This answer for every pane.
    Fixed(Result<PaneProcesses, HostError>),
}

/// A test host: see the module doc.
#[derive(Default)]
pub struct FakeHost {
    /// Calls that ran (past the ownership check), in order.
    calls: Mutex<Vec<String>>,
    /// Every call made, refused or not.
    attempts: Mutex<Vec<String>>,
    /// The ownership check fails: the server answering isn't the home's.
    not_ours: AtomicBool,
    /// Something already answers the home's pipe: a start is refused.
    occupied: AtomicBool,
    running: AtomicBool,
    next: AtomicU32,
    panes: Mutex<Vec<HostPane>>,
    /// The cwd and env of the last create.
    pub(crate) last_create: Mutex<Option<Created>>,
    /// The agent each create that ran was for (`None`: a plain shell), in order.
    create_agents: Mutex<Vec<Option<PathBuf>>>,
    /// Where the running server's exit is told.
    exit_tx: Mutex<Option<mpsc::Sender<String>>>,
    /// A create in the folder waits for a message here first (to hold its launch), once.
    hold_create_in: Mutex<BTreeMap<PathBuf, mpsc::Receiver<()>>>,
    /// The pane I/O calls that ran, in order (reads included).
    io: Mutex<Vec<String>>,
    /// The text typed into each pane, in order.
    sent: Mutex<Vec<(String, String)>>,
    /// The paste chunks typed into each pane, in order.
    pasted: Mutex<Vec<(String, String)>>,
    /// The agent prompts sent to each pane, in order.
    prompts: Mutex<Vec<(String, String)>>,
    /// What the next agent prompt answers instead of sending (one use).
    pub(crate) fail_prompt: Mutex<Option<HostError>>,
    /// The paste chunk that fails, by how many chunks were recorded before it (a failed
    /// chunk isn't recorded; a cut-short paste's end marker is).
    pub(crate) fail_paste_at: Mutex<Option<usize>>,
    /// What a read answers (`None`: an empty screen).
    pub(crate) read_answer: Mutex<Option<Result<String, HostError>>>,
    /// What `agent list` answers (`None`: an idle entry for each pane whose foreground
    /// process is a program, named by its file).
    pub(crate) agent_list: Mutex<Option<Vec<keitora_core::herdr_agents::AgentInfo>>>,
    /// `agent list` fails with this (the server down or not answering).
    pub(crate) fail_agents: Mutex<Option<HostError>>,
    /// What `processes` answers.
    pub(crate) procs: Mutex<Procs>,
    /// Images by pid (what `image_of` answers); filled by agent runs and tests.
    pub(crate) images: Mutex<BTreeMap<u32, String>>,
    /// The agent each pane runs, by pane id.
    agents: Mutex<BTreeMap<String, String>>,
    /// A close fails (the pane stays).
    pub(crate) fail_close: AtomicBool,
    /// Pressing this key fails (nothing is pressed).
    pub(crate) fail_key: Mutex<Option<PaneKey>>,
    /// Claude's projects folder: where a Claude start keeps its transcripts (`None`: none
    /// are kept and every agent runs).
    claude_projects: Option<PathBuf>,
    /// Each pane's cwd, by pane id.
    cwds: Mutex<BTreeMap<String, PathBuf>>,
    /// Fresh Claude conversations started (the next transcript's number).
    conversations: AtomicU32,
    /// Server starts so far.
    starts: AtomicU32,
    /// The running server's pid.
    pid: AtomicU32,
    /// Every start reports the first start's pid again (a pid the OS reused).
    pub(crate) reuse_pid: AtomicBool,
    /// The next start adopts the server an earlier run left (once): its panes stay, its pid
    /// is the last one's, and it answers [`HostStart::Adopted`].
    pub(crate) adopt_next_start: AtomicBool,
    /// The next adoption finds the server started with other inputs (one use).
    pub(crate) adopt_drifted: AtomicBool,
    /// A pane list read fails.
    pub(crate) fail_list: AtomicBool,
    /// Run (once) by the next create, before it makes its pane.
    pub(crate) on_create: Mutex<Option<Hook>>,
    /// Every create is refused with this before anything runs (as the live gate refuses a
    /// lane another Keitora has a pane in), until cleared.
    pub(crate) refuse_create: Mutex<Option<HostError>>,
    /// Why the panes' shell can't start an agent.
    pub(crate) no_agent_shell: Mutex<Option<String>>,
    /// Run (once) by the next pane list read, before it answers.
    pub(crate) on_list: Mutex<Option<Hook>>,
    /// Run by every pane list read, after `on_list` and before it answers.
    pub(crate) on_every_list: Mutex<Option<EveryHook>>,
    /// Run (once) by the next pane list read after it read its panes, before it answers:
    /// a test holds a list there whose answer was read before something changed.
    pub(crate) in_list: Mutex<Option<Hook>>,
    /// Every agent run is refused with this before anything is typed, until cleared.
    pub(crate) refuse_run: Mutex<Option<HostError>>,
    /// Each agent run in the folder takes the front: it runs, then exits once that many
    /// pane list reads begun after it ran answered with it. An empty queue changes nothing.
    exit_after_lists_in: Mutex<BTreeMap<PathBuf, VecDeque<u32>>>,
    /// The panes whose agent exits after a number of list reads, by pane id: the reads
    /// left, and the last read begun before it ran (that one and earlier don't count).
    leaving: Mutex<BTreeMap<String, (u32, u64)>>,
    /// Pane list reads begun so far.
    list_reads: AtomicU64,
    /// The rules the host's sessions judge its panes by (`None`: the build's own family's,
    /// which is the world this fake plays).
    rules: Option<&'static dyn PlatformRules>,
}

/// The rules a fake host plays by unless told otherwise: the build's own family's, as its
/// images and paths are.
pub(crate) fn build_rules() -> &'static dyn PlatformRules {
    crate::server::platform::current()
}

/// The first server start's pid; each later start reports the next one (unless the host
/// plays a reused pid).
pub const PID: u32 = 4242;

/// A pane's shell pid and its agent's pid, from its id (`p3` -> 1003, 2003).
fn pids_of(pane: &HostPane) -> (u32, u32) {
    let n: u32 = pane.pane_id.trim_start_matches('p').parse().unwrap_or(0);
    // On Unix an agent takes its shell's place and pid.
    (1000 + n, if cfg!(unix) { 1000 } else { 2000 } + n)
}

impl FakeHost {
    /// This host, its sessions judging its panes by `rules` (only the rules change: its
    /// images and paths still follow the build's own family).
    pub fn with_rules(self, rules: &'static dyn PlatformRules) -> FakeHost {
        FakeHost {
            rules: Some(rules),
            ..self
        }
    }

    /// A host that plays Claude over the transcripts in `dir` (a Claude projects folder).
    pub fn with_claude_projects(dir: PathBuf) -> FakeHost {
        FakeHost {
            claude_projects: Some(dir),
            ..FakeHost::default()
        }
    }

    /// The agents run in `dir` from now on, one per entry, each exit once its count of pane
    /// list reads (begun after it ran) answered with it.
    pub(crate) fn exit_after_lists_in(&self, dir: &Path, counts: impl IntoIterator<Item = u32>) {
        lock(&self.exit_after_lists_in)
            .entry(dir.to_path_buf())
            .or_default()
            .extend(counts);
    }

    /// Hold the next create in `dir` until the test sends on the answer (or drops it).
    pub(crate) fn hold_create_in(&self, dir: &Path) -> mpsc::Sender<()> {
        let (release, held) = mpsc::channel();
        lock(&self.hold_create_in).insert(dir.to_path_buf(), held);
        release
    }

    /// Whether a hold set on `dir` still waits for its create (`false` once a create there
    /// took it).
    pub(crate) fn create_hold_waits_in(&self, dir: &Path) -> bool {
        lock(&self.hold_create_in).contains_key(dir)
    }

    /// The pane's agent is gone, as if the user quit it: the pane leaves the list.
    pub(crate) fn remove_pane(&self, pane: &HostPane) {
        lock(&self.panes).retain(|p| p != pane);
        lock(&self.agents).remove(&pane.pane_id);
        let (shell, agent) = pids_of(pane);
        let mut images = lock(&self.images);
        images.remove(&shell);
        images.remove(&agent);
    }

    /// Whether a Claude start in `pane` with `words` runs, keeping its transcripts: a fresh
    /// one writes a new transcript; a resume needs its transcript and a continue any. True
    /// (and nothing written) without a projects folder, or for any other agent.
    fn claude_runs(&self, pane: &HostPane, exe: &Path, words: &[String]) -> bool {
        let is_claude = exe
            .file_stem()
            .is_some_and(|s| s.eq_ignore_ascii_case("claude"));
        let (Some(projects), true) = (&self.claude_projects, is_claude) else {
            return true;
        };
        let Some(cwd) = lock(&self.cwds).get(&pane.pane_id).cloned() else {
            return true;
        };
        let Ok(encoded) = encoded_cwd_dir_name(&cwd) else {
            return true;
        };
        let dir = projects.join(encoded);
        // A live line may lead with the autonomy flag; the resume words follow it.
        let words = match words.split_first() {
            Some((first, rest)) if first == keitora_core::resume::SKIP_PERMISSIONS_FLAG => rest,
            _ => words,
        };
        match words {
            [] => {
                let n = self.conversations.fetch_add(1, Ordering::SeqCst) + 1;
                write_transcript(&dir, &format!("00000000-0000-4000-8000-{n:012}"));
                true
            }
            [flag, id] if flag == "--resume" => dir.join(format!("{id}.jsonl")).is_file(),
            [flag] if flag == "--continue" => newest_transcript(&dir).is_some(),
            _ => true,
        }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }

    pub(crate) fn attempts(&self) -> Vec<String> {
        lock(&self.attempts).clone()
    }

    /// The agent each create that ran was for (`None`: a plain shell), in order.
    pub(crate) fn create_agents(&self) -> Vec<Option<PathBuf>> {
        lock(&self.create_agents).clone()
    }

    pub(crate) fn clear(&self) {
        lock(&self.calls).clear();
        lock(&self.attempts).clear();
        lock(&self.io).clear();
    }

    pub(crate) fn set_not_ours(&self, yes: bool) {
        self.not_ours.store(yes, Ordering::SeqCst);
    }

    pub(crate) fn set_occupied(&self, yes: bool) {
        self.occupied.store(yes, Ordering::SeqCst);
    }

    /// The server exits by itself (not a stop): its panes go, and the exit is told.
    pub fn crash(&self, why: &str) {
        self.running.store(false, Ordering::SeqCst);
        lock(&self.panes).clear();
        if let Some(tx) = lock(&self.exit_tx).take() {
            let _ = tx.send(why.to_string());
        }
    }

    /// The panes that still run.
    pub(crate) fn panes(&self) -> Vec<HostPane> {
        lock(&self.panes).clone()
    }

    /// The pane I/O calls that ran.
    pub(crate) fn io_calls(&self) -> Vec<String> {
        lock(&self.io).clone()
    }

    /// The text typed into panes, as `(pane id, text)`.
    pub(crate) fn sent(&self) -> Vec<(String, String)> {
        lock(&self.sent).clone()
    }

    /// The agent prompts sent into panes, as `(pane id, text)`.
    pub(crate) fn prompts(&self) -> Vec<(String, String)> {
        lock(&self.prompts).clone()
    }

    /// The paste chunks typed into panes, in order.
    pub(crate) fn pasted_chunks(&self) -> Vec<String> {
        lock(&self.pasted).iter().map(|(_, c)| c.clone()).collect()
    }

    /// Every agent it started has exited: each pane is a bare shell again.
    pub(crate) fn forget_agents(&self) {
        for id in std::mem::take(&mut *lock(&self.agents)).into_keys() {
            let (shell, _) = pids_of(&HostPane {
                pane_id: id,
                terminal_id: String::new(),
            });
            lock(&self.images).insert(shell, SHELL_IMAGE.into());
        }
    }

    /// The agent runs that reached the host (`run <pane> <exe>[ <word>…]`).
    pub(crate) fn runs(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| c.starts_with("run "))
            .collect()
    }

    /// Record an attempt; refuse it unless the server is ours; then record the call.
    fn call(&self, what: String) -> Result<(), HostError> {
        lock(&self.attempts).push(what.clone());
        self.check()?;
        lock(&self.calls).push(what);
        Ok(())
    }

    /// Refused unless the server is ours and running.
    fn check(&self) -> Result<(), HostError> {
        if self.not_ours.load(Ordering::SeqCst) {
            return Err(HostError::Refused("not the home's server".into()));
        }
        if !self.running.load(Ordering::SeqCst) {
            return Err(HostError::Down("the server is not running".into()));
        }
        Ok(())
    }

    /// A pane I/O call: the server's checks, then the pane must be one it made.
    fn io_call(&self, pane: &HostPane, what: String) -> Result<(), HostError> {
        self.check()?;
        if !lock(&self.panes).contains(pane) {
            return Err(HostError::Refused(format!(
                "pane `{}` is not ours",
                pane.pane_id
            )));
        }
        lock(&self.io).push(what);
        Ok(())
    }

    fn up(&self) -> HostStatus {
        HostStatus {
            running: true,
            pid: Some(self.pid.load(Ordering::SeqCst)),
            version: Some("0.9.5".into()),
            how: HostStart::Started,
            restart_advised: false,
        }
    }

    /// The app quits and leaves its server running: the next start adopts it, its panes
    /// still there ([`FakeHost::adopt_next_start`]).
    pub(crate) fn leave_running(&self) {
        self.adopt_next_start.store(true, Ordering::SeqCst);
    }
}

/// The newest mtime of the transcripts (`*.jsonl`) in `dir`, if it holds any.
fn newest_transcript(dir: &Path) -> Option<std::time::SystemTime> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("jsonl"))
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max()
}

/// Write a new transcript `<id>.jsonl` in `dir`, modified now, or a second after the
/// newest one already there if that isn't older (so the newest is always the last written).
fn write_transcript(dir: &Path, id: &str) {
    let now = std::time::SystemTime::now();
    let mtime = match newest_transcript(dir) {
        Some(newest) if newest >= now => newest + std::time::Duration::from_secs(1),
        _ => now,
    };
    let file = dir.join(format!("{id}.jsonl"));
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| {
            std::fs::write(
                &file,
                format!("{{\"type\":\"summary\",\"sessionId\":\"{id}\"}}\n"),
            )
        })
        .and_then(|()| std::fs::File::options().write(true).open(&file))
        .and_then(|f| f.set_modified(mtime));
    if let Err(e) = written {
        panic!("the fake host could not write {}: {e}", file.display());
    }
}

impl SessionHost for FakeHost {
    fn rules(&self) -> &'static dyn PlatformRules {
        self.rules.unwrap_or_else(build_rules)
    }

    fn start(&self) -> Result<HostStatus, HostError> {
        lock(&self.attempts).push("start".into());
        // Another server answers the home's pipe: this one can't start there.
        if self.occupied.load(Ordering::SeqCst) || self.not_ours.load(Ordering::SeqCst) {
            return Err(HostError::Refused(
                "a server already runs on this home".into(),
            ));
        }
        lock(&self.calls).push("start".into());
        if self.adopt_next_start.swap(false, Ordering::SeqCst) {
            self.running.store(true, Ordering::SeqCst);
            return Ok(HostStatus {
                how: HostStart::Adopted,
                restart_advised: self.adopt_drifted.swap(false, Ordering::SeqCst),
                ..self.up()
            });
        }
        let n = self.starts.fetch_add(1, Ordering::SeqCst);
        let n = if self.reuse_pid.load(Ordering::SeqCst) {
            0
        } else {
            n
        };
        self.pid.store(PID + n, Ordering::SeqCst);
        self.running.store(true, Ordering::SeqCst);
        Ok(self.up())
    }

    fn status(&self) -> Result<HostStatus, HostError> {
        self.call("status".into())?;
        Ok(self.up())
    }

    fn no_agent_shell(&self) -> Option<String> {
        lock(&self.no_agent_shell).clone()
    }

    fn create(
        &self,
        cwd: &Path,
        env: &[(String, OsString)],
        agent: Option<&Path>,
    ) -> Result<HostPane, HostError> {
        let held = lock(&self.hold_create_in).remove(cwd);
        if let Some(rx) = held {
            let _ = rx.recv();
        }
        let hook = lock(&self.on_create).take();
        if let Some(hook) = hook {
            hook();
        }
        let refused = lock(&self.refuse_create).clone();
        if let Some(e) = refused {
            lock(&self.attempts).push(format!("create {}", cwd.display()));
            return Err(e);
        }
        self.call(format!("create {}", cwd.display()))?;
        *lock(&self.last_create) = Some((cwd.to_path_buf(), env.to_vec()));
        lock(&self.create_agents).push(agent.map(Path::to_path_buf));
        let n = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let pane = HostPane {
            pane_id: format!("p{n}"),
            terminal_id: format!("t{n}"),
        };
        lock(&self.cwds).insert(pane.pane_id.clone(), cwd.to_path_buf());
        let (shell, _) = pids_of(&pane);
        lock(&self.images).insert(shell, SHELL_IMAGE.into());
        lock(&self.panes).push(pane.clone());
        Ok(pane)
    }

    fn run_agent(&self, pane: &HostPane, exe: &Path, args: AgentArgs) -> Result<(), HostError> {
        let mut what = format!("run {} {}", pane.pane_id, exe.display());
        for word in args.words() {
            what = format!("{what} {word}");
        }
        let refused = lock(&self.refuse_run).clone();
        if let Some(e) = refused {
            lock(&self.attempts).push(what);
            return Err(e);
        }
        self.call(what)?;
        if !self.claude_runs(pane, exe, args.words()) {
            // Claude found nothing to come back to and exited: its pane ends with it. The
            // line was typed, so the call itself succeeded.
            self.remove_pane(pane);
            return Ok(());
        }
        let is_exe = exe
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            || (cfg!(unix) && !crate::sessions::pane_io::is_shim(exe));
        let image = if is_exe {
            exe.to_string_lossy().into_owned()
        } else {
            CMD_IMAGE.to_string()
        };
        let (_, agent) = pids_of(pane);
        lock(&self.images).insert(agent, image.clone());
        lock(&self.agents).insert(pane.pane_id.clone(), image);
        let cwd = lock(&self.cwds).get(&pane.pane_id).cloned();
        let queued = cwd.and_then(|cwd| {
            lock(&self.exit_after_lists_in)
                .get_mut(&cwd)
                .and_then(VecDeque::pop_front)
        });
        if let Some(n) = queued {
            let since = self.list_reads.load(Ordering::SeqCst);
            lock(&self.leaving).insert(pane.pane_id.clone(), (n, since));
        }
        Ok(())
    }

    fn close(&self, pane: &HostPane) -> Result<(), HostError> {
        if self.fail_close.load(Ordering::SeqCst) {
            lock(&self.attempts).push(format!("close {}", pane.pane_id));
            return Err(HostError::Failed("close failed".into()));
        }
        self.call(format!("close {}", pane.pane_id))?;
        lock(&self.panes).retain(|p| p != pane);
        lock(&self.agents).remove(&pane.pane_id);
        Ok(())
    }

    fn agents(&self) -> Result<Vec<keitora_core::herdr_agents::AgentInfo>, HostError> {
        if let Some(e) = lock(&self.fail_agents).clone() {
            return Err(e);
        }
        if let Some(list) = lock(&self.agent_list).clone() {
            return Ok(list);
        }
        let panes = lock(&self.panes).clone();
        Ok(panes
            .iter()
            .filter_map(|p| {
                let procs = PaneIo::processes(self, p).ok()?;
                let pid = *procs.pids.first()?;
                let image = PaneIo::image_of(self, pid)?.image;
                let name = Path::new(&image)
                    .file_stem()?
                    .to_string_lossy()
                    .to_lowercase();
                Some(fake_agent(
                    &p.pane_id,
                    &p.terminal_id,
                    &name,
                    "idle",
                    0,
                    None,
                ))
            })
            .collect())
    }

    fn list(&self) -> Result<Vec<HostPane>, HostError> {
        let read = self.list_reads.fetch_add(1, Ordering::SeqCst) + 1;
        let hook = lock(&self.on_list).take();
        if let Some(hook) = hook {
            hook();
        }
        let every = lock(&self.on_every_list).clone();
        if let Some(every) = every {
            every();
        }
        self.call("list".into())?;
        if self.fail_list.load(Ordering::SeqCst) {
            return Err(HostError::Failed("pane list failed".into()));
        }
        // An agent due to exit goes once its count of reads ran out; the rest count down.
        // Only reads begun after its agent ran count.
        let due: Vec<String> = {
            let mut leaving = lock(&self.leaving);
            let due: Vec<String> = leaving
                .iter()
                .filter(|(_, (n, since))| *n == 0 && read > *since)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &due {
                leaving.remove(id);
            }
            for (n, since) in leaving.values_mut() {
                if read > *since {
                    *n -= 1;
                }
            }
            due
        };
        for pane in self.panes() {
            if due.contains(&pane.pane_id) {
                self.remove_pane(&pane);
            }
        }
        let panes = self.panes();
        let hook = lock(&self.in_list).take();
        if let Some(hook) = hook {
            hook();
        }
        Ok(panes)
    }

    /// The saved panes it still runs, by both ids.
    fn adopt(&self, saved: &[HostPane]) -> Result<Vec<HostPane>, HostError> {
        self.call(format!(
            "adopt {}",
            saved
                .iter()
                .map(|p| p.pane_id.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        ))?;
        let panes = lock(&self.panes).clone();
        Ok(saved
            .iter()
            .filter(|p| panes.contains(p))
            .cloned()
            .collect())
    }

    fn stop(&self) -> Result<(), HostError> {
        self.call("stop".into())?;
        self.running.store(false, Ordering::SeqCst);
        lock(&self.panes).clear();
        // Unlike the home's host, the fake keeps telling exits after a stop, so a test can
        // play a late one.
        Ok(())
    }

    fn exited(&self) -> Option<mpsc::Receiver<String>> {
        let (tx, rx) = mpsc::channel();
        *lock(&self.exit_tx) = Some(tx);
        Some(rx)
    }
}

impl PaneIo for FakeHost {
    fn send_text(&self, pane: &HostPane, text: &str) -> Result<(), HostError> {
        self.io_call(pane, format!("send-text {} {text}", pane.pane_id))?;
        lock(&self.sent).push((pane.pane_id.clone(), text.to_string()));
        Ok(())
    }

    fn agent_prompt(&self, pane: &HostPane, text: &str) -> Result<(), HostError> {
        if let Some(e) = lock(&self.fail_prompt).take() {
            return Err(e);
        }
        self.io_call(pane, format!("prompt {} {}", pane.pane_id, text.len()))?;
        lock(&self.prompts).push((pane.pane_id.clone(), text.to_string()));
        Ok(())
    }

    fn paste_chunk(&self, pane: &HostPane, chunk: &str) -> Result<(), HostError> {
        let n = lock(&self.pasted).len();
        {
            let mut fail = lock(&self.fail_paste_at);
            if *fail == Some(n) {
                *fail = None;
                return Err(HostError::Failed("paste chunk failed".into()));
            }
        }
        self.io_call(pane, format!("paste {} {}", pane.pane_id, chunk.len()))?;
        lock(&self.pasted).push((pane.pane_id.clone(), chunk.to_string()));
        Ok(())
    }

    fn send_keys(&self, pane: &HostPane, key: PaneKey) -> Result<(), HostError> {
        if *lock(&self.fail_key) == Some(key) {
            return Err(HostError::Failed(format!(
                "send-keys {} failed",
                key.wire()
            )));
        }
        self.io_call(pane, format!("send-keys {} {}", pane.pane_id, key.wire()))
    }

    fn read(&self, pane: &HostPane, lines: u32) -> Result<String, HostError> {
        self.io_call(pane, format!("read {} {lines}", pane.pane_id))?;
        lock(&self.read_answer)
            .clone()
            .unwrap_or_else(|| Ok(String::new()))
    }

    fn processes(&self, pane: &HostPane) -> Result<PaneProcesses, HostError> {
        self.io_call(pane, format!("process-info {}", pane.pane_id))?;
        match lock(&self.procs).clone() {
            Procs::Fixed(answer) => answer,
            Procs::Auto => {
                let (shell, agent) = pids_of(pane);
                let runs = lock(&self.agents).contains_key(&pane.pane_id);
                Ok(PaneProcesses {
                    shell_pid: Some(shell),
                    pids: if runs { vec![agent] } else { vec![] },
                })
            }
        }
    }

    fn image_of(&self, pid: u32) -> Option<ProcessImage> {
        let known = lock(&self.images).get(&pid).cloned();
        let bare = cfg!(unix) && pid == BARE_SHELL;
        known
            .or_else(|| bare.then(|| SHELL_IMAGE.to_string()))
            .map(|image| ProcessImage { image })
    }
}

/// A memory headroom source a test switches: plenty, or starved from a given sample on.
#[derive(Default)]
pub struct SwitchHeadroom {
    /// Samples still answered with plenty before every later one is starved (`None`:
    /// plenty for good).
    starve_after: Mutex<Option<u32>>,
}

impl SwitchHeadroom {
    /// Plenty from now on.
    pub fn plenty(&self) {
        *lock(&self.starve_after) = None;
    }

    /// Plenty for the next `samples` samples, then starved (with nothing to commit or
    /// map) until switched back.
    pub fn starve_after(&self, samples: u32) {
        *lock(&self.starve_after) = Some(samples);
    }
}

impl keitora_core::headroom::Headroom for SwitchHeadroom {
    fn sample(&self) -> Option<keitora_core::headroom::HeadroomSnapshot> {
        let mut left = lock(&self.starve_after);
        let starved = match left.as_mut() {
            None => false,
            Some(0) => true,
            Some(n) => {
                *n -= 1;
                false
            }
        };
        let gib = 1024 * keitora_core::headroom::MIB;
        Some(keitora_core::headroom::HeadroomSnapshot {
            commit_avail: if starved { 0 } else { 1024 * gib },
            phys_avail: if starved { 0 } else { 1024 * gib },
            pressure: None,
        })
    }
}

/// Recovery with no waits to speak of (sustain, stagger and every window zero, one resume
/// at a time), except two: a backoff of a few milliseconds, so a death reads as down
/// before recovery moves on (a zero backoff goes straight to the memory wait), and the
/// memory wait's cap, so a starved wait holds until the user says so.
pub fn quick_recovery() -> keitora_core::recovery::machine::RecoveryParams {
    use std::time::Duration;
    keitora_core::recovery::machine::RecoveryParams {
        sustain: Duration::ZERO,
        headroom_cap: Duration::from_secs(60 * 60),
        stagger: Duration::ZERO,
        resume_concurrency: 1,
        backoff: vec![Duration::from_millis(5)],
        breaker_window: Duration::ZERO,
        early_death: Duration::ZERO,
        resume_retrip: Duration::ZERO,
        healthy_reset: Duration::ZERO,
        ..keitora_core::recovery::machine::RecoveryParams::default()
    }
}

/// [`quick_recovery`] over `headroom`.
pub fn quick_tuning(headroom: std::sync::Arc<SwitchHeadroom>) -> super::SessionTuning {
    super::SessionTuning {
        recovery: Some(quick_recovery()),
        headroom,
        ..Default::default()
    }
}

/// `tuning` launching agents as the production launcher does on `home` (the agent CLIs in
/// its agents folder), a launch's hooks naming a `keitora` and Antigravity files under
/// `root` (never the machine's).
pub fn agent_tuning(
    root: &std::path::Path,
    home: &crate::real::Home,
    tuning: super::SessionTuning,
) -> super::SessionTuning {
    let bin = root
        .join("hook-bin")
        .join(format!("keitora{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    keitora_core::hooks::claude::write_executable(&bin, "");
    let bin = bin.display().to_string();
    let base = root.join("gemini");
    let agy = keitora_core::hooks::fill::AgyTargets {
        hooks_file: base.join("config").join("hooks.json"),
        trust_file: base.join("antigravity-cli").join("settings.json"),
    };
    super::SessionTuning {
        live_launcher: crate::real::live_launcher(home, Some(build_rules().flavor())),
        hook_live: std::sync::Arc::new(move || crate::hooks::LivePaths {
            on_path: Some(bin.clone()),
            agy: Some(agy.clone()),
            ..Default::default()
        }),
        ..tuning
    }
}

/// An `agent list` entry for `pane` running `agent` at `status`, with the two seqs.
pub(crate) fn fake_agent(
    pane: &str,
    terminal: &str,
    agent: &str,
    status: &str,
    state_change_seq: u64,
    completion_seq: Option<u64>,
) -> keitora_core::herdr_agents::AgentInfo {
    keitora_core::herdr_agents::AgentInfo {
        pane_id: pane.to_string(),
        terminal_id: terminal.to_string(),
        agent: Some(agent.to_string()),
        agent_status: status.to_string(),
        launch_pending: false,
        interactive_ready: Some(true),
        screen_detection_skipped: false,
        completion_seq,
        state_change_seq,
        agent_session: None,
        revision: 0,
        name: None,
        cwd: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_answers_plenty_then_starves_after_its_count() {
        use keitora_core::headroom::Headroom;
        let h = SwitchHeadroom::default();
        let plenty = |s: Option<keitora_core::headroom::HeadroomSnapshot>| {
            s.is_some_and(|s| s.commit_avail > 0 && s.phys_avail > 0)
        };
        assert!(plenty(h.sample()));
        h.starve_after(1);
        assert!(plenty(h.sample()));
        assert!(!plenty(h.sample()));
        assert!(!plenty(h.sample()));
        h.plenty();
        assert!(plenty(h.sample()));
    }

    #[test]
    fn a_server_that_is_not_the_home_s_answers_its_pipe_and_no_start_runs() {
        let host = FakeHost::default();
        host.set_not_ours(true);
        assert!(matches!(host.start(), Err(HostError::Refused(_))));
        assert!(host.calls().is_empty());
        assert_eq!(host.attempts(), ["start"]);
    }

    fn rig() -> (tempfile::TempDir, FakeHost, PathBuf, PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let projects = tmp.path().join("projects");
        let cwd = tmp.path().join("repos").join("alpha");
        std::fs::create_dir_all(&cwd).unwrap();
        let host = FakeHost::with_claude_projects(projects.clone());
        host.start().unwrap();
        (tmp, host, projects, cwd)
    }

    fn args(words: &[&str]) -> AgentArgs {
        let d = match words {
            [] => keitora_core::resume::ResumeDecision::Fresh,
            ["--continue"] => keitora_core::resume::ResumeDecision::Continue,
            ["--resume", id] => keitora_core::resume::ResumeDecision::Resume {
                cli: keitora_tasks::CliKind::Claude,
                id: id.to_string(),
            },
            _ => unreachable!("{words:?}"),
        };
        AgentArgs::from_decision(keitora_tasks::CliKind::Claude, &d)
    }

    fn transcripts(dir: &Path) -> Vec<String> {
        let mut ids: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path().file_stem().unwrap().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        ids
    }

    #[test]
    fn a_fresh_claude_writes_a_numbered_transcript_newer_than_the_last() {
        let (_tmp, host, projects, cwd) = rig();
        let dir = projects.join(encoded_cwd_dir_name(&cwd).unwrap());
        let claude = Path::new("/sb/bin/claude.exe");
        for _ in 0..2 {
            let pane = host.create(&cwd, &[], None).unwrap();
            host.run_agent(&pane, claude, args(&[])).unwrap();
            assert!(host.panes().contains(&pane));
        }
        assert_eq!(
            transcripts(&dir),
            [
                "00000000-0000-4000-8000-000000000001",
                "00000000-0000-4000-8000-000000000002"
            ]
        );
        let newest = keitora_core::transfer::transcript::pick_jsonl(&dir).unwrap();
        assert!(newest.ends_with("00000000-0000-4000-8000-000000000002.jsonl"));
    }

    #[test]
    fn a_resume_or_continue_with_nothing_to_come_back_to_ends_its_pane() {
        let (_tmp, host, _projects, cwd) = rig();
        let claude = Path::new("/sb/bin/claude.exe");
        for words in [&["--resume", "gone-1"][..], &["--continue"][..]] {
            let pane = host.create(&cwd, &[], None).unwrap();
            host.run_agent(&pane, claude, args(words)).unwrap();
            assert!(!host.panes().contains(&pane), "{words:?}");
            assert!(host.processes(&pane).is_err(), "{words:?}");
        }
        // Once there is a conversation, both run.
        let pane = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&pane, claude, args(&[])).unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        for words in [&["--resume", id][..], &["--continue"][..]] {
            let pane = host.create(&cwd, &[], None).unwrap();
            host.run_agent(&pane, claude, args(words)).unwrap();
            assert!(host.panes().contains(&pane), "{words:?}");
        }
    }

    #[test]
    fn without_a_projects_folder_or_for_codex_every_agent_runs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cwd = tmp.path().join("alpha");
        std::fs::create_dir_all(&cwd).unwrap();
        let host = FakeHost::default();
        host.start().unwrap();
        let pane = host.create(&cwd, &[], None).unwrap();
        let claude = Path::new("/sb/bin/claude.exe");
        host.run_agent(&pane, claude, args(&["--resume", "gone-1"]))
            .unwrap();
        assert!(host.panes().contains(&pane));
        let (_tmp, host, projects, cwd) = rig();
        let pane = host.create(&cwd, &[], None).unwrap();
        let codex = Path::new(r"C:\sb\bin\codex.exe");
        let resume = AgentArgs::from_decision(
            keitora_tasks::CliKind::Codex,
            &keitora_core::resume::ResumeDecision::Continue,
        );
        host.run_agent(&pane, codex, resume).unwrap();
        assert!(host.panes().contains(&pane));
        assert!(!projects.exists(), "nothing written");
        assert_eq!(
            host.runs(),
            [format!(
                "run {} {} resume --last",
                pane.pane_id,
                codex.display()
            )]
        );
    }

    #[test]
    fn each_start_reports_a_new_pid() {
        let host = FakeHost::default();
        assert_eq!(host.start().unwrap().pid, Some(PID));
        assert_eq!(host.status().unwrap().pid, Some(PID));
        host.stop().unwrap();
        assert_eq!(host.start().unwrap().pid, Some(PID + 1));
        assert_eq!(host.status().unwrap().pid, Some(PID + 1));
    }

    #[test]
    fn an_agent_set_to_exit_runs_then_leaves_the_list_after_its_reads() {
        let (_tmp, host, _projects, cwd) = rig();
        let codex = Path::new(r"C:\sb\bin\codex.exe");
        host.exit_after_lists_in(&cwd, [1]);
        let leaving = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&leaving, codex, AgentArgs::none()).unwrap();
        // The entry is used once: the next agent stays.
        let staying = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&staying, codex, AgentArgs::none()).unwrap();
        assert!(!host.processes(&leaving).unwrap().pids.is_empty());
        assert_eq!(host.list().unwrap(), [leaving.clone(), staying.clone()]);
        assert_eq!(host.list().unwrap(), std::slice::from_ref(&staying));
        assert_eq!(host.list().unwrap(), [staying]);
    }

    #[test]
    fn queued_exits_go_in_order_and_every_list_hook_runs_on_each_read() {
        let (_tmp, host, _projects, cwd) = rig();
        let codex = Path::new(r"C:\sbin\codex.exe");
        let reads = std::sync::Arc::new(AtomicU32::new(0));
        let r = reads.clone();
        *lock(&host.on_every_list) = Some(std::sync::Arc::new(move || {
            r.fetch_add(1, Ordering::SeqCst);
        }));
        host.exit_after_lists_in(&cwd, [0, 1, 0]);
        let first = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&first, codex, AgentArgs::none()).unwrap();
        let second = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&second, codex, AgentArgs::none()).unwrap();
        let third = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&third, codex, AgentArgs::none()).unwrap();
        // An empty queue: the next agent stays.
        let fourth = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&fourth, codex, AgentArgs::none()).unwrap();
        assert_eq!(host.list().unwrap(), [second.clone(), fourth.clone()]);
        assert_eq!(host.list().unwrap(), std::slice::from_ref(&fourth));
        assert_eq!(host.list().unwrap(), [fourth]);
        assert_eq!(reads.load(Ordering::SeqCst), 3);
    }

    /// Each lane's exit count is its own, and a create held in one folder never holds a
    /// create in another.
    #[test]
    fn exits_and_create_holds_are_per_lane() {
        let (tmp, host, _projects, cwd) = rig();
        let other = tmp.path().join("repos").join("bravo");
        std::fs::create_dir_all(&other).unwrap();
        let codex = Path::new(r"C:\sbin\codex.exe");
        host.exit_after_lists_in(&other, [0]);
        let release = host.hold_create_in(&other);
        assert!(host.create_hold_waits_in(&other));
        // Not held, and never set to exit: the lane in `cwd` stays.
        let staying = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&staying, codex, AgentArgs::none()).unwrap();
        assert!(host.create_hold_waits_in(&other));
        let leaving = std::thread::scope(|s| {
            let creating = s.spawn(|| host.create(&other, &[], None).unwrap());
            while host.create_hold_waits_in(&other) {
                std::thread::yield_now();
            }
            release.send(()).unwrap();
            creating.join().unwrap()
        });
        host.run_agent(&leaving, codex, AgentArgs::none()).unwrap();
        assert_eq!(host.list().unwrap(), std::slice::from_ref(&staying));
    }

    /// A list read begun before an agent ran never counts toward its exit, even when it
    /// answers after the run.
    #[test]
    fn a_list_begun_before_an_agent_ran_never_counts_for_its_exit() {
        let (_tmp, host, _projects, cwd) = rig();
        let host = std::sync::Arc::new(host);
        let codex = Path::new(r"C:\sbin\codex.exe");
        host.exit_after_lists_in(&cwd, [0]);
        let pane = host.create(&cwd, &[], None).unwrap();
        // The read begins, then the agent runs before it reads its panes.
        let (h, p) = (host.clone(), pane.clone());
        *lock(&host.on_list) = Some(Box::new(move || {
            h.run_agent(&p, codex, AgentArgs::none()).unwrap();
        }));
        assert_eq!(host.list().unwrap(), std::slice::from_ref(&pane));
        assert_eq!(host.list().unwrap(), []);
    }

    #[test]
    fn a_failed_list_read_fails_and_hooks_run_once() {
        let (_tmp, host, _projects, cwd) = rig();
        let ran = std::sync::Arc::new(AtomicU32::new(0));
        let (c, l) = (ran.clone(), ran.clone());
        *lock(&host.on_create) = Some(Box::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        *lock(&host.on_list) = Some(Box::new(move || {
            l.fetch_add(10, Ordering::SeqCst);
        }));
        host.create(&cwd, &[], None).unwrap();
        host.create(&cwd, &[], None).unwrap();
        host.fail_list.store(true, Ordering::SeqCst);
        assert!(host.list().is_err());
        assert!(host.list().is_err());
        assert_eq!(ran.load(Ordering::SeqCst), 11);
    }

    /// A refused create makes no pane and runs nothing until the refusal is cleared.
    #[test]
    fn a_refused_create_makes_no_pane_until_cleared() {
        let (_tmp, host, _projects, cwd) = rig();
        host.clear();
        let refusal = HostError::Refused("the live herdr already has a pane there (p1)".into());
        *lock(&host.refuse_create) = Some(refusal.clone());
        assert_eq!(host.create(&cwd, &[], None), Err(refusal.clone()));
        assert_eq!(host.create(&cwd, &[], None), Err(refusal));
        assert!(host.calls().is_empty(), "{:?}", host.calls());
        assert_eq!(host.attempts().len(), 2);
        assert!(host.list().unwrap().is_empty());
        *lock(&host.refuse_create) = None;
        host.create(&cwd, &[], None).unwrap();
        assert_eq!(host.list().unwrap().len(), 1);
        assert_eq!(
            host.create_agents(),
            [None],
            "a refused create records nothing"
        );
    }

    #[test]
    fn a_create_records_the_agent_it_was_for() {
        let (_tmp, host, _projects, cwd) = rig();
        let exe = PathBuf::from(r"D:\tools\claude.exe");
        host.create(&cwd, &[], Some(&exe)).unwrap();
        host.create(&cwd, &[], None).unwrap();
        assert_eq!(host.create_agents(), [Some(exe), None]);
    }

    #[test]
    fn a_removed_pane_leaves_the_list() {
        let (_tmp, host, _projects, cwd) = rig();
        let pane = host.create(&cwd, &[], None).unwrap();
        host.run_agent(&pane, Path::new(r"C:\sb\bin\codex.exe"), AgentArgs::none())
            .unwrap();
        host.remove_pane(&pane);
        assert!(host.list().unwrap().is_empty());
        assert!(host.processes(&pane).is_err());
    }
}
