//! The Settings Surface: the settings drawer's forms, health and dependencies.

use crate::providers::ByCli;
use crate::settings::{ProjectSettingsSave, SettingsSnapshot, UserSettingsSave};
use crate::BackendFuture;
use crate::{CliKind, DepsStatus, DepsTier, DoctorRow, HealthFinding};

pub trait Settings: Send + Sync {
    /// The active project's and the user's settings in one read.
    fn get_settings(&self) -> BackendFuture<SettingsSnapshot>;
    /// Write the active project's editable settings, every provider included. Emits
    /// `Event::ProjectChanged`, and `Event::DiffBaseChanged` when the project's diff base
    /// changed.
    fn save_project_settings(&self, save: ProjectSettingsSave) -> BackendFuture<()>;
    /// Write every provider's user-level path and the default CLI. Emits
    /// `Event::ProjectChanged`.
    fn save_user_settings(&self, save: UserSettingsSave) -> BackendFuture<()>;
    /// Persist `cli`'s user-level autonomy flag. Persist-only: the next session spawned
    /// reads it.
    fn set_skip_permissions(&self, cli: CliKind, enabled: bool) -> BackendFuture<()>;
    /// Write the active project's settings to a `keitora.toml` in its root. Emits
    /// `Event::ProjectChanged`.
    fn commit_settings_to_project(&self) -> BackendFuture<()>;
    /// Which provider CLIs are installed.
    fn available_providers(&self) -> BackendFuture<ByCli<bool>>;
    fn health_list(&self) -> BackendFuture<Vec<HealthFinding>>;
    fn deps_status(&self) -> BackendFuture<DepsStatus>;
    /// "Restart to finish": restart herdr onto the pinned binary; also emits
    /// `Event::DepsStatus`.
    fn deps_restart_to_finish(&self) -> BackendFuture<DepsStatus>;
    /// Re-read the pinned herdr and its version; also emits `Event::DepsStatus`.
    fn deps_recheck(&self) -> BackendFuture<DepsStatus>;
    /// herdr, git and one row per provider CLI.
    fn deps_doctor(&self) -> BackendFuture<Vec<DoctorRow>>;
    /// The plain-text "Copy details" report.
    fn deps_details(&self) -> BackendFuture<String>;
    /// Start (or attach to) an install or upgrade on `tier` (the preflight's choice when
    /// `None`). Resolves once started; progress arrives as `Event::DepsProgress` and the
    /// end as `Event::DepsStatus`. `confirm_overwrite` answers the snapshot's
    /// `overwrite_target`.
    fn deps_install(&self, tier: Option<DepsTier>, confirm_overwrite: bool) -> BackendFuture<()>;
    /// "Later" on a soft upgrade prompt (in memory, this run only).
    fn deps_snooze_upgrade(&self) -> BackendFuture<()>;
    /// Pin the herdr at `path` (validated first), or clear the pin with `None`.
    fn deps_set_herdr_bin(&self, path: Option<String>) -> BackendFuture<DepsStatus>;
}
