//! The flows on the real backend over the Test home's fakes (never a process, never a live
//! path), and scans over the flows' own source: they never resolve a live path, and only
//! the pane seam's own files type into a pane.

use keitora_surfaces::Sessions as _;
use keitora_surfaces::{AgentUpdates as _, Events as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::executor::block_on;
use keitora_core::agent_updates::fakes::Call;
use keitora_core::agent_updates::UpdatePane;
use keitora_core::session::SessionKey;
use keitora_core::transfer::PaneError;
use keitora_core::transfer::{TransferFailure, TransferOutcome};
use keitora_surfaces::transfer::TransferOutcome as ModelOutcome;
use keitora_surfaces::CliKind;
use keitora_surfaces::{BackendError, World};
use keitora_tasks::UserConfig;

use super::fakes::FakeLauncher;
use super::transfer::map_outcome;
use super::FlowParts;
use crate::opener::RecordingOpener;
use crate::real::tests::flows::{backend, fixture, Fakes, Fixture, THREAD};
use crate::real::Live;
use crate::test_util::unavailable;

/// The text before a file's test module.
fn production(src: &str) -> &str {
    src.split("#[cfg(test)]").next().unwrap_or(src)
}

/// Every flow file, by its path under `src`.
const FLOW_FILES: [(&str, &str); 6] = [
    (
        "sessions/pane_io.rs",
        include_str!("../sessions/pane_io.rs"),
    ),
    ("flows/mod.rs", include_str!("mod.rs")),
    ("flows/guard.rs", include_str!("guard.rs")),
    ("flows/transfer.rs", include_str!("transfer.rs")),
    ("flows/drive.rs", include_str!("drive.rs")),
    ("flows/agent_update.rs", include_str!("agent_update.rs")),
];

#[test]
fn flow_code_never_resolves_the_active_project() {
    let words = [
        "resolve_active",
        "dirs::",
        "temp_dir(",
        "env::var",
        "user_config_path",
        "global()",
        "host_trusted",
    ];
    for (file, src) in FLOW_FILES {
        let code = production(src);
        for word in words {
            // The guard alone turns a vetted path into a launch token.
            if word == "host_trusted" && file == "flows/guard.rs" {
                continue;
            }
            assert!(!code.contains(word), "{file} uses {word}");
        }
    }
}

/// Every `.rs` file under `dir`, recursively.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn only_two_files_send_to_panes() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let allowed = [
        "sessions/pane_io.rs",
        "sessions/fake.rs",
        "flows/agent_update.rs",
        // The home's host: the server's verbs as `pane_io`'s, and the host contract.
        "host.rs",
        "host_tests.rs",
        // A gated test, typing as the user does to start an agent in a shell of its own
        // server's (the backend itself still types only through `pane_io`).
        "home_dispatch_gated.rs",
    ];
    let needles = [concat!("send_", "text("), concat!("send_", "keys(")];
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 10, "{files:?}");
    for file in files {
        let rel = file
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        // The server module defines the verbs every other file sends through.
        if allowed.contains(&rel.as_str()) || rel.starts_with("server/") {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        for needle in needles {
            assert!(!text.contains(needle), "{rel} calls {needle}");
        }
    }
}

/// The flows', the fake agents' and the Test home's code, tests included, never copies or
/// runs a Windows system binary under another name, never starts a shell, and never passes
/// shell-style
/// `/C` or `/D` arguments: the only exes a flow test runs are our own fake, in its own role
/// and with its own arguments. (The needles are split so this file doesn't match itself.)
#[test]
fn flow_and_fake_code_never_runs_or_copies_a_system_binary() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest.join("../..");
    let mut files = Vec::new();
    rust_files(&manifest.join("src/flows"), &mut files);
    rust_files(&workspace.join("tools/keitora-fake-agents/src"), &mut files);
    rust_files(
        &workspace.join("tools/keitora-fake-agents/tests"),
        &mut files,
    );
    rust_files(&workspace.join("tools/keitora-test-home/src"), &mut files);
    rust_files(&workspace.join("tools/keitora-test-home/tests"), &mut files);
    files.push(manifest.join("src/sessions/pane_io.rs"));
    files.push(manifest.join("src/sessions/live_flow_tests.rs"));
    files.push(manifest.join("src/settings.rs"));
    let needles = [
        concat!("Command::new(\"", "cmd"),
        concat!("Command::new(\"", "powershell"),
        concat!("Command::new(\"", "pwsh"),
        concat!("\"/", "C\""),
        concat!("\"/", "D\""),
        concat!("\"/", "c\""),
        concat!("\"/", "d\""),
        concat!("var_os(\"", "ComSpec\")"),
        concat!("var(\"", "ComSpec\")"),
        concat!("\"COM", "SPEC\""),
        concat!("mk", "link"),
    ];
    assert!(files.len() > 6, "{files:?}");
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        let rel = file.display();
        for needle in needles {
            assert!(!text.contains(needle), "{rel} holds {needle}");
        }
        // A copy whose source is a system binary.
        for line in text.lines().filter(|l| l.contains("fs::copy(")) {
            for bad in ["System32", "ComSpec", "cmd.exe", "powershell", "where.exe"] {
                assert!(!line.contains(bad), "{rel} copies a system binary: {line}");
            }
        }
    }
}

/// The test files that run on every OS, Linux included, never name a real terminal server:
/// no real server's operations, no real server host, no real build and no variable naming
/// one. A test that needs one stays gated to Windows and macOS. (The needles are split so
/// this file doesn't match itself.)
#[test]
fn ungated_tests_never_name_a_real_server() {
    let files = [
        ("sessions/tests.rs", include_str!("../sessions/tests.rs")),
        (
            "sessions/live_flow_tests.rs",
            include_str!("../sessions/live_flow_tests.rs"),
        ),
        (
            "sessions/hold_tests.rs",
            include_str!("../sessions/hold_tests.rs"),
        ),
        (
            "sessions/moved_tests.rs",
            include_str!("../sessions/moved_tests.rs"),
        ),
        (
            "sessions/actor_tests.rs",
            include_str!("../sessions/actor_tests.rs"),
        ),
        (
            "sessions/claim_tests.rs",
            include_str!("../sessions/claim_tests.rs"),
        ),
        (
            "sessions/concurrent_tests.rs",
            include_str!("../sessions/concurrent_tests.rs"),
        ),
        (
            "sessions/poller_tests.rs",
            include_str!("../sessions/poller_tests.rs"),
        ),
        ("flows/tests.rs", include_str!("tests.rs")),
        ("tasks_tests.rs", include_str!("../tasks_tests.rs")),
        ("real/tests.rs", include_str!("../real/tests.rs")),
        (
            "tests/live_canary.rs",
            include_str!("../../tests/live_canary.rs"),
        ),
    ];
    let needles = [
        concat!("RealServer", "Ops"),
        concat!("home_", "host("),
        concat!("keitora-", "herdr"),
        concat!("KEITORA_TEST_", "HERDR_BIN"),
    ];
    for (rel, text) in files {
        for needle in needles {
            let hits: Vec<usize> = text
                .lines()
                .enumerate()
                .filter(|(_, l)| l.contains(needle))
                .map(|(i, _)| i + 1)
                .collect();
            assert!(hits.is_empty(), "{rel} names {needle} at lines {hits:?}");
        }
    }
}

/// The flow guard holds the rules every run uses and nothing of a run of its own: no
/// sandbox item and no fake, tests included.
#[test]
fn the_flow_guard_names_no_sandbox_item() {
    let src = include_str!("guard.rs");
    for word in ["Sandbox", "sandbox", "fake", "FAKE"] {
        let hits: Vec<(usize, &str)> = src
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains(word))
            .map(|(i, l)| (i + 1, l))
            .collect();
        assert!(hits.is_empty(), "flows/guard.rs names {word}: {hits:?}");
    }
}

/// No settings call is refused for being off a sandbox: the dependency service and the
/// settings writes are the one path for every run. (The needles are split so this file
/// doesn't match itself.)
#[test]
fn no_settings_call_is_refused_for_being_off_a_sandbox() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let needles = [concat!("SANDBOX", "_ONLY"), concat!("needs a ", "sandbox")];
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 10, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for needle in needles {
            assert!(!text.contains(needle), "{} has {needle}", file.display());
        }
    }
}

// ── Shared ───────────────────────────────────────────────────────────────────

const PROJECT: &str = "proj-core";
const MAIN: &str = "proj";

fn key() -> SessionKey {
    SessionKey {
        project: PROJECT.into(),
        worktree: MAIN.into(),
    }
}

/// A backend with no fakes held: imports run straight through.
fn plain(f: &Fixture) -> (Arc<Live>, Fakes) {
    let fakes = Fakes::new(FakeLauncher::new(THREAD));
    (backend(f, &fakes, true), fakes)
}

// ── Transfer ─────────────────────────────────────────────────────────────────

/// Every core outcome reaches the rail as its own variant; a fresh start keeps its text,
/// whichever failure it carries.
#[test]
fn every_outcome_maps() {
    use keitora_core::transfer::SkipReason;
    assert_eq!(
        map_outcome(&TransferOutcome::Imported {
            thread_id: "t-1".into()
        })
        .unwrap(),
        ModelOutcome::Imported {
            thread_id: "t-1".into()
        }
    );
    assert_eq!(
        map_outcome(&TransferOutcome::Done).unwrap(),
        ModelOutcome::Done
    );
    assert_eq!(
        map_outcome(&TransferOutcome::Cancelled).unwrap(),
        ModelOutcome::Cancelled
    );
    assert_eq!(
        map_outcome(&TransferOutcome::Switched {
            from: keitora_tasks::CliKind::Codex,
            to: keitora_tasks::CliKind::Antigravity,
        })
        .unwrap(),
        ModelOutcome::Switched {
            from: CliKind::Codex,
            to: CliKind::Antigravity
        }
    );
    let tail = String::new;
    let failures = [
        TransferFailure::CodexNotFound {
            message: "m".into(),
            stderr_tail: tail(),
        },
        TransferFailure::CodexTooOld {
            version: Some("0.1.0".into()),
            message: "m".into(),
            stderr_tail: tail(),
        },
        TransferFailure::SessionNotDetected {
            message: "m".into(),
            stderr_tail: tail(),
        },
        TransferFailure::Skipped {
            reason: SkipReason::NoOp,
            message: "m".into(),
            stderr_tail: tail(),
        },
        TransferFailure::Timeout {
            phase: keitora_core::transfer::TransferPhase::Import,
            message: "m".into(),
            stderr_tail: tail(),
        },
        TransferFailure::ProtocolError {
            message: "m".into(),
            stderr_tail: tail(),
        },
        TransferFailure::Other {
            message: "m".into(),
            stderr_tail: tail(),
        },
    ];
    for reason in failures {
        let text = reason.user_copy();
        let out = TransferOutcome::Fresh {
            reason,
            reason_text: text.clone(),
        };
        assert_eq!(
            map_outcome(&out).unwrap(),
            ModelOutcome::Fresh { reason_text: text }
        );
    }
}

// ── Drive ────────────────────────────────────────────────────────────────────

/// A core drive view reads as the rail's, field by field, with the keys the CLI
/// reads.
#[test]
fn drive_view_wire_parity() {
    let core = keitora_core::drive::DriveView {
        driven: "alpha".into(),
        driver: "proj".into(),
        since: "2026-01-01 12:00:00".into(),
        forced_from: Some("bravo".into()),
        paused: true,
        escalate_after_s: 600,
        awaiting_turn: Some(4),
        pending: vec![
            keitora_core::drive::PendingPromptView {
                id: 1,
                kind: "permission".into(),
                tool_name: "Bash".into(),
                summary: "run a command".into(),
                created_at: "2026-01-01 12:00:01".into(),
            },
            keitora_core::drive::PendingPromptView {
                id: 2,
                kind: "question".into(),
                tool_name: "AskUserQuestion".into(),
                summary: "which one?".into(),
                created_at: "2026-01-01 12:00:02".into(),
            },
        ],
    };
    let json = serde_json::to_value(&core).unwrap();
    let keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for k in [
        "driven",
        "driver",
        "since",
        "forced_from",
        "paused",
        "escalate_after_s",
        "awaiting_turn",
        "pending",
    ] {
        assert!(keys.contains(&k), "{k} in {keys:?}");
    }
    let model: keitora_surfaces::DriveView = serde_json::from_value(json).unwrap();
    assert_eq!(model.driven, "alpha");
    assert_eq!(model.driver, "proj");
    assert_eq!(model.since, "2026-01-01 12:00:00");
    assert_eq!(model.forced_from.as_deref(), Some("bravo"));
    assert!(model.paused);
    assert_eq!(model.escalate_after_s, 600);
    assert_eq!(model.awaiting_turn, Some(4));
    assert_eq!(model.pending.len(), 2);
    assert_eq!(
        model.pending[0].kind,
        keitora_surfaces::PromptKind::Permission
    );
    assert_eq!(
        model.pending[1].kind,
        keitora_surfaces::PromptKind::Question
    );
    assert_eq!(model.pending[1].tool_name, "AskUserQuestion");
    assert_eq!(model.pending[1].summary, "which one?");
    assert_eq!(model.pending[1].created_at, "2026-01-01 12:00:02");
    assert_eq!(model.pending[1].id, 2);
}

/// A world's drives are bound in the Test home it builds.
#[test]
fn a_world_s_drives_are_seeded_in_the_test_home() {
    let f = fixture(&World::standard().with_drive("proj", "proj", "alpha", 2));
    let (b, _fakes) = plain(&f);
    let drives = block_on(b.drives_list(PROJECT)).unwrap();
    assert_eq!(drives.len(), 1);
    assert_eq!(
        (drives[0].driver.as_str(), drives[0].pending.len()),
        ("proj", 2)
    );
}

// ── Agent updates ────────────────────────────────────────────────────────────

// ── The Test home's sessions: the send rule, the hold, launch by CLI ──────────

use crate::real::tests::flows::backend_on_sessions;
use crate::sessions::fake::FakeHost;
use crate::sessions::fake::{Procs, BARE_SHELL, CMD_IMAGE};
use crate::sessions::{HostError, PaneProcesses};

/// A backend whose flows type into and read the Test home's sessions on a fake host (the
/// strict send rule included); imports run straight through.
fn on_sessions(f: &Fixture) -> (Arc<Live>, Arc<FakeHost>, Fakes) {
    let fakes = Fakes::new(FakeLauncher::new(THREAD));
    let host = Arc::new(FakeHost::default());
    (backend_on_sessions(f, &fakes, &host), host, fakes)
}

/// Enter failing after the handoff was typed clears the typed line (Escape), so a retry
/// doesn't type it twice; the write fails.
#[test]
fn a_failed_enter_clears_the_typed_line() {
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
    *keitora_core::locks::lock(&host.fail_key) = Some(crate::sessions::PaneKey::Enter);
    let panes = Arc::clone(&b.state().panes);
    assert!(matches!(
        panes.write_line(&key(), "carry on", 0),
        Err(PaneError::Failed(_))
    ));
    let io = host.io_calls();
    let typed = io
        .iter()
        .position(|c| c == "send-text p1 carry on")
        .unwrap();
    assert_eq!(
        io[typed + 1..],
        ["send-keys p1 Escape".to_string()],
        "{io:?}"
    );
}

/// Without a host there is no store: the record is dropped, and that is no error.
#[test]
fn no_panes_keeps_no_resume_record() {
    use keitora_core::transfer::{PaneControl, ResumeRecord};
    let panes = crate::flows::NoPanes;
    for record in [
        ResumeRecord::Codex {
            thread_id: "thr-1".into(),
        },
        ResumeRecord::Cleared,
    ] {
        assert!(panes.set_resume_record(&key(), record).is_ok());
    }
}

/// A launch runs the worktree's registry CLI found in the home's agents folder; without it
/// the launch is refused before any pane, naming the CLI.
#[test]
fn a_launch_runs_the_cli_in_the_agents_folder_or_names_it_missing() {
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
    let claude = f.sb.bin().join(keitora_test_home::exe_name("claude"));
    // The fixture's worktree holds a Claude transcript: the launch resumes it.
    assert_eq!(
        host.runs(),
        [format!(
            "run p1 {} --resume {}",
            claude.display(),
            keitora_surfaces::MAIN_TRANSCRIPT_FILE.trim_end_matches(".jsonl")
        )]
    );
    std::fs::remove_file(&claude).unwrap();
    host.clear();
    let m = unavailable(block_on(b.session_launch(PROJECT, "alpha", false)));
    assert!(m.starts_with("claude can't launch"), "{m}");
    assert!(host.calls().is_empty(), "{:?}", host.calls());
}

/// A pane never seen running the vetted fake is closed and the launch fails.
#[test]
fn a_pane_never_seen_running_its_fake_is_closed() {
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    *keitora_core::locks::lock(&host.procs) = Procs::Fixed(Ok(PaneProcesses::default()));
    let m = unavailable(block_on(b.session_launch(PROJECT, MAIN, false)));
    assert!(m.contains("never ran"), "{m}");
    assert!(
        host.calls().contains(&"close p1".to_string()),
        "{:?}",
        host.calls()
    );
    assert!(b.session_map().unwrap().get("proj", MAIN).is_none());
}

/// Launches require seeing the vetted fake run until the Test home smoke says otherwise.
#[test]
fn launches_require_seeing_the_fake_by_default() {
    assert_eq!(
        crate::sessions::LAUNCH_SEEN,
        crate::sessions::LaunchSeen::Require
    );
}

/// `b`'s launches keep a pane whose process list names no process, unsendable.
fn keep_unsendable(b: &Live) {
    b.sessions_for_test()
        .unwrap()
        .set_launch_seen(crate::sessions::LaunchSeen::KeepUnsendable);
}

/// Under `KeepUnsendable`, a missing process list keeps the pane too; one whose pids run
/// another image is still closed and the launch fails.
#[test]
fn keep_unsendable_keeps_a_missing_list_and_closes_other_images() {
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    keep_unsendable(&b);
    *keitora_core::locks::lock(&host.procs) = Procs::Fixed(Err(HostError::Failed(
        "pane process-info: no process_info".into(),
    )));
    block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
    assert!(
        b.session_map()
            .unwrap()
            .get("proj", MAIN)
            .unwrap()
            .unsendable
    );
    keitora_core::locks::lock(&host.images).insert(7, CMD_IMAGE.to_string());
    *keitora_core::locks::lock(&host.procs) = Procs::Fixed(Ok(PaneProcesses {
        shell_pid: Some(BARE_SHELL),
        pids: vec![7],
    }));
    host.clear();
    let m = unavailable(block_on(b.session_launch(PROJECT, "alpha", false)));
    assert!(m.contains("never ran"), "{m}");
    assert!(
        host.calls().iter().any(|c| c.starts_with("close ")),
        "{:?}",
        host.calls()
    );
    assert!(b.session_map().unwrap().get("proj", "alpha").is_none());
}

/// Under `Require` (today's), a seen binding is sendable.
#[test]
fn a_seen_launch_is_sendable() {
    let f = fixture(&World::standard());
    let (b, _host, _fakes) = on_sessions(&f);
    block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
    assert!(
        !b.session_map()
            .unwrap()
            .get("proj", MAIN)
            .unwrap()
            .unsendable
    );
}

// ── The update pane on the Test home's server ──────────────────────────────────

// ── The prompt watch ─────────────────────────────────────────────────────────

/// Codex's own update screen, as a read shows it.
const UPDATE_SCREEN: &str =
    "  Update available! 0.1.0 -> 0.2.0\n  1. Update now\n  2. Skip\n  3. Skip until next version\n";

/// `alpha` set to Codex in the Test home's registry.
fn alpha_on_codex(f: &Fixture) {
    let config = UserConfig::load_from(&f.sb.registry())
        .unwrap()
        .project_config_by_name(PROJECT, &f.sb.path_roots())
        .unwrap();
    #[allow(clippy::disallowed_methods)] // the test sandbox's own registry
    keitora_core::transfer::persist::persist_worktree_cli_at(
        &f.sb.registry(),
        &config,
        "alpha",
        keitora_tasks::CliKind::Codex,
        keitora_tasks::ProviderIds::keep(),
    )
    .unwrap();
}

/// A Codex launch whose pane shows the update screen tells the rail once.
#[test]
fn a_codex_launch_on_its_update_screen_tells_the_rail_once() {
    use keitora_surfaces::Event;
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    alpha_on_codex(&f);
    *keitora_core::locks::lock(&host.read_answer) = Some(Ok(UPDATE_SCREEN.into()));
    let mut rx = b.subscribe();
    block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
    let want = Event::AgentUpdatePrompt {
        project: PROJECT.into(),
        worktree: "alpha".into(),
        cli: CliKind::Codex,
    };
    keitora_surfaces::contract::wait_for(&mut rx, |e| *e == want);
    std::thread::sleep(Duration::from_millis(1200));
    let mut again = Vec::new();
    while let Ok(e) = rx.try_recv() {
        again.push(e);
    }
    assert!(!again.contains(&want), "told once: {again:?}");
    let reads = host
        .io_calls()
        .iter()
        .filter(|c| c.starts_with("read "))
        .count();
    assert_eq!(reads, 1);
}

/// Codex's update screen parks the agent and never ends it: a Codex launch that comes
/// back to its conversation and sits on that screen is no early exit. It runs once, falls
/// back to nothing, and the screen is left to the prompt watch.
#[test]
fn a_codex_update_screen_is_no_early_exit() {
    use keitora_surfaces::Event;
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    alpha_on_codex(&f);
    *keitora_core::locks::lock(&host.read_answer) = Some(Ok(UPDATE_SCREEN.into()));
    host.clear();
    let mut rx = b.subscribe();
    block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
    let runs = host.runs();
    let codex =
        f.sb.bin()
            .join("npm")
            .join(keitora_test_home::exe_name("codex"))
            .display()
            .to_string();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(
        runs[0].starts_with(&format!("run p1 {codex} ")) && runs[0].contains(" resume "),
        "a resume or a continue: {runs:?}"
    );
    let mut sent = Vec::new();
    while let Ok(e) = rx.try_recv() {
        sent.push(e);
    }
    let notices: Vec<bool> = sent
        .iter()
        .filter_map(|e| match e {
            Event::ResumeNotice { fell_back, .. } => Some(*fell_back),
            _ => None,
        })
        .collect();
    assert_eq!(notices, [false], "{sent:?}");
    let want = Event::AgentUpdatePrompt {
        project: PROJECT.into(),
        worktree: "alpha".into(),
        cli: CliKind::Codex,
    };
    keitora_surfaces::contract::wait_for(&mut rx, |e| *e == want);
    assert!(b.session_map().unwrap().get("proj", "alpha").is_some());
}

/// A launch of a worktree that isn't on Codex starts no watch.
#[test]
fn a_non_codex_launch_starts_no_watch() {
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    assert!(
        host.io_calls().iter().all(|c| !c.starts_with("read ")),
        "{:?}",
        host.io_calls()
    );
}

/// The watch stops without telling on a new generation, on a terminate, on a failed read,
/// and once the backend is gone; it reads no more than its count.
#[test]
fn the_watch_stops_on_a_new_generation_a_terminate_a_failed_read_or_no_backend() {
    use super::agent_update::{watch_prompt_now, WatchTimes};
    let f = fixture(&World::standard());
    let (b, host, _fakes) = on_sessions(&f);
    block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
    let binding = b.session_map().unwrap().get("proj", MAIN).unwrap();
    let quick = WatchTimes {
        first: Duration::ZERO,
        every: Duration::ZERO,
        reads: 6,
    };
    let weak = b.state().weak();
    let watch = |binding: &crate::sessions::Binding| {
        watch_prompt_now(&weak, &*host, "proj", binding, PROJECT, MAIN, quick)
    };
    let reads = || {
        host.io_calls()
            .iter()
            .filter(|c| c.starts_with("read "))
            .count()
    };
    // No screen: all six reads, nothing told.
    assert!(!watch(&binding));
    assert_eq!(reads(), 6);
    // The screen: told at the first read.
    *keitora_core::locks::lock(&host.read_answer) = Some(Ok(UPDATE_SCREEN.into()));
    assert!(watch(&binding));
    assert_eq!(reads(), 7);
    // Another generation: no read.
    let mut old = binding.clone();
    old.gen += 1;
    assert!(!watch(&old));
    assert_eq!(reads(), 7);
    // A failed read stops it.
    *keitora_core::locks::lock(&host.read_answer) = Some(Err(HostError::Failed("gone".into())));
    assert!(!watch(&binding));
    assert_eq!(reads(), 8);
    // Terminated: no read.
    *keitora_core::locks::lock(&host.read_answer) = Some(Ok(UPDATE_SCREEN.into()));
    block_on(b.session_terminate(PROJECT, MAIN)).unwrap();
    assert!(!watch(&binding));
    assert_eq!(reads(), 8);
    // The backend gone: no read.
    let gone = std::sync::Weak::new();
    assert!(!watch_prompt_now(
        &gone, &*host, "proj", &binding, PROJECT, MAIN, quick
    ));
    assert_eq!(reads(), 8);
}

/// A transfer's hold keeps its session out of recovery's queue until it is released.
#[test]
fn a_hold_locks_its_session_in_recovery_until_released() {
    use keitora_core::recovery::machine::Event as Rec;
    let holds = Arc::new(super::Holds::default());
    let (handle, rx) = keitora_core::recovery::driver::recording_handle();
    holds.tell_recovery(handle);
    let key = keitora_core::session::SessionKey {
        project: PROJECT.into(),
        worktree: MAIN.into(),
    };
    let guard = holds.hold(&key);
    assert!(holds.held(&key));
    assert_eq!(rx.try_recv().unwrap(), Rec::TransferLock(key.clone(), true));
    drop(guard);
    assert!(!holds.held(&key));
    assert_eq!(rx.try_recv().unwrap(), Rec::TransferLock(key, false));
    assert!(rx.try_recv().is_err());
}

// ── Transfer preview ─────────────────────────────────────────────────────────

/// The preview reads only the Claude projects folder the import reads: a transcript of the
/// worktree kept in another Claude folder is not offered (the import would not find it
/// either), and nothing is marked or held.
#[test]
fn a_transfer_preview_refuses_a_transcript_outside_the_claude_projects_folder() {
    use crate::real::tests::flows::{main_transcript_dir, transcript};
    let f = fixture(&World::standard());
    let inside = main_transcript_dir(&f.sb).unwrap();
    std::fs::remove_dir_all(&inside).unwrap();
    let elsewhere =
        f.sb.root()
            .join("other-claude")
            .join("projects")
            .join(inside.file_name().unwrap());
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(
        elsewhere.join(keitora_surfaces::MAIN_TRANSCRIPT_FILE),
        transcript("not this one"),
    )
    .unwrap();
    let (b, _fakes) = plain(&f);
    let e = block_on(b.transfer_preview(PROJECT, MAIN)).unwrap_err();
    assert!(
        matches!(&e, BackendError::Failed(m) if m.contains("no Claude sessions found")),
        "{e:?}"
    );
    assert!(!b.state().holds.held(&key()));
    assert!(!b.state().transfers.is_transferring(PROJECT, MAIN));
}

/// A worktree the project does not list has nothing to preview.
#[test]
fn a_transfer_preview_of_an_unknown_worktree_is_not_found() {
    let f = fixture(&World::standard());
    let (b, _fakes) = plain(&f);
    let e = block_on(b.transfer_preview(PROJECT, "nope")).unwrap_err();
    assert!(matches!(e, BackendError::NotFound(_)), "{e:?}");
}

/// A name two registered projects resolve to is refused by the preview exactly as the
/// transfer refuses it: the preview never shows another project's transcript.
#[test]
fn a_transfer_preview_refuses_a_name_two_projects_resolve_to() {
    let f = fixture(&World::standard());
    let mut user = keitora_tasks::UserConfig::load_from(&f.sb.registry()).unwrap();
    let repo = f.sb.root().join("repos").join("dup");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::copy(
        user.projects["proj"].path.join("keitora.toml"),
        repo.join("keitora.toml"),
    )
    .unwrap();
    user.register("dup", repo);
    #[allow(clippy::disallowed_methods)] // the Test home's own registry
    user.save_to(&f.sb.registry()).unwrap();
    let (b, _fakes) = plain(&f);
    let e = block_on(b.transfer_preview(PROJECT, MAIN)).unwrap_err();
    assert_eq!(
        e,
        BackendError::Invalid(format!("two registered projects resolve to {PROJECT}"))
    );
}

// ── Transfers, handoffs and holds on the home ────────────────────────────────

mod on_the_home {
    use std::time::Instant;

    use keitora_core::transfer::HandoffSummary;

    use super::*;
    use crate::flows::fakes::Gate;
    use crate::flows::transfer::HANDOFF_MAX;
    use crate::real::tests::flows::{backend_on_sessions, home_of};
    use crate::real::State;
    use crate::sessions::fake::{FakeHost, Procs, BARE_SHELL, CMD_IMAGE};
    use crate::sessions::{HostError, PaneProcesses};
    use crate::test_util::wait_until;
    use keitora_surfaces::rules::TRANSFER_IN_PROGRESS;

    /// The CLI the home's registry persists for `worktree` of the project.
    fn persisted_cli(f: &Fixture, worktree: &str) -> Option<keitora_tasks::CliKind> {
        UserConfig::load_from(&f.sb.registry())
            .unwrap()
            .project_config_by_name(PROJECT, &f.sb.path_roots())
            .unwrap()
            .worktree_entry(worktree)
            .and_then(|e| e.cli)
    }

    /// A backend on sessions whose imports run straight through.
    fn on_sessions(f: &Fixture) -> (Arc<Live>, Arc<FakeHost>, Fakes) {
        let fakes = Fakes::new(FakeLauncher::new(THREAD));
        let host = Arc::new(FakeHost::default());
        (backend_on_sessions(f, &fakes, &host), host, fakes)
    }

    /// A backend on sessions whose imports wait at `gate`, with `MAIN` launched.
    fn held_on_sessions(f: &Fixture, gate: &Arc<Gate>) -> (Arc<Live>, Arc<FakeHost>, Fakes) {
        let fakes = Fakes::new(FakeLauncher::held(THREAD, Arc::clone(gate)));
        let host = Arc::new(FakeHost::default());
        let b = backend_on_sessions(f, &fakes, &host);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        (b, host, fakes)
    }

    /// How long a test here waits for a flow to get somewhere, and how often it looks.
    const WAIT: Duration = Duration::from_secs(20);
    const POLL: Duration = Duration::from_millis(10);

    /// No Codex installed in the home's agents folder.
    fn no_codex(f: &Fixture) {
        std::fs::remove_file(
            f.sb.bin()
                .join("npm")
                .join(keitora_test_home::exe_name("codex")),
        )
        .unwrap();
        std::fs::remove_file(f.sb.bin().join(keitora_test_home::exe_name("codex"))).unwrap();
    }

    /// A transfer whose Codex isn't installed is refused before anything runs: no import, no
    /// pane, the worktree's CLI unchanged.
    #[test]
    fn a_codex_that_is_not_installed_is_refused_and_nothing_runs() {
        let f = fixture(&World::standard());
        let (b, host, fakes) = on_sessions(&f);
        no_codex(&f);
        host.clear();
        let e = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap_err();
        assert!(e.message().contains("codex"), "{e:?}");
        assert!(fakes.launcher.calls().is_empty());
        assert!(host.calls().is_empty(), "{:?}", host.calls());
        assert_eq!(persisted_cli(&f, MAIN), None);
    }

    /// Codex to Claude checks its Codex before it releases the session: a refusal touches
    /// no pane.
    #[test]
    fn a_refused_exe_in_codex_to_claude_touches_no_pane() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let out = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap();
        assert!(matches!(out, ModelOutcome::Imported { .. }), "{out:?}");
        block_on(b.transfer_settled(PROJECT, MAIN)).unwrap();
        no_codex(&f);
        host.clear();
        assert!(block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Claude,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None
        ))
        .is_err());
        assert!(host.calls().is_empty(), "{:?}", host.calls());
        assert_eq!(persisted_cli(&f, MAIN), Some(keitora_tasks::CliKind::Codex));
    }

    /// Dropping the backend mid-import cancels it: the thread ends `Cancelled` and nothing
    /// is persisted.
    #[test]
    fn dropping_the_backend_mid_import_persists_nothing() {
        let f = fixture(&World::standard());
        let gate = Arc::new(Gate::default());
        let (b, _host, fakes) = held_on_sessions(&f, &gate);
        let fut = b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        );
        wait_until("the import never started", WAIT, POLL, || {
            fakes.launcher.calls().contains(&"spawn".to_string())
        });
        drop(b);
        let out = block_on(fut).unwrap();
        gate.open();
        assert_eq!(out, ModelOutcome::Cancelled);
        assert_eq!(persisted_cli(&f, MAIN), None);
    }

    /// A transfer's body holds its worktree for as long as it runs, and lets go at its end.
    #[test]
    fn the_transfer_body_holds_its_worktree_until_it_ends() {
        let f = fixture(&World::standard());
        let gate = Arc::new(Gate::default());
        let (b, _host, _fakes) = held_on_sessions(&f, &gate);
        let state = Arc::clone(b.state());
        let fut = crate::flows::transfer::spawn(
            &state,
            PROJECT,
            MAIN,
            crate::flows::transfer::Mode::Transfer {
                to: keitora_tasks::CliKind::Codex,
                jsonl: None,
            },
        );
        wait_until("never held", WAIT, POLL, || state.holds.held(&key()));
        gate.open();
        assert!(matches!(
            block_on(fut).unwrap(),
            ModelOutcome::Imported { .. }
        ));
        assert!(!state.holds.held(&key()));
        // Persisted: marked until it settles.
        assert!(state.transfers.is_transferring(PROJECT, MAIN));
    }

    /// A terminated session is refused before anything runs.
    #[test]
    fn a_terminated_session_is_refused() {
        let f = fixture(&World::standard());
        let (b, _host, fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        block_on(b.session_terminate(PROJECT, MAIN)).unwrap();
        let e = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap_err();
        assert_eq!(
            e,
            BackendError::Failed("session is terminated; launch it before transferring".into())
        );
        let e = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Switch,
            None,
        ))
        .unwrap_err();
        assert_eq!(
            e.message(),
            "session is terminated; launch it before switching"
        );
        assert!(fakes.launcher.calls().is_empty());
    }

    /// The second transfer's refusal is the real wording.
    #[test]
    fn a_second_transfer_is_refused_in_the_real_wording() {
        let f = fixture(&World::standard());
        let (b, _host, _fakes) = on_sessions(&f);
        block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Antigravity,
            keitora_surfaces::transfer::TransferMode::Switch,
            None,
        ))
        .unwrap();
        let e = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Claude,
            keitora_surfaces::transfer::TransferMode::Switch,
            None,
        ))
        .unwrap_err();
        assert_eq!(e, BackendError::Failed(TRANSFER_IN_PROGRESS.into()));
    }

    /// A second registered project resolving to the same name refuses the transfer before
    /// anything is held or marked: nothing runs.
    #[test]
    fn a_name_two_projects_resolve_to_is_refused() {
        let f = fixture(&World::standard());
        let mut user = UserConfig::load_from(&f.sb.registry()).unwrap();
        let repo = f.sb.root().join("repos").join("dup");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::copy(
            user.projects["proj"].path.join("keitora.toml"),
            repo.join("keitora.toml"),
        )
        .unwrap();
        user.register("dup", repo);
        #[allow(clippy::disallowed_methods)] // the Test home's own registry
        user.save_to(&f.sb.registry()).unwrap();
        let (b, _host, fakes) = on_sessions(&f);
        let e = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap_err();
        assert_eq!(
            e,
            BackendError::Invalid(format!("two registered projects resolve to {PROJECT}"))
        );
        assert!(fakes.launcher.calls().is_empty());
        assert!(!b.state().holds.held(&key()));
        assert!(!b.state().transfers.is_transferring(PROJECT, MAIN));
    }

    /// The preview names the newest transcript; a transfer handed an older one the user
    /// confirmed imports exactly that one (its session id is what the registry keeps), not
    /// the newest.
    #[test]
    fn a_transfer_confirmed_with_a_path_imports_exactly_that_transcript() {
        use crate::real::tests::flows::{main_transcript_dir, transcript};
        let f = fixture(&World::standard());
        let dir = main_transcript_dir(&f.sb).unwrap();
        let confirmed = dir.join(keitora_surfaces::MAIN_TRANSCRIPT_FILE);
        let newer_id = "11111111-1111-4111-8111-111111111111";
        let newer = dir.join(format!("{newer_id}.jsonl"));
        std::fs::write(&newer, transcript("a later conversation")).unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&newer)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let (b, _host, fakes) = on_sessions(&f);
        let preview = block_on(b.transfer_preview(PROJECT, MAIN)).unwrap();
        assert_eq!(preview.filename, format!("{newer_id}.jsonl"));
        assert_eq!(preview.first_user_line, "a later conversation");
        let out = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            Some(confirmed.to_string_lossy().into_owned()),
        ))
        .unwrap();
        assert!(matches!(out, ModelOutcome::Imported { .. }), "{out:?}");
        assert!(fakes.launcher.calls().contains(&"spawn".to_string()));
        let entry = UserConfig::load_from(&f.sb.registry())
            .unwrap()
            .project_config_by_name(PROJECT, &f.sb.path_roots())
            .unwrap()
            .worktree_entry(MAIN)
            .unwrap();
        let confirmed_id = keitora_surfaces::MAIN_TRANSCRIPT_FILE.trim_end_matches(".jsonl");
        assert_eq!(entry.claude_session_id.as_deref(), Some(confirmed_id));
    }

    /// The hold and the registry marker are taken before the transfer's thread runs: a
    /// terminate right after the call is refused.
    #[test]
    fn a_terminate_right_after_a_transfer_call_is_refused() {
        let f = fixture(&World::standard());
        let gate = Arc::new(Gate::default());
        let (b, _host, _fakes) = held_on_sessions(&f, &gate);
        let fut = b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        );
        assert!(b.state().holds.held(&key()), "held before the thread runs");
        assert!(b.state().transfers.is_transferring(PROJECT, MAIN));
        assert_eq!(
            unavailable(block_on(b.session_terminate(PROJECT, MAIN))),
            "a transfer is running for @proj"
        );
        gate.open();
        assert!(matches!(
            block_on(fut).unwrap(),
            ModelOutcome::Imported { .. }
        ));
    }

    /// While a transfer body runs, a rail launch and a terminate are refused with the
    /// reason; the overlay's restart still runs.
    #[test]
    fn a_held_worktree_refuses_a_rail_launch_and_a_terminate_but_not_a_restart() {
        let f = fixture(&World::standard());
        let gate = Arc::new(Gate::default());
        let (b, _host, _fakes) = held_on_sessions(&f, &gate);
        let fut = b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        );
        wait_until("never held", WAIT, POLL, || b.state().holds.held(&key()));
        let want = "a transfer is running for @proj";
        assert_eq!(
            unavailable(block_on(b.session_launch(PROJECT, MAIN, false))),
            want
        );
        assert_eq!(
            unavailable(block_on(b.session_terminate(PROJECT, MAIN))),
            want
        );
        block_on(b.session_restart(PROJECT, MAIN, false)).unwrap();
        // Another worktree isn't held.
        block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
        gate.open();
        assert!(matches!(
            block_on(fut).unwrap(),
            ModelOutcome::Imported { .. }
        ));
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
    }

    /// A server start while a transfer is in flight resumes every live session but the
    /// held one.
    #[test]
    fn boot_resume_skips_a_held_key() {
        let f = fixture(&World::standard());
        let gate = Arc::new(Gate::default());
        let (b, host, _fakes) = held_on_sessions(&f, &gate);
        block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
        let fut = b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        );
        wait_until("never held", WAIT, POLL, || b.state().holds.held(&key()));
        let map = b.session_map().unwrap();
        let old = map.get("proj", "alpha").unwrap().gen;
        host.clear();
        block_on(b.daemon_restart()).unwrap();
        // The restart may return before recovery clears the old binding: wait for the new.
        wait_until("alpha never resumed", WAIT, POLL, || {
            map.get("proj", "alpha").is_some_and(|b| b.gen > old)
        });
        let creates: Vec<String> = host
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("create "))
            .collect();
        assert_eq!(creates.len(), 1, "only alpha: {creates:?}");
        assert!(map.get("proj", MAIN).is_none());
        // The held session waits in recovery's queue for the transfer to let it go.
        let r = block_on(b.daemon_recovery()).unwrap();
        assert_eq!(r.phase, keitora_surfaces::RecoveryPhase::Resuming, "{r:?}");
        assert!(r.queue.iter().any(|q| q.worktree == MAIN), "{r:?}");
        gate.open();
        let _ = block_on(fut);
    }

    /// Once the transfer body ended, the restart before the settle succeeds.
    #[test]
    fn restart_before_settle_succeeds() {
        let f = fixture(&World::standard());
        let (b, _host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let out = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap();
        assert!(matches!(out, ModelOutcome::Imported { .. }), "{out:?}");
        assert!(
            b.state().transfers.is_transferring(PROJECT, MAIN),
            "not settled"
        );
        assert_eq!(
            block_on(b.session_restart(PROJECT, MAIN, false)).unwrap(),
            2
        );
        block_on(b.transfer_settled(PROJECT, MAIN)).unwrap();
    }

    /// A restart after a transfer to Codex runs the home's Codex resuming the imported
    /// thread.
    #[test]
    fn a_restart_after_a_transfer_runs_codex_with_the_thread_id() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        let out = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap();
        assert!(matches!(out, ModelOutcome::Imported { .. }), "{out:?}");
        block_on(b.session_restart(PROJECT, MAIN, false)).unwrap();
        let codex =
            f.sb.bin()
                .join("npm")
                .join(keitora_test_home::exe_name("codex"));
        let runs = host.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(
            runs[0].starts_with(&format!("run p1 {} ", codex.display())),
            "{runs:?}"
        );
        assert!(runs[0].contains(&format!(" resume {THREAD}")), "{runs:?}");
    }

    /// A transfer's resume record reaches the resume store: a Codex thread is what the next
    /// Codex launch resumes, and a cleared record forgets it (the launch then resumes the
    /// last thread, never the cleared one).
    #[test]
    fn a_transfers_resume_record_drives_the_next_codex_launch() {
        use keitora_core::transfer::ResumeRecord;
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        let out = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap();
        assert!(matches!(out, ModelOutcome::Imported { .. }), "{out:?}");
        let store = || {
            b.sessions_for_test()
                .unwrap()
                .resume_store()
                .row(&key())
                .unwrap()
        };
        let row = store();
        assert_eq!(
            (row.cli, row.session_id.as_deref(), row.source.as_str()),
            (
                keitora_tasks::CliKind::Codex,
                Some(THREAD),
                "keitora:transfer"
            )
        );
        let panes = Arc::clone(&b.state().panes);
        panes
            .set_resume_record(&key(), ResumeRecord::Cleared)
            .unwrap();
        let row = store();
        assert_eq!(
            (row.session_id.as_deref(), row.cleared_id.as_deref()),
            (None, Some(THREAD))
        );
        block_on(b.session_restart(PROJECT, MAIN, false)).unwrap();
        let last = host.runs().pop().unwrap();
        assert!(last.contains(" resume --last"), "{last}");
        panes
            .set_resume_record(
                &key(),
                ResumeRecord::Codex {
                    thread_id: "thr-2".into(),
                },
            )
            .unwrap();
        block_on(b.session_restart(PROJECT, MAIN, false)).unwrap();
        let last = host.runs().pop().unwrap();
        assert!(last.contains(" resume thr-2"), "{last}");
    }

    /// Under `KeepUnsendable`, a pane whose process list is empty stays up, unsendable: the
    /// handoff is refused, nothing is typed, and the file is kept.
    #[test]
    fn keep_unsendable_keeps_a_pane_with_no_pids_and_never_types_into_it() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        keep_unsendable(&b);
        *keitora_core::locks::lock(&host.procs) = Procs::Fixed(Ok(PaneProcesses {
            shell_pid: Some(BARE_SHELL),
            pids: vec![],
        }));
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let binding = b.session_map().unwrap().get("proj", MAIN).unwrap();
        assert!(binding.unsendable);
        assert!(!host.calls().contains(&format!("close {}", binding.pane_id)));
        let file = write_handoff(&b, "carry on");
        unavailable(block_on(b.inject_handoff_summary(PROJECT, MAIN)));
        assert!(host.sent().is_empty(), "{:?}", host.sent());
        assert!(host.prompts().is_empty(), "{:?}", host.prompts());
        assert!(file.is_file());
    }

    /// The handoff's own text rules, checked once the agent passed.
    #[test]
    fn a_handoff_that_cannot_be_typed_is_refused_with_its_reason() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let panes = Arc::clone(&b.state().panes);
        let refused = |text: &str| match panes.write_line(&key(), text, 0) {
            Err(PaneError::Refused(m)) => m,
            other => panic!("{text:?}: {other:?}"),
        };
        assert_eq!(refused("a\nb"), "the handoff text can't be typed");
        assert_eq!(refused("-rf"), "the handoff text can't be typed");
        assert_eq!(
            refused(&"x".repeat(HANDOFF_MAX + 1)),
            "the handoff summary is over 8 KiB"
        );
        assert!(host.sent().is_empty());
        panes.write_line(&key(), "carry on", 0).unwrap();
        assert_eq!(host.sent(), [("p1".to_string(), "carry on".to_string())]);
    }

    /// A switch releases the session: its pane closes and its live flag clears, and it is
    /// never marked terminated.
    #[test]
    fn a_switch_releases_the_live_session_without_terminating_it() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let out = block_on(b.transfer(
            PROJECT,
            MAIN,
            CliKind::Antigravity,
            keitora_surfaces::transfer::TransferMode::Switch,
            None,
        ))
        .unwrap();
        assert!(matches!(out, ModelOutcome::Switched { .. }), "{out:?}");
        assert!(
            host.calls().contains(&"close p1".to_string()),
            "{:?}",
            host.calls()
        );
        assert!(b.session_map().unwrap().get("proj", MAIN).is_none());
        let flags = crate::sessions::FlagStore::open(&f.sb.herdr_home())
            .0
            .load()
            .unwrap();
        assert_eq!(
            flags.get("proj", MAIN),
            crate::sessions::Flag {
                live: false,
                terminated: false
            }
        );
    }

    // ── The handoff ──────────────────────────────────────────────────────────

    /// A handoff file in the home's scratch, as Codex to Claude writes it, admitted for
    /// `MAIN` as a move this run made.
    fn write_handoff(b: &Live, goal: &str) -> PathBuf {
        let home = b.state().guard.live_quiet_home("a test").unwrap();
        let summary = HandoffSummary {
            goal: goal.into(),
            key_decisions: Vec::new(),
            next_steps: Vec::new(),
            open_files: Vec::new(),
            notes: String::new(),
        };
        keitora_core::transfer::steps::write_handoff(&home, PROJECT, MAIN, &summary).unwrap();
        b.state().admit_handoff(&key());
        keitora_core::transfer::handoff::handoff_summary_path(&home.scratch, PROJECT, MAIN).unwrap()
    }

    /// A handoff over 8 KiB is refused as invalid (a retry can't help) and its file kept;
    /// nothing is typed.
    #[test]
    fn inject_over_8_kib_keeps_the_file() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let file = write_handoff(&b, &"x".repeat(HANDOFF_MAX + 1));
        let e = block_on(b.inject_handoff_summary(PROJECT, MAIN)).unwrap_err();
        assert_eq!(
            e,
            BackendError::Invalid("the handoff summary is over 8 KiB".into())
        );
        assert!(file.is_file());
        assert!(host.sent().is_empty(), "{:?}", host.sent());
    }

    /// A lane whose agent isn't running refuses the write: nothing typed, the file kept;
    /// once it runs, the summary is typed and the file removed.
    #[test]
    fn inject_with_the_agent_exited_sends_nothing_and_keeps_the_file() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let file = write_handoff(&b, "carry on");
        *keitora_core::locks::lock(&host.procs) = Procs::Fixed(Ok(PaneProcesses {
            shell_pid: Some(BARE_SHELL),
            pids: vec![],
        }));
        unavailable(block_on(b.inject_handoff_summary(PROJECT, MAIN)));
        assert!(file.is_file());
        assert!(host.sent().is_empty(), "{:?}", host.sent());
        *keitora_core::locks::lock(&host.procs) = Procs::default();
        assert!(block_on(b.inject_handoff_summary(PROJECT, MAIN)).unwrap());
        assert!(!file.exists(), "removed once typed");
        assert_eq!(host.sent().len(), 1, "{:?}", host.sent());
    }

    /// A pane whose process list can't be read, or runs only another image, refuses:
    /// nothing sent, the file kept.
    #[test]
    fn an_unreadable_or_foreign_process_list_refuses_the_handoff() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        let file = write_handoff(&b, "carry on");
        let refused = |procs: Procs| {
            *keitora_core::locks::lock(&host.procs) = procs;
            unavailable(block_on(b.inject_handoff_summary(PROJECT, MAIN)));
            assert!(host.sent().is_empty(), "{:?}", host.sent());
            assert!(file.is_file(), "the handoff file is kept");
        };
        refused(Procs::Fixed(Err(HostError::Failed(
            "pane process-info: no process_info".into(),
        ))));
        keitora_core::locks::lock(&host.images).insert(7, CMD_IMAGE.to_string());
        refused(Procs::Fixed(Ok(PaneProcesses {
            shell_pid: Some(BARE_SHELL),
            pids: vec![7],
        })));
    }

    /// Without the home's sessions (no server host) there are no live flows: a handoff is
    /// refused by name, pending or not, and its file kept.
    #[test]
    fn inject_without_sessions_is_unavailable() {
        let f = fixture(&World::standard());
        let (with, _host, _fakes) = on_sessions(&f);
        let file = write_handoff(&with, "carry on");
        let fakes = Fakes::new(FakeLauncher::new(THREAD));
        let b = crate::real::tests::flows::backend_with(&f, &fakes, false, None);
        let refused = "injecting the handoff summary runs only on the home's live lanes";
        assert_eq!(
            unavailable(block_on(b.inject_handoff_summary(PROJECT, MAIN))),
            refused
        );
        b.state().admit_handoff(&key());
        assert_eq!(
            unavailable(block_on(b.inject_handoff_summary(PROJECT, MAIN))),
            refused
        );
        assert!(file.is_file());
    }

    // ── A drive read from the session's pane ─────────────────────────────────

    /// A served drive `read` reads the session's own pane, capped at 2000 lines; with no
    /// session it is refused.
    #[test]
    fn a_drive_read_is_served_from_the_session_pane() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        let reader = Arc::clone(&b.state().reader);
        assert_eq!(
            reader.read("proj", MAIN, 50).unwrap_err(),
            "no pane is running"
        );
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        *keitora_core::locks::lock(&host.read_answer) = Some(Ok("the pane's text\n".into()));
        assert_eq!(reader.read("proj", MAIN, 50).unwrap(), "the pane's text\n");
        assert_eq!(
            reader.read("proj", MAIN, 5000).unwrap(),
            "the pane's text\n"
        );
        let reads: Vec<String> = host
            .io_calls()
            .into_iter()
            .filter(|c| c.starts_with("read "))
            .collect();
        assert_eq!(reads, ["read p1 50", "read p1 2000"]);
        *keitora_core::locks::lock(&host.read_answer) = Some(Err(HostError::Failed("gone".into())));
        assert_eq!(reader.read("proj", MAIN, 50).unwrap_err(), "gone");
    }

    // ── Drive requests served on the home ────────────────────────────────────

    use keitora_tasks::{LocalStore, DRIVE_READ_RESULT_MAX};

    use crate::flows::drive::{self, PaneReader};
    use crate::flows::fakes::{FakeReader, PanickingReader};

    /// `proj` drives `alpha`, which runs its agent in the backend's session on a fake
    /// host; the backend's own poll is stopped. A state over the same home and sessions
    /// whose served reads go through `reader` serves the rows.
    struct Drive {
        _b: Arc<Live>,
        state: Arc<State>,
    }

    fn drive_on(f: &Fixture, reader: Arc<dyn PaneReader>) -> Drive {
        drive_with(f, reader, true)
    }

    /// [`drive_on`], with `alpha` launched only if `launch`.
    fn drive_with(f: &Fixture, reader: Arc<dyn PaneReader>, launch: bool) -> Drive {
        let (b, host, fakes) = on_sessions(f);
        f.sb.bind_drive("proj", "proj", "alpha", 0).unwrap();
        if launch {
            block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
        }
        b.quiesce();
        host.clear();
        let state = State::with_sessions(
            home_of(f),
            Arc::new(RecordingOpener::default()),
            b.sessions_for_test().cloned(),
            FlowParts {
                panes: Some(fakes.panes.clone()),
                launcher: fakes.launcher.clone(),
                reader: Some(reader),
                app_env: None,
            },
        );
        Drive { _b: b, state }
    }

    /// `id`'s row in `proj`'s store: (status, reason, result).
    fn row(f: &Fixture, id: i64) -> (String, String, String) {
        let local = LocalStore::open_read_only(&f.sb.task_db("proj").to_string_lossy()).unwrap();
        let r = local.drive_request_get(id).unwrap().unwrap();
        (r.status, r.reason, r.result)
    }

    /// A read of `alpha` filed by its driver; the row's id.
    fn read_filed(f: &Fixture) -> i64 {
        f.sb.file_request(
            "proj",
            "read",
            "alpha",
            "proj",
            &serde_json::json!({ "lines": 50 }),
        )
        .unwrap()
    }

    /// A request as the CLI files it, decided straight (for rows the CLI won't file).
    fn request(kind: &str, by: &str, payload: serde_json::Value) -> keitora_tasks::DriveRequest {
        serde_json::from_value(serde_json::json!({
            "id": 1, "kind": kind, "worktree": "alpha", "requested_by": by,
            "payload": payload.to_string(), "queue": false, "status": "running",
            "reason": "", "result": "", "created_at": "2026-01-01 12:00:00",
            "resolved_at": null, "seen_at": null, "wait_reason": "", "wait_reason_at": null
        }))
        .unwrap()
    }

    /// Waits (bounded) until `id`'s row is resolved.
    fn served(f: &Fixture, id: i64) -> (String, String, String) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let r = row(f, id);
            if r.0 != "pending" && r.0 != "running" {
                return r;
            }
            assert!(Instant::now() < until, "row {id} was never served");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_read_row_is_served_with_the_pane_text() {
        let f = fixture(&World::standard());
        let reader = Arc::new(FakeReader::answering(Ok("y".repeat(70 * 1024))));
        let d = drive_on(&f, reader.clone());
        let id = read_filed(&f);
        drive::serve(&d.state, &[PROJECT.into()]);
        let (status, reason, result) = row(&f, id);
        assert_eq!((status.as_str(), reason.as_str()), ("applied", ""));
        assert_eq!(result.len(), DRIVE_READ_RESULT_MAX);
        assert!(result.starts_with(keitora_core::drive::request::TRUNCATED_MARKER));
        assert_eq!(
            *keitora_core::locks::lock(&reader.reads),
            [("proj".to_string(), "alpha".to_string(), 50)]
        );
    }

    #[test]
    fn a_read_error_is_refused_with_its_reason() {
        let f = fixture(&World::standard());
        let d = drive_on(&f, Arc::new(drive::NoPaneReader));
        let id = read_filed(&f);
        drive::serve(&d.state, &[PROJECT.into()]);
        let (status, reason, _) = row(&f, id);
        assert_eq!(status, "refused");
        assert_eq!(
            reason,
            "could not read @alpha: the home's herdr server is not running"
        );
    }

    #[test]
    fn a_read_by_a_non_driver_is_refused() {
        let f = fixture(&World::standard());
        let reader = Arc::new(FakeReader::answering(Ok("text".into())));
        let d = drive_on(&f, reader.clone());
        let local = LocalStore::open_read_only(&f.sb.task_db("proj").to_string_lossy()).unwrap();
        let out = drive::decide(
            &d.state,
            PROJECT,
            &local,
            &request("read", "bravo", serde_json::json!({})),
        );
        assert_eq!(out.status, "refused");
        assert_eq!(out.reason, "@alpha is not driven by @bravo");
        assert!(keitora_core::locks::lock(&reader.reads).is_empty());
    }

    #[test]
    fn a_paused_drive_still_serves_read() {
        let f = fixture(&World::standard());
        let d = drive_on(&f, Arc::new(FakeReader::answering(Ok("text".into()))));
        let id = read_filed(&f);
        #[allow(clippy::disallowed_methods)] // the Test home's own DB, as the CLI pauses it
        let cli = LocalStore::open(&f.sb.task_db("proj").to_string_lossy()).unwrap();
        cli.drive_set_paused("alpha", true).unwrap();
        drive::serve(&d.state, &[PROJECT.into()]);
        assert_eq!(
            row(&f, id),
            ("applied".into(), String::new(), "text".into())
        );
    }

    /// Decided with no session in the lane, a send is refused offline and a relaunch is
    /// refused; what never parses is refused by its kind or agent.
    #[test]
    fn sends_and_relaunches_without_a_session_are_refused() {
        let f = fixture(&World::standard());
        let d = drive_with(
            &f,
            Arc::new(FakeReader::answering(Ok("text".into()))),
            false,
        );
        let local = LocalStore::open_read_only(&f.sb.task_db("proj").to_string_lossy()).unwrap();
        let decide = |kind: &str, payload: serde_json::Value| {
            let out = drive::decide(&d.state, PROJECT, &local, &request(kind, "proj", payload));
            assert_eq!(out.status, "refused", "{kind}");
            out.reason
        };
        assert!(decide("send", serde_json::json!({ "text": "hi" })).contains("offline"));
        assert!(decide("reset", serde_json::json!({})).contains("relaunch"));
        assert!(decide("reset", serde_json::json!({ "mode": "wake" })).contains("relaunch"));
        assert!(decide("wake", serde_json::json!({ "to": "agy" })).contains("relaunch"));
        assert!(decide("wake", serde_json::json!({ "to": "vim" })).contains("unknown agent"));
        assert!(decide("send", serde_json::json!({ "text": "a\nb" })).contains("offline"));
        assert!(decide("bogus", serde_json::json!({})).starts_with("unknown request kind"));
    }

    #[test]
    fn a_lost_claim_skips_the_row() {
        let f = fixture(&World::standard());
        let reader = Arc::new(FakeReader::answering(Ok("text".into())));
        let d = drive_on(&f, reader.clone());
        // A first pass sweeps what an earlier run left; a claim lost after it is skipped.
        let first = read_filed(&f);
        drive::serve(&d.state, &[PROJECT.into()]);
        assert_eq!(row(&f, first).0, "applied");
        keitora_core::locks::lock(&reader.reads).clear();
        let id = read_filed(&f);
        #[allow(clippy::disallowed_methods)] // the Test home's own DB, as another app claims it
        let other = LocalStore::open(&f.sb.task_db("proj").to_string_lossy()).unwrap();
        assert!(other.drive_request_begin(id).unwrap());
        drive::serve(&d.state, &[PROJECT.into()]);
        assert_eq!(
            row(&f, id),
            ("running".into(), String::new(), String::new())
        );
        assert!(keitora_core::locks::lock(&reader.reads).is_empty());
    }

    /// A row filed later moves the drives revision: the poll tells the banner and serves
    /// it.
    #[test]
    fn a_row_filed_later_is_served_by_the_poll() {
        let f = fixture(&World::standard());
        let (b, _host, _fakes) = on_sessions(&f);
        f.sb.bind_drive("proj", "proj", "alpha", 0).unwrap();
        block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
        b.poll_sessions_once();
        let mut rx = b.subscribe();
        let id = read_filed(&f);
        *keitora_core::locks::lock(&_host.read_answer) = Some(Ok("text".into()));
        b.poll_sessions_once();
        assert_eq!(served(&f, id).0, "applied");
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            events.contains(&keitora_surfaces::Event::DrivesChanged {
                project: PROJECT.into()
            }),
            "{events:?}"
        );
    }

    /// A row filed while a serve is in flight (its tick skipped the serve) is served by a
    /// later tick in which nothing moved, with no further write.
    #[test]
    fn a_request_filed_while_a_serve_runs_is_served_by_a_later_tick() {
        let f = fixture(&World::standard());
        let gate = Arc::new(Gate::default());
        let reader = Arc::new(FakeReader::held(Ok("text".into()), Arc::clone(&gate)));
        let d = drive_on(&f, reader.clone());
        let first = read_filed(&f);
        let poller = crate::poll::Poller::new();
        // The baseline serves every project: held at the first row's read.
        poller.run_once(&d.state);
        wait_until("the first serve never read", WAIT, POLL, || {
            !keitora_core::locks::lock(&reader.reads).is_empty()
        });
        let second =
            f.sb.file_request(
                "proj",
                "read",
                "alpha",
                "proj",
                &serde_json::json!({ "lines": 5 }),
            )
            .unwrap();
        // The drives moved, but a serve is in flight.
        poller.run_once(&d.state);
        gate.open();
        assert_eq!(served(&f, first).0, "applied");
        wait_until("the first serve never ended", WAIT, POLL, || {
            !d.state.serving()
        });
        assert_eq!(row(&f, second).0, "pending");
        // Nothing moved since the last tick.
        poller.run_once(&d.state);
        assert_eq!(
            served(&f, second),
            ("applied".into(), String::new(), "text".into())
        );
    }

    /// A serve whose deciding panics refuses the row it claimed and ends: the next serve
    /// runs.
    #[test]
    fn a_serve_that_panics_refuses_its_row_and_ends() {
        let f = fixture(&World::standard());
        let d = drive_on(&f, Arc::new(PanickingReader));
        let id = read_filed(&f);
        d.state.serve_requests(vec![PROJECT.into()]);
        let (status, reason, _) = served(&f, id);
        assert_eq!(
            (status.as_str(), reason.as_str()),
            ("refused", drive::SERVE_BUG)
        );
        wait_until("a serve that panicked stays in flight", WAIT, POLL, || {
            !d.state.serving()
        });
        let again = read_filed(&f);
        d.state.serve_requests(vec![PROJECT.into()]);
        assert_eq!(served(&f, again).0, "refused");
    }

    /// A state without the home's sessions serves nothing: every row is the user's app's.
    #[test]
    fn serving_leaves_every_row_without_sessions() {
        let f = fixture(&World::standard());
        f.sb.bind_drive("proj", "proj", "alpha", 0).unwrap();
        let id = read_filed(&f);
        let fakes = Fakes::new(FakeLauncher::new(THREAD));
        let state = State::with_sessions(
            home_of(&f),
            Arc::new(RecordingOpener::default()),
            None,
            FlowParts {
                panes: Some(fakes.panes.clone()),
                launcher: fakes.launcher.clone(),
                reader: Some(Arc::new(FakeReader::answering(Ok("text".into())))),
                app_env: None,
            },
        );
        drive::serve(&state, &[PROJECT.into()]);
        state.serve_requests(vec![PROJECT.into()]);
        wait_until("a serve stays in flight", WAIT, POLL, || !state.serving());
        assert_eq!(row(&f, id).0, "pending");
    }

    // ── Agent updates ────────────────────────────────────────────────────────

    /// The update line for `npm` with `args`, as the core renders it for `cmd.exe`, on Unix
    /// for a POSIX shell.
    fn update_line(npm: &Path, args: &str) -> String {
        if cfg!(unix) {
            return format!(
                "'{}'{args}; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\"",
                npm.display()
            );
        }
        format!(
            "\"{}\"{args} & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%",
            npm.display()
        )
    }

    /// The npm beside the home's Codex.
    fn npm_of(f: &Fixture) -> PathBuf {
        f.sb.bin()
            .join("npm")
            .join(keitora_test_home::exe_name("npm"))
    }

    /// The shell of the home's panes.
    const PANE_SHELL: &str = if cfg!(unix) { "zsh" } else { "cmd.exe" };

    /// The update line typed into a `cmd.exe` pane (on Unix, a `zsh` one): the npm beside the lane's Codex,
    /// quoted, its arguments, then the exit code echoed after it ran.
    #[test]
    fn a_cmd_pane_runs_the_update_line() {
        let f = fixture(&World::standard());
        let (b, fakes) = plain(&f);
        block_on(b.agent_update_run(CliKind::Codex)).unwrap();
        let want = update_line(&npm_of(&f), " install -g @openai/codex@latest");
        assert_eq!(fakes.pane.typed(), [(1, want)]);
    }

    /// An update that would run a program found on PATH (no npm beside the install) is
    /// refused before the pane opens: nothing typed, the run over.
    #[test]
    fn an_update_the_guard_refuses_leaves_the_pane_untouched() {
        let f = fixture(&World::standard());
        std::fs::remove_file(npm_of(&f)).unwrap();
        let (b, fakes) = plain(&f);
        let m = unavailable(block_on(b.agent_update_run(CliKind::Codex)));
        assert!(m.contains("runs a program found on PATH"), "{m}");
        assert!(fakes.pane.calls().is_empty(), "{:?}", fakes.pane.calls());
        assert_eq!(block_on(b.agent_updates_status()).unwrap().running, None);
    }

    /// A pane whose shell isn't one the update is written for is refused and closed; nothing typed.
    #[test]
    fn a_wrong_shell_is_refused() {
        let f = fixture(&World::standard());
        let fakes = Fakes::new(FakeLauncher::new(THREAD));
        *keitora_core::locks::lock(&fakes.pane.shell) = Ok(Some("pwsh.exe".into()));
        let b = backend(&f, &fakes, true);
        let e = block_on(b.agent_update_run(CliKind::Codex)).unwrap_err();
        assert!(matches!(e, BackendError::Failed(_)), "{e:?}");
        assert!(fakes.pane.typed().is_empty());
        assert!(fakes.pane.calls().contains(&Call::Kill(1)));
    }

    /// Without a server host there are no live flows: an update run is refused by name,
    /// before or after a pane is bound, and nothing is typed.
    #[test]
    fn without_a_host_an_update_run_is_refused_with_or_without_a_pane() {
        let f = fixture(&World::standard());
        let fakes = Fakes::new(FakeLauncher::new(THREAD));
        let parts = crate::real::tests::settings::parts(Arc::default());
        let cell = Arc::clone(&parts.pane);
        let home = home_of(&f);
        let tuning = crate::real::tests::agent_tuning(
            f.sb.root(),
            &home,
            crate::sessions::fake::quick_tuning(Arc::default()),
        );
        let b = Live::with_flow_parts(
            home,
            Arc::new(RecordingOpener::default()),
            parts,
            None,
            FlowParts {
                panes: Some(fakes.panes.clone()),
                launcher: fakes.launcher.clone(),
                reader: Some(Arc::clone(&fakes.reader)),
                app_env: None,
            },
            tuning,
        );
        let refused = "running an agent update runs only on the home's live lanes";
        assert_eq!(
            unavailable(block_on(b.agent_update_run(CliKind::Codex))),
            refused
        );
        let p: Arc<dyn UpdatePane> = fakes.pane.clone();
        assert!(cell.set(p).is_ok());
        assert_eq!(
            unavailable(block_on(b.agent_update_run(CliKind::Codex))),
            refused
        );
        assert!(fakes.pane.typed().is_empty());
    }

    /// The live sessions of a CLI are the home's running sessions whose worktree runs it;
    /// stopping them closes their panes (never terminating them) and hands them back.
    #[test]
    fn stop_closes_the_cli_s_sessions_and_hands_them_back() {
        let f = fixture(&World::standard());
        let (b, _host, _fakes) = on_sessions(&f);
        block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
        block_on(b.session_launch(PROJECT, MAIN, false)).unwrap();
        // No transcript for alpha: the import fails and alpha starts a fresh Codex.
        let out = block_on(b.transfer(
            PROJECT,
            "alpha",
            CliKind::Codex,
            keitora_surfaces::transfer::TransferMode::Transfer,
            None,
        ))
        .unwrap();
        assert!(matches!(out, ModelOutcome::Fresh { .. }), "{out:?}");
        let alpha = keitora_surfaces::agent_updates::UpdateSession {
            project: PROJECT.into(),
            worktree: "alpha".into(),
        };
        assert_eq!(
            block_on(b.agent_update_live_sessions(CliKind::Codex)).unwrap(),
            std::slice::from_ref(&alpha)
        );
        let stopped = block_on(b.agent_update_stop(CliKind::Codex)).unwrap();
        assert_eq!(stopped, std::slice::from_ref(&alpha));
        let hints = block_on(b.daemon_list_sessions()).unwrap();
        assert!(hints.iter().all(|h| h.worktree != "alpha"), "{hints:?}");
        assert!(block_on(b.agent_update_live_sessions(CliKind::Codex))
            .unwrap()
            .is_empty());
        let mut rx = b.subscribe();
        let restarted = block_on(b.agent_update_restart(CliKind::Codex)).unwrap();
        assert_eq!(restarted, std::slice::from_ref(&alpha));
        // The event the pane overlay store restarts the sessions from.
        let told: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            told.contains(&keitora_surfaces::Event::AgentUpdateRestart(
                keitora_surfaces::agent_updates::AgentSessionsEvent {
                    cli: CliKind::Codex,
                    keys: vec![alpha],
                }
            )),
            "{told:?}"
        );
        // Stopped, not terminated: a restart may launch it.
        block_on(b.session_restart(PROJECT, MAIN, false)).unwrap();
        block_on(b.session_launch(PROJECT, "alpha", false)).unwrap();
    }

    // ── The update pane on the home's server ─────────────────────────────────

    /// The home's update pane over a started fake host, its guard the backend's (on the
    /// same home), and the npm the home's Codex update runs.
    fn update_pane(
        f: &Fixture,
    ) -> (
        crate::flows::agent_update::AgentUpdatePane,
        Arc<FakeHost>,
        PathBuf,
        Arc<Live>,
    ) {
        use crate::sessions::SessionHost;
        let (b, _fakes) = plain(f);
        let host = Arc::new(FakeHost::default());
        host.start().unwrap();
        let pane = crate::flows::agent_update::AgentUpdatePane::new(
            host.clone(),
            host.clone(),
            Arc::clone(&b.state().guard),
            Vec::new(),
        );
        (pane, host, npm_of(f), b)
    }

    /// Its own pane in the user home, the panes' own shell, the vetted line typed then
    /// Enter, its history read, and closed by its generation only.
    #[test]
    fn the_home_update_pane_types_only_the_vetted_line() {
        let f = fixture(&World::standard());
        let (pane, host, npm, _b) = update_pane(&f);
        assert_eq!(pane.shell().unwrap(), None);
        let gen = pane.open(&f.sb.user().to_string_lossy()).unwrap();
        assert_eq!(gen, 1);
        assert_eq!(pane.shell().unwrap().as_deref(), Some(PANE_SHELL));
        let line = update_line(&npm, " install -g @openai/codex@latest");
        pane.type_line(gen, &line).unwrap();
        assert_eq!(host.sent(), [("p1".to_string(), line.clone())]);
        assert!(host.io_calls().contains(&"send-keys p1 Enter".to_string()));
        assert_eq!(
            pane.type_line(gen + 1, &line).unwrap_err(),
            "the update pane was replaced"
        );
        *keitora_core::locks::lock(&host.read_answer) = Some(Ok("done".into()));
        assert_eq!(pane.history(0).as_deref(), Some("done"));
        assert!(host.io_calls().contains(&"read p1 1".to_string()));
        pane.kill(gen + 1).unwrap();
        assert!(!host.calls().contains(&"close p1".to_string()));
        pane.kill(gen).unwrap();
        assert!(host.calls().contains(&"close p1".to_string()));
        assert_eq!(pane.history(10), None);
        assert_eq!(host.sent().len(), 1);
    }

    /// Enter failing after the update line was typed clears the typed line (Escape), so a
    /// retry doesn't type it twice; the line fails.
    #[test]
    fn a_failed_enter_clears_the_typed_update_line() {
        let f = fixture(&World::standard());
        let (pane, host, npm, _b) = update_pane(&f);
        let gen = pane.open(&f.sb.user().to_string_lossy()).unwrap();
        *keitora_core::locks::lock(&host.fail_key) = Some(crate::sessions::PaneKey::Enter);
        let line = update_line(&npm, " install -g @openai/codex@latest");
        assert!(pane.type_line(gen, &line).is_err());
        let io = host.io_calls();
        let typed = io
            .iter()
            .position(|c| c == &format!("send-text p1 {line}"))
            .unwrap();
        assert_eq!(
            io[typed + 1..],
            ["send-keys p1 Escape".to_string()],
            "{io:?}"
        );
    }

    /// A close that fails keeps the pane recorded (it still runs); the next open closes it
    /// first, so no pane is forgotten.
    #[test]
    fn a_failed_close_keeps_the_update_pane_until_it_closes() {
        use std::sync::atomic::Ordering;
        let f = fixture(&World::standard());
        let (pane, host, _npm, _b) = update_pane(&f);
        let home = f.sb.user().to_string_lossy().into_owned();
        let gen = pane.open(&home).unwrap();
        host.fail_close.store(true, Ordering::SeqCst);
        assert!(pane.close_existing().is_err());
        // Still recorded: its history reads.
        assert_eq!(pane.history(5).as_deref(), Some(""));
        // An open whose close of the old pane fails opens nothing.
        assert!(pane.open(&home).is_err());
        assert_eq!(host.panes().len(), 1);
        host.fail_close.store(false, Ordering::SeqCst);
        let next = pane.open(&home).unwrap();
        assert!(next > gen);
        assert!(host.calls().contains(&"close p1".to_string()));
        let ids: Vec<String> = host.panes().into_iter().map(|p| p.pane_id).collect();
        assert_eq!(ids, ["p2"]);
        pane.close_existing().unwrap();
        assert!(host.panes().is_empty());
        pane.close_existing().unwrap();
    }

    /// A line that isn't exactly the vetted shape, or whose program isn't the update's
    /// own, is never typed.
    #[test]
    fn the_home_update_pane_refuses_any_other_line() {
        let f = fixture(&World::standard());
        let (pane, host, npm, _b) = update_pane(&f);
        let gen = pane.open(&f.sb.user().to_string_lossy()).unwrap();
        let agy = f.sb.bin().join(keitora_test_home::exe_name("agy"));
        for line in [
            format!("\"{}\" install & del x", npm.display()),
            format!(
                "{} install & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%",
                npm.display()
            ),
            update_line(&npm, " install %PATH%"),
            update_line(&npm, " "),
            update_line(&npm, "install"),
            update_line(&agy, " install"),
            update_line(Path::new(&keitora_test_home::exe_name("npm")), " install"),
            "echo hi".to_string(),
        ] {
            assert!(pane.type_line(gen, &line).is_err(), "{line}");
        }
        assert!(host.sent().is_empty(), "{:?}", host.sent());
    }

    /// With a host, the backend's update pane is the home's own (a test's pane aside).
    #[test]
    fn a_backend_with_a_host_runs_updates_in_the_home_pane() {
        let f = fixture(&World::standard());
        let host = Arc::new(FakeHost::default());
        let parts = crate::real::tests::settings::parts(Arc::default());
        let cell = Arc::clone(&parts.pane);
        let home = home_of(&f);
        let tuning = crate::real::tests::agent_tuning(
            f.sb.root(),
            &home,
            crate::sessions::fake::quick_tuning(Arc::default()),
        );
        let b = Live::with_flow_parts(
            home,
            Arc::new(RecordingOpener::default()),
            parts,
            Some(crate::sessions::HostParts::of(host.clone())),
            FlowParts::production(crate::real::taskkill(
                &crate::real::HostEnv::for_tests().spawn,
            )),
            tuning,
        );
        block_on(b.wait_for_sessions()).unwrap();
        let pane = cell.get().expect("the home's update pane");
        let gen = pane.open(&f.sb.user().to_string_lossy()).unwrap();
        assert_eq!(pane.shell().unwrap().as_deref(), Some(PANE_SHELL));
        pane.kill(gen).unwrap();
        assert!(host.calls().iter().any(|c| c.starts_with("create ")));
    }

    // ── Drive sends, relaunches and swaps on a running lane ──────────────────

    use keitora_surfaces::drive::{DriveSwapAsk, SwapReport};

    /// The driven lane.
    const W: &str = "alpha";

    /// The `proj` store, writable, as the CLI opens it.
    fn drive_store(f: &Fixture) -> LocalStore {
        #[allow(clippy::disallowed_methods)] // the Test home's own DB, as the CLI writes it
        LocalStore::open(&f.sb.task_db("proj").to_string_lossy()).unwrap()
    }

    fn drive_get(f: &Fixture, id: i64) -> keitora_tasks::DriveRequest {
        LocalStore::open_read_only(&f.sb.task_db("proj").to_string_lossy())
            .unwrap()
            .drive_request_get(id)
            .unwrap()
            .unwrap()
    }

    /// Waits (bounded) until row `id` reads as `done` says.
    fn wait_row(
        f: &Fixture,
        id: i64,
        done: impl Fn(&keitora_tasks::DriveRequest) -> bool,
    ) -> keitora_tasks::DriveRequest {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let row = drive_get(f, id);
            if done(&row) {
                return row;
            }
            assert!(Instant::now() < until, "{row:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Row `id` once resolved (applied or refused).
    fn drive_row(f: &Fixture, id: i64) -> keitora_tasks::DriveRequest {
        wait_row(f, id, |r| r.status == "applied" || r.status == "refused")
    }

    /// Row `id` once it reads `status`.
    fn row_reads(f: &Fixture, id: i64, status: &str) -> keitora_tasks::DriveRequest {
        wait_row(f, id, |r| r.status == status)
    }

    /// Row `id` once noted with why it waits: its status and reason.
    fn drive_noted(f: &Fixture, id: i64) -> (String, String) {
        let row = wait_row(f, id, |r| !r.wait_reason.is_empty());
        (row.status, row.wait_reason)
    }

    /// File a `send` of `text` from `proj`, as `keitora send` does.
    fn file_send(f: &Fixture, text: &str, queue: bool) -> i64 {
        drive_store(f)
            .drive_request_add(
                "send",
                W,
                "proj",
                &serde_json::json!({ "text": text }),
                queue,
            )
            .unwrap()
            .id
    }

    fn file_kind(f: &Fixture, kind: &str, payload: serde_json::Value) -> i64 {
        drive_store(f)
            .drive_request_add(kind, W, "proj", &payload, false)
            .unwrap()
            .id
    }

    /// The prompts the server delivered to `alpha`'s agent.
    fn prompted(host: &FakeHost) -> Vec<String> {
        host.prompts().into_iter().map(|(_, t)| t).collect()
    }

    /// The `run`s the host saw.
    fn runs(host: &FakeHost) -> Vec<String> {
        host.calls()
            .into_iter()
            .filter(|c| c.starts_with("run "))
            .collect()
    }

    /// A launched, idle, driven `alpha` on a backend over the home's sessions.
    fn driven_lane(f: &Fixture) -> (Arc<Live>, Arc<FakeHost>) {
        let (b, host, _fakes) = on_sessions(f);
        block_on(b.session_launch(PROJECT, W, false)).unwrap();
        f.sb.write_hook("proj", W, keitora_surfaces::SessionState::Idle)
            .unwrap();
        f.sb.bind_drive("proj", "proj", W, 0).unwrap();
        (b, host)
    }

    #[test]
    fn a_drive_send_to_an_idle_lane_is_delivered_after_its_delivery_is_recorded() {
        let f = fixture(&World::standard());
        let (b, host) = driven_lane(&f);
        let id = file_send(&f, "run the tests", false);
        b.poll_sessions_once();
        let row = drive_row(&f, id);
        assert_eq!(row.status, "applied", "{}", row.reason);
        let result: serde_json::Value = serde_json::from_str(&row.result).unwrap();
        assert_eq!(result["awaiting_turn"], 1);
        assert_eq!(prompted(&host), ["run the tests"]);
        let delivery = drive_store(&f).drive_delivery_get(W).unwrap().unwrap();
        assert_eq!(delivery.awaiting_turn, Some(1));
    }

    #[test]
    fn a_second_send_waits_for_the_first_turn_to_start() {
        let f = fixture(&World::standard());
        let (b, host) = driven_lane(&f);
        let first = file_send(&f, "first", false);
        b.poll_sessions_once();
        assert_eq!(drive_row(&f, first).status, "applied");
        let second = file_send(&f, "second", true);
        b.poll_sessions_once();
        // The settle hold keeps it pending until the agent's hook writes again, with why.
        let (status, reason) = drive_noted(&f, second);
        assert_eq!(status, "pending");
        assert!(reason.contains("send settling"), "{reason}");
        assert!(!prompted(&host).contains(&"second".to_string()));
    }

    /// A queued send to a lane with no session is left for whoever runs one.
    #[test]
    fn a_queued_send_to_an_offline_lane_waits_for_its_session() {
        let f = fixture(&World::standard());
        let (b, host, _fakes) = on_sessions(&f);
        f.sb.bind_drive("proj", "proj", W, 0).unwrap();
        let queued = file_send(&f, "later", true);
        b.poll_sessions_once();
        std::thread::sleep(Duration::from_millis(300));
        let row = drive_get(&f, queued);
        assert_eq!(row.status, "pending", "{row:?}");
        assert!(prompted(&host).is_empty());
    }

    #[test]
    fn a_reset_relaunches_the_lane_and_a_wake_of_a_running_agent_is_already_awake() {
        let f = fixture(&World::standard());
        let (b, host) = driven_lane(&f);
        let reset = file_kind(&f, "reset", serde_json::json!({}));
        b.poll_sessions_once();
        let row = drive_row(&f, reset);
        assert_eq!(row.status, "applied", "{}", row.reason);
        assert!(row.result.contains(r#""provider":"#), "{}", row.result);
        assert_eq!(runs(&host).len(), 2, "launched, then relaunched");
        let wake = file_kind(&f, "wake", serde_json::json!({}));
        b.poll_sessions_once();
        let row = drive_row(&f, wake);
        assert_eq!(row.status, "applied", "{}", row.reason);
        assert!(row.result.contains("already_awake"), "{}", row.result);
    }

    #[test]
    fn a_reset_to_another_agent_switches_the_lane_and_names_its_provider() {
        let f = fixture(&World::standard());
        let (b, host) = driven_lane(&f);
        let reset = file_kind(&f, "reset", serde_json::json!({ "to": "codex" }));
        b.poll_sessions_once();
        let row = drive_row(&f, reset);
        assert_eq!(row.status, "applied", "{}", row.reason);
        let result: serde_json::Value = serde_json::from_str(&row.result).unwrap();
        assert_eq!(result["provider"], "codex", "{}", row.result);
        let codex =
            f.sb.bin()
                .join("npm")
                .join(keitora_test_home::exe_name("codex"));
        assert!(
            runs(&host)
                .last()
                .is_some_and(|r| r.starts_with(&format!("run p2 {}", codex.display()))),
            "{:?}",
            host.calls()
        );
    }

    #[test]
    fn a_reset_to_antigravity_switches_the_lane_to_it() {
        let f = fixture(&World::standard());
        let (b, host) = driven_lane(&f);
        let reset = file_kind(&f, "reset", serde_json::json!({ "to": "antigravity" }));
        b.poll_sessions_once();
        let row = drive_row(&f, reset);
        assert_eq!(row.status, "applied", "{}", row.reason);
        let result: serde_json::Value = serde_json::from_str(&row.result).unwrap();
        assert_eq!(result["provider"], "antigravity", "{}", row.result);
        let agy = f.sb.bin().join(keitora_test_home::exe_name("agy"));
        assert!(
            runs(&host)
                .last()
                .is_some_and(|r| r.starts_with(&format!("run p2 {}", agy.display()))),
            "{:?}",
            host.calls()
        );
    }

    #[test]
    fn a_wake_of_an_awake_lane_names_its_provider_and_keeps_the_awaited_turn() {
        let f = fixture(&World::standard());
        let (b, _host) = driven_lane(&f);
        let send = file_send(&f, "go", false);
        b.poll_sessions_once();
        assert_eq!(drive_row(&f, send).status, "applied");
        let wake = file_kind(&f, "wake", serde_json::json!({}));
        b.poll_sessions_once();
        let row = drive_row(&f, wake);
        assert_eq!(row.status, "applied", "{}", row.reason);
        let result: serde_json::Value = serde_json::from_str(&row.result).unwrap();
        assert_eq!(result["already_awake"], true);
        assert_eq!(result["provider"], "claude");
        let delivery = drive_store(&f).drive_delivery_get(W).unwrap().unwrap();
        assert_eq!(delivery.awaiting_turn, Some(1), "a no-op wake ends no turn");
    }

    #[test]
    fn a_wake_to_another_agent_of_an_awake_lane_is_refused() {
        let f = fixture(&World::standard());
        let (b, host) = driven_lane(&f);
        let wake = file_kind(&f, "wake", serde_json::json!({ "to": "codex" }));
        b.poll_sessions_once();
        let row = drive_row(&f, wake);
        assert_eq!(row.status, "refused");
        assert!(row.reason.contains("reset --to codex"), "{}", row.reason);
        assert_eq!(runs(&host).len(), 1, "never relaunched: {:?}", host.calls());
    }

    /// A wake of a lane the user terminated is left as filed: nothing runs, the lane stays
    /// terminated.
    #[test]
    fn a_wake_leaves_a_terminated_lane_as_filed() {
        let f = fixture(&World::standard());
        let (b, host) = driven_lane(&f);
        block_on(b.session_terminate(PROJECT, W)).unwrap();
        host.clear();
        let wake = file_kind(&f, "wake", serde_json::json!({}));
        b.poll_sessions_once();
        std::thread::sleep(Duration::from_millis(300));
        let row = drive_get(&f, wake);
        assert_eq!(row.status, "pending", "{row:?}");
        assert!(runs(&host).is_empty(), "{:?}", host.calls());
        let flags = crate::sessions::FlagStore::open(&f.sb.herdr_home())
            .0
            .load()
            .unwrap();
        assert!(flags.get("proj", W).terminated);
    }

    #[test]
    fn rows_an_earlier_run_left_in_flight_are_refused_even_with_nothing_pending() {
        let f = fixture(&World::standard());
        f.sb.bind_drive("proj", "proj", W, 0).unwrap();
        let lost = file_send(&f, "lost", false);
        assert!(drive_store(&f).drive_request_begin(lost).unwrap());
        let (b, _host, _fakes) = on_sessions(&f);
        let claims = b.state().home().drive_claims_file().unwrap();
        std::fs::create_dir_all(claims.parent().unwrap()).unwrap();
        std::fs::write(
            &claims,
            format!("{lost}\t{}\n", f.sb.task_db("proj").display()),
        )
        .unwrap();
        b.poll_sessions_once();
        let row = drive_row(&f, lost);
        assert_eq!(row.status, "refused");
        assert!(
            row.reason.contains("restarted before this finished"),
            "{}",
            row.reason
        );
    }

    /// A driven lane whose app confirms swaps (or not), with test-short timeouts.
    fn swap_lane(f: &Fixture, confirmer: bool, confirm: Duration, run: Duration) -> Arc<Live> {
        let (b, _host) = driven_lane(f);
        if confirmer {
            block_on(b.drive_swaps_confirmed_here()).unwrap();
        }
        b.state().drive_rt.swaps.set_timeouts(confirm, run);
        b
    }

    const LONG: Duration = Duration::from_secs(30);

    /// A cancel's text, as the app sends it.
    const CANCELLED: &str = "swap cancelled";

    /// File a swap to `to`, serve it, and wait for its ask (bounded).
    fn ask_swap(f: &Fixture, b: &Live, to: &str) -> (i64, DriveSwapAsk) {
        let mut rx = b.subscribe();
        let id = file_kind(f, "swap", serde_json::json!({ "to": to }));
        b.poll_sessions_once();
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            while let Ok(ev) = rx.try_recv() {
                if let keitora_surfaces::Event::DriveSwap(ask) = ev {
                    return (id, ask);
                }
            }
            assert!(Instant::now() < until, "no ask: {:?}", drive_get(f, id));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_confirmed_swap_waits_for_its_transfer_then_resolves_applied() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        let (id, ask) = ask_swap(&f, &b, "codex");
        assert_eq!(
            ask,
            DriveSwapAsk {
                request_id: id,
                project: PROJECT.into(),
                worktree: W.into(),
                driver: "proj".into(),
                to: CliKind::Codex,
            }
        );
        row_reads(&f, id, "pending_confirm");
        block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap();
        row_reads(&f, id, "running");
        block_on(b.drive_swap_report(PROJECT, id, SwapReport::Applied("Transferred.".into())))
            .unwrap();
        let row = drive_row(&f, id);
        assert_eq!(row.status, "applied", "{row:?}");
        assert_eq!(row.result, r#"{"provider":"codex"}"#);
        let e = block_on(b.drive_swap_report(PROJECT, id, SwapReport::Applied("again".into())))
            .unwrap_err();
        assert!(
            matches!(&e, BackendError::Unavailable(m) if m == keitora_surfaces::SWAP_NOT_WAITING),
            "{e:?}"
        );
        // The lane's slot is free again: a reset runs.
        let reset = file_kind(&f, "reset", serde_json::json!({}));
        b.poll_sessions_once();
        assert_eq!(drive_row(&f, reset).status, "applied");
    }

    /// A report that ends the swap takes its waiter out at once: one sent right after it,
    /// before the waiter thread has even recorded the row, is refused rather than accepted
    /// and dropped; and once the row reads settled the lane is free for the next swap.
    #[test]
    fn a_report_right_after_the_one_that_ended_the_swap_is_refused() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        for last in [
            SwapReport::Refused(CANCELLED.into()),
            SwapReport::Applied("Transferred.".into()),
        ] {
            let (id, _) = ask_swap(&f, &b, "codex");
            if matches!(last, SwapReport::Applied(_)) {
                block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap();
            }
            block_on(b.drive_swap_report(PROJECT, id, last.clone())).unwrap();
            for late in [
                SwapReport::Accepted,
                SwapReport::Refused(CANCELLED.into()),
                SwapReport::Applied("again".into()),
            ] {
                let e = block_on(b.drive_swap_report(PROJECT, id, late)).unwrap_err();
                assert!(
                    matches!(&e, BackendError::Unavailable(m) if m == keitora_surfaces::SWAP_NOT_WAITING),
                    "{e:?}"
                );
            }
            drive_row(&f, id);
        }
    }

    #[test]
    fn a_cancelled_or_failed_swap_resolves_refused_with_why() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        let (id, _) = ask_swap(&f, &b, "codex");
        block_on(b.drive_swap_report(PROJECT, id, SwapReport::Refused(CANCELLED.into()))).unwrap();
        let row = drive_row(&f, id);
        assert_eq!(
            (row.status.as_str(), row.reason.as_str()),
            ("refused", CANCELLED)
        );
        let (id, _) = ask_swap(&f, &b, "codex");
        block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap();
        block_on(b.drive_swap_report(
            PROJECT,
            id,
            SwapReport::Refused("Transfer cancelled.".into()),
        ))
        .unwrap();
        assert_eq!(drive_row(&f, id).reason, "Transfer cancelled.");
    }

    #[test]
    fn a_swap_confirmed_twice_is_refused() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        let (id, _) = ask_swap(&f, &b, "codex");
        block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap();
        block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap();
        assert_eq!(drive_row(&f, id).reason, "the swap was confirmed twice");
    }

    #[test]
    fn an_unanswered_swap_and_an_unfinished_transfer_time_out() {
        let f = fixture(&World::standard());
        let short = Duration::from_millis(300);
        let b = swap_lane(&f, true, short, LONG);
        let (id, _) = ask_swap(&f, &b, "codex");
        let row = drive_row(&f, id);
        assert_eq!(row.status, "refused");
        assert!(
            row.reason.starts_with(&format!(
                "swap was not confirmed in {} within",
                keitora_surfaces::brand::APP_NAME
            )),
            "{row:?}"
        );
        // A late confirm is refused: the app starts nothing.
        assert!(block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).is_err());

        b.state().drive_rt.swaps.set_timeouts(LONG, short);
        let (id, _) = ask_swap(&f, &b, "codex");
        block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap();
        let row = drive_row(&f, id);
        assert!(
            row.reason.starts_with("the transfer did not finish within"),
            "{row:?}"
        );
        assert!(row.reason.ends_with("check @alpha's pane"), "{row:?}");
    }

    /// A report that lands as the deadline passes is honoured or refused, never both: when
    /// it was accepted, the row says what it said.
    #[test]
    fn a_report_at_the_deadline_is_honoured_or_refused_never_dropped() {
        for _ in 0..5 {
            let f = fixture(&World::standard());
            let b = swap_lane(&f, true, Duration::from_millis(150), LONG);
            let (id, _) = ask_swap(&f, &b, "codex");
            std::thread::sleep(Duration::from_millis(140));
            let sent = block_on(b.drive_swap_report(PROJECT, id, SwapReport::Refused("no".into())));
            let row = drive_row(&f, id);
            match sent {
                Ok(()) => assert_eq!(row.reason, "no", "{row:?}"),
                Err(_) => assert!(row.reason.starts_with("swap was not confirmed"), "{row:?}"),
            }
        }
    }

    #[test]
    fn a_swap_with_no_app_to_confirm_it_is_refused_at_once() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, false, LONG, LONG);
        let id = file_kind(&f, "swap", serde_json::json!({ "to": "codex" }));
        b.poll_sessions_once();
        assert_eq!(
            drive_row(&f, id).reason,
            crate::flows::drive_swap::NO_CONFIRMER
        );
    }

    #[test]
    fn a_swap_to_the_lane_s_own_agent_or_on_a_busy_lane_is_refused() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        let id = file_kind(&f, "swap", serde_json::json!({ "to": "claude" }));
        b.poll_sessions_once();
        assert_eq!(drive_row(&f, id).reason, "@alpha is already on claude");
        let id = file_kind(&f, "swap", serde_json::json!({ "to": "agy" }));
        b.poll_sessions_once();
        assert!(
            drive_row(&f, id).reason.contains("antigravity"),
            "{:?}",
            drive_get(&f, id)
        );
        // While one swap holds the lane, a second is refused and a reset waits.
        let (first, _) = ask_swap(&f, &b, "codex");
        let second = file_kind(&f, "swap", serde_json::json!({ "to": "codex" }));
        b.poll_sessions_once();
        assert_eq!(
            drive_row(&f, second).reason,
            "another reset, swap or wake is in progress for @alpha"
        );
        let reset = file_kind(&f, "reset", serde_json::json!({}));
        b.poll_sessions_once();
        let (status, reason) = drive_noted(&f, reset);
        assert_eq!(status, "pending");
        assert!(!reason.is_empty());
        block_on(b.drive_swap_report(PROJECT, first, SwapReport::Refused("no".into()))).unwrap();
        drive_row(&f, first);
    }

    /// An `Accepted` for a lane the backend sees transferring (a transfer the user started)
    /// is refused, and so is the row: the swap never adopts the user's transfer.
    #[test]
    fn a_confirm_while_the_lane_transfers_is_refused() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        let (id, _) = ask_swap(&f, &b, "codex");
        let held = b.state().transfers.begin_owned(PROJECT, W).unwrap();
        let e = block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap_err();
        let want = "a transfer or switch is in progress for @alpha";
        assert!(
            matches!(&e, BackendError::Unavailable(m) if m == want),
            "{e:?}"
        );
        assert_eq!(drive_row(&f, id).reason, want);
        drop(held);
    }

    /// A confirm for a row that left `pending_confirm` meanwhile (expired, or resolved by
    /// another pass) is refused before the app starts a transfer for it.
    #[test]
    fn a_confirm_for_a_row_resolved_meanwhile_starts_nothing() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        let (id, _) = ask_swap(&f, &b, "codex");
        row_reads(&f, id, "pending_confirm");
        let expired = "expired: the confirm wasn't answered in time";
        drive_store(&f)
            .drive_request_resolve(id, "refused", expired, "")
            .unwrap();
        let e = block_on(b.drive_swap_report(PROJECT, id, SwapReport::Accepted)).unwrap_err();
        assert!(
            matches!(&e, BackendError::Unavailable(m) if m == keitora_surfaces::SWAP_NOT_WAITING),
            "{e:?}"
        );
        assert_eq!(drive_row(&f, id).reason, expired, "the expiry stands");
    }

    /// Stopping the backend answers the driver at once.
    #[test]
    fn stopping_the_backend_refuses_a_waiting_swap() {
        let f = fixture(&World::standard());
        let b = swap_lane(&f, true, LONG, LONG);
        let (id, _) = ask_swap(&f, &b, "codex");
        drop(b);
        let row = drive_row(&f, id);
        assert_eq!(row.reason, crate::flows::drive_serve::LEFTOVER, "{row:?}");
    }
}
