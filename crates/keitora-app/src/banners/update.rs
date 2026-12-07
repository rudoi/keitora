//! The app update banner's rules (`src/lib/updates.ts`): the reducer over the
//! `update_status` seed and the `updater://status` / `updater://progress` events, and the
//! banner, label, progress and toast copy derived from that state. The wire types are in
//! `keitora_surfaces::updates`.

use std::fmt::Display;
use std::future::Future;

use keitora_surfaces::format::format_bytes;

use keitora_surfaces::updates::{
    UpdatePhase, UpdateProgress, UpdateProgressEvent, UpdateSnapshot, UpdateStatus,
    UpdateStatusEvent,
};

/// The app's updater state, as the banner and the settings section read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdatesState {
    pub status: UpdateStatus,
    pub phase: UpdatePhase,
    pub progress: Option<UpdateProgress>,
    /// A user-requested check is in flight.
    pub checking: bool,
    /// An install (download then apply) is in flight from this app.
    pub installing: bool,
    /// The last install failure; cleared when the next install starts.
    pub error: Option<String>,
    /// The version whose banner the user dismissed; a different version shows again.
    pub dismissed_version: Option<String>,
    pub current_version: String,
    /// Installing may restart the app's terminal server, and so its sessions (unless the
    /// update keeps its build, which can't be told before it is downloaded).
    pub restarts_terminals: bool,
}

impl Default for UpdatesState {
    fn default() -> Self {
        UpdatesState {
            status: UpdateStatus::Unchecked,
            phase: UpdatePhase::Idle,
            progress: None,
            checking: false,
            installing: false,
            error: None,
            dismissed_version: None,
            current_version: String::new(),
            restarts_terminals: false,
        }
    }
}

/// What changes the updater state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdatesAction {
    Seed(UpdateSnapshot),
    Status(UpdateStatusEvent),
    Progress(UpdateProgressEvent),
    CheckStart,
    CheckEnd,
    InstallStart,
    InstallEnd { error: Option<String> },
    Dismiss,
}

/// The state after `action`.
pub fn reduce(state: &UpdatesState, action: UpdatesAction) -> UpdatesState {
    match action {
        UpdatesAction::Seed(snapshot) => {
            // Events that already landed are fresher than the snapshot; status and phase
            // are judged apart, since progress arrives often during a download and status
            // rarely.
            let status_fresh = state.status == UpdateStatus::Unchecked;
            let phase_fresh = state.phase == UpdatePhase::Idle && state.progress.is_none();
            let mut next = state.clone();
            next.current_version = snapshot.current_version;
            if status_fresh {
                next.status = snapshot.status;
            }
            if phase_fresh {
                next.phase = snapshot.phase;
                next.progress = snapshot.progress;
            }
            next
        }
        UpdatesAction::Status(event) => {
            let mut next = state.clone();
            // A user asking again wants to see the result, so a past dismissal no longer
            // applies.
            if event.manual && matches!(event.status, UpdateStatus::Available { .. }) {
                next.dismissed_version = None;
            }
            next.status = event.status;
            next
        }
        UpdatesAction::Progress(UpdateProgressEvent {
            phase,
            downloaded,
            total,
        }) => {
            let same = phase == state.phase
                && if phase == UpdatePhase::Idle {
                    state.progress.is_none()
                } else {
                    state.progress == Some(UpdateProgress { downloaded, total })
                };
            if same {
                return state.clone();
            }
            UpdatesState {
                phase,
                progress: (phase != UpdatePhase::Idle)
                    .then_some(UpdateProgress { downloaded, total }),
                ..state.clone()
            }
        }
        UpdatesAction::CheckStart => UpdatesState {
            checking: true,
            ..state.clone()
        },
        UpdatesAction::CheckEnd => UpdatesState {
            checking: false,
            ..state.clone()
        },
        UpdatesAction::InstallStart => UpdatesState {
            installing: true,
            error: None,
            ..state.clone()
        },
        UpdatesAction::InstallEnd { error } => UpdatesState {
            installing: false,
            error,
            ..state.clone()
        },
        UpdatesAction::Dismiss => match &state.status {
            UpdateStatus::Available { version, .. } => UpdatesState {
                dismissed_version: Some(version.clone()),
                ..state.clone()
            },
            _ => state.clone(),
        },
    }
}

/// Whether a user's check may start now (Settings' Check now, the Mac menu's Check for
/// Updates…): not while updates are unsupported, an update is underway, or a check is
/// already running.
#[cfg(any(test, target_os = "macos"))]
pub fn check_allowed(state: &UpdatesState) -> bool {
    state.status != UpdateStatus::Unsupported && !is_busy(state) && !state.checking
}

/// Whether an install is underway, here or reported by the backend. A `Ready` phase alone
/// is not busy: it is also where the backend parks a downloaded update after a failed
/// apply, so it can be retried.
pub fn is_busy(state: &UpdatesState) -> bool {
    state.installing
        || matches!(
            state.phase,
            UpdatePhase::Downloading | UpdatePhase::Applying
        )
}

/// A banner's tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerTone {
    Info,
    Error,
}

/// The update banner, as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateBanner {
    pub version: String,
    pub text: String,
    pub tone: BannerTone,
    pub button_label: String,
    pub busy: bool,
    pub can_dismiss: bool,
    pub release_url: String,
}

/// The banner to show, or `None` when there is nothing to announce.
pub fn banner_of(state: &UpdatesState) -> Option<UpdateBanner> {
    let UpdateStatus::Available {
        version,
        release_url,
        ..
    } = &state.status
    else {
        return None;
    };
    if state.dismissed_version.as_deref() == Some(version.as_str()) {
        return None;
    }
    let busy = is_busy(state);
    let failed = state.error.as_ref().filter(|_| !busy);
    Some(UpdateBanner {
        version: version.clone(),
        text: match failed {
            Some(e) => format!("Update failed: {e}"),
            None if state.restarts_terminals => {
                format!("Keitora {version} is available. Installing may restart the terminals.")
            }
            None => format!("Keitora {version} is available. Your sessions keep running."),
        },
        tone: if failed.is_some() {
            BannerTone::Error
        } else {
            BannerTone::Info
        },
        button_label: install_label(state),
        busy,
        can_dismiss: !busy,
        release_url: release_url.clone(),
    })
}

/// The install button's label, in the banner and the settings section.
pub fn install_label(state: &UpdatesState) -> String {
    if state.phase == UpdatePhase::Applying
        || (state.phase == UpdatePhase::Ready && state.installing)
    {
        return "Restarting…".to_string();
    }
    if state.phase == UpdatePhase::Downloading || state.installing {
        return match state.progress {
            Some(p) => format_progress(p.downloaded, p.total),
            None => "Downloading…".to_string(),
        };
    }
    if state.error.is_some() {
        "Retry".to_string()
    } else {
        "Install & restart".to_string()
    }
}

/// `Downloading {pct}%…` when the total is known, else `Downloading {bytes}…`.
pub fn format_progress(downloaded: u64, total: Option<u64>) -> String {
    match total {
        Some(total) if total > 0 => {
            let pct = (downloaded.saturating_mul(100) / total).min(100);
            format!("Downloading {pct}%…")
        }
        _ => format!("Downloading {}…", format_bytes(downloaded as f64)),
    }
}

/// One line for the Updates settings section.
pub fn status_line(status: &UpdateStatus) -> String {
    match status {
        UpdateStatus::Unchecked => "Not checked yet".to_string(),
        UpdateStatus::UpToDate => "Up to date".to_string(),
        UpdateStatus::Available { version, .. } => format!("Version {version} is available"),
        UpdateStatus::Failed { message } => format!("Last check failed: {message}"),
        UpdateStatus::Unsupported => "Updates aren't available on this platform.".to_string(),
    }
}

/// The toast for a status event; only user-requested checks toast.
pub fn toast_for(event: &UpdateStatusEvent) -> Option<String> {
    if !event.manual {
        return None;
    }
    match &event.status {
        UpdateStatus::UpToDate => Some("Keitora is up to date.".to_string()),
        UpdateStatus::Failed { message } => Some(format!("Update check failed: {message}")),
        UpdateStatus::Unsupported => Some("Updates aren't available on this platform.".to_string()),
        _ => None,
    }
}

/// Download, then apply. A download failure skips the apply; the first failure is returned
/// as its text.
pub async fn install_update<D, A, F, E>(download: D, apply: A) -> Result<(), String>
where
    D: Future<Output = Result<(), E>>,
    A: FnOnce() -> F,
    F: Future<Output = Result<(), E>>,
    E: Display,
{
    download.await.map_err(|e| e.to_string())?;
    apply().await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use futures::executor::block_on;

    use super::*;

    fn available() -> UpdateStatus {
        UpdateStatus::Available {
            version: "0.4.1".into(),
            notes: "- Faster boot".into(),
            release_url: "https://example.com/releases/v0.4.1".into(),
            published_at: Some("2026-11-01T00:00:00Z".into()),
        }
    }

    fn available_v(version: &str) -> UpdateStatus {
        match available() {
            UpdateStatus::Available {
                notes,
                release_url,
                published_at,
                ..
            } => UpdateStatus::Available {
                version: version.into(),
                notes,
                release_url,
                published_at,
            },
            _ => unreachable!(),
        }
    }

    fn ev(status: UpdateStatus, manual: bool) -> UpdateStatusEvent {
        UpdateStatusEvent { status, manual }
    }

    fn st() -> UpdatesState {
        UpdatesState {
            current_version: "0.4.0".into(),
            ..UpdatesState::default()
        }
    }

    fn with_status(status: UpdateStatus) -> UpdatesState {
        UpdatesState { status, ..st() }
    }

    fn progress(phase: UpdatePhase, downloaded: u64, total: Option<u64>) -> UpdatesAction {
        UpdatesAction::Progress(UpdateProgressEvent {
            phase,
            downloaded,
            total,
        })
    }

    // ---- updatesReducer ----

    #[test]
    fn seeds_status_phase_progress_and_version_from_the_snapshot() {
        let snapshot = UpdateSnapshot {
            status: available(),
            phase: UpdatePhase::Downloading,
            progress: Some(UpdateProgress {
                downloaded: 5,
                total: Some(10),
            }),
            current_version: "0.4.0".into(),
        };
        let s = reduce(&UpdatesState::default(), UpdatesAction::Seed(snapshot));
        assert_eq!(s.status, available());
        assert_eq!(s.phase, UpdatePhase::Downloading);
        assert_eq!(
            s.progress,
            Some(UpdateProgress {
                downloaded: 5,
                total: Some(10)
            })
        );
        assert_eq!(s.current_version, "0.4.0");
    }

    #[test]
    fn does_not_let_a_late_snapshot_overwrite_a_fresher_event() {
        let live = reduce(
            &UpdatesState::default(),
            UpdatesAction::Status(ev(available(), false)),
        );
        let snapshot = UpdateSnapshot {
            status: UpdateStatus::Unchecked,
            phase: UpdatePhase::Idle,
            progress: None,
            current_version: "0.4.0".into(),
        };
        let s = reduce(&live, UpdatesAction::Seed(snapshot));
        assert!(matches!(s.status, UpdateStatus::Available { .. }));
        assert_eq!(s.current_version, "0.4.0");
    }

    #[test]
    fn keeps_the_snapshot_s_status_when_only_progress_events_arrived_first() {
        let live = reduce(
            &UpdatesState::default(),
            progress(UpdatePhase::Downloading, 7, Some(10)),
        );
        let snapshot = UpdateSnapshot {
            status: available(),
            phase: UpdatePhase::Downloading,
            progress: Some(UpdateProgress {
                downloaded: 5,
                total: Some(10),
            }),
            current_version: "0.4.0".into(),
        };
        let s = reduce(&live, UpdatesAction::Seed(snapshot));
        assert_eq!(s.status, available());
        assert_eq!(
            s.progress,
            Some(UpdateProgress {
                downloaded: 7,
                total: Some(10)
            })
        );
    }

    #[test]
    fn stores_the_status_without_the_manual_flag() {
        let s = reduce(
            &UpdatesState::default(),
            UpdatesAction::Status(ev(available(), true)),
        );
        assert_eq!(s.status, available());
        // The status type has no `manual` field, so its wire form carries none.
        assert!(serde_json::to_value(&s.status)
            .unwrap()
            .get("manual")
            .is_none());
    }

    #[test]
    fn tracks_progress_and_clears_it_when_idle() {
        let s = reduce(&st(), progress(UpdatePhase::Downloading, 3, None));
        assert_eq!(s.phase, UpdatePhase::Downloading);
        assert_eq!(
            s.progress,
            Some(UpdateProgress {
                downloaded: 3,
                total: None
            })
        );
        let s = reduce(&s, progress(UpdatePhase::Idle, 0, None));
        assert_eq!(s.phase, UpdatePhase::Idle);
        assert_eq!(s.progress, None);
    }

    #[test]
    fn returns_the_same_state_for_a_progress_event_that_changes_nothing() {
        let s = reduce(&st(), progress(UpdatePhase::Downloading, 3, Some(9)));
        assert_eq!(
            reduce(&s, progress(UpdatePhase::Downloading, 3, Some(9))),
            s
        );
        let initial = UpdatesState::default();
        assert_eq!(
            reduce(&initial, progress(UpdatePhase::Idle, 0, None)),
            initial
        );
    }

    #[test]
    fn dismisses_the_available_version_only() {
        let s = reduce(&with_status(available()), UpdatesAction::Dismiss);
        assert_eq!(s.dismissed_version.as_deref(), Some("0.4.1"));
        assert_eq!(banner_of(&s), None);
        // A newer version shows again.
        let s = reduce(&s, UpdatesAction::Status(ev(available_v("0.4.2"), false)));
        assert_eq!(banner_of(&s).map(|b| b.version).as_deref(), Some("0.4.2"));
    }

    #[test]
    fn ignores_dismiss_when_nothing_is_available() {
        let s = st();
        assert_eq!(reduce(&s, UpdatesAction::Dismiss), s);
    }

    #[test]
    fn clears_a_dismissal_on_a_manual_available_event_but_not_a_background_one() {
        let dismissed = UpdatesState {
            dismissed_version: Some("0.4.1".into()),
            ..with_status(available())
        };
        assert_eq!(
            reduce(&dismissed, UpdatesAction::Status(ev(available(), false)))
                .dismissed_version
                .as_deref(),
            Some("0.4.1")
        );
        assert_eq!(
            reduce(&dismissed, UpdatesAction::Status(ev(available(), true))).dismissed_version,
            None
        );
    }

    #[test]
    fn runs_the_check_and_install_lifecycles() {
        let s = reduce(&st(), UpdatesAction::CheckStart);
        assert!(s.checking);
        let s = reduce(&s, UpdatesAction::CheckEnd);
        assert!(!s.checking);

        let old = UpdatesState {
            error: Some("old".into()),
            ..st()
        };
        let s = reduce(&old, UpdatesAction::InstallStart);
        assert!(s.installing);
        assert_eq!(s.error, None);
        let s = reduce(
            &s,
            UpdatesAction::InstallEnd {
                error: Some("boom".into()),
            },
        );
        assert!(!s.installing);
        assert_eq!(s.error.as_deref(), Some("boom"));
    }

    // ---- bannerOf ----

    #[test]
    fn is_null_unless_an_update_is_available() {
        for status in [
            UpdateStatus::Unchecked,
            UpdateStatus::UpToDate,
            UpdateStatus::Failed {
                message: "x".into(),
            },
            UpdateStatus::Unsupported,
        ] {
            assert_eq!(banner_of(&with_status(status)), None);
        }
    }

    #[test]
    fn is_null_once_that_version_is_dismissed() {
        let s = UpdatesState {
            dismissed_version: Some("0.4.1".into()),
            ..with_status(available())
        };
        assert_eq!(banner_of(&s), None);
    }

    /// With the app's own terminal server, installing may restart its sessions (on either
    /// system: an update of the same build keeps it, but that can't be told before the
    /// download): the banner says so instead of promising they keep running, or that they
    /// restart.
    #[test]
    fn the_banner_warns_when_installing_may_restart_the_terminals() {
        let s = UpdatesState {
            restarts_terminals: true,
            ..with_status(available())
        };
        let text = banner_of(&s).unwrap().text;
        assert_eq!(
            text,
            "Keitora 0.4.1 is available. Installing may restart the terminals."
        );
        assert!(!text.contains("keep running"), "{text}");
        // A failure still says only what failed.
        let failed = UpdatesState {
            error: Some("no space".into()),
            ..s
        };
        assert_eq!(banner_of(&failed).unwrap().text, "Update failed: no space");
    }

    #[test]
    fn announces_an_available_update() {
        assert_eq!(
            banner_of(&with_status(available())),
            Some(UpdateBanner {
                version: "0.4.1".into(),
                text: "Keitora 0.4.1 is available. Your sessions keep running.".into(),
                tone: BannerTone::Info,
                button_label: "Install & restart".into(),
                busy: false,
                can_dismiss: true,
                release_url: "https://example.com/releases/v0.4.1".into(),
            })
        );
    }

    #[test]
    fn shows_progress_while_downloading_and_blocks_dismissing() {
        let b = banner_of(&UpdatesState {
            phase: UpdatePhase::Downloading,
            progress: Some(UpdateProgress {
                downloaded: 42,
                total: Some(100),
            }),
            ..with_status(available())
        })
        .unwrap();
        assert_eq!(b.button_label, "Downloading 42%…");
        assert!(b.busy);
        assert!(!b.can_dismiss);
    }

    #[test]
    fn shows_restarting_once_applying() {
        let s = UpdatesState {
            phase: UpdatePhase::Applying,
            ..with_status(available())
        };
        assert_eq!(banner_of(&s).unwrap().button_label, "Restarting…");
    }

    #[test]
    fn surfaces_an_install_error_with_a_retry_button() {
        let b = banner_of(&UpdatesState {
            error: Some("signature mismatch".into()),
            ..with_status(available())
        })
        .unwrap();
        assert_eq!(b.tone, BannerTone::Error);
        assert_eq!(b.text, "Update failed: signature mismatch");
        assert_eq!(b.button_label, "Retry");
        assert!(!b.busy);
    }

    // ---- after a failed apply ----

    #[test]
    fn shows_the_error_and_a_retry_while_the_download_stays_ready() {
        let b = banner_of(&UpdatesState {
            phase: UpdatePhase::Ready,
            error: Some("Move Keitora to your Applications folder, then try again.".into()),
            ..with_status(available())
        })
        .unwrap();
        assert_eq!(b.tone, BannerTone::Error);
        assert_eq!(b.button_label, "Retry");
        assert!(!b.busy);
        assert!(b.can_dismiss);
    }

    #[test]
    fn says_restarting_while_the_ready_update_is_being_applied() {
        let s = UpdatesState {
            phase: UpdatePhase::Ready,
            installing: true,
            ..with_status(available())
        };
        assert_eq!(install_label(&s), "Restarting…");
    }

    // ---- installLabel ----

    #[test]
    fn says_downloading_before_the_first_progress_event() {
        let s = UpdatesState {
            installing: true,
            ..st()
        };
        assert_eq!(install_label(&s), "Downloading…");
    }

    // ---- toastFor ----

    #[test]
    fn toasts_manual_results_only() {
        assert_eq!(
            toast_for(&ev(UpdateStatus::UpToDate, true)).as_deref(),
            Some("Keitora is up to date.")
        );
        assert_eq!(
            toast_for(&ev(
                UpdateStatus::Failed {
                    message: "offline".into()
                },
                true
            ))
            .as_deref(),
            Some("Update check failed: offline")
        );
        assert_eq!(toast_for(&ev(available(), true)), None);
        assert_eq!(
            toast_for(&ev(UpdateStatus::Unsupported, true)).as_deref(),
            Some("Updates aren't available on this platform.")
        );
    }

    #[test]
    fn stays_quiet_for_background_checks() {
        assert_eq!(toast_for(&ev(UpdateStatus::UpToDate, false)), None);
        assert_eq!(
            toast_for(&ev(
                UpdateStatus::Failed {
                    message: "offline".into()
                },
                false
            )),
            None
        );
    }

    // ---- formatProgress ----

    #[test]
    fn shows_a_percentage_when_the_total_is_known() {
        assert_eq!(format_progress(42, Some(100)), "Downloading 42%…");
        assert_eq!(format_progress(500, Some(100)), "Downloading 100%…");
    }

    #[test]
    fn shows_bytes_when_the_total_is_unknown_or_zero() {
        assert_eq!(format_progress(3_250_000, None), "Downloading 3.1 MB…");
        assert_eq!(format_progress(256_000, Some(0)), "Downloading 250 KB…");
    }

    // ---- installUpdate ----

    #[test]
    fn downloads_then_applies() {
        let calls = RefCell::new(Vec::new());
        let r = block_on(install_update(
            async {
                calls.borrow_mut().push("download");
                Ok::<(), String>(())
            },
            || async {
                calls.borrow_mut().push("apply");
                Ok(())
            },
        ));
        assert_eq!(r, Ok(()));
        assert_eq!(*calls.borrow(), ["download", "apply"]);
    }

    #[test]
    fn skips_apply_when_the_download_fails() {
        let applied = RefCell::new(false);
        let r = block_on(install_update(
            async { Err::<(), _>("no space") },
            || async {
                *applied.borrow_mut() = true;
                Ok(())
            },
        ));
        assert_eq!(r, Err("no space".to_string()));
        assert!(!*applied.borrow());
    }

    #[test]
    fn surfaces_an_apply_error() {
        let r = block_on(install_update(async { Ok(()) }, || async {
            Err("not in /Applications")
        }));
        assert_eq!(r, Err("not in /Applications".to_string()));
    }

    #[test]
    fn status_line_says_where_the_check_stands() {
        assert_eq!(status_line(&UpdateStatus::Unchecked), "Not checked yet");
        assert_eq!(status_line(&UpdateStatus::UpToDate), "Up to date");
        assert_eq!(status_line(&available()), "Version 0.4.1 is available");
        assert_eq!(
            status_line(&UpdateStatus::Failed {
                message: "offline".into()
            }),
            "Last check failed: offline"
        );
        assert_eq!(
            status_line(&UpdateStatus::Unsupported),
            "Updates aren't available on this platform."
        );
    }

    #[test]
    fn a_users_check_waits_its_turn() {
        let idle = UpdatesState {
            status: UpdateStatus::UpToDate,
            ..UpdatesState::default()
        };
        assert!(check_allowed(&idle));
        let checking = UpdatesState {
            checking: true,
            ..idle.clone()
        };
        assert!(!check_allowed(&checking));
        let installing = UpdatesState {
            installing: true,
            ..idle.clone()
        };
        assert_eq!(check_allowed(&installing), !is_busy(&installing));
        let unsupported = UpdatesState {
            status: UpdateStatus::Unsupported,
            ..idle
        };
        assert!(!check_allowed(&unsupported));
    }
}
