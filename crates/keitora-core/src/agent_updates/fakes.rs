//! Test doubles for agent updates: a scripted [`Prober`], an event recorder and a scripted
//! update pane, shared by core's tests and the hosts' (`test-support`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use keitora_tasks::{CliKind, UserConfig};

use super::model;
use super::pane::UpdatePane;
use super::probe::Prober;
use super::AgentUpdates;
use crate::emit::EmitSink;
use crate::locks::lock;
use crate::session::SessionKey;

#[derive(Default)]
pub struct FakeProber {
    /// The skipped codex version the config reports.
    pub skip_codex: Arc<Mutex<Option<String>>>,
    /// The skipped antigravity version the config reports.
    pub skip_antigravity: Arc<Mutex<Option<String>>>,
    pub config_calls: Arc<AtomicUsize>,
    pub exes: HashMap<CliKind, String>,
    /// Symlink targets; an exe not listed resolves to itself.
    pub links: HashMap<String, String>,
    /// The files that exist.
    pub files: Vec<String>,
    /// Installed version per CLI; replaced by `after_update` once invalidated.
    pub installed: Mutex<HashMap<CliKind, String>>,
    pub after_update: HashMap<CliKind, String>,
    pub latest: HashMap<CliKind, String>,
    pub invalidated: Mutex<Vec<(CliKind, String)>>,
    pub latest_calls: Arc<AtomicUsize>,
    /// The npm file names this host looks for; `None` keeps the platform's usual one.
    pub npm_names: Option<Vec<&'static str>>,
    /// The absolute program each bare program name runs as, or the refusal of it (none:
    /// the bare name stays).
    pub absolute: HashMap<String, Result<String, String>>,
}

impl Prober for FakeProber {
    fn config(&self) -> UserConfig {
        self.config_calls.fetch_add(1, Ordering::SeqCst);
        let mut cfg = UserConfig::default();
        cfg.updates.agent_skip_codex = lock(&self.skip_codex).clone();
        cfg.updates.agent_skip_antigravity = lock(&self.skip_antigravity).clone();
        cfg
    }
    fn exe(&self, cli: CliKind, _cfg: &UserConfig) -> Option<String> {
        self.exes.get(&cli).cloned()
    }
    fn resolve(&self, exe: &str) -> String {
        self.links
            .get(exe)
            .cloned()
            .unwrap_or_else(|| exe.to_string())
    }
    fn is_file(&self, path: &str) -> bool {
        self.files.iter().any(|f| f == path)
    }
    fn installed(&self, cli: CliKind, _exe: &str) -> Option<String> {
        lock(&self.installed).get(&cli).cloned()
    }
    fn invalidate(&self, cli: CliKind, exe: &str) {
        lock(&self.invalidated).push((cli, exe.to_string()));
        if let Some(v) = self.after_update.get(&cli) {
            lock(&self.installed).insert(cli, v.clone());
        }
    }
    fn latest(&self, cli: CliKind) -> Option<String> {
        self.latest_calls.fetch_add(1, Ordering::SeqCst);
        self.latest.get(&cli).cloned()
    }
    fn npm_candidates(&self, exe: &str, resolved: &str) -> Vec<String> {
        match &self.npm_names {
            Some(names) => model::npm_candidates_named(exe, resolved, cfg!(windows), names),
            None => model::npm_candidates(exe, resolved, cfg!(windows)),
        }
    }
    fn absolute_program(
        &self,
        _cli: CliKind,
        program: &str,
        _exe: &str,
    ) -> Result<Option<String>, String> {
        self.absolute.get(program).cloned().transpose()
    }
}

#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<(String, serde_json::Value)>>);

impl EmitSink for Recorder {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        lock(&self.0).push((event.to_string(), payload));
    }
}

impl Recorder {
    pub fn named(&self, event: &str) -> Vec<serde_json::Value> {
        lock(&self.0)
            .iter()
            .filter(|(e, _)| e == event)
            .map(|(_, v)| v.clone())
            .collect()
    }
}

/// Codex via npm at 0.160.0 with 0.163.0 out; Claude native and current.
pub fn prober() -> FakeProber {
    FakeProber {
        exes: HashMap::from([
            (
                CliKind::Codex,
                "/Users/me/.nvm/versions/node/v22.0.0/bin/codex".to_string(),
            ),
            (CliKind::Claude, "/Users/me/.local/bin/claude".to_string()),
        ]),
        installed: Mutex::new(HashMap::from([
            (CliKind::Codex, "0.160.0".to_string()),
            (CliKind::Claude, "2.1.328".to_string()),
        ])),
        after_update: HashMap::from([(CliKind::Codex, "0.163.0".to_string())]),
        latest: HashMap::from([
            (CliKind::Codex, "0.163.0".to_string()),
            (CliKind::Claude, "2.1.328".to_string()),
        ]),
        ..Default::default()
    }
}

pub fn updates_with(
    mut prober: FakeProber,
    skip: Arc<Mutex<Option<String>>>,
) -> (AgentUpdates, Arc<Recorder>) {
    prober.skip_codex = skip;
    let rec = Arc::new(Recorder::default());
    let updates = AgentUpdates::new(Box::new(prober), rec.clone(), Some("/Users/me".into()));
    (updates, rec)
}

pub fn key(p: &str, w: &str) -> SessionKey {
    SessionKey {
        project: p.into(),
        worktree: w.into(),
    }
}

/// Checked, with Codex's update ready to run.
pub fn checked() -> (AgentUpdates, Arc<Recorder>) {
    let (updates, rec) = updates_with(prober(), Arc::default());
    updates.check(true);
    (updates, rec)
}

/// A call [`FakePane`] received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    CloseExisting,
    Open(String),
    Shell,
    TypeLine(u64, String),
    Kill(u64),
    History(u32),
}

/// A scripted [`UpdatePane`] that records every call in order. `open` and `type_line`
/// answer from their queues front first, then `Ok(1)` / `Ok(())` once empty.
pub struct FakePane {
    pub calls: Mutex<Vec<Call>>,
    pub close_existing: Mutex<Result<(), String>>,
    pub open: Mutex<Vec<Result<u64, String>>>,
    pub shell: Mutex<Result<Option<String>, String>>,
    pub type_line: Mutex<Vec<Result<(), String>>>,
    pub kill: Mutex<Result<(), String>>,
    pub history: Mutex<Box<dyn FnMut() -> Option<String> + Send>>,
}

impl Default for FakePane {
    fn default() -> Self {
        FakePane {
            calls: Mutex::default(),
            close_existing: Mutex::new(Ok(())),
            open: Mutex::default(),
            shell: Mutex::new(Ok(None)),
            type_line: Mutex::default(),
            kill: Mutex::new(Ok(())),
            history: Mutex::new(Box::new(|| None)),
        }
    }
}

impl FakePane {
    /// A pane whose shell process is named `shell` (`None`: it cannot be told).
    pub fn with_shell(shell: Option<&str>) -> FakePane {
        let pane = FakePane::default();
        *lock(&pane.shell) = Ok(shell.map(str::to_string));
        pane
    }

    pub fn calls(&self) -> Vec<Call> {
        lock(&self.calls).clone()
    }

    /// The lines typed, as (gen, line).
    pub fn typed(&self) -> Vec<(u64, String)> {
        self.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::TypeLine(gen, line) => Some((gen, line)),
                _ => None,
            })
            .collect()
    }

    fn record(&self, call: Call) {
        lock(&self.calls).push(call);
    }
}

/// The front of `queue`, or `default` when it is empty.
fn next<T>(queue: &Mutex<Vec<T>>, default: T) -> T {
    let mut queue = lock(queue);
    if queue.is_empty() {
        default
    } else {
        queue.remove(0)
    }
}

impl UpdatePane for FakePane {
    fn close_existing(&self) -> Result<(), String> {
        self.record(Call::CloseExisting);
        lock(&self.close_existing).clone()
    }
    fn open(&self, cwd: &str) -> Result<u64, String> {
        self.record(Call::Open(cwd.to_string()));
        next(&self.open, Ok(1))
    }
    fn shell(&self) -> Result<Option<String>, String> {
        self.record(Call::Shell);
        lock(&self.shell).clone()
    }
    fn type_line(&self, gen: u64, line: &str) -> Result<(), String> {
        self.record(Call::TypeLine(gen, line.to_string()));
        next(&self.type_line, Ok(()))
    }
    fn kill(&self, gen: u64) -> Result<(), String> {
        self.record(Call::Kill(gen));
        lock(&self.kill).clone()
    }
    fn history(&self, lines: u32) -> Option<String> {
        self.record(Call::History(lines));
        (lock(&self.history))()
    }
}
