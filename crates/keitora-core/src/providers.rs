//! Which provider CLIs are available: a configured path resolves, or discovery finds the
//! executable. Claude is always available, since its launch falls back to the bare `claude`,
//! so nothing that targets it is ever disabled. Discovery is the host's (the app's
//! cached machine discovery), so this never probes the machine.

use std::collections::BTreeMap;

use keitora_tasks::{CliKind, ProjectConfig, UserConfig};

/// Each provider's availability for `user` and the active `project`'s overrides, with
/// `discovered` answering whether the executable was found.
pub fn cli_availability_with(
    user: &UserConfig,
    project: Option<&ProjectConfig>,
    discovered: impl Fn(CliKind) -> bool,
) -> BTreeMap<CliKind, bool> {
    CliKind::ALL
        .into_iter()
        .map(|cli| {
            let always = cli == CliKind::Claude;
            let configured = keitora_tasks::resolve_provider_path(cli, project, user).is_some();
            (cli, always || configured || discovered(cli))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `available[cli]` is true when a configured path resolves (project or user
    /// level) or discovery finds the executable; false only when neither holds,
    /// and never for Claude.
    #[test]
    fn cli_availability_is_configured_path_or_discovery() {
        use keitora_tasks::CliKind;
        let tmp = tempfile::tempdir().unwrap();
        let mut pc = keitora_tasks::ProjectConfig::scaffold(tmp.path());
        pc.antigravity.path = Some("/home/u/bin/agy".to_string());
        let mut user = keitora_tasks::UserConfig::default();
        user.codex.path = Some("/home/u/bin/codex".to_string());

        let a = cli_availability_with(&user, Some(&pc), |_| false);
        assert_eq!(a.len(), keitora_tasks::CLI_COUNT);
        assert!(
            a[&CliKind::Claude],
            "Claude is available even when nothing is configured or discovered"
        );
        assert!(a[&CliKind::Codex], "user path counts");
        assert!(a[&CliKind::Antigravity], "project path counts");

        let a = cli_availability_with(&user, None, |cli| cli == CliKind::Antigravity);
        assert!(a[&CliKind::Claude]);
        assert!(a[&CliKind::Codex]);
        assert!(a[&CliKind::Antigravity], "discovery counts");

        let a = cli_availability_with(&user, None, |_| false);
        assert!(
            !a[&CliKind::Antigravity],
            "project path ignored without a project"
        );
    }
}
