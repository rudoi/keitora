//! The Demo's Settings Surface.

use futures::future::{self, FutureExt};
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::{ProjectSettingsSave, SettingsSnapshot, UserSettingsSave};
use keitora_surfaces::{
    BackendError, BackendFuture, CliKind, DepsStatus, DepsTier, DoctorRow, HealthFinding, Settings,
};

use crate::mock::{Action, Demo, State};

impl Settings for Demo {
    fn get_settings(&self) -> BackendFuture<SettingsSnapshot> {
        let (hold, v) = {
            let mut st = self.inner.lock();
            let (fail, hold) = st.settings_reads.begin();
            let v = if fail {
                Err(BackendError::Failed("injected failure: GetSettings".into()))
            } else {
                st.settings_snapshot()
            };
            (hold, v)
        };
        match hold {
            None => future::ready(v).boxed(),
            Some(rx) => async move {
                let _ = rx.await;
                v
            }
            .boxed(),
        }
    }

    fn save_project_settings(&self, save: ProjectSettingsSave) -> BackendFuture<()> {
        self.act(
            Action::SaveProjectSettings { save: save.clone() },
            move |st| st.save_project_settings(save),
        )
    }

    fn save_user_settings(&self, save: UserSettingsSave) -> BackendFuture<()> {
        self.act(Action::SaveUserSettings { save: save.clone() }, move |st| {
            st.save_user_settings(save)
        })
    }

    fn set_skip_permissions(&self, cli: CliKind, enabled: bool) -> BackendFuture<()> {
        self.act(Action::SetSkipPermissions { cli, enabled }, move |st| {
            st.settings.set_skip_permissions(cli, enabled);
            Ok(())
        })
    }

    fn commit_settings_to_project(&self) -> BackendFuture<()> {
        self.act(
            Action::CommitSettingsToProject,
            State::commit_settings_to_project,
        )
    }

    fn available_providers(&self) -> BackendFuture<ByCli<bool>> {
        self.read(|st| st.providers)
    }

    fn health_list(&self) -> BackendFuture<Vec<HealthFinding>> {
        self.read(|st| st.health.clone())
    }

    fn deps_status(&self) -> BackendFuture<DepsStatus> {
        self.read(|st| st.deps.clone())
    }

    fn deps_restart_to_finish(&self) -> BackendFuture<DepsStatus> {
        self.act(Action::DepsRestartToFinish, State::deps_restart_to_finish)
    }

    fn deps_recheck(&self) -> BackendFuture<DepsStatus> {
        self.act(Action::DepsRecheck, |st| Ok(st.emit_deps()))
    }

    fn deps_doctor(&self) -> BackendFuture<Vec<DoctorRow>> {
        let v = {
            let mut st = self.inner.lock();
            st.doctor_reads += 1;
            st.doctor()
        };
        future::ready(Ok(v)).boxed()
    }

    fn deps_details(&self) -> BackendFuture<String> {
        self.read(|st| st.deps_details())
    }

    fn deps_install(&self, tier: Option<DepsTier>, confirm_overwrite: bool) -> BackendFuture<()> {
        self.act(
            Action::DepsInstall {
                tier,
                confirm_overwrite,
            },
            move |st| st.deps_install(tier, confirm_overwrite),
        )
    }

    fn deps_snooze_upgrade(&self) -> BackendFuture<()> {
        self.act(Action::DepsSnoozeUpgrade, |st| {
            st.deps_snooze();
            Ok(())
        })
    }

    fn deps_set_herdr_bin(&self, path: Option<String>) -> BackendFuture<DepsStatus> {
        self.act(Action::DepsSetHerdrBin { path: path.clone() }, move |st| {
            st.deps_set_herdr_bin(path)
        })
    }
}
