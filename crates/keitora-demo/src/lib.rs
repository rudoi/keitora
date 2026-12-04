//! The Demo world, for the demo run, screenshots, perf runs and tests.
//!
//! [`Demo`]: a deterministic world loaded from a [`Scenario`] (JSON fixtures under
//! `fixtures/`, or the generated `large` one): state and scripted timing, with failure and
//! delay knobs, a cold project switch and an action log. Its refusals come from the shared
//! rules (`keitora_tasks::rules`, `keitora_surfaces::rules`), never copies.
//!
//! It implements every Surface of `keitora-surfaces` (one file each under `surface/`),
//! hands them out as one handle ([`Demo::keitora`]), and runs that crate's contract
//! suites in its own tests.
//!
//! [`panes::demo_feed`]: the Demo world's sessions as a pane feed.
//!
//! No GPUI dependency.

pub mod folders;
pub mod mock;
pub mod mock_diff;
mod mock_settings;
pub mod panes;
pub mod scenario;
mod world_scenario;

pub use mock::{
    default_preview, Action, ActionKind, Demo, LoggedAction, TransferScript, TypedPrompt,
    CLAIM_TICKS, DOWNLOAD_STEP, DOWNLOAD_STEPS, DOWNLOAD_TOTAL, MOCK_CURRENT_VERSION,
    PERF_FIRST_SAMPLE_STEPS, PERF_SAMPLE_STEPS, SCRIPT_STEP, TICK_MS,
};
pub use scenario::{shape, Scenario, Shape, SCENARIOS};

/// The mock under every Surface's contract.
#[cfg(test)]
mod mock_contract {
    use std::sync::Arc;

    use keitora_surfaces::agent_updates::{AgentUpdateEntry, AgentUpdateState, RunOutcome};
    use keitora_surfaces::transfer::TransferPhase;
    use keitora_surfaces::CliKind;

    use crate::mock::MOCK_THREAD;
    use crate::Demo;
    use keitora_surfaces::contract::{FakeCodexScript, FakePanes, Subject, Until, World};
    use keitora_surfaces::{Event, ManualTimer};

    /// The most script steps a run runs before it gives up.
    const MAX_STEPS: u32 = 500;

    /// The mock loaded with `world`, its Codex with an update to run.
    fn mock(world: &World) -> Subject {
        let timer = Arc::new(ManualTimer::new());
        let mock = Arc::new(Demo::new(crate::Scenario::from_world(world), timer));
        mock.set_agent_update(AgentUpdateEntry {
            state: AgentUpdateState::Available {
                installed: "1.0.0".into(),
                latest: "1.1.0".into(),
                command: Some("npm install -g @openai/codex@latest".into()),
            },
            installed: Some("1.0.0".into()),
            latest: Some("1.1.0".into()),
            command: Some("npm install -g @openai/codex@latest".into()),
            ..AgentUpdateEntry::unchecked(CliKind::Codex)
        });
        let keitora = mock.keitora();
        let rx = std::sync::Mutex::new(keitora.subscribe());
        let m = || Arc::clone(&mock);
        let (writer, editor, crasher, stepper) = (m(), m(), m(), m());
        let (ticker, typed, finisher, seeder, saved) = (m(), m(), m(), m(), m());
        Subject {
            keitora,
            keep: Box::new(()),
            set_hook: Box::new(move |key, worktree, state| {
                writer.set_session(key, worktree, state).unwrap()
            }),
            set_task_title: Box::new(move |key, id, title| {
                editor.edit_task_title(key, id, title).unwrap()
            }),
            tick: Box::new(|| {}),
            crash_server: Some(Box::new(move |starved| crasher.crash_server(starved))),
            step_recovery: Box::new(move || stepper.tick()),
            codex: FakeCodexScript {
                thread_id: MOCK_THREAD.into(),
                hold_at_importing: false,
                release: Box::new(|| {}),
            },
            panes: FakePanes {
                handoffs: Box::new(move || typed.handoffs_typed()),
                update_lines: Box::new(|| None),
            },
            finish_run: Box::new(move |cli, code| {
                let outcome = if code == 0 {
                    RunOutcome::Unchanged { version: None }
                } else {
                    RunOutcome::Failed { code, hint: None }
                };
                finisher.finish_agent_run(cli, outcome);
            }),
            run_until: Box::new(move |until| {
                let seen = |phase: TransferPhase| {
                    let mut rx = rx.lock().unwrap();
                    std::iter::from_fn(|| rx.try_recv().ok())
                        .any(|e| matches!(e, Event::TransferProgress(p) if p.phase == phase))
                };
                match until {
                    Until::Steps(n) => ticker.step_scripts(n),
                    Until::Settled => {
                        for _ in 0..MAX_STEPS {
                            if ticker.transfers_in_flight() == 0 {
                                return;
                            }
                            ticker.step_scripts(1);
                        }
                    }
                    Until::Phase(phase) => {
                        for _ in 0..MAX_STEPS {
                            ticker.step_scripts(1);
                            if seen(phase) {
                                return;
                            }
                        }
                    }
                }
            }),
            seed_drive: Box::new(move |key, driver, driven, pending| {
                seeder.add_drive(key, driver, driven, pending).unwrap()
            }),
            saved: Box::new(move || saved.saved()),
            herdr_fixture: Box::new(|| "D:/scratch/herdr.exe".to_string()),
        }
    }

    keitora_surfaces::sessions_contract!(mock);
    keitora_surfaces::tasks_contract!(mock);
    keitora_surfaces::projects_contract!(mock);
    keitora_surfaces::diff_contract!(mock);
    keitora_surfaces::settings_contract!(mock);
    keitora_surfaces::agent_updates_contract!(mock);
    keitora_surfaces::perf_contract!(mock);
}

/// The mock's updater simulation under the updater contract suite.
#[cfg(test)]
mod mock_updates_contract {
    use std::sync::Arc;

    use crate::Demo;
    use keitora_surfaces::contract::{ImmediateTimer, UpdatesSubject};

    fn mock() -> UpdatesSubject {
        let mock = Arc::new(Demo::named("normal", Arc::new(ImmediateTimer)).unwrap());
        let publisher = Arc::clone(&mock);
        UpdatesSubject {
            updates: mock,
            keep: Box::new(()),
            publish_newer: Box::new(move || {
                publisher.set_update_available("0.6.0", "https://example.com/releases/0.6.0");
                "0.6.0".to_string()
            }),
        }
    }

    keitora_surfaces::updates_contract!(mock);
}
