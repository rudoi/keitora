//! What a settings intent's answer means to the form, as plain code: the toast it raises
//! and the section to read again; and the busy flag an intent holds. A read is not an
//! intent: its snapshot is the form's own to apply (`SettingsForm::read_landed`).

use super::controller::{SettingsDone, SettingsIntent};
use super::form::{Busy, Seed, COMMITTED, PROJECT_SAVED, USER_SAVED};
use crate::intent::Notice;
use crate::toast::Toast;

/// What a settled settings intent asks of the form.
#[derive(Debug, Default, PartialEq)]
pub struct SettingsFolded {
    pub notices: Vec<Notice>,
    /// The section to read again (only after a success).
    pub reseed: Option<Seed>,
}

impl SettingsIntent {
    /// The busy flag a save holds while its call runs (an autonomy toggle keeps its own).
    pub fn busy(&self) -> Option<Busy> {
        match self {
            SettingsIntent::SaveProject(_) => Some(Busy::Project),
            SettingsIntent::SaveUser(_) => Some(Busy::User),
            SettingsIntent::Commit => Some(Busy::Commit),
            SettingsIntent::SetSkipPermissions { .. } => None,
        }
    }
}

/// Fold `done`, the answer to `intent`.
pub fn settle(intent: &SettingsIntent, done: &SettingsDone) -> SettingsFolded {
    let error = done.as_ref().err();
    let mut f = SettingsFolded::default();
    let save = match intent {
        SettingsIntent::SaveProject(_) => Some((PROJECT_SAVED, Seed::Project)),
        SettingsIntent::SaveUser(_) => Some((USER_SAVED, Seed::User)),
        SettingsIntent::Commit => Some((COMMITTED, Seed::Project)),
        SettingsIntent::SetSkipPermissions { .. } => None,
    };
    if let Some((saved, seed)) = save.filter(|_| error.is_none()) {
        f.notices.push(Notice::Toast(Toast::success(saved)));
        f.reseed = Some(seed);
    }
    if let Some(e) = error {
        f.notices.push(Notice::failure(None, e));
    }
    f
}

#[cfg(test)]
mod tests {
    use keitora_surfaces::providers::ByCli;
    use keitora_surfaces::settings::{ProjectSettingsSave, UserSettingsSave};
    use keitora_surfaces::{BackendError, CliKind};

    use super::*;
    use crate::toast::ToastKind;

    fn ok() -> SettingsDone {
        Ok(())
    }

    fn failed() -> SettingsDone {
        Err(BackendError::Invalid("bad value".into()))
    }

    fn toasts(f: &SettingsFolded) -> Vec<(ToastKind, String)> {
        f.notices
            .iter()
            .map(|n| {
                let t = n.toast();
                (t.kind, t.body)
            })
            .collect()
    }

    fn saves() -> [(SettingsIntent, &'static str, Seed, Busy); 3] {
        [
            (
                SettingsIntent::SaveProject(ProjectSettingsSave {
                    archive_days: 30,
                    log_retention_days: 14,
                    worktrees_dir: None,
                    providers: ByCli::default(),
                    diff_base: None,
                }),
                PROJECT_SAVED,
                Seed::Project,
                Busy::Project,
            ),
            (
                SettingsIntent::SaveUser(UserSettingsSave {
                    providers: ByCli::default(),
                    default_cli: CliKind::Claude,
                }),
                USER_SAVED,
                Seed::User,
                Busy::User,
            ),
            (
                SettingsIntent::Commit,
                COMMITTED,
                Seed::Project,
                Busy::Commit,
            ),
        ]
    }

    #[test]
    fn a_saved_section_toasts_clears_its_busy_flag_and_is_read_again() {
        for (intent, text, seed, busy) in saves() {
            let f = settle(&intent, &ok());
            assert_eq!(toasts(&f), [(ToastKind::Success, text.to_string())]);
            assert_eq!(f.reseed, Some(seed), "{intent:?}");
            assert_eq!(intent.busy(), Some(busy), "{intent:?}");
        }
    }

    #[test]
    fn a_failed_save_says_why_clears_its_busy_flag_and_reads_nothing() {
        for (intent, _, _, busy) in saves() {
            let f = settle(&intent, &failed());
            assert_eq!(toasts(&f), [(ToastKind::Error, "bad value".to_string())]);
            assert_eq!(f.reseed, None, "{intent:?}");
            assert_eq!(intent.busy(), Some(busy), "{intent:?}");
        }
    }

    #[test]
    fn an_autonomy_toggle_says_only_a_failure_and_holds_no_save_flag() {
        let intent = SettingsIntent::SetSkipPermissions {
            cli: CliKind::Codex,
            on: true,
        };
        assert_eq!(intent.busy(), None);
        let f = settle(&intent, &ok());
        assert!(f.notices.is_empty() && f.reseed.is_none());
        let f = settle(&intent, &failed());
        assert_eq!(f.reseed, None);
        assert_eq!(toasts(&f), [(ToastKind::Error, "bad value".to_string())]);
    }
}
