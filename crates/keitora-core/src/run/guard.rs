//! A test build's refusal of the user's real homes: when the live-path guard is armed
//! (`keitora_tasks::guard_armed`), [`super::resolve`] refuses settings whose homes are,
//! lie under, or hold one of [`real_homes`]. Production binaries call
//! `keitora_tasks::allow_live_paths` first, which disarms it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use keitora_tasks::path_key::{disk_key, is_within};

use super::{env_names, AgentDiscovery, Homes, OsDirs, RunError};

/// Whether [`super::resolve_with`] refuses the real homes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guard {
    Armed,
    Off,
}

/// The user's real homes, as the OS and the profile variables name them: Keitora's
/// (`<config>/keitora`, `<data_local>/keitora`, `~/.keitora`), herdr's, the agent CLIs'
/// (`~/.claude`, `~/.codex`, `~/.gemini`) and the app's data folders. Homes an override
/// variable names are left out: a Test home's launcher sets those to the Test home.
pub fn real_homes(os: &OsDirs, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut homes = Vec::new();
    homes.extend(os.config.as_ref().map(|d| d.join("keitora")));
    homes.extend(os.data_local.as_ref().map(|d| d.join("keitora")));
    let var = if cfg!(windows) {
        env_names::USERPROFILE
    } else {
        env_names::HOME
    };
    let profile_var = keitora_tasks::usable_override(env(var)).map(PathBuf::from);
    let mut profiles: Vec<PathBuf> = os.home.iter().cloned().collect();
    profiles.extend(profile_var);
    for p in &profiles {
        for sub in [".keitora", ".herdr", ".claude", ".codex", ".gemini"] {
            homes.push(p.join(sub));
        }
    }
    for base in [&os.data_local, &os.state].into_iter().flatten() {
        for name in [
            "com.keitora.dispatch",
            "com.keitora.gpui-preview",
            "keitora-gpui-poc",
        ] {
            homes.push(base.join(name));
        }
    }
    homes.dedup();
    homes
}

/// Refuse `homes` when one of its folders is, lies under, or holds one of `real`.
pub fn refuse_real_homes(homes: &Homes, real: &[PathBuf]) -> Result<(), RunError> {
    let mut checked: Vec<&Path> = vec![
        &homes.keitora_home,
        &homes.config_home,
        &homes.data_dir,
        &homes.user.home,
        &homes.user.claude_config,
        &homes.user.codex_home,
        &homes.herdr.home,
    ];
    if let AgentDiscovery::Only(dir) = &homes.agents {
        checked.push(dir);
    }
    checked
        .into_iter()
        .try_for_each(|path| refuse_overlap(path, real))
}

/// Refuse `path` when it is, lies under, or holds one of `real` (a `--home` root that
/// holds `~/.keitora` is refused, though none of its own folders is inside it).
pub(super) fn refuse_overlap(path: &Path, real: &[PathBuf]) -> Result<(), RunError> {
    let key = disk_key(path);
    match real.iter().find(|h| {
        let h = disk_key(h);
        is_within(&key, &h) || is_within(&h, &key)
    }) {
        Some(home) => Err(RunError::RealHome {
            path: path.to_path_buf(),
            home: home.clone(),
        }),
        None => Ok(()),
    }
}
