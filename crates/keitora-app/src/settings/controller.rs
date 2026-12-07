//! The settings form's intents and [`run`], the one place one becomes a Surface call. It
//! holds no state and raises no toast; `settings::intents::settle` folds an intent's
//! answer, and the form reads (`Settings::get_settings`) and applies a snapshot itself.

use futures::future::BoxFuture;
use keitora_surfaces::settings::{ProjectSettingsSave, UserSettingsSave};
use keitora_surfaces::{BackendError, CliKind, Settings};

/// Something the settings form asks the backend to do.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsIntent {
    /// `Save project`.
    SaveProject(ProjectSettingsSave),
    /// `Save user`.
    SaveUser(UserSettingsSave),
    /// `Commit to project file` / `Update project file`.
    Commit,
    /// A provider's autonomy toggle.
    SetSkipPermissions { cli: CliKind, on: bool },
}

/// A settings intent's answer: only whether it went through is read.
pub type SettingsDone = Result<(), BackendError>;

/// Run `intent`'s call on `s`.
pub fn run(s: &dyn Settings, intent: &SettingsIntent) -> BoxFuture<'static, SettingsDone> {
    match intent {
        SettingsIntent::SaveProject(save) => s.save_project_settings(save.clone()),
        SettingsIntent::SaveUser(save) => s.save_user_settings(save.clone()),
        SettingsIntent::Commit => s.commit_settings_to_project(),
        SettingsIntent::SetSkipPermissions { cli, on } => s.set_skip_permissions(*cli, *on),
    }
}
