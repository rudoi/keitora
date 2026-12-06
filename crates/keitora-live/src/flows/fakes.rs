//! Test doubles for the flows: a Codex launcher that plays the core's in-process fake
//! app-server (nothing is ever spawned), worktree panes that record what is typed, and a
//! pane reader with a fixed answer.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use keitora_core::locks::lock;
use keitora_core::session::SessionKey;
use keitora_core::transfer::app_server::{AppServer, SpawnError};
use keitora_core::transfer::codex_env::CodexEnv;
use keitora_core::transfer::fake_app_server::{FakeServer, Script};
use keitora_core::transfer::{
    CodexLauncher, HandoffSummary, PaneControl, PaneError, ResumeRecord, TransferHome, VettedExe,
};

use super::drive::PaneReader;

/// A gate a held call (an import, a read, a launch step) waits at until it is opened (then
/// it stays open).
#[derive(Default)]
pub(crate) struct Gate {
    open: Mutex<bool>,
    opened: Condvar,
}

impl Gate {
    pub(crate) fn open(&self) {
        *lock(&self.open) = true;
        self.opened.notify_all();
    }

    /// Wait until open, for at most 30 s (a test that never opens it fails on its outcome).
    pub(crate) fn wait(&self) {
        let until = Instant::now() + Duration::from_secs(30);
        let mut open = lock(&self.open);
        while !*open && Instant::now() < until {
            open = self
                .opened
                .wait_timeout(open, Duration::from_millis(50))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }
}

/// Plays one scripted Codex app-server per import, in process; records each call and
/// every exe it was handed (each one a vetted token).
pub(crate) struct FakeLauncher {
    pub thread_id: String,
    /// An import waits at its `externalAgentConfig/import` until this opens.
    pub hold: Option<Arc<Gate>>,
    pub summary: Mutex<Result<HandoffSummary, String>>,
    pub calls: Mutex<Vec<String>>,
    /// What each call was handed, in order.
    pub handed: Mutex<Vec<Handed>>,
}

/// What one launcher call was handed: the exe, the child's environment, the scratch
/// folder, how the registry is written and the Codex home it resolved. Recorded on every
/// platform, read only by the Windows live-flow tests.
#[derive(Clone, Debug)]
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) struct Handed {
    pub call: String,
    pub exe: std::path::PathBuf,
    pub env: keitora_core::transfer::ChildEnv,
    pub scratch: std::path::PathBuf,
    pub registry_write: keitora_core::transfer::RegistryWrite,
    pub codex_home: std::path::PathBuf,
}

impl FakeLauncher {
    pub(crate) fn new(thread_id: &str) -> FakeLauncher {
        FakeLauncher {
            thread_id: thread_id.into(),
            hold: None,
            summary: Mutex::new(Ok(HandoffSummary {
                goal: "carry on with the parser".into(),
                key_decisions: vec!["keep the grammar small".into()],
                next_steps: vec!["wire it in".into()],
                open_files: vec!["src/parser.rs".into()],
                notes: String::new(),
            })),
            calls: Mutex::default(),
            handed: Mutex::default(),
        }
    }

    pub(crate) fn held(thread_id: &str, gate: Arc<Gate>) -> FakeLauncher {
        FakeLauncher {
            hold: Some(gate),
            ..FakeLauncher::new(thread_id)
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }

    /// What every call so far was handed (the Windows live-flow tests read it).
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn handed(&self) -> Vec<Handed> {
        lock(&self.handed).clone()
    }

    fn record(&self, call: &str, exe: &VettedExe) {
        assert!(exe.is_held(), "every exe is a vetted, held fake");
        lock(&self.calls).push(call.to_string());
    }

    fn hand(&self, call: &str, exe: &VettedExe, env: &CodexEnv, home: &TransferHome) {
        self.record(call, exe);
        lock(&self.handed).push(Handed {
            call: call.to_string(),
            exe: exe.path().to_path_buf(),
            env: home.child_env.clone(),
            scratch: home.scratch.clone(),
            registry_write: home.registry_write(),
            codex_home: env.codex_home.clone(),
        });
    }
}

impl CodexLauncher for FakeLauncher {
    fn version(&self, exe: &VettedExe, env: &CodexEnv, home: &TransferHome) -> Option<String> {
        self.hand("version", exe, env, home);
        Some("0.166.0".into())
    }

    fn spawn_app_server(
        &self,
        exe: &VettedExe,
        env: &CodexEnv,
        home: &TransferHome,
        _: &str,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<AppServer<Box<dyn std::io::Write + Send>>, SpawnError> {
        self.hand("spawn", exe, env, home);
        let mut script = Script::default_success("imp-1", &self.thread_id);
        if let Some(gate) = &self.hold {
            let gate = Arc::clone(gate);
            script.on_import = Some(Box::new(move || gate.wait()));
        }
        let fake = FakeServer::scripted(script);
        let teardown = Some(fake.handle.teardown());
        Ok(AppServer::from_streams(
            fake.reader,
            fake.stderr,
            Box::new(fake.writer) as Box<dyn std::io::Write + Send>,
            cancel,
            deadline,
            teardown,
        ))
    }

    fn run_summary(
        &self,
        exe: &VettedExe,
        env: &CodexEnv,
        home: &TransferHome,
        _: &str,
        _: Option<&str>,
    ) -> Result<HandoffSummary, String> {
        self.hand("summary", exe, env, home);
        lock(&self.summary).clone()
    }
}

/// Worktree panes that record every call: `live` is the running session's generation,
/// `write` what a write answers.
pub(crate) struct FakePaneControl {
    pub calls: Mutex<Vec<String>>,
    pub live: Mutex<Option<u64>>,
    pub terminated: Mutex<bool>,
    pub write: Mutex<Result<(), PaneError>>,
}

impl Default for FakePaneControl {
    fn default() -> Self {
        FakePaneControl {
            calls: Mutex::default(),
            live: Mutex::default(),
            terminated: Mutex::new(false),
            write: Mutex::new(Ok(())),
        }
    }
}

impl FakePaneControl {
    fn record(&self, c: String) {
        lock(&self.calls).push(c);
    }

    /// The scripted write result, recording `c` when it succeeds.
    fn typed_as(&self, c: String) -> Result<(), PaneError> {
        let r = lock(&self.write).clone();
        if r.is_ok() {
            self.record(c);
        }
        r
    }
}

impl PaneControl for FakePaneControl {
    fn is_terminated(&self, _: &SessionKey) -> bool {
        *lock(&self.terminated)
    }
    fn live_gen(&self, _: &SessionKey) -> Result<Option<u64>, PaneError> {
        self.record("live_gen".into());
        Ok(*lock(&self.live))
    }
    fn kill(&self, _: &SessionKey, gen: u64) -> Result<(), PaneError> {
        self.record(format!("kill {gen}"));
        *lock(&self.live) = None;
        Ok(())
    }
    fn is_live(&self, _: &SessionKey) -> bool {
        lock(&self.live).is_some()
    }
    fn write_line(&self, _: &SessionKey, text: &str, _: u32) -> Result<(), PaneError> {
        self.typed_as(format!("write {text}"))
    }
    fn set_resume_record(&self, _: &SessionKey, rec: ResumeRecord) -> Result<(), PaneError> {
        self.record(format!("resume {rec:?}"));
        Ok(())
    }
    fn paste_line(&self, _: &SessionKey, text: &str, _: u32) -> Result<(), PaneError> {
        self.typed_as(format!("paste {text}"))
    }
}

/// A pane reader that answers `text` (or fails with it) and records what it read.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) struct FakeReader {
    pub answer: Result<String, String>,
    pub reads: Mutex<Vec<(String, String, u32)>>,
    /// A read waits here (once recorded) until it opens.
    pub hold: Option<Arc<Gate>>,
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
impl FakeReader {
    pub(crate) fn answering(answer: Result<String, String>) -> FakeReader {
        FakeReader {
            answer,
            reads: Mutex::default(),
            hold: None,
        }
    }

    /// A reader whose reads wait at `gate` before they answer.
    pub(crate) fn held(answer: Result<String, String>, gate: Arc<Gate>) -> FakeReader {
        FakeReader {
            hold: Some(gate),
            ..FakeReader::answering(answer)
        }
    }
}

impl PaneReader for FakeReader {
    fn read(&self, key: &str, worktree: &str, lines: u32) -> Result<String, String> {
        lock(&self.reads).push((key.into(), worktree.into(), lines));
        if let Some(gate) = &self.hold {
            gate.wait();
        }
        self.answer.clone()
    }
}

/// A pane reader with a bug: every read panics.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(crate) struct PanickingReader;

impl PaneReader for PanickingReader {
    fn read(&self, _: &str, _: &str, _: u32) -> Result<String, String> {
        panic!("a pane reader bug");
    }
}
