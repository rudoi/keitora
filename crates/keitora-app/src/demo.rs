//! The `--demo <surface>:<variant>` setups: a banner or overlay put into a screenshot's
//! state through the mock backend's hooks and the app's own stores, never by drawing
//! anything the app wouldn't draw itself.
//!
//! A demo runs in up to four phases, each followed by a settle (the screenshot redraws a
//! frame at a time, the tests run the executor), so the events a phase sends reach the
//! stores before the next phase reads them:
//! 1. [`seed`]: the mock hooks (update status and phase, agent entries, run outcomes,
//!    recovery, armed failures and delays).
//! 2. [`act`]: what the user would do (install, open an overlay, focus the rail).
//! 3. [`advance`]: mock script steps run at once, so a held transfer lands in its phase
//!    (pane overlay demos; their scripts hang there, so the running driver can't move on).
//! 4. Once [`sampler_ready`], [`sample`]: a full sparkline at once (perf demos only).
//! 5. [`arrange`]: the perf overlay's collapse and expansion.

use std::time::Duration;

use gpui_kit::{App, Entity, Window};
use keitora_demo::{ActionKind, Demo as DemoWorld};
use keitora_surfaces::agent_updates::{
    AgentUpdateEntry, AgentUpdateState, InstallKind, RunOutcome,
};
use keitora_surfaces::updates::{UpdatePhase, UpdateProgress};
use keitora_surfaces::{
    CliKind, DaemonRecovery, RecoveryItemState, RecoveryPhase, RecoveryQueueItem,
};

use crate::focus::FocusShell;
use crate::updates;
use keitora_demo::TransferScript;
use keitora_surfaces::transfer::{TransferMode, TransferOutcome, TransferPhase};

/// A banner or overlay set up before a screenshot (`--demo <surface>:<variant>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Demo {
    pub surface: DemoSurface,
    pub variant: DemoVariant,
}

/// What a `--demo` shows.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoSurface {
    /// The banner stack under the TopBar.
    Banner,
    /// The perf overlay over the body.
    Perf,
    /// The keybinding help.
    Help,
    /// The shown pane's overlays (drive banner, update hint, transfer overlay).
    Overlay,
    /// A keyboard stop with the keyboard on it, its focus ring showing.
    Keys,
}

/// The state a `--demo` sets its surface in.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoVariant {
    /// The app update offered.
    Update,
    /// The app update downloading, half done.
    UpdateBusy,
    /// The app update's install failed.
    UpdateError,
    /// An agent CLI update with an Update button.
    Agent,
    /// An agent CLI update with only a guidance command to copy.
    AgentGuidance,
    /// The row an agent update run's outcome leaves.
    AgentOutcome,
    /// Recovery resuming sessions.
    Recovery,
    /// Recovery paused after repeated failures.
    RecoveryPaused,
    /// Recovery waiting for memory headroom.
    RecoveryHeadroom,
    /// Recovery, the app update and an agent update at once.
    Stack,
    /// The overlay open with a full sparkline.
    Open,
    /// The overlay with a project collapsed and a worktree and Other expanded.
    Expanded,
    /// A driven pane with nothing pending.
    Drive,
    /// A driven pane whose driver is deciding two prompts.
    DriveDeciding,
    /// A paused drive that took over from another driver.
    DrivePaused,
    /// A prompt the driver escalated to the human.
    DriveEscalated,
    /// The launched CLI sits on its update screen.
    UpdatePrompt,
    /// The CLI was updated while the pane was away.
    UpdateRestart,
    /// A Claude to Codex import, held at its importing phase.
    Transfer,
    /// An import done, the new CLI starting.
    TransferRestarting,
    /// A switch waiting for the backend.
    Switching,
    /// The rail, the keyboard on the first group's toggle.
    Rail,
    /// A toast with an action, the keyboard on it.
    Toast,
}

impl Demo {
    /// Every demo, in the order the screenshots are listed.
    pub const ALL: [Demo; 27] = [
        Demo::of(DemoSurface::Banner, DemoVariant::Update),
        Demo::of(DemoSurface::Banner, DemoVariant::UpdateBusy),
        Demo::of(DemoSurface::Banner, DemoVariant::UpdateError),
        Demo::of(DemoSurface::Banner, DemoVariant::Agent),
        Demo::of(DemoSurface::Banner, DemoVariant::AgentGuidance),
        Demo::of(DemoSurface::Banner, DemoVariant::AgentOutcome),
        Demo::of(DemoSurface::Banner, DemoVariant::Recovery),
        Demo::of(DemoSurface::Banner, DemoVariant::RecoveryPaused),
        Demo::of(DemoSurface::Banner, DemoVariant::RecoveryHeadroom),
        Demo::of(DemoSurface::Banner, DemoVariant::Stack),
        Demo::of(DemoSurface::Perf, DemoVariant::Open),
        Demo::of(DemoSurface::Perf, DemoVariant::Expanded),
        Demo::of(DemoSurface::Help, DemoVariant::Open),
        Demo::of(DemoSurface::Overlay, DemoVariant::Drive),
        Demo::of(DemoSurface::Overlay, DemoVariant::DriveDeciding),
        Demo::of(DemoSurface::Overlay, DemoVariant::DrivePaused),
        Demo::of(DemoSurface::Overlay, DemoVariant::DriveEscalated),
        Demo::of(DemoSurface::Overlay, DemoVariant::UpdatePrompt),
        Demo::of(DemoSurface::Overlay, DemoVariant::UpdateRestart),
        Demo::of(DemoSurface::Overlay, DemoVariant::Transfer),
        Demo::of(DemoSurface::Overlay, DemoVariant::TransferRestarting),
        Demo::of(DemoSurface::Overlay, DemoVariant::Switching),
        Demo::of(DemoSurface::Overlay, DemoVariant::Stack),
        Demo::of(DemoSurface::Keys, DemoVariant::Rail),
        Demo::of(DemoSurface::Keys, DemoVariant::Transfer),
        Demo::of(DemoSurface::Keys, DemoVariant::Update),
        Demo::of(DemoSurface::Keys, DemoVariant::Toast),
    ];

    const fn of(surface: DemoSurface, variant: DemoVariant) -> Demo {
        Demo { surface, variant }
    }

    /// `surface:variant`, as the flag takes it (each part its kebab-case name).
    pub fn name(self) -> String {
        use clap::ValueEnum as _;
        let name = |v: Option<clap::builder::PossibleValue>| {
            v.expect("no demo part is skipped").get_name().to_string()
        };
        format!(
            "{}:{}",
            name(self.surface.to_possible_value()),
            name(self.variant.to_possible_value())
        )
    }

    /// The demo named `surface:variant`; only the pairs in [`Demo::ALL`] exist.
    pub fn parse(v: &str) -> Result<Demo, String> {
        Demo::ALL
            .into_iter()
            .find(|d| d.name() == v)
            .ok_or_else(|| {
                let names: Vec<String> = Demo::ALL.iter().map(|d| d.name()).collect();
                format!("an unknown demo (one of {})", names.join(", "))
            })
    }
}

/// The release the update demos offer.
pub const UPDATE_VERSION: &str = "0.6.0";
pub const UPDATE_URL: &str = "https://example.com/releases/0.6.0";
/// Perf samples the perf demos take at once: a full sparkline (every history slot).
pub const PERF_SAMPLES: usize = keitora_surfaces::perf::HISTORY_LEN;
/// Long enough that the busy demo's download never finishes.
const FOREVER: Duration = Duration::from_secs(3600);

fn available(
    cli: CliKind,
    installed: &str,
    latest: &str,
    command: Option<&str>,
) -> AgentUpdateEntry {
    AgentUpdateEntry {
        state: AgentUpdateState::Available {
            installed: installed.into(),
            latest: latest.into(),
            command: command.map(str::to_string),
        },
        installed: Some(installed.into()),
        latest: Some(latest.into()),
        command: command.map(str::to_string),
        ..AgentUpdateEntry::unchecked(cli)
    }
}

fn recovery(phase: RecoveryPhase, reason: &str) -> DaemonRecovery {
    DaemonRecovery {
        phase,
        reason: Some(reason.into()),
        ..DaemonRecovery::healthy()
    }
}

fn resuming() -> DaemonRecovery {
    DaemonRecovery {
        total: 3,
        resumed: 1,
        ..recovery(RecoveryPhase::Resuming, "herdr server exited")
    }
}

fn claude_available() -> AgentUpdateEntry {
    available(CliKind::Claude, "2.0.9", "2.1.0", Some("claude update"))
}

/// The import the transfer demos hold: its phases up to importing, then no end.
fn held_import() -> TransferScript {
    TransferScript {
        steps: vec![
            (1, TransferPhase::Preflight, None),
            (1, TransferPhase::StartingCodex, None),
            (
                1,
                TransferPhase::Importing,
                Some("Imported 12 of 40 turns".into()),
            ),
        ],
        end: None,
        end_wait: 1,
    }
}

/// Steps the held transfer scripts take to their held phase.
const HELD_STEPS: u32 = 3;

/// The pane overlay demos' mock hooks.
fn seed_overlay(demo: Demo, mock: &DemoWorld) {
    use DemoVariant::*;
    let ok = |r: Result<(), keitora_surfaces::BackendError>| {
        if let Err(e) = r {
            eprintln!("keitora-app: a demo seed failed: {e}");
        }
    };
    match demo.variant {
        Drive => ok(mock.update_drive("my-game", "alpha", |v| v.pending.clear())),
        DrivePaused => {
            ok(futures::executor::block_on(mock.keitora().sessions.drive(
                "my-game",
                "alpha",
                keitora_surfaces::drive::DriveAction::Pause { paused: true },
            ))
            .map(drop));
            ok(mock.update_drive("my-game", "alpha", |v| {
                v.pending.clear();
                v.forced_from = Some("charlie".into());
            }));
        }
        DriveEscalated => ok(mock.set_drive_session(
            "my-game",
            "alpha",
            false,
            Some("needs prod credentials".into()),
        )),
        UpdatePrompt => mock.agent_update_prompt("my-game", "main", CliKind::Claude),
        UpdateRestart => {
            if let Err(e) = futures::executor::block_on(
                mock.keitora()
                    .agent_updates
                    .agent_update_restart(CliKind::Claude),
            ) {
                eprintln!("keitora-app: a demo seed failed: {e}");
            }
        }
        Transfer => mock.set_transfer_script(held_import()),
        TransferRestarting => {
            mock.set_transfer_script(TransferScript {
                steps: Vec::new(),
                end: Some(Ok(TransferOutcome::Imported {
                    thread_id: "mock-thread-1".into(),
                })),
                end_wait: 1,
            });
            mock.delay(ActionKind::SessionRestart, FOREVER);
        }
        Switching => mock.set_transfer_script(TransferScript {
            steps: Vec::new(),
            end: None,
            end_wait: 1,
        }),
        Stack => mock.agent_update_prompt("my-game", "alpha", CliKind::Codex),
        _ => {}
    }
}

/// The pane overlay demos' acts: show the lane, re-read activity, start the transfer.
fn act_overlay(demo: Demo, shell: &Entity<FocusShell>, cx: &mut App) {
    use DemoVariant::*;
    let rail = shell.read(cx).rail().clone();
    let lane = match demo.variant {
        Drive | DriveDeciding | DrivePaused | DriveEscalated | Stack => Some("alpha"),
        UpdateRestart => Some("bravo"),
        _ => None,
    };
    rail.update(cx, |r, cx| {
        // The paused flag lives on the activity row, which only the poll reads.
        r.poll_activity_now(cx);
        if let Some(lane) = lane {
            r.select_lane("my-game", lane, cx);
        }
    });
    let begin = match demo.variant {
        Transfer | TransferRestarting => Some((CliKind::Codex, TransferMode::Transfer)),
        Switching => Some((CliKind::Antigravity, TransferMode::Switch)),
        _ => None,
    };
    if let Some((to, mode)) = begin {
        crate::pane_overlay_store::store(cx)
            .update(cx, |s, cx| s.begin("my-game", "main", to, mode, None, cx));
    }
}

/// The keyboard demos: a key press puts the window in keyboard mode, so the focused stop
/// draws its focus ring (`focus_visible`), as after real keyboard navigation. Tab from
/// the rail's root reaches the top row's +, then the first group's toggle; the transfer
/// overlay takes the keyboard to its Cancel itself; the update banner's demo puts it where F6
/// lands in the banners, the toast's on the action of a toast it raises.
fn act_keys(
    variant: DemoVariant,
    shell: &Entity<FocusShell>,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    fn key(k: &'static str) -> Result<gpui_kit::Keystroke, String> {
        gpui_kit::Keystroke::parse(k).map_err(|_| format!("bad keystroke {k:?}"))
    }
    /// Give `h` the keyboard, then press Shift (a key that types nothing), so it shows its
    /// focus ring.
    fn focus_by_key(
        h: &gpui_kit::FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String> {
        window.focus(h, cx);
        window.dispatch_keystroke(key("shift")?, cx);
        Ok(())
    }
    match variant {
        DemoVariant::Rail => {
            let rail = shell.read(cx).rail().read(cx).focus_handle().clone();
            window.focus(&rail, cx);
            window.dispatch_keystroke(key("tab")?, cx);
            window.dispatch_keystroke(key("tab")?, cx);
        }
        DemoVariant::Update => {
            let landing = shell
                .read(cx)
                .banners()
                .clone()
                .update(cx, |b, cx| b.landing(cx))
                .ok_or("no banner button to focus")?;
            focus_by_key(&landing, window, cx)?;
        }
        DemoVariant::Toast => {
            crate::toast::show_with(
                cx,
                crate::toast::Toast::error("Resume failed: the daemon is restarting")
                    .action("Retry"),
                crate::toast::Handlers::on_action(|_, _| {}),
            );
            let landing = crate::toast::layer(cx)
                .read(cx)
                .landing()
                .ok_or("no toast button to focus")?;
            focus_by_key(&landing, window, cx)?;
        }
        _ => {
            // On the rail, which takes no text (the pane would type it); the transfer then
            // moves the keyboard to its Cancel.
            let rail = shell.read(cx).rail().read(cx).focus_handle().clone();
            focus_by_key(&rail, window, cx)?;
            act_overlay(
                Demo {
                    surface: DemoSurface::Overlay,
                    variant,
                },
                shell,
                cx,
            );
        }
    }
    Ok(())
}

/// Phase 3: run the held transfer to its phase at once.
pub fn advance(demo: Demo, mock: &DemoWorld) {
    if !matches!(demo.surface, DemoSurface::Overlay | DemoSurface::Keys) {
        return;
    }
    match demo.variant {
        DemoVariant::Transfer => mock.step_scripts(HELD_STEPS),
        DemoVariant::TransferRestarting | DemoVariant::Switching => mock.step_scripts(1),
        _ => {}
    }
}

/// Phase 1: the mock hooks.
pub fn seed(demo: Demo, mock: &DemoWorld) {
    use DemoVariant::*;
    let offer = || mock.set_update_available(UPDATE_VERSION, UPDATE_URL);
    if (demo.surface, demo.variant) == (DemoSurface::Keys, Update) {
        return offer();
    }
    if matches!(demo.surface, DemoSurface::Overlay | DemoSurface::Keys) {
        return seed_overlay(demo, mock);
    }
    if demo.surface != DemoSurface::Banner {
        return;
    }
    match demo.variant {
        Update => offer(),
        UpdateBusy => {
            offer();
            mock.set_update_phase(
                UpdatePhase::Downloading,
                Some(UpdateProgress {
                    downloaded: 20_000_000,
                    total: Some(40_000_000),
                }),
            );
            mock.delay(ActionKind::UpdateDownload, FOREVER);
        }
        UpdateError => {
            offer();
            mock.fail_next(ActionKind::UpdateDownload);
        }
        Agent => mock.set_agent_update(claude_available()),
        AgentGuidance => mock.set_agent_update(AgentUpdateEntry {
            install_kind: Some(InstallKind::Unknown),
            guidance: Some("npm install -g codex@latest".into()),
            ..available(CliKind::Codex, "0.40.0", "0.41.0", None)
        }),
        AgentOutcome => mock.finish_agent_run(
            CliKind::Claude,
            RunOutcome::Updated {
                from: Some("2.0.9".into()),
                to: "2.1.0".into(),
            },
        ),
        Recovery => mock.set_recovery(resuming()),
        RecoveryPaused => mock.set_recovery(DaemonRecovery {
            queue: vec![RecoveryQueueItem {
                project: "proj".into(),
                worktree: "alpha".into(),
                state: RecoveryItemState::Suspended,
            }],
            can_resume_now: true,
            ..recovery(
                RecoveryPhase::Paused,
                "Recovery paused after repeated failures",
            )
        }),
        RecoveryHeadroom => mock.set_recovery(DaemonRecovery {
            can_resume_now: true,
            ..recovery(RecoveryPhase::AwaitHeadroom, "Waiting for memory headroom")
        }),
        Stack => {
            mock.set_recovery(resuming());
            offer();
            mock.set_agent_update(claude_available());
        }
        _ => {}
    }
}

/// Phase 2: what the user does once the seeds landed.
pub fn act(
    demo: Demo,
    shell: &Entity<FocusShell>,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    match (demo.surface, demo.variant) {
        (DemoSurface::Banner, DemoVariant::UpdateBusy | DemoVariant::UpdateError) => {
            updates::store(cx).update(cx, |s, cx| s.install(cx));
        }
        (DemoSurface::Perf, _) => {
            if shell.read(cx).perf_overlay().is_none() {
                shell.update(cx, |s, cx| s.toggle_perf(cx));
            }
        }
        (DemoSurface::Help, _) => {
            let rail = shell.read(cx).rail().read(cx).focus_handle().clone();
            window.focus(&rail, cx);
            shell.update(cx, |s, cx| s.open_help(window, cx));
            if shell.read(cx).help_overlay().is_none() {
                return Err("the help did not open".into());
            }
        }
        (DemoSurface::Banner, _) => {}
        (DemoSurface::Overlay, _) => act_overlay(demo, shell, cx),
        (DemoSurface::Keys, variant) => act_keys(variant, shell, window, cx)?,
    }
    Ok(())
}

/// Whether the demo waits for the sampler and takes [`PERF_SAMPLES`] at once.
pub fn samples(demo: Demo) -> bool {
    demo.surface == DemoSurface::Perf
}

/// The perf lease's subscribe has landed, so samples can be taken.
pub fn sampler_ready(mock: &DemoWorld) -> bool {
    mock.perf_active()
}

/// Phase 3: a full sparkline at once.
pub fn sample(mock: &DemoWorld) {
    mock.perf_sample_now(PERF_SAMPLES);
}

/// Phase 4: collapse the second project and expand the first worktree and Other.
pub fn arrange(demo: Demo, shell: &Entity<FocusShell>, cx: &mut App) -> Result<(), String> {
    if (demo.surface, demo.variant) != (DemoSurface::Perf, DemoVariant::Expanded) {
        return Ok(());
    }
    let perf = shell
        .read(cx)
        .perf_overlay()
        .cloned()
        .ok_or("the perf overlay is not open")?;
    perf.update(cx, |p, cx| p.demo_expand(cx))
}
