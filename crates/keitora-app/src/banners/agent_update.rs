//! The agent CLI update banner's rules (`src/lib/agentUpdates.ts`, the banner's part): the
//! banner's rows, the Update button's disabled reason and an update run's outcome copy; the
//! settings section's lines and the update dialog's steps. The wire types are in
//! `keitora_surfaces::agent_updates`.

use crate::banners::update::BannerTone;
use keitora_surfaces::format::plural;
use keitora_surfaces::providers::{cli_title, ByCli};
use keitora_surfaces::types::{CliKind, RecoveryPhase, CLI_KINDS};

use keitora_surfaces::agent_updates::{
    AgentUpdateEntry, AgentUpdateState, AgentUpdatesSnapshot, InstallKind, RunOutcome, RunPlan,
    UpdateSession,
};

/// "Later" choices for this run, by CLI: the version the user put off. A newer release
/// shows the row again.
pub type LaterMap = ByCli<Option<String>>;

/// One CLI's row in the banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentBannerRow {
    pub cli: CliKind,
    pub latest: String,
    pub text: String,
    /// The update can run from Keitora (there is a command).
    pub can_run: bool,
    /// A copyable command for the user's own terminal when Keitora can't run one.
    pub guidance: Option<String>,
    /// Shown with the guidance when Keitora can't run the update itself.
    pub guidance_note: Option<String>,
}

/// One row per CLI with an update available that the user neither skipped nor put off
/// until later this run, in provider display order.
pub fn banner_rows(
    snapshot: Option<&AgentUpdatesSnapshot>,
    later: &LaterMap,
) -> Vec<AgentBannerRow> {
    let Some(snapshot) = snapshot else {
        return Vec::new();
    };
    CLI_KINDS
        .into_iter()
        .filter_map(|cli| {
            let entry = snapshot.agents.get(&cli)?;
            let AgentUpdateState::Available {
                installed,
                latest,
                command,
            } = &entry.state
            else {
                return None;
            };
            if later.get(cli).as_deref() == Some(latest.as_str()) {
                return None;
            }
            let can_run = command.is_some();
            Some(AgentBannerRow {
                cli,
                latest: latest.clone(),
                text: format!(
                    "{} {latest} is available (you have {installed})",
                    cli_title(cli)
                ),
                can_run,
                guidance: if can_run {
                    None
                } else {
                    entry.guidance.clone()
                },
                guidance_note: (!can_run).then(|| guidance_note(cli, entry.install_kind)),
            })
        })
        .collect()
}

fn guidance_note(cli: CliKind, kind: Option<InstallKind>) -> String {
    match kind {
        None | Some(InstallKind::Unknown) => format!(
            "Keitora couldn't tell how {} was installed. Run this in your own terminal:",
            cli_title(cli)
        ),
        Some(_) => "Run this in your own terminal:".to_string(),
    }
}

/// Why the row's Update button is disabled, or `None` when it can run.
pub fn update_disabled_reason(row: &AgentBannerRow, recovery: RecoveryPhase) -> Option<String> {
    if !row.can_run {
        return Some(format!(
            "Keitora can't update this {} install itself",
            cli_title(row.cli)
        ));
    }
    if recovery != RecoveryPhase::Healthy {
        return Some("Wait for session recovery to finish".to_string());
    }
    None
}

/// What an update run's outcome says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutcomeCopy {
    pub text: String,
    pub tone: BannerTone,
    /// Offer "restart {cli} sessions".
    pub can_restart: bool,
}

/// What an update run's outcome says, in the dialog and (for `Updated`) the banner.
pub fn run_outcome_copy(cli: CliKind, outcome: &RunOutcome) -> OutcomeCopy {
    let name = cli_title(cli);
    match outcome {
        RunOutcome::Updated { to, .. } => OutcomeCopy {
            text: format!(
                "{name} updated to {to} — running sessions keep the old version until restarted"
            ),
            tone: BannerTone::Info,
            can_restart: true,
        },
        RunOutcome::Unchanged { version } => OutcomeCopy {
            text: match version {
                Some(v) => format!("The update finished but {name} is still {v}"),
                None => format!("The update finished but {name}'s version didn't change"),
            },
            tone: BannerTone::Info,
            can_restart: false,
        },
        RunOutcome::Failed { code, hint } => OutcomeCopy {
            text: match hint {
                Some(h) => format!("The update failed (exit {code}): {h}"),
                None => format!("The update failed (exit {code})"),
            },
            tone: BannerTone::Error,
            can_restart: false,
        },
        RunOutcome::TimedOut => OutcomeCopy {
            text: "The update never reported back — check the terminal".to_string(),
            tone: BannerTone::Error,
            can_restart: false,
        },
    }
}

// ── The pane hint (`TerminalPane.tsx`'s `.pane-update-hint`) ──────────────────

/// The pane-level hint while a launched pane sits on its CLI's update screen.
pub fn update_prompt_hint(cli: CliKind) -> String {
    format!(
        "{} is asking to update — answer in the terminal, or use keitora's updater",
        cli_title(cli)
    )
}

/// One line for the settings section, per CLI.
pub fn entry_status_line(entry: &AgentUpdateEntry) -> String {
    match &entry.state {
        AgentUpdateState::Available { latest, .. } => format!("{latest} available"),
        AgentUpdateState::Skipped { latest } => format!("{latest} skipped"),
        AgentUpdateState::Unchecked => "not checked yet".to_string(),
        AgentUpdateState::NotInstalled => "not installed".to_string(),
        AgentUpdateState::Unknown => "couldn't check (offline?)".to_string(),
        AgentUpdateState::UpToDate => "up to date".to_string(),
    }
}

/// The install-kind label for the settings section.
pub fn install_kind_label(kind: Option<InstallKind>) -> &'static str {
    match kind {
        None => "—",
        Some(InstallKind::Npm) => "npm",
        Some(InstallKind::Brew) => "homebrew",
        Some(InstallKind::Native) => "native installer",
        Some(InstallKind::Unknown) => "unknown",
    }
}

/// The settings section's second line per CLI: `installed {x} · latest {y} · via {how}`,
/// `—` for what isn't known (no entry at all reads the same).
pub fn versions_line(entry: Option<&AgentUpdateEntry>) -> String {
    let dash = |v: Option<&String>| v.map_or("—".to_string(), Clone::clone);
    format!(
        "installed {} · latest {} · via {}",
        dash(entry.and_then(|e| e.installed.as_ref())),
        dash(entry.and_then(|e| e.latest.as_ref())),
        install_kind_label(entry.and_then(|e| e.install_kind)),
    )
}

/// `last checked {local date and time}` for the snapshot's RFC 3339 `checked_at`, the local
/// zone being `utc_offset_min` minutes east of UTC; a time that doesn't parse shows as given.
pub fn last_checked_line(checked_at: &str, utc_offset_min: i32) -> String {
    let when = keitora_surfaces::format::parse_iso_zoned(checked_at).map_or_else(
        || checked_at.to_string(),
        |ms| keitora_surfaces::format::format_utc(ms + i64::from(utc_offset_min) * 60_000),
    );
    format!("last checked {when}")
}

/// The check interval input: a whole number of hours, 0..=168, or `None` when invalid.
pub fn parse_check_hours(text: &str) -> Option<u32> {
    let t = text.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse::<u32>().ok().filter(|n| *n <= 168)
}

/// Whether an update first asks to stop the `live` sessions. On Windows a running CLI holds
/// its executable open, so the update would fail while sessions run. Elsewhere, it runs.
pub fn should_ask_to_stop(windows: bool, live: &[UpdateSession]) -> bool {
    windows && !live.is_empty()
}

/// The ask step's description: Windows can't replace a running CLI.
pub fn ask_to_stop_copy(cli: CliKind, count: usize) -> String {
    let verb = if count == 1 { "is" } else { "are" };
    let who = format!("{count} {} {verb}", plural(count as u64, "session"));
    let c = cli.as_str();
    format!(
        "{who} running {c}. Windows can't replace {c} while it runs, so the update will likely fail \
         unless they stop first. They can be restarted on the new version afterwards."
    )
}

/// "stop 1 session and update" / "stop N sessions and update".
pub fn stop_sessions_label(count: usize) -> String {
    format!(
        "stop {count} {} and update",
        plural(count as u64, "session")
    )
}

/// Where the update dialog stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentUpdateStep {
    /// Reading the live sessions, or starting the run.
    Preparing,
    /// Asking to stop `count` live sessions first.
    Ask {
        count: usize,
    },
    /// Stopping those sessions.
    Stopping,
    /// The update command runs, as `agent_update_run` planned it.
    Running(RunPlan),
    Error {
        message: String,
    },
}

/// Whether closing the update dialog would interrupt a run: the command is running and no
/// outcome has come back. Every way out then asks first.
pub fn close_interrupts_run(step: &AgentUpdateStep, has_outcome: bool) -> bool {
    matches!(step, AgentUpdateStep::Running(_)) && !has_outcome
}

/// The confirm shown before closing interrupts a run.
pub fn interrupt_run_copy(cli: CliKind) -> String {
    format!(
        "The {} update is still running — closing will interrupt it.",
        cli_title(cli)
    )
}

/// The pending-restart notice: `restart to use Codex 0.163.0`.
pub fn restart_notice_copy(cli: CliKind, version: Option<&str>) -> String {
    match version {
        Some(v) => format!("restart to use {} {v}", cli_title(cli)),
        None => format!("restart to use the updated {}", cli_title(cli)),
    }
}

/// What a pane does about a pending restart onto an updated CLI (`PendingRestartAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PendingRestartAction {
    /// Nothing yet (no mark, a transfer owns the pane, or it hasn't settled).
    None,
    /// Kill and relaunch now (the user asked while this pane was mounted).
    Restart,
    /// Offer the restart, never forcing it (the mark was set before this pane mounted).
    Notice,
    /// Forget the mark (a terminated session stays down).
    Drop,
}

/// The pane's [`PendingRestartAction`] (`pendingRestartAction`).
pub fn pending_restart_action(
    pending: bool,
    marked_before_mount: bool,
    status: keitora_terminal::pane_status::Status,
    transferring: bool,
) -> PendingRestartAction {
    use keitora_terminal::pane_status::Status as S;
    if !pending || transferring {
        return PendingRestartAction::None;
    }
    if status == S::Terminated {
        return PendingRestartAction::Drop;
    }
    if marked_before_mount {
        return if status == S::Running {
            PendingRestartAction::Notice
        } else {
            PendingRestartAction::None
        };
    }
    // Settled statuses a restart asked for while the pane was mounted acts on.
    match status {
        S::Running | S::SpawnFailed | S::Ended | S::EndedWhileAway | S::Lost => {
            PendingRestartAction::Restart
        }
        _ => PendingRestartAction::None,
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use CliKind::*;

    fn entry(cli: CliKind, state: AgentUpdateState) -> AgentUpdateEntry {
        AgentUpdateEntry {
            cli,
            state,
            installed: None,
            latest: None,
            exe: Some(format!("/Users/me/.local/bin/{}", cli.as_str())),
            install_kind: Some(InstallKind::Npm),
            command: None,
            guidance: None,
        }
    }

    fn snap(
        codex: AgentUpdateEntry,
        claude: AgentUpdateEntry,
        antigravity: Option<AgentUpdateEntry>,
    ) -> AgentUpdatesSnapshot {
        let antigravity =
            antigravity.unwrap_or_else(|| entry(Antigravity, AgentUpdateState::Unchecked));
        AgentUpdatesSnapshot {
            agents: [(Claude, claude), (Codex, codex), (Antigravity, antigravity)].into(),
            checked_at: Some("2026-11-18T00:00:00Z".into()),
            stopped: Vec::new(),
            running: None,
        }
    }

    fn available(installed: &str, latest: &str, command: Option<&str>) -> AgentUpdateState {
        AgentUpdateState::Available {
            installed: installed.into(),
            latest: latest.into(),
            command: command.map(Into::into),
        }
    }

    fn codex_avail() -> AgentUpdateEntry {
        entry(
            Codex,
            available(
                "0.160.0",
                "0.163.0",
                Some("npm install -g @openai/codex@latest"),
            ),
        )
    }

    fn claude_avail() -> AgentUpdateEntry {
        entry(
            Claude,
            available("2.1.300", "2.1.328", Some("claude update")),
        )
    }

    fn later(codex: Option<&str>) -> LaterMap {
        LaterMap {
            codex: codex.map(Into::into),
            ..LaterMap::default()
        }
    }

    fn clis(rows: &[AgentBannerRow]) -> Vec<CliKind> {
        rows.iter().map(|r| r.cli).collect()
    }

    // ---- bannerRows ----

    #[test]
    fn shows_nothing_without_a_snapshot() {
        assert_eq!(banner_rows(None, &LaterMap::default()), vec![]);
    }

    #[test]
    fn shows_no_row_for_state() {
        for state in [
            AgentUpdateState::Unchecked,
            AgentUpdateState::NotInstalled,
            AgentUpdateState::Unknown,
            AgentUpdateState::UpToDate,
            AgentUpdateState::Skipped {
                latest: "0.163.0".into(),
            },
        ] {
            let s = snap(entry(Codex, state.clone()), entry(Claude, state), None);
            assert_eq!(banner_rows(Some(&s), &LaterMap::default()), vec![]);
        }
    }

    #[test]
    fn orders_claude_codex_antigravity_and_words_the_antigravity_row() {
        let agy = entry(
            Antigravity,
            available("1.5.17", "1.5.18", Some("agy update")),
        );
        let s = snap(codex_avail(), claude_avail(), Some(agy));
        let rows = banner_rows(Some(&s), &LaterMap::default());
        assert_eq!(clis(&rows), [Claude, Codex, Antigravity]);
        assert_eq!(
            rows[2].text,
            "Antigravity 1.5.18 is available (you have 1.5.17)"
        );
    }

    #[test]
    fn shows_one_row_per_available_cli_in_provider_order() {
        let s = snap(codex_avail(), claude_avail(), None);
        let rows = banner_rows(Some(&s), &LaterMap::default());
        assert_eq!(clis(&rows), [Claude, Codex]);
        assert_eq!(
            rows[1],
            AgentBannerRow {
                cli: Codex,
                latest: "0.163.0".into(),
                text: "Codex 0.163.0 is available (you have 0.160.0)".into(),
                can_run: true,
                guidance: None,
                guidance_note: None,
            }
        );
        assert_eq!(
            rows[0].text,
            "Claude 2.1.328 is available (you have 2.1.300)"
        );
    }

    #[test]
    fn hides_a_cli_put_off_until_later_but_shows_a_newer_release_again() {
        let s = snap(codex_avail(), claude_avail(), None);
        assert_eq!(
            clis(&banner_rows(Some(&s), &later(Some("0.163.0")))),
            [Claude]
        );
        assert_eq!(
            clis(&banner_rows(Some(&s), &later(Some("0.162.0")))),
            [Claude, Codex]
        );
    }

    #[test]
    fn offers_guidance_instead_of_a_run_when_there_is_no_command() {
        let native = AgentUpdateEntry {
            install_kind: Some(InstallKind::Native),
            guidance: Some("codex update".into()),
            ..entry(Codex, available("0.160.0", "0.163.0", None))
        };
        let up = || entry(Claude, AgentUpdateState::UpToDate);
        let rows = banner_rows(
            Some(&snap(native.clone(), up(), None)),
            &LaterMap::default(),
        );
        assert!(!rows[0].can_run);
        assert_eq!(rows[0].guidance.as_deref(), Some("codex update"));
        assert_eq!(
            rows[0].guidance_note.as_deref(),
            Some("Run this in your own terminal:")
        );

        let unknown = AgentUpdateEntry {
            install_kind: Some(InstallKind::Unknown),
            guidance: Some("npm i -g x".into()),
            ..native
        };
        let rows = banner_rows(Some(&snap(unknown, up(), None)), &LaterMap::default());
        assert!(rows[0]
            .guidance_note
            .as_deref()
            .unwrap()
            .contains("couldn't tell how Codex was installed"));
    }

    // ---- updateDisabledReason ----

    fn codex_row() -> AgentBannerRow {
        let s = snap(
            codex_avail(),
            entry(Claude, AgentUpdateState::UpToDate),
            None,
        );
        banner_rows(Some(&s), &LaterMap::default()).remove(0)
    }

    #[test]
    fn runs_only_while_recovery_is_healthy() {
        let row = codex_row();
        assert_eq!(update_disabled_reason(&row, RecoveryPhase::Healthy), None);
        assert_eq!(
            update_disabled_reason(&row, RecoveryPhase::Resuming).as_deref(),
            Some("Wait for session recovery to finish")
        );
    }

    #[test]
    fn is_disabled_without_a_command_whatever_recovery_says() {
        let row = AgentBannerRow {
            can_run: false,
            ..codex_row()
        };
        assert_eq!(
            update_disabled_reason(&row, RecoveryPhase::Healthy).as_deref(),
            Some("Keitora can't update this Codex install itself")
        );
    }

    // ---- runOutcomeCopy ----

    #[test]
    fn offers_a_restart_after_an_update() {
        assert_eq!(
            run_outcome_copy(
                Codex,
                &RunOutcome::Updated {
                    from: Some("0.160.0".into()),
                    to: "0.163.0".into()
                }
            ),
            OutcomeCopy {
                text: "Codex updated to 0.163.0 — running sessions keep the old version until restarted"
                    .into(),
                tone: BannerTone::Info,
                can_restart: true,
            }
        );
    }

    #[test]
    fn explains_an_unchanged_version() {
        let c = run_outcome_copy(
            Claude,
            &RunOutcome::Unchanged {
                version: Some("2.1.300".into()),
            },
        );
        assert_eq!(c.text, "The update finished but Claude is still 2.1.300");
        assert!(!c.can_restart);
        assert!(
            run_outcome_copy(Claude, &RunOutcome::Unchanged { version: None })
                .text
                .contains("didn't change")
        );
    }

    #[test]
    fn reports_failures_with_the_hint_when_there_is_one() {
        assert_eq!(
            run_outcome_copy(
                Codex,
                &RunOutcome::Failed {
                    code: 1,
                    hint: Some("close running Codex sessions first".into())
                }
            ),
            OutcomeCopy {
                text: "The update failed (exit 1): close running Codex sessions first".into(),
                tone: BannerTone::Error,
                can_restart: false,
            }
        );
        assert_eq!(
            run_outcome_copy(
                Codex,
                &RunOutcome::Failed {
                    code: 243,
                    hint: None
                }
            )
            .text,
            "The update failed (exit 243)"
        );
        assert_eq!(
            run_outcome_copy(Codex, &RunOutcome::TimedOut).tone,
            BannerTone::Error
        );
    }

    // ── pane copy / pendingRestartAction ─────────────────────────────────────

    #[test]
    fn hints_at_a_pane_parked_on_the_update_screen() {
        assert_eq!(
            update_prompt_hint(Codex),
            "Codex is asking to update — answer in the terminal, or use keitora's updater"
        );
    }

    fn act(
        pending: bool,
        before: bool,
        status: keitora_terminal::pane_status::Status,
        transferring: bool,
    ) -> PendingRestartAction {
        pending_restart_action(pending, before, status, transferring)
    }

    // A pane mounted when the user asked restarts once it settles.
    #[test]
    fn restarts_a_pane_that_was_mounted_when_the_user_asked_once_it_settles() {
        use keitora_terminal::pane_status::Status as S;
        for status in [
            S::Running,
            S::SpawnFailed,
            S::Ended,
            S::EndedWhileAway,
            S::Lost,
        ] {
            assert_eq!(
                act(true, false, status, false),
                PendingRestartAction::Restart
            );
        }
        for status in [S::Attaching, S::DetachedAlive, S::Recovering, S::Suspended] {
            assert_eq!(act(true, false, status, false), PendingRestartAction::None);
        }
    }

    // A pane mounted after the mark never kills what it attached to.
    #[test]
    fn never_auto_kills_a_session_found_by_a_pane_mounted_after_the_mark() {
        use keitora_terminal::pane_status::Status as S;
        assert_eq!(
            act(true, true, S::Running, false),
            PendingRestartAction::Notice
        );
        for status in [
            S::Attaching,
            S::Ended,
            S::EndedWhileAway,
            S::SpawnFailed,
            S::Lost,
        ] {
            assert_eq!(act(true, true, status, false), PendingRestartAction::None);
        }
    }

    // A terminated session drops the mark; no mark or a transfer means nothing.
    #[test]
    fn drops_the_mark_of_a_terminated_session_and_ignores_panes_without_one() {
        use keitora_terminal::pane_status::Status as S;
        assert_eq!(
            act(true, false, S::Terminated, false),
            PendingRestartAction::Drop
        );
        assert_eq!(
            act(true, true, S::Terminated, false),
            PendingRestartAction::Drop
        );
        assert_eq!(
            act(false, false, S::Running, false),
            PendingRestartAction::None
        );
        assert_eq!(
            act(false, true, S::Running, false),
            PendingRestartAction::None
        );
        assert_eq!(
            act(true, false, S::Running, true),
            PendingRestartAction::None
        );
    }

    #[test]
    fn words_the_notice_with_the_new_version_when_known() {
        assert_eq!(
            restart_notice_copy(Codex, Some("0.163.0")),
            "restart to use Codex 0.163.0"
        );
        assert_eq!(
            restart_notice_copy(Claude, None),
            "restart to use the updated Claude"
        );
    }

    // ── the settings section and the dialog ──

    #[test]
    fn entry_status_line_summarises_each_state() {
        assert_eq!(entry_status_line(&codex_avail()), "0.163.0 available");
        let line = |state| entry_status_line(&entry(CliKind::Codex, state));
        assert_eq!(
            line(AgentUpdateState::Skipped {
                latest: "0.163.0".into()
            }),
            "0.163.0 skipped"
        );
        assert_eq!(line(AgentUpdateState::NotInstalled), "not installed");
        assert_eq!(line(AgentUpdateState::UpToDate), "up to date");
        assert_eq!(line(AgentUpdateState::Unchecked), "not checked yet");
        assert_eq!(line(AgentUpdateState::Unknown), "couldn't check (offline?)");
    }

    #[test]
    fn install_kind_label_labels_each_install_kind() {
        assert_eq!(install_kind_label(Some(InstallKind::Brew)), "homebrew");
        assert_eq!(
            install_kind_label(Some(InstallKind::Native)),
            "native installer"
        );
        assert_eq!(install_kind_label(Some(InstallKind::Npm)), "npm");
        assert_eq!(install_kind_label(Some(InstallKind::Unknown)), "unknown");
        assert_eq!(install_kind_label(None), "—");
    }

    #[test]
    fn parse_check_hours_takes_whole_hours_up_to_a_week() {
        assert_eq!(parse_check_hours("6"), Some(6));
        assert_eq!(parse_check_hours(" 0 "), Some(0));
        assert_eq!(parse_check_hours("168"), Some(168));
        for bad in ["169", "-1", "1.5", "", "+3", "99999999999999999999"] {
            assert_eq!(parse_check_hours(bad), None, "{bad:?}");
        }
    }

    fn live() -> Vec<UpdateSession> {
        ["alpha", "bravo"]
            .into_iter()
            .map(|w| UpdateSession {
                project: "proj".into(),
                worktree: w.into(),
            })
            .collect()
    }

    #[test]
    fn asks_to_stop_on_windows_when_sessions_run() {
        assert!(should_ask_to_stop(true, &live()));
    }

    #[test]
    fn runs_straight_away_with_no_sessions_or_off_windows() {
        assert!(!should_ask_to_stop(true, &[]));
        assert!(!should_ask_to_stop(false, &live()));
    }

    #[test]
    fn labels_the_stop_button_by_count() {
        assert_eq!(stop_sessions_label(1), "stop 1 session and update");
        assert_eq!(stop_sessions_label(3), "stop 3 sessions and update");
    }

    #[test]
    fn asks_before_closing_only_while_a_run_has_no_outcome() {
        let running = AgentUpdateStep::Running(RunPlan {
            command: "claude update".into(),
            cwd: "/Users/me".into(),
        });
        assert!(close_interrupts_run(&running, false));
        assert!(!close_interrupts_run(&running, true));
        for step in [
            AgentUpdateStep::Preparing,
            AgentUpdateStep::Ask { count: 2 },
            AgentUpdateStep::Stopping,
            AgentUpdateStep::Error {
                message: "boom".into(),
            },
        ] {
            assert!(!close_interrupts_run(&step, false), "{step:?}");
        }
        assert_eq!(
            interrupt_run_copy(CliKind::Codex),
            "The Codex update is still running — closing will interrupt it."
        );
    }

    #[test]
    fn the_versions_line_dashes_what_is_unknown() {
        let mut e = entry(Codex, AgentUpdateState::UpToDate);
        e.installed = Some("0.160.0".into());
        e.latest = Some("0.163.0".into());
        assert_eq!(
            versions_line(Some(&e)),
            "installed 0.160.0 · latest 0.163.0 · via npm"
        );
        e.latest = None;
        e.install_kind = None;
        assert_eq!(
            versions_line(Some(&e)),
            "installed 0.160.0 · latest — · via —"
        );
        assert_eq!(versions_line(None), "installed — · latest — · via —");
    }

    #[test]
    fn last_checked_reads_in_local_time() {
        assert_eq!(
            last_checked_line("2026-11-18T09:30:00Z", 0),
            "last checked 2026-11-18 09:30:00"
        );
        assert_eq!(
            last_checked_line("2026-11-18T09:30:00Z", -300),
            "last checked 2026-11-18 04:30:00"
        );
        assert_eq!(last_checked_line("yesterday", 60), "last checked yesterday");
    }

    #[test]
    fn the_ask_copy_counts_the_sessions() {
        assert_eq!(
            ask_to_stop_copy(Claude, 1),
            concat!(
                "1 session is running claude. Windows can't replace claude while it runs, ",
                "so the update will likely fail unless they stop first. They can be restarted ",
                "on the new version afterwards."
            )
        );
        assert!(ask_to_stop_copy(Codex, 3).starts_with("3 sessions are running codex. "));
    }
}
