//! Persisting a worktree's provider state to the registry file the caller names.

use keitora_tasks::{CliKind, ProviderIds};

/// Persist provider state for one worktree of the already-resolved `project`, on the
/// registry file at `registry`. Each id follows its intent (`Keep` leaves it, `Clear`
/// removes it, `Set` writes it); `cli` is always written. The load-modify-save holds
/// the registry write lock throughout, and saves only when the project is registered.
pub fn persist_worktree_cli_at(
    registry: &std::path::Path,
    project: &keitora_tasks::ProjectConfig,
    worktree: &str,
    cli: CliKind,
    ids: ProviderIds,
) -> Result<(), String> {
    let current = project.worktree_entries();
    let matched = keitora_tasks::UserConfig::update_at(registry, |user| {
        user.set_worktree_provider_state_by_root(&project.root, worktree, cli, ids, &current)
            .then_some(())
    })
    .map_err(|e| e.to_string())?
    .is_some();
    if !matched {
        return Err(format!(
            "project {} is not registered; cannot persist transfer state",
            project.project.name
        ));
    }
    Ok(())
}

/// Why a narrow write refuses a change that reaches past the worktree's agent fields.
pub const NARROW_WIDER: &str =
    "the registry change would reach past this worktree's agent and conversation ids";

/// [`persist_worktree_cli_at`] on a registry another Keitora shares (the user's own, which
/// their Keitora watches and writes): the same change, narrowed, as a compare-and-swap
/// ([`keitora_tasks::try_update_shared_at`]). The file is read once, and those bytes must
/// round-trip through this build without dropping a key it doesn't know; exactly one
/// registered project must have `project`'s root. After the change, everything but that
/// project's `worktree` entry must read as before, and that entry may differ only in its
/// `cli` and its conversation ids (it is added, as the project reads it, when the registry
/// had none). A registry with no worktree list of its own for the project gets the list the
/// project reads: the same entries, now kept in the registry. The save happens only while the
/// file still holds the bytes read (once retried, then refused). Anything wider is refused
/// and nothing is written.
pub fn persist_worktree_cli_narrow_at(
    registry: &std::path::Path,
    project: &keitora_tasks::ProjectConfig,
    worktree: &str,
    cli: CliKind,
    ids: ProviderIds,
) -> Result<(), String> {
    persist_narrow_with(registry, project, worktree, cli, ids, || {})
}

/// [`persist_worktree_cli_narrow_at`] with `before_save` run between the change and the
/// compare (a test stands in for the other Keitora there).
fn persist_narrow_with(
    registry: &std::path::Path,
    project: &keitora_tasks::ProjectConfig,
    worktree: &str,
    cli: CliKind,
    ids: ProviderIds,
    before_save: impl FnMut(),
) -> Result<(), String> {
    let current = project.worktree_entries();
    let root = keitora_tasks::canonical_key(&project.root);
    keitora_tasks::try_update_shared_at_with(registry, before_save, |user| {
        let keys: Vec<String> = user
            .projects
            .iter()
            .filter(|(_, p)| keitora_tasks::canonical_key(&p.path) == root)
            .map(|(k, _)| k.clone())
            .collect();
        let key = match keys.as_slice() {
            [key] => key.clone(),
            [] => {
                return Err(format!(
                    "project {} is not registered; cannot persist transfer state",
                    project.project.name
                ))
            }
            _ => {
                return Err(format!(
                    "project {} is registered more than once; cannot persist transfer state",
                    project.project.name
                ))
            }
        };
        let before = user.clone();
        if !user.set_worktree_provider_state_by_root(
            &project.root,
            worktree,
            cli,
            ids.clone(),
            &current,
        ) {
            return Err(NARROW_WIDER.to_string());
        }
        only_the_lane_changed(&before, user, &key, worktree, &current)
    })
}

/// `Ok` when `after` differs from `before` only in project `key`'s `worktree` entry, and
/// there only in its `cli` and conversation ids. `current` is the project's list when the
/// registry had none.
fn only_the_lane_changed(
    before: &keitora_tasks::UserConfig,
    after: &keitora_tasks::UserConfig,
    key: &str,
    worktree: &str,
    current: &[keitora_tasks::WorktreeEntry],
) -> Result<(), String> {
    use keitora_tasks::WorktreeEntry;
    let wider = || NARROW_WIDER.to_string();
    // Everything but the project's worktree list, as it serializes.
    let rest = |u: &keitora_tasks::UserConfig| -> Result<serde_json::Value, String> {
        let mut v = serde_json::to_value(u).map_err(|e| e.to_string())?;
        if let Some(p) = v
            .get_mut("projects")
            .and_then(|p| p.get_mut(key))
            .and_then(serde_json::Value::as_object_mut)
        {
            p.remove("worktrees");
        }
        Ok(v)
    };
    if rest(before)? != rest(after)? {
        return Err(wider());
    }
    let base = before
        .projects
        .get(key)
        .and_then(|p| p.worktrees.clone())
        .unwrap_or_else(|| current.to_vec());
    let got = after
        .projects
        .get(key)
        .and_then(|p| p.worktrees.as_deref())
        .ok_or_else(wider)?;
    let lane = |e: &&WorktreeEntry| e.name == worktree;
    let others = |l: &[WorktreeEntry]| -> Vec<WorktreeEntry> {
        l.iter().filter(|e| !lane(e)).cloned().collect()
    };
    if others(&base) != others(got) || got.iter().filter(lane).count() != 1 {
        return Err(wider());
    }
    let old = base
        .iter()
        .chain(current)
        .find(lane)
        .cloned()
        .unwrap_or_else(|| WorktreeEntry::name_only(worktree));
    let new = got.iter().find(lane).ok_or_else(wider)?;
    let bare = |e: &WorktreeEntry| WorktreeEntry {
        cli: None,
        codex_thread_id: None,
        claude_session_id: None,
        antigravity_conversation_id: None,
        ..e.clone()
    };
    if bare(&old) != bare(new) {
        return Err(wider());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::resolve_project;
    use crate::transfer::tests::{registry_in, two_projects};
    use keitora_tasks::FieldIntent;

    fn entry<'a>(
        user: &'a keitora_tasks::UserConfig,
        key: &str,
        worktree: &str,
    ) -> Option<&'a keitora_tasks::WorktreeEntry> {
        user.projects[key]
            .worktrees
            .as_ref()?
            .iter()
            .find(|e| e.name == worktree)
    }

    #[test]
    fn persist_worktree_cli_resolves_by_project_not_active() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        two_projects(tmp.path()).save_to(&reg).unwrap();

        let user = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        persist_worktree_cli_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thread-a".into())),
        )
        .unwrap();

        let after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let alpha = entry(&after, "key-two", "alpha").expect("proj-b entry written");
        assert_eq!(alpha.cli, Some(CliKind::Codex));
        assert_eq!(alpha.codex_thread_id.as_deref(), Some("thread-a"));
        assert_eq!(alpha.claude_session_id, None);
        assert!(
            entry(&after, "key-one", "alpha").is_none(),
            "the active project is untouched"
        );

        // A failed import clears the thread and keeps the Claude session.
        persist_worktree_cli_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep()
                .with(CliKind::Codex, FieldIntent::Clear)
                .with(CliKind::Claude, FieldIntent::Set("sess-1".into())),
        )
        .unwrap();
        let after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let alpha = entry(&after, "key-two", "alpha").unwrap();
        assert_eq!(alpha.codex_thread_id, None);
        assert_eq!(alpha.claude_session_id.as_deref(), Some("sess-1"));
    }

    #[test]
    fn persist_worktree_cli_unregistered_project_errors_without_writing() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        two_projects(tmp.path()).save_to(&reg).unwrap();
        let before = std::fs::read(&reg).unwrap();

        // A project that resolves but is not in the saved registry.
        let other = tmp.path().join("other-proj");
        std::fs::create_dir_all(&other).unwrap();
        let mut unsaved = keitora_tasks::UserConfig::default();
        unsaved.register("other-proj", other);
        let config = resolve_project(&unsaved, "other-proj", &roots).unwrap();

        let err = persist_worktree_cli_at(
            &reg,
            &config,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thread-a".into())),
        )
        .unwrap_err();
        assert_eq!(
            err,
            "project other-proj is not registered; cannot persist transfer state"
        );
        assert_eq!(std::fs::read(&reg).unwrap(), before, "nothing was written");
    }

    #[test]
    fn switch_persists_cli_and_clears_target_id() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        two_projects(tmp.path()).save_to(&reg).unwrap();

        let user = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        // On Claude with a session, plus a stale id from an earlier switch.
        persist_worktree_cli_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Claude,
            ProviderIds::keep()
                .with(CliKind::Claude, FieldIntent::Set("s1".into()))
                .with(CliKind::Antigravity, FieldIntent::Set("old".into())),
        )
        .unwrap();

        let plan = crate::transfer::switch::switch_plan(CliKind::Antigravity);
        persist_worktree_cli_at(&reg, &config_b, "alpha", plan.cli, plan.ids).unwrap();

        let after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let alpha = entry(&after, "key-two", "alpha").unwrap();
        assert_eq!(alpha.cli, Some(CliKind::Antigravity));
        assert_eq!(alpha.claude_session_id.as_deref(), Some("s1"));
        assert_eq!(alpha.antigravity_conversation_id, None);
    }

    #[test]
    fn persist_worktree_cli_writes_antigravity_and_keeps_other_ids() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        two_projects(tmp.path()).save_to(&reg).unwrap();

        let user = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        persist_worktree_cli_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep()
                .with(CliKind::Codex, FieldIntent::Set("thread-a".into()))
                .with(CliKind::Claude, FieldIntent::Set("sess-1".into())),
        )
        .unwrap();
        persist_worktree_cli_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Antigravity,
            ProviderIds::keep().with(CliKind::Antigravity, FieldIntent::Set("conv-1".into())),
        )
        .unwrap();

        let after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let alpha = entry(&after, "key-two", "alpha").unwrap();
        assert_eq!(alpha.cli, Some(CliKind::Antigravity));
        assert_eq!(alpha.antigravity_conversation_id.as_deref(), Some("conv-1"));
        assert_eq!(alpha.codex_thread_id.as_deref(), Some("thread-a"));
        assert_eq!(alpha.claude_session_id.as_deref(), Some("sess-1"));
    }

    /// `proj-b` with a registry list of its own: `alpha` on Claude with a session, and
    /// `beta` on Codex with a thread.
    fn listed(reg: &std::path::Path, tmp: &std::path::Path) -> keitora_tasks::ProjectConfig {
        let roots = keitora_tasks::PathRoots::for_test(&tmp.join("roots"));
        two_projects(tmp).save_to(reg).unwrap();
        let user = keitora_tasks::UserConfig::load_from(reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        persist_worktree_cli_at(
            reg,
            &config_b,
            "alpha",
            CliKind::Claude,
            ProviderIds::keep().with(CliKind::Claude, FieldIntent::Set("s1".into())),
        )
        .unwrap();
        let user = keitora_tasks::UserConfig::load_from(reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        persist_worktree_cli_at(
            reg,
            &config_b,
            "beta",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("t-beta".into())),
        )
        .unwrap();
        let user = keitora_tasks::UserConfig::load_from(reg).unwrap();
        resolve_project(&user, "proj-b", &roots).unwrap()
    }

    /// The narrow write sets the worktree's `cli` and ids, and the rest of the file is
    /// byte for byte what it was: putting the entry's old values back gives the old file.
    #[test]
    fn the_narrow_write_changes_only_the_worktree_s_agent_and_ids() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        let config_b = listed(&reg, tmp.path());
        let before = std::fs::read(&reg).unwrap();
        let old = entry(
            &keitora_tasks::UserConfig::load_from(&reg).unwrap(),
            "key-two",
            "alpha",
        )
        .cloned()
        .unwrap();

        persist_worktree_cli_narrow_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep()
                .with(CliKind::Codex, FieldIntent::Set("t-new".into()))
                .with(CliKind::Claude, FieldIntent::Set("s2".into())),
        )
        .unwrap();

        let mut after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let alpha = entry(&after, "key-two", "alpha").unwrap();
        assert_eq!(alpha.cli, Some(CliKind::Codex));
        assert_eq!(alpha.codex_thread_id.as_deref(), Some("t-new"));
        assert_eq!(alpha.claude_session_id.as_deref(), Some("s2"));
        let list = after
            .projects
            .get_mut("key-two")
            .unwrap()
            .worktrees
            .as_mut()
            .unwrap();
        let back = list.iter_mut().find(|e| e.name == "alpha").unwrap();
        *back = old;
        let restored = tmp.path().join("restored.toml");
        after.save_to(&restored).unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), before);
    }

    /// The user's Keitora writing the registry while the narrow write runs: that change is
    /// never overwritten. Raced on every attempt, the write refuses and the other change
    /// survives; nothing of this write lands.
    #[test]
    fn the_narrow_write_never_overwrites_a_concurrent_change() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        let config_b = listed(&reg, tmp.path());
        let mut n = 0;
        let err = persist_narrow_with(
            &reg,
            &config_b,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("t-new".into())),
            || {
                n += 1;
                let mut other = keitora_tasks::UserConfig::load_from(&reg).unwrap();
                other.set_active(if n % 2 == 1 { "key-two" } else { "key-one" });
                other.save_to(&reg).unwrap();
            },
        )
        .unwrap_err();
        assert_eq!(err, keitora_tasks::REGISTRY_CHANGED);
        let after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        assert_eq!(
            after.active.as_deref(),
            Some("key-one"),
            "the other change survives"
        );
        let alpha = entry(&after, "key-two", "alpha").unwrap();
        assert_ne!(alpha.codex_thread_id.as_deref(), Some("t-new"));
    }

    /// A project with no list of its own gets the list it reads, with only the worktree's
    /// agent fields set.
    #[test]
    fn the_narrow_write_keeps_the_project_s_own_list() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        two_projects(tmp.path()).save_to(&reg).unwrap();
        let user = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        let plan = crate::transfer::switch::switch_plan(CliKind::Codex);
        persist_worktree_cli_narrow_at(&reg, &config_b, "alpha", plan.cli, plan.ids).unwrap();
        let after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let alpha = entry(&after, "key-two", "alpha").unwrap();
        assert_eq!(alpha.cli, Some(CliKind::Codex));
        assert!(entry(&after, "key-one", "alpha").is_none());
    }

    /// A key this build doesn't know would be dropped by the save: refused, nothing
    /// written.
    #[test]
    fn the_narrow_write_refuses_a_registry_it_would_lose_keys_of() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        let config_b = listed(&reg, tmp.path());
        let mut text = std::fs::read_to_string(&reg).unwrap();
        text.insert_str(0, "future_setting = true\n");
        std::fs::write(&reg, &text).unwrap();
        let err = persist_worktree_cli_narrow_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep(),
        )
        .unwrap_err();
        assert!(err.contains("future_setting"), "{err}");
        assert_eq!(std::fs::read_to_string(&reg).unwrap(), text);
    }

    /// Two registry keys over one root, or none: refused, nothing written.
    #[test]
    fn the_narrow_write_needs_exactly_one_registered_project() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        let mut user = two_projects(tmp.path());
        user.register("key-three", tmp.path().join("proj-b"));
        user.save_to(&reg).unwrap();
        let before = std::fs::read(&reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        let err = persist_worktree_cli_narrow_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep(),
        )
        .unwrap_err();
        assert!(err.contains("more than once"), "{err}");
        assert_eq!(std::fs::read(&reg).unwrap(), before);

        let other = tmp.path().join("other-proj");
        std::fs::create_dir_all(&other).unwrap();
        let mut unsaved = keitora_tasks::UserConfig::default();
        unsaved.register("other-proj", other);
        let config = resolve_project(&unsaved, "other-proj", &roots).unwrap();
        let err = persist_worktree_cli_narrow_at(
            &reg,
            &config,
            "alpha",
            CliKind::Codex,
            ProviderIds::keep(),
        )
        .unwrap_err();
        assert!(err.contains("not registered"), "{err}");
        assert_eq!(std::fs::read(&reg).unwrap(), before);
    }

    /// Any change past the worktree's agent fields is wider than the narrow write.
    #[test]
    fn a_change_past_the_lane_s_agent_fields_is_refused() {
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        let config_b = listed(&reg, tmp.path());
        let before = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let current = config_b.worktree_entries();
        let check = |after: &keitora_tasks::UserConfig| {
            only_the_lane_changed(&before, after, "key-two", "alpha", &current)
        };
        let lane =
            |u: &mut keitora_tasks::UserConfig, name: &str| -> keitora_tasks::WorktreeEntry {
                u.projects["key-two"]
                    .worktrees
                    .as_ref()
                    .unwrap()
                    .iter()
                    .find(|e| e.name == name)
                    .cloned()
                    .unwrap()
            };
        let set = |u: &mut keitora_tasks::UserConfig, e: keitora_tasks::WorktreeEntry| {
            let list = u
                .projects
                .get_mut("key-two")
                .unwrap()
                .worktrees
                .as_mut()
                .unwrap();
            let at = list.iter().position(|x| x.name == e.name).unwrap();
            list[at] = e;
        };

        // Only the lane's agent and ids: accepted.
        let mut ok = before.clone();
        let mut alpha = lane(&mut ok, "alpha");
        alpha.cli = Some(CliKind::Codex);
        alpha.codex_thread_id = Some("t".into());
        set(&mut ok, alpha);
        assert_eq!(check(&ok), Ok(()));

        // The active project.
        let mut wide = before.clone();
        wide.set_active("key-two");
        assert_eq!(check(&wide), Err(NARROW_WIDER.to_string()));
        // Another worktree's ids.
        let mut wide = before.clone();
        let mut beta = lane(&mut wide, "beta");
        beta.codex_thread_id = None;
        set(&mut wide, beta);
        assert_eq!(check(&wide), Err(NARROW_WIDER.to_string()));
        // The lane's path.
        let mut wide = before.clone();
        let mut alpha = lane(&mut wide, "alpha");
        alpha.path = Some(tmp.path().join("elsewhere"));
        set(&mut wide, alpha);
        assert_eq!(check(&wide), Err(NARROW_WIDER.to_string()));
        // A worktree added.
        let mut wide = before.clone();
        wide.projects
            .get_mut("key-two")
            .unwrap()
            .worktrees
            .as_mut()
            .unwrap()
            .push(keitora_tasks::WorktreeEntry::name_only("gamma"));
        assert_eq!(check(&wide), Err(NARROW_WIDER.to_string()));
        // Another project's list.
        let mut wide = before.clone();
        wide.projects.get_mut("key-one").unwrap().worktrees = Some(Vec::new());
        assert_eq!(check(&wide), Err(NARROW_WIDER.to_string()));
    }

    /// A home made narrow writes through the narrow write; the default writes whole.
    #[test]
    fn a_transfer_home_persists_the_way_it_was_made() {
        use crate::transfer::{ChildEnv, RegistryWrite, TransferHome};
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        let config_b = listed(&reg, tmp.path());
        let home = || {
            TransferHome::new(
                reg.clone(),
                tmp.path().join("projects"),
                None,
                tmp.path().join("scratch"),
                ChildEnv::Inherit,
            )
        };
        assert_eq!(home().registry_write(), RegistryWrite::Whole);
        let narrow = home().narrow_registry_write();
        assert_eq!(narrow.registry_write(), RegistryWrite::Narrow);
        let mut text = std::fs::read_to_string(&reg).unwrap();
        text.insert_str(0, "future_setting = true\n");
        std::fs::write(&reg, &text).unwrap();
        let err = narrow
            .persist(&config_b, "alpha", CliKind::Codex, ProviderIds::keep())
            .unwrap_err();
        assert!(err.contains("future_setting"), "{err}");
        home()
            .persist(&config_b, "alpha", CliKind::Codex, ProviderIds::keep())
            .unwrap();
        let after = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        assert_eq!(
            entry(&after, "key-two", "alpha").unwrap().cli,
            Some(CliKind::Codex)
        );
    }
}
