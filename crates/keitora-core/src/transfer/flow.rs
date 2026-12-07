//! The whole transfer and switch, sync, composed from [`super::steps`] for a host
//! that runs it on a thread of its own (the app). The host's [`Vet`] runs
//! before any state changes: before a pane is touched, a process runs or the
//! registry is written.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::json;

use keitora_tasks::{CliKind, FieldIntent, ProjectConfig, ProviderIds, UserConfig};

use super::codex_env::CodexEnvProbe;
use super::registry::{OwnedTransferGuard, TrailStage, TransferRegistry};
use super::seams::{CodexLauncher, PaneControl, TransferHome, VettedExe};
use super::steps::{self, SinkProgress, WRITER_RELEASE_POLL, WRITER_RELEASE_TIMEOUT};
use super::switch::{check_switch, switch_plan};
use super::transcript::{selection_trail, session_id_from_jsonl};
use super::{
    commit_then_persist, env_trail, intent_label, outcome_for, outcome_trail, persist_plan,
    resume_record_for, source_cli, CommitCancel, Committed, HandoffSummary, ProgressPhase,
    ResumeRecord, TransferOutcome,
};
use crate::session::SessionKey;
use crate::EmitSink;

/// What a flow runs against, all of it the host's.
pub struct Flow<'a> {
    pub home: &'a TransferHome,
    pub panes: &'a dyn PaneControl,
    pub launcher: &'a dyn CodexLauncher,
    pub registry: &'a TransferRegistry,
    pub sink: Arc<dyn EmitSink>,
    pub vet: &'a dyn Vet,
    pub probe: &'a CodexEnvProbe<'a>,
    /// The host's version, sent in the app-server handshake.
    pub client_version: &'static str,
    /// Whether the host is still there, asked right before anything is persisted: a host
    /// gone mid-flow (its app closed) ends the flow `Cancelled` with nothing persisted.
    pub alive: &'a dyn Fn() -> bool,
}

/// The host's guard over what a flow may touch. Its `Err` is a refusal.
pub trait Vet {
    /// The Codex executable a flow is about to run.
    fn exe(&self, exe: &str) -> Result<VettedExe, String>;
    /// The worktree cwd and, when there is one, the transcript a flow reads.
    fn paths(&self, cwd: &Path, jsonl: Option<&Path>) -> Result<(), String>;
}

/// One request. `project` is the resolved project name.
pub struct Req<'a> {
    pub project: &'a str,
    pub worktree: &'a str,
    pub user: &'a UserConfig,
    pub config: &'a ProjectConfig,
    /// Claude -> Codex: the transcript the user confirmed, if any.
    pub jsonl: Option<String>,
    pub target: CliKind,
}

/// Why a flow ended without an outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowError {
    /// The guard refused; nothing ran and nothing changed.
    Refused(String),
    /// Everything else.
    Failed(String),
}

impl Req<'_> {
    fn key(&self) -> SessionKey {
        SessionKey {
            project: self.project.to_string(),
            worktree: self.worktree.to_string(),
        }
    }
}

impl Flow<'_> {
    fn trail(&self, r: &Req, stage: TrailStage, detail: serde_json::Value) {
        self.registry
            .trail_on(log::Level::Info, r.project, r.worktree, stage, detail);
    }

    fn trail_warn(&self, r: &Req, stage: TrailStage, detail: serde_json::Value) {
        self.registry
            .trail_on(log::Level::Warn, r.project, r.worktree, stage, detail);
    }

    /// Best effort: the resume row only matters to a later default launch.
    fn record_resume(&self, r: &Req, record: ResumeRecord) {
        if let Err(e) = self.panes.set_resume_record(&r.key(), record) {
            self.trail_warn(
                r,
                TrailStage::Persist,
                json!({ "resume_record_error": e.to_string() }),
            );
        }
    }
}

/// Claude -> Codex: the live import. Nothing is persisted until the outcome is
/// known; a failed import still switches the worktree to a fresh Codex, except
/// when Codex can't be found (the worktree stays on Claude); a cancel changes
/// nothing.
pub fn claude_to_codex(
    f: &Flow,
    g: &OwnedTransferGuard,
    r: &Req,
) -> Result<TransferOutcome, FlowError> {
    let cwd = r.config.worktree_path(r.worktree);
    f.vet.paths(&cwd, None).map_err(FlowError::Refused)?;
    let confirmed = match &r.jsonl {
        Some(jsonl) => {
            let confirmed =
                steps::confirm_transcript(f.home, &cwd, jsonl).map_err(FlowError::Failed)?;
            f.vet
                .paths(&cwd, Some(&confirmed))
                .map_err(FlowError::Refused)?;
            Some(confirmed)
        }
        None => None,
    };
    // Only goes to the trail: it can be stale and never chooses the file.
    let persisted = r
        .config
        .worktree_entry(r.worktree)
        .and_then(|e| e.claude_session_id);
    let progress = SinkProgress::new(f.sink.clone(), r.project, r.worktree, g.elapsed_ms());
    let cancel = g.cancel_flag();

    let (result, claude_session_id) = match steps::resolve_env(f.probe) {
        // Without a resolved environment no Codex can start, fresh or not.
        Err(message) => (steps::not_found(message), None),
        Ok(env) => {
            let exe = f.vet.exe(&env.exe).map_err(FlowError::Refused)?;
            let env = steps::probe_version(f.launcher, &exe, env, f.home);
            f.trail(r, TrailStage::Env, env_trail(&env));
            match steps::pick_transcript(f.home, &cwd, confirmed) {
                Err(result) => (result, None),
                Ok(jsonl) => {
                    f.vet
                        .paths(&cwd, Some(&jsonl))
                        .map_err(FlowError::Refused)?;
                    f.trail(
                        r,
                        TrailStage::Import,
                        selection_trail(&jsonl, persisted.as_deref()),
                    );
                    let emit = |phase: ProgressPhase, message: Option<String>| {
                        progress.emit(phase, message)
                    };
                    let trail = |stage: TrailStage, detail: serde_json::Value| {
                        f.registry
                            .trail_on(log::Level::Info, r.project, r.worktree, stage, detail)
                    };
                    let cwd_s = cwd.to_string_lossy().into_owned();
                    let result = steps::run_import(
                        f.launcher,
                        &exe,
                        f.home,
                        &env,
                        &cwd_s,
                        &jsonl,
                        f.client_version,
                        cancel,
                        &emit,
                        &trail,
                    );
                    (result, session_id_from_jsonl(&jsonl))
                }
            }
        }
    };
    f.trail(r, TrailStage::Classify, outcome_trail(&result));

    // A cancel observed after the import returned still changes nothing.
    if g.cancel_flag().load(Ordering::Acquire) {
        return Ok(TransferOutcome::Cancelled);
    }
    // Codex missing: nothing is persisted and the live Claude session is untouched.
    let Some(plan) = persist_plan(&result, claude_session_id).map_err(FlowError::Failed)? else {
        return Ok(TransferOutcome::Cancelled);
    };

    if !(f.alive)() {
        return Ok(TransferOutcome::Cancelled);
    }
    let committed = commit_then_persist(
        f.registry,
        r.project,
        r.worktree,
        CommitCancel::Honour,
        || {
            progress.emit(ProgressPhase::Persisting, None);
            f.trail(
                r,
                TrailStage::Persist,
                json!({
                    "cli": "codex",
                    "codex_thread_id": intent_label(&plan.codex_thread_id),
                    "claude_session_id": intent_label(&plan.claude_session_id),
                }),
            );
            f.home.persist(
                r.config,
                r.worktree,
                plan.cli,
                ProviderIds {
                    claude: plan.claude_session_id.clone(),
                    codex: plan.codex_thread_id.clone(),
                    antigravity: FieldIntent::Keep,
                },
            )?;
            if let Some(record) = resume_record_for(&plan) {
                f.record_resume(r, record);
            }
            Ok(())
        },
    );
    match committed {
        Committed::Cancelled => Ok(TransferOutcome::Cancelled),
        Committed::Done(Err(e)) => {
            f.trail_warn(r, TrailStage::Persist, json!({ "error": e }));
            Err(FlowError::Failed(e))
        }
        Committed::Done(Ok(())) => Ok(outcome_for(result)),
    }
}

/// Codex -> Claude: release the live Codex session (it holds the thread's writer),
/// summarize, write the handoff file and flip the worktree to Claude. The summary
/// is best effort: once the session is released the move completes.
pub fn codex_to_claude(
    f: &Flow,
    _g: &OwnedTransferGuard,
    r: &Req,
) -> Result<TransferOutcome, FlowError> {
    let cwd = r.config.worktree_path(r.worktree);
    f.vet.paths(&cwd, None).map_err(FlowError::Refused)?;
    // A resolve error only becomes an unavailable summary after the release.
    let resolved = match steps::resolve_env(f.probe) {
        Ok(env) => {
            let exe = f.vet.exe(&env.exe).map_err(FlowError::Refused)?;
            Ok((env, exe))
        }
        Err(message) => Err(message),
    };
    // The persisted thread, else `--last` (a native Codex worktree has none).
    let thread_id = r
        .config
        .worktree_entry(r.worktree)
        .and_then(|e| e.codex_thread_id);

    steps::release_session(
        f.panes,
        &r.key(),
        WRITER_RELEASE_TIMEOUT,
        WRITER_RELEASE_POLL,
    )
    .map_err(FlowError::Failed)?;
    let cwd_s = cwd.to_string_lossy().into_owned();
    let summary = match resolved {
        Ok((env, exe)) => {
            steps::summarize(f.launcher, &exe, f.home, &env, &cwd_s, thread_id.as_deref())
        }
        Err(message) => {
            log::warn!("codex→claude handoff summary unavailable: {message}");
            HandoffSummary::unavailable(&message)
        }
    };

    if !(f.alive)() {
        return Ok(TransferOutcome::Cancelled);
    }
    // Both ids are kept: the Claude session captured on the outbound leg resumes.
    let committed = commit_then_persist(
        f.registry,
        r.project,
        r.worktree,
        CommitCancel::Ignore,
        || {
            steps::write_handoff(f.home, r.project, r.worktree, &summary)?;
            f.home
                .persist(r.config, r.worktree, CliKind::Claude, ProviderIds::keep())
        },
    );
    match committed {
        Committed::Done(result) => result
            .map(|()| TransferOutcome::Done)
            .map_err(FlowError::Failed),
        // Unreachable with `Ignore`; nothing was persisted.
        Committed::Cancelled => Ok(TransferOutcome::Cancelled),
    }
}

/// Switch the worktree to `r.target`, started fresh: stop the live pane, persist
/// the target with its stored id cleared. No conversation is carried over.
pub fn switch(
    f: &Flow,
    _g: &OwnedTransferGuard,
    r: &Req,
    target_available: bool,
) -> Result<TransferOutcome, FlowError> {
    let cwd = r.config.worktree_path(r.worktree);
    f.vet.paths(&cwd, None).map_err(FlowError::Refused)?;
    let current = source_cli(r.user, r.config, r.worktree);
    check_switch(current, r.target, target_available).map_err(FlowError::Failed)?;
    steps::release_session(
        f.panes,
        &r.key(),
        WRITER_RELEASE_TIMEOUT,
        WRITER_RELEASE_POLL,
    )
    .map_err(FlowError::Failed)?;

    if !(f.alive)() {
        return Ok(TransferOutcome::Cancelled);
    }
    let plan = switch_plan(r.target);
    let committed = commit_then_persist(
        f.registry,
        r.project,
        r.worktree,
        CommitCancel::Ignore,
        || {
            f.home.persist(r.config, r.worktree, plan.cli, plan.ids)?;
            f.record_resume(r, plan.resume.clone());
            Ok(())
        },
    );
    match committed {
        Committed::Done(Ok(())) => Ok(TransferOutcome::Switched {
            from: current,
            to: r.target,
        }),
        Committed::Done(Err(e)) => Err(FlowError::Failed(e)),
        // Unreachable with `Ignore`.
        Committed::Cancelled => Err(FlowError::Failed("switch was cancelled".to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::app_server::{AppServer, SpawnError};
    use crate::transfer::codex_env::CodexEnv;
    use crate::transfer::fake_app_server::{FakeServer, Reply, Script};
    use crate::transfer::handoff::handoff_summary_path;
    use crate::transfer::persist::persist_worktree_cli_at;
    use crate::transfer::seams::{ChildEnv, PaneError};
    use crate::transfer::tests::{registry_in, two_projects};
    use crate::transfer::transcript::encoded_cwd_dir_name;
    use crate::transfer::{resolve_project, TransferFailure};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;
    use std::time::Instant;

    // --- fakes -------------------------------------------------------------

    /// Plays one scripted app-server per spawn, in process; records each call.
    struct Launcher {
        scripts: Mutex<Vec<Script>>,
        summary: Result<HandoffSummary, String>,
        calls: Mutex<Vec<&'static str>>,
    }

    impl Launcher {
        fn new(scripts: Vec<Script>) -> Self {
            Launcher {
                scripts: Mutex::new(scripts),
                summary: Ok(summary("carry on")),
                calls: Mutex::default(),
            }
        }
        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CodexLauncher for Launcher {
        fn version(&self, _: &VettedExe, _: &CodexEnv, _: &TransferHome) -> Option<String> {
            self.calls.lock().unwrap().push("version");
            Some("0.166.0".into())
        }
        fn spawn_app_server(
            &self,
            _: &VettedExe,
            _: &CodexEnv,
            _: &TransferHome,
            _: &str,
            cancel: Arc<AtomicBool>,
            deadline: Instant,
        ) -> Result<AppServer<Box<dyn std::io::Write + Send>>, SpawnError> {
            self.calls.lock().unwrap().push("spawn");
            let script = self.scripts.lock().unwrap().remove(0);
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
            _: &VettedExe,
            _: &CodexEnv,
            _: &TransferHome,
            _: &str,
            _: Option<&str>,
        ) -> Result<HandoffSummary, String> {
            self.calls.lock().unwrap().push("summary");
            self.summary.clone()
        }
    }

    /// Records every pane call; `live` is the running session's generation.
    #[derive(Default)]
    struct Panes {
        calls: Mutex<Vec<String>>,
        live: Mutex<Option<u64>>,
    }

    impl Panes {
        fn live(gen: u64) -> Self {
            let p = Panes::default();
            *p.live.lock().unwrap() = Some(gen);
            p
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn record(&self, c: String) {
            self.calls.lock().unwrap().push(c);
        }
    }

    impl PaneControl for Panes {
        fn is_terminated(&self, _: &SessionKey) -> bool {
            self.record("is_terminated".into());
            false
        }
        fn live_gen(&self, _: &SessionKey) -> Result<Option<u64>, PaneError> {
            self.record("live_gen".into());
            Ok(*self.live.lock().unwrap())
        }
        fn kill(&self, _: &SessionKey, gen: u64) -> Result<(), PaneError> {
            self.record(format!("kill {gen}"));
            *self.live.lock().unwrap() = None;
            Ok(())
        }
        fn is_live(&self, _: &SessionKey) -> bool {
            self.record("is_live".into());
            self.live.lock().unwrap().is_some()
        }
        fn write_line(&self, _: &SessionKey, text: &str, _: u32) -> Result<(), PaneError> {
            self.record(format!("write_line {text}"));
            Ok(())
        }
        fn set_resume_record(&self, _: &SessionKey, rec: ResumeRecord) -> Result<(), PaneError> {
            self.record(format!("resume {rec:?}"));
            Ok(())
        }
    }

    /// Allows everything, or refuses paths or the exe; records what it vetted.
    #[derive(Default)]
    struct TestVet {
        refuse_paths: bool,
        refuse_exe: bool,
        calls: Mutex<Vec<String>>,
    }

    impl Vet for TestVet {
        fn exe(&self, exe: &str) -> Result<VettedExe, String> {
            self.calls.lock().unwrap().push(format!("exe {exe}"));
            if self.refuse_exe {
                return Err(format!("{exe} isn't the sandbox fake"));
            }
            Ok(VettedExe::host_trusted(PathBuf::from(exe)))
        }
        fn paths(&self, cwd: &Path, jsonl: Option<&Path>) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("paths {}", jsonl.is_some()));
            if self.refuse_paths {
                return Err(format!("{} lies outside the sandbox", cwd.display()));
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Events(Mutex<Vec<(String, serde_json::Value)>>);
    impl EmitSink for Events {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap().push((event.to_string(), payload));
        }
    }

    // --- world -------------------------------------------------------------

    /// A temp registry with two projects, a temp user home and scratch dir.
    struct World {
        _env: keitora_tasks::test_env::EnvOverride,
        tmp: tempfile::TempDir,
        home: TransferHome,
        registry: TransferRegistry,
        events: Arc<Events>,
    }

    impl World {
        fn new() -> World {
            let env = keitora_tasks::test_env::EnvOverride::isolated();
            let tmp = tempfile::tempdir().unwrap();
            let reg = registry_in(tmp.path());
            two_projects(tmp.path()).save_to(&reg).unwrap();
            let user = tmp.path().join("user");
            let home = TransferHome::new(
                reg,
                user.join(".claude").join("projects"),
                Some(user),
                tmp.path().join("scratch"),
                ChildEnv::Inherit,
            );
            World {
                _env: env,
                tmp,
                home,
                registry: TransferRegistry::new(),
                events: Arc::default(),
            }
        }

        fn user(&self) -> UserConfig {
            UserConfig::load_from(&self.home.registry).unwrap()
        }

        fn config(&self) -> ProjectConfig {
            let roots = keitora_tasks::PathRoots::for_test(&self.tmp.path().join("roots"));
            resolve_project(&self.user(), "proj-a", &roots).unwrap()
        }

        fn worktree(&self) -> String {
            self.config().main_worktree()
        }

        fn registry_bytes(&self) -> Vec<u8> {
            std::fs::read(&self.home.registry).unwrap()
        }

        /// A Claude transcript `<id>.jsonl` for the main worktree.
        fn transcript(&self, id: &str) -> PathBuf {
            let cwd = self.config().worktree_path(&self.worktree());
            let dir = self
                .home
                .claude_projects
                .join(encoded_cwd_dir_name(&cwd).unwrap());
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join(format!("{id}.jsonl"));
            std::fs::write(&file, "{}\n").unwrap();
            file
        }

        fn probe(&self) -> CodexEnvProbe<'static> {
            let user = self.tmp.path().join("user");
            CodexEnvProbe {
                configured: Some("codex-fake".into()),
                discover: &|| None,
                base_path: None,
                env_codex_home: Some(user.join(".codex").to_string_lossy().into_owned()),
                home_dir: Some(user),
                path_sep: ';',
            }
        }

        /// A probe that can't resolve a Codex home: Codex is not found.
        fn homeless_probe() -> CodexEnvProbe<'static> {
            CodexEnvProbe {
                configured: Some("codex-fake".into()),
                discover: &|| None,
                base_path: None,
                env_codex_home: None,
                home_dir: None,
                path_sep: ';',
            }
        }

        fn flow<'a>(
            &'a self,
            panes: &'a Panes,
            launcher: &'a Launcher,
            vet: &'a TestVet,
            probe: &'a CodexEnvProbe<'a>,
        ) -> Flow<'a> {
            Flow {
                home: &self.home,
                panes,
                launcher,
                registry: &self.registry,
                sink: self.events.clone(),
                vet,
                probe,
                client_version: "0.0.0-test",
                alive: &|| true,
            }
        }

        fn entry(&self) -> keitora_tasks::WorktreeEntry {
            self.config().worktree_entry(&self.worktree()).unwrap()
        }
    }

    fn summary(goal: &str) -> HandoffSummary {
        HandoffSummary {
            goal: goal.into(),
            key_decisions: vec![],
            next_steps: vec![],
            open_files: vec![],
            notes: String::new(),
        }
    }

    fn req<'a>(
        w: &'a str,
        user: &'a UserConfig,
        config: &'a ProjectConfig,
        target: CliKind,
    ) -> Req<'a> {
        Req {
            project: "proj-a",
            worktree: w,
            user,
            config,
            jsonl: None,
            target,
        }
    }

    /// Put the main worktree on `cli` with these ids.
    fn seed(w: &World, cli: CliKind, ids: ProviderIds) {
        persist_worktree_cli_at(&w.home.registry, &w.config(), &w.worktree(), cli, ids).unwrap();
    }

    // --- the guard ---------------------------------------------------------

    #[test]
    fn flow_vets_before_it_releases_the_session() {
        let w = World::new();
        seed(&w, CliKind::Codex, ProviderIds::keep());
        w.transcript("sess-1");
        let before = w.registry_bytes();
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();

        for refuse in [
            TestVet {
                refuse_paths: true,
                ..TestVet::default()
            },
            TestVet {
                refuse_exe: true,
                ..TestVet::default()
            },
        ] {
            for target in [CliKind::Codex, CliKind::Claude, CliKind::Antigravity] {
                let panes = Panes::live(3);
                let launcher = Launcher::new(vec![Script::default_success("i", "t")]);
                let f = w.flow(&panes, &launcher, &refuse, &probe);
                let g = w.registry.begin_owned("proj-a", &wt).unwrap();
                let r = req(&wt, &user, &config, target);
                let got = match target {
                    CliKind::Codex => claude_to_codex(&f, &g, &r),
                    CliKind::Claude => codex_to_claude(&f, &g, &r),
                    CliKind::Antigravity => switch(&f, &g, &r, true),
                };
                // The switch runs no Codex, so only a path refusal stops it.
                if target == CliKind::Antigravity && !refuse.refuse_paths {
                    assert!(got.is_ok(), "{got:?}");
                    continue;
                }
                assert!(
                    matches!(got, Err(FlowError::Refused(_))),
                    "{target:?}: {got:?}"
                );
                assert!(panes.calls().is_empty(), "{target:?}: {:?}", panes.calls());
                assert!(launcher.calls().is_empty(), "{target:?}");
                assert_eq!(w.registry_bytes(), before, "{target:?}: registry written");
                assert!(w.events.0.lock().unwrap().is_empty());
                // Nothing committed: dropping the guard releases the marker.
                drop(g);
                assert!(!w.registry.is_transferring("proj-a", &wt));
            }
        }
    }

    // --- Claude -> Codex ---------------------------------------------------

    #[test]
    fn a_host_gone_before_the_commit_persists_nothing() {
        let w = World::new();
        w.transcript("sess-1");
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::live(3);
        let vet = TestVet::default();
        let before = w.registry_bytes();
        for target in [CliKind::Codex, CliKind::Claude] {
            let launcher = Launcher::new(vec![Script::default_success("imp-1", "thread-1")]);
            let f = Flow {
                alive: &|| false,
                ..w.flow(&panes, &launcher, &vet, &probe)
            };
            let g = w.registry.begin_owned("proj-a", &wt).unwrap();
            let r = req(&wt, &user, &config, target);
            let got = match target {
                CliKind::Codex => claude_to_codex(&f, &g, &r),
                _ => codex_to_claude(&f, &g, &r),
            };
            assert_eq!(got, Ok(TransferOutcome::Cancelled));
            let got = switch(
                &f,
                &g,
                &req(&wt, &user, &config, CliKind::Antigravity),
                true,
            );
            assert_eq!(got, Ok(TransferOutcome::Cancelled));
        }
        assert_eq!(w.registry_bytes(), before, "nothing persisted");
    }

    #[test]
    fn claude_to_codex_persists_codex_and_the_thread() {
        let w = World::new();
        w.transcript("sess-1");
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::default();
        let launcher = Launcher::new(vec![Script::default_success("imp-1", "thread-1")]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        let got = claude_to_codex(&f, &g, &req(&wt, &user, &config, CliKind::Codex));
        assert_eq!(
            got,
            Ok(TransferOutcome::Imported {
                thread_id: "thread-1".into()
            })
        );
        let e = w.entry();
        assert_eq!(e.cli, Some(CliKind::Codex));
        assert_eq!(e.codex_thread_id.as_deref(), Some("thread-1"));
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));
        assert_eq!(
            panes.calls(),
            vec![r#"resume Codex { thread_id: "thread-1" }"#.to_string()]
        );
        assert_eq!(launcher.calls(), vec!["version", "spawn"]);
        assert_eq!(
            *vet.calls.lock().unwrap(),
            vec!["paths false", "exe codex-fake", "paths true"]
        );
        let phases: Vec<String> = w
            .events
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(_, p)| p["phase"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(phases.first().map(String::as_str), Some("preflight"));
        assert_eq!(phases.last().map(String::as_str), Some("persisting"));
        // Committed: the marker outlives the guard until settled.
        drop(g);
        assert!(w.registry.is_transferring("proj-a", &wt));
    }

    #[test]
    fn a_confirmed_transcript_is_vetted_and_imported() {
        let w = World::new();
        w.transcript("older");
        let picked = w.transcript("sess-2");
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::default();
        let launcher = Launcher::new(vec![Script::default_success("imp-1", "thread-2")]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();
        let mut r = req(&wt, &user, &config, CliKind::Codex);
        r.jsonl = Some(picked.to_string_lossy().into_owned());

        assert!(claude_to_codex(&f, &g, &r).is_ok());
        assert_eq!(w.entry().claude_session_id.as_deref(), Some("sess-2"));
        assert_eq!(
            *vet.calls.lock().unwrap(),
            vec!["paths false", "paths true", "exe codex-fake", "paths true"]
        );
    }

    #[test]
    fn a_cancel_before_the_commit_changes_nothing() {
        let w = World::new();
        w.transcript("sess-1");
        let before = w.registry_bytes();
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let mut script = Script::default_success("imp-1", "thread-1");
        let (registry, cancel_wt) = (w.registry.clone(), wt.clone());
        script.on_import = Some(Box::new(move || {
            registry.request_cancel("proj-a", &cancel_wt);
        }));
        let panes = Panes::default();
        let launcher = Launcher::new(vec![script]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        let got = claude_to_codex(&f, &g, &req(&wt, &user, &config, CliKind::Codex));
        assert_eq!(got, Ok(TransferOutcome::Cancelled));
        assert_eq!(w.registry_bytes(), before);
        assert!(panes.calls().is_empty());
        drop(g);
        assert!(!w.registry.is_transferring("proj-a", &wt));
    }

    #[test]
    fn a_failed_import_still_switches_to_a_fresh_codex() {
        let w = World::new();
        w.transcript("sess-1");
        seed(
            &w,
            CliKind::Claude,
            ProviderIds {
                codex: FieldIntent::Set("stale".into()),
                ..ProviderIds::keep()
            },
        );
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let mut script = Script::default_success("imp-1", "thread-1");
        script.import = Reply::Error(-32601, "Method not found");
        script.after_import_response.clear();
        let panes = Panes::default();
        let launcher = Launcher::new(vec![script]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        let got = claude_to_codex(&f, &g, &req(&wt, &user, &config, CliKind::Codex)).unwrap();
        match got {
            TransferOutcome::Fresh {
                reason,
                reason_text,
            } => {
                assert!(
                    matches!(reason, TransferFailure::CodexTooOld { .. }),
                    "{reason:?}"
                );
                assert_eq!(reason_text, reason.user_copy());
            }
            other => panic!("expected Fresh, got {other:?}"),
        }
        let e = w.entry();
        assert_eq!(e.cli, Some(CliKind::Codex));
        assert_eq!(e.codex_thread_id, None);
        assert_eq!(panes.calls(), vec!["resume Cleared".to_string()]);
    }

    #[test]
    fn a_codex_home_outside_the_home_fails_the_import() {
        let mut w = World::new();
        w.home = TransferHome::new(
            w.home.registry.clone(),
            w.home.claude_projects.clone(),
            w.home.user_home.clone(),
            w.home.scratch.clone(),
            ChildEnv::Inherit,
        )
        .contained_by(Arc::new(|_: &Path| false));
        w.transcript("sess-1");
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::default();
        let launcher = Launcher::new(vec![Script::default_success("imp-1", "thread-1")]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        match claude_to_codex(&f, &g, &req(&wt, &user, &config, CliKind::Codex)).unwrap() {
            TransferOutcome::Fresh {
                reason: TransferFailure::ProtocolError { message, .. },
                ..
            } => assert!(message.contains("outside the allowed paths"), "{message}"),
            other => panic!("expected a refused home, got {other:?}"),
        }
    }

    #[test]
    fn codex_not_found_keeps_claude() {
        let w = World::new();
        w.transcript("sess-1");
        let before = w.registry_bytes();
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = World::homeless_probe();
        let panes = Panes::default();
        let launcher = Launcher::new(vec![]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        let got = claude_to_codex(&f, &g, &req(&wt, &user, &config, CliKind::Codex));
        assert_eq!(
            got,
            Err(FlowError::Failed("Codex could not be found".to_string()))
        );
        assert_eq!(w.registry_bytes(), before);
        assert!(panes.calls().is_empty());
        assert!(launcher.calls().is_empty());
        assert_eq!(*vet.calls.lock().unwrap(), vec!["paths false"]);
    }

    // --- Codex -> Claude ---------------------------------------------------

    #[test]
    fn codex_to_claude_writes_the_handoff_then_flips_the_cli() {
        let w = World::new();
        seed(
            &w,
            CliKind::Codex,
            ProviderIds {
                claude: FieldIntent::Set("sess-1".into()),
                codex: FieldIntent::Set("thread-1".into()),
                antigravity: FieldIntent::Keep,
            },
        );
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::live(4);
        let launcher = Launcher::new(vec![]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        let got = codex_to_claude(&f, &g, &req(&wt, &user, &config, CliKind::Claude));
        assert_eq!(got, Ok(TransferOutcome::Done));
        assert_eq!(panes.calls(), vec!["live_gen", "kill 4", "is_live"]);
        assert_eq!(launcher.calls(), vec!["summary"]);
        let e = w.entry();
        assert_eq!(e.cli, Some(CliKind::Claude));
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));
        assert_eq!(e.codex_thread_id.as_deref(), Some("thread-1"));
        let path = handoff_summary_path(&w.home.scratch, "proj-a", &wt).unwrap();
        let written: HandoffSummary =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(written.goal, "carry on");
    }

    #[test]
    fn a_missing_summary_still_completes_the_move() {
        let w = World::new();
        seed(&w, CliKind::Codex, ProviderIds::keep());
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::default();
        let mut launcher = Launcher::new(vec![]);
        launcher.summary = Err("usage limit reached".into());
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        let got = codex_to_claude(&f, &g, &req(&wt, &user, &config, CliKind::Claude));
        assert_eq!(got, Ok(TransferOutcome::Done));
        assert_eq!(w.entry().cli, Some(CliKind::Claude));
        let path = handoff_summary_path(&w.home.scratch, "proj-a", &wt).unwrap();
        let written: HandoffSummary =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(
            written.notes.contains("usage limit reached"),
            "{}",
            written.notes
        );

        // No Codex at all: the move still completes, with the resolve error noted.
        let probe = World::homeless_probe();
        let launcher = Launcher::new(vec![]);
        seed(&w, CliKind::Codex, ProviderIds::keep());
        let (user, config) = (w.user(), w.config());
        let f = w.flow(&panes, &launcher, &vet, &probe);
        drop(g);
        w.registry.settle("proj-a", &wt);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();
        let got = codex_to_claude(&f, &g, &req(&wt, &user, &config, CliKind::Claude));
        assert_eq!(got, Ok(TransferOutcome::Done));
        assert!(launcher.calls().is_empty());
        let path = handoff_summary_path(&w.home.scratch, "proj-a", &wt).unwrap();
        let written: HandoffSummary =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(
            written.notes.contains("could not resolve home"),
            "{}",
            written.notes
        );
    }

    // --- switch ------------------------------------------------------------

    #[test]
    fn switch_clears_the_target_id() {
        let w = World::new();
        seed(
            &w,
            CliKind::Claude,
            ProviderIds {
                claude: FieldIntent::Set("sess-1".into()),
                codex: FieldIntent::Keep,
                antigravity: FieldIntent::Set("stale".into()),
            },
        );
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::live(2);
        let launcher = Launcher::new(vec![]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();

        let got = switch(
            &f,
            &g,
            &req(&wt, &user, &config, CliKind::Antigravity),
            true,
        );
        assert_eq!(
            got,
            Ok(TransferOutcome::Switched {
                from: CliKind::Claude,
                to: CliKind::Antigravity
            })
        );
        let e = w.entry();
        assert_eq!(e.cli, Some(CliKind::Antigravity));
        assert_eq!(e.antigravity_conversation_id, None);
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));
        assert_eq!(
            panes.calls(),
            vec!["live_gen", "kill 2", "is_live", "resume Cleared"]
        );
        assert!(launcher.calls().is_empty());
    }

    #[test]
    fn a_refused_switch_touches_nothing() {
        let w = World::new();
        let before = w.registry_bytes();
        let (user, config, wt) = (w.user(), w.config(), w.worktree());
        let probe = w.probe();
        let panes = Panes::live(2);
        let launcher = Launcher::new(vec![]);
        let vet = TestVet::default();
        let f = w.flow(&panes, &launcher, &vet, &probe);
        let g = w.registry.begin_owned("proj-a", &wt).unwrap();
        let got = switch(
            &f,
            &g,
            &req(&wt, &user, &config, CliKind::Antigravity),
            false,
        );
        assert_eq!(
            got,
            Err(FlowError::Failed("Antigravity isn't installed".to_string()))
        );
        assert!(panes.calls().is_empty());
        assert_eq!(w.registry_bytes(), before);
    }
}
