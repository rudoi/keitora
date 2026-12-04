//! The settings drawer's write rules: how a project
//! save becomes a registry patch, how a user save changes the user config, and what a
//! "Commit to project file" writes. Pure: each caller writes through its own registry and
//! project file.

use std::collections::BTreeMap;

use keitora_tasks::{
    check_days, clean_dispatch_steps, normalize_worktrees_dir, project_provider,
    resolve_provider_path, user_provider_mut, CliKind, DiffBase, ProjectConfig,
    ProjectSettingsPatch, ProviderWrite, UserConfig,
};

/// The registry patch for a project save: the drawer's full form, so each field is a
/// definite intent. An empty `worktrees_dir` clears it (the default folder); every provider's
/// dispatch steps are set, an empty list explicitly (it clears dispatch rather than falling
/// back to the committed steps); the day counts are checked first. `db_path` isn't editable
/// in the drawer, and the project-level provider paths live only in a committed file.
pub fn project_patch(
    archive_days: i64,
    log_retention_days: i64,
    worktrees_dir: Option<&str>,
    steps: &BTreeMap<CliKind, Vec<String>>,
    diff_base: Option<DiffBase>,
) -> Result<ProjectSettingsPatch, String> {
    check_days("archive_days", archive_days).map_err(|e| e.to_string())?;
    check_days("log_retention_days", log_retention_days).map_err(|e| e.to_string())?;
    let cleaned =
        |cli: CliKind| clean_dispatch_steps(steps.get(&cli).map_or(&[][..], Vec::as_slice));
    Ok(ProjectSettingsPatch {
        db_path: None,
        worktrees_dir: Some(normalize_worktrees_dir(worktrees_dir)),
        archive_days: Some(Some(archive_days)),
        log_retention_days: Some(Some(log_retention_days)),
        dispatch_steps: Some(Some(cleaned(CliKind::Claude))),
        codex_dispatch_steps: Some(Some(cleaned(CliKind::Codex))),
        antigravity_dispatch_steps: Some(Some(cleaned(CliKind::Antigravity))),
        // `None` is Auto: a cleared override, back to the committed or scaffold value.
        diff_base: Some(diff_base),
    })
}

/// Apply a user save to `user`: each provider's path (trimmed; `None`, empty or absent clears
/// it) and the default CLI. Whether any provider path changed.
pub fn apply_user_settings(
    user: &mut UserConfig,
    providers: &BTreeMap<CliKind, Option<String>>,
    default_cli: CliKind,
) -> bool {
    let paths = |user: &UserConfig| -> Vec<Option<String>> {
        CliKind::ALL
            .iter()
            .map(|cli| resolve_provider_path(*cli, None, user))
            .collect()
    };
    let before = paths(user);
    for cli in CliKind::ALL {
        let path = providers
            .get(&cli)
            .and_then(|p| p.as_deref())
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string);
        user_provider_mut(user, cli).path = path;
    }
    user.default_cli = Some(default_cli);
    paths(user) != before
}

/// Set `cli`'s user-level autonomy (skip permissions) flag.
pub fn apply_skip_permissions(user: &mut UserConfig, cli: CliKind, enabled: bool) {
    user_provider_mut(user, cli).autonomy = Some(enabled);
}

/// Each provider's effective path, autonomy and dispatch steps in `pc`, as a committed-file
/// write.
pub fn provider_writes(pc: &ProjectConfig) -> BTreeMap<CliKind, ProviderWrite> {
    CliKind::ALL
        .into_iter()
        .map(|cli| {
            let provider = project_provider(pc, cli);
            let write = ProviderWrite {
                path: provider.path.clone(),
                autonomy: provider.autonomy,
                dispatch_steps: pc.dispatch.steps_for(cli).to_vec(),
            };
            (cli, write)
        })
        .collect()
}

/// A new `keitora.toml` for `pc`: the scaffold (its relative or `~` task DB and the
/// committed-fallback worktrees, so the file can be shared) carrying `pc`'s effective
/// retention, worktrees folder, dispatch steps and provider paths. `pc.tasks.db_path` is the
/// resolved absolute path, so the scaffold's own form is kept on purpose.
pub fn commit_seed(pc: &ProjectConfig) -> ProjectConfig {
    let mut seed = ProjectConfig::scaffold(&pc.root);
    seed.tasks.archive_days = pc.tasks.archive_days;
    seed.tasks.log_retention_days = pc.tasks.log_retention_days;
    seed.project.worktrees_dir = pc.project.worktrees_dir.clone();
    seed.dispatch.claude_steps = pc.dispatch.claude_steps.clone();
    seed.dispatch.codex_steps = pc.dispatch.codex_steps.clone();
    seed.dispatch.antigravity_steps = pc.dispatch.antigravity_steps.clone();
    seed.claude.path = pc.claude.path.clone();
    seed.codex.path = pc.codex.path.clone();
    seed.antigravity.path = pc.antigravity.path.clone();
    seed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(
        claude: &[&str],
        codex: &[&str],
        antigravity: &[&str],
    ) -> BTreeMap<CliKind, Vec<String>> {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        [
            (CliKind::Claude, v(claude)),
            (CliKind::Codex, v(codex)),
            (CliKind::Antigravity, v(antigravity)),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn a_project_save_maps_the_form_and_checks_the_days() {
        let p = project_patch(
            14,
            45,
            Some("  ~/wt  "),
            &steps(
                &["/clear", "  ", "/park"],
                &["/codex-clear", "  "],
                &[" /agy "],
            ),
            Some(DiffBase::Upstream),
        )
        .unwrap();
        assert!(p.db_path.is_none(), "db_path is not drawer-editable");
        assert_eq!(p.worktrees_dir, Some(Some("~/wt".to_string())), "trimmed");
        assert_eq!(p.archive_days, Some(Some(14)));
        assert_eq!(p.log_retention_days, Some(Some(45)));
        assert_eq!(p.diff_base, Some(Some(DiffBase::Upstream)));
        assert_eq!(
            p.dispatch_steps,
            Some(Some(vec!["/clear".to_string(), "/park".to_string()]))
        );
        assert_eq!(
            p.codex_dispatch_steps,
            Some(Some(vec!["/codex-clear".to_string()]))
        );
        assert_eq!(
            p.antigravity_dispatch_steps,
            Some(Some(vec!["/agy".to_string()]))
        );

        let none = BTreeMap::new();
        let p = project_patch(30, 90, Some("   "), &none, None).unwrap();
        assert_eq!(p.worktrees_dir, Some(None));
        assert_eq!(p.diff_base, Some(None), "Auto clears the override");
        assert!(project_patch(0, 90, None, &none, None).is_err());
        assert!(project_patch(30, 0, None, &none, None).is_err());
    }

    #[test]
    fn an_empty_or_absent_step_list_is_an_explicit_empty_one() {
        for given in [steps(&[], &[], &[]), BTreeMap::new()] {
            let p = project_patch(30, 90, None, &given, None).unwrap();
            assert_eq!(p.dispatch_steps, Some(Some(vec![])));
            assert_eq!(p.codex_dispatch_steps, Some(Some(vec![])));
            assert_eq!(p.antigravity_dispatch_steps, Some(Some(vec![])));
        }
    }

    #[test]
    fn skip_permissions_sets_only_that_provider() {
        let mut user = UserConfig::default();
        apply_skip_permissions(&mut user, CliKind::Antigravity, true);
        assert_eq!(user.antigravity.autonomy, Some(true));
        assert_eq!((user.claude.autonomy, user.codex.autonomy), (None, None));
        apply_skip_permissions(&mut user, CliKind::Antigravity, false);
        assert_eq!(user.antigravity.autonomy, Some(false));
    }

    #[test]
    fn a_user_save_sets_paths_and_the_default_and_reports_a_change() {
        let mut user = UserConfig::default();
        user.claude.path = Some("/usr/bin/claude".to_string());
        user.claude.autonomy = Some(true);
        let mut providers = BTreeMap::new();
        providers.insert(CliKind::Claude, Some("/usr/bin/claude".to_string()));
        providers.insert(CliKind::Codex, Some("  /usr/bin/codex  ".to_string()));
        providers.insert(CliKind::Antigravity, Some("   ".to_string()));
        assert!(apply_user_settings(
            &mut user,
            &providers,
            CliKind::Antigravity
        ));
        assert_eq!(user.claude.path.as_deref(), Some("/usr/bin/claude"));
        assert_eq!(user.claude.autonomy, Some(true), "autonomy untouched");
        assert_eq!(user.codex.path.as_deref(), Some("/usr/bin/codex"));
        assert_eq!(user.antigravity.path, None);
        assert_eq!(user.default_cli, Some(CliKind::Antigravity));
        // The same paths again: nothing changed. An absent provider clears its path.
        assert!(!apply_user_settings(&mut user, &providers, CliKind::Claude));
        providers.remove(&CliKind::Codex);
        assert!(apply_user_settings(&mut user, &providers, CliKind::Claude));
        assert_eq!(user.codex.path, None);
    }

    #[test]
    fn a_commit_writes_the_effective_providers_and_seeds_a_shareable_file() {
        let root = std::path::Path::new("/x/proj");
        let mut pc = ProjectConfig::scaffold(root);
        pc.antigravity.path = Some("/usr/bin/agy".to_string());
        pc.antigravity.autonomy = Some(true);
        pc.dispatch.antigravity_steps = vec!["/a".to_string()];
        pc.claude.path = Some("/usr/bin/claude".to_string());
        pc.tasks.archive_days = 7;
        pc.tasks.db_path = std::path::PathBuf::from("/abs/resolved/tasks.db");
        let w = provider_writes(&pc);
        assert_eq!(
            w[&CliKind::Antigravity].path.as_deref(),
            Some("/usr/bin/agy")
        );
        assert_eq!(w[&CliKind::Antigravity].autonomy, Some(true));
        assert_eq!(
            w[&CliKind::Antigravity].dispatch_steps,
            vec!["/a".to_string()]
        );
        assert_eq!(w[&CliKind::Codex].path, None);
        let seed = commit_seed(&pc);
        assert_eq!(seed.root, root);
        assert_eq!(seed.tasks.archive_days, 7);
        assert_eq!(seed.claude.path.as_deref(), Some("/usr/bin/claude"));
        assert_eq!(seed.dispatch.antigravity_steps, vec!["/a".to_string()]);
        // The scaffold's own task DB, not the resolved absolute one.
        assert_eq!(
            seed.tasks.db_path,
            ProjectConfig::scaffold(root).tasks.db_path
        );
    }
}
