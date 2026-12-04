//! The app's identity: the installed Keitora's (`shell::brand::MAIN`, app id
//! `com.keitora.dispatch`). Its data folder is `%LOCALAPPDATA%\com.keitora.dispatch`, which
//! its first start fills from the Tauri app's data (`shell::first_run`).
//!
//! The data folder comes from the Run settings (`keitora_core::run`): a given one (a flag,
//! `--home`, or `KEITORA_DATA_DIR`) is a throwaway folder kept apart from the
//! installed app's, and the default is `%LOCALAPPDATA%\<app id>` (or the XDG state folder).
//! A run without homes (a demo, screenshot or perf run) has none and keeps no state.
//! `KEITORA_HOME` never picks it: that variable moves the
//! *live* Keitora home. A data folder inside the Keitora home is refused, so the app never
//! writes there.

use std::path::{Component, Path, PathBuf};

use keitora_core::run::{Homes, RunSettings};

use super::brand::Brand;

/// The identity this build carries (`shell::brand`).
pub const BRAND: Brand = super::brand::MAIN;
/// The AppUserModelID / bundle identifier.
pub const APP_ID: &str = BRAND.app_id;
/// The product name.
pub const APP_NAME: &str = BRAND.app_name;
/// The version this build reports (the updater's current version, `--version`, the log, the
/// status writer row): the app crate's.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Points the data folder somewhere else (a mock run kept apart from the installed one).
pub const DATA_DIR_ENV: &str = keitora_core::run::env_names::DATA_DIR;
/// The data folder's name under `%LOCALAPPDATA%` (or the XDG state folder).
pub const DATA_DIR_NAME: &str = APP_ID;

/// Where the app keeps its data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataDir {
    /// The default folder under the user's local app data.
    Local { dir: PathBuf },
    /// A given folder (a flag, `--home` or `KEITORA_DATA_DIR`).
    Given(PathBuf),
    /// No usable folder; the reason when one was refused.
    None(Option<String>),
}

impl DataDir {
    /// The folder, if there is one.
    pub fn dir(&self) -> Option<&Path> {
        match self {
            DataDir::Local { dir } | DataDir::Given(dir) => Some(dir),
            DataDir::None(_) => None,
        }
    }
}

impl DataDir {
    /// The data folder of a run with `homes`: the default one, or a given one, refused when
    /// it lies inside the Keitora home.
    pub fn from_settings(homes: &Homes) -> DataDir {
        let dir = homes.data_dir.clone();
        if !homes.data_dir_is_explicit() {
            return DataDir::Local { dir };
        }
        let live = [homes.keitora_home.clone(), homes.user.home.join(".keitora")];
        if let Some(home) = live.iter().find(|h| is_within(&dir, h)) {
            return DataDir::None(Some(format!(
                "the data folder ({}) is inside the live Keitora home ({}); running without saved state",
                dir.display(),
                home.display()
            )));
        }
        DataDir::Given(dir)
    }

    /// The data folder of the run `settings`: none for a run without homes.
    pub fn of(settings: &RunSettings) -> DataDir {
        settings
            .homes
            .as_ref()
            .map_or(DataDir::None(None), DataDir::from_settings)
    }
}

/// Whether `path` is `home` or inside it, by path components after normalising both
/// (so `~/.keitora-x` is not inside `~/.keitora`).
pub fn is_within(path: &Path, home: &Path) -> bool {
    let (p, h) = (normalise(path), normalise(home));
    let (mut p, h) = (comparable(&p), comparable(&h));
    if h.is_empty() || p.len() < h.len() {
        return false;
    }
    p.truncate(h.len());
    p == h
}

/// Whether paths ignore letter case here: the same answer as the task store's
/// `path_key::FOLD_CASE`, which this crate reaches only in its tests.
const FOLD_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// A path's components as comparable text: case-folded where paths ignore case (Windows and
/// a Mac). On a Mac this changed every lock name once, which was safe only because no Mac
/// build had been released before it.
fn comparable(p: &Path) -> Vec<String> {
    p.components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| {
            let s = c.as_os_str().to_string_lossy().into_owned();
            if FOLD_CASE {
                s.to_lowercase()
            } else {
                s
            }
        })
        .collect()
}

/// `path` resolved lexically, then with its deepest existing ancestor canonicalised (links, junctions and short
/// names resolved; no `\\?\` prefix) and the rest appended, so a folder that doesn't exist
/// yet compares like one that does.
pub fn normalise(path: &Path) -> PathBuf {
    let lexical = lexical(path);
    let mut rest = Vec::new();
    let mut cur = lexical.as_path();
    loop {
        if let Ok(real) = dunce::canonicalize(cur) {
            return rest.iter().rev().fold(real, |acc, c| acc.join(c));
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                cur = parent;
            }
            _ => return dunce::simplified(&lexical).to_path_buf(),
        }
    }
}

/// `path` with its `.` steps dropped and each `..` taking off the step before it, without
/// touching the disk (a `..` past the root stays at the root).
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    None | Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.pop();
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// The single-instance name for a state file and an executable: one per pair, so the
/// installed app, a run on another home and another worktree's build each keep their
/// own, while launching the same build on the same home again finds the first.
pub fn instance_name(state: &Path, exe: &Path) -> String {
    let key = format!(
        "{}\0{}",
        comparable(&normalise(state)).join("/"),
        comparable(&normalise(exe)).join("/")
    );
    format!(
        "keitora-app-{:016x}",
        keitora_core::digest::fnv1a64(key.as_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_file::tests::TempDir;

    use keitora_core::run::{env_names, resolve_with, Guard, OsDirs, RunArgs};
    use std::ffi::OsString;

    /// The homes of an installed build over `vars`, with `user` as the profile and `local`
    /// as the local app-data base, and `data` given or not.
    fn homes(user: &Path, local: &Path, data: Option<PathBuf>, keitora: Option<PathBuf>) -> Homes {
        let vars: Vec<(&str, OsString)> = vec![
            (env_names::USERPROFILE, user.into()),
            (env_names::HOME, user.into()),
            (env_names::LOCALAPPDATA, local.into()),
        ];
        let env = |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        let os = OsDirs {
            home: Some(user.to_path_buf()),
            config: Some(user.join("config")),
            data_local: Some(local.to_path_buf()),
            state: None,
        };
        let args = RunArgs {
            installed: true,
            data_dir: data,
            keitora_home: keitora,
            data_dir_name: DATA_DIR_NAME,
            ..RunArgs::default()
        };
        resolve_with(&args, &env, &os, &[], Guard::Off)
            .expect("an installed build resolves")
            .homes
            .expect("homes")
    }

    #[test]
    fn a_default_data_dir_is_local() {
        let user = TempDir::new("id-user");
        let local = TempDir::new("id-local");
        assert_eq!(
            DataDir::from_settings(&homes(&user.0, &local.0, None, None)),
            DataDir::Local {
                dir: local.0.join(DATA_DIR_NAME),
            }
        );
    }

    #[test]
    fn an_explicit_data_dir_is_given() {
        let user = TempDir::new("id-given-user");
        let local = TempDir::new("id-given-local");
        let given = TempDir::new("id-given");
        assert_eq!(
            DataDir::from_settings(&homes(&user.0, &local.0, Some(given.0.clone()), None)),
            DataDir::Given(given.0.clone())
        );
    }

    #[test]
    fn a_run_without_homes_has_no_data_folder() {
        assert_eq!(DataDir::of(&RunSettings::demo()), DataDir::None(None));
    }

    #[test]
    fn a_data_folder_inside_the_live_home_is_refused() {
        let user = TempDir::new("id-live");
        let local = TempDir::new("id-live-local");
        let live = user.0.join(".keitora");
        std::fs::create_dir_all(&live).unwrap();
        // Inside `~/.keitora`, even where the folder doesn't exist yet.
        for inside in [
            live.clone(),
            live.join("proj"),
            live.join("not").join("yet"),
        ] {
            let d = DataDir::from_settings(&homes(&user.0, &local.0, Some(inside.clone()), None));
            assert!(
                matches!(&d, DataDir::None(Some(why)) if why.contains("live Keitora home")),
                "{inside:?}: {d:?}"
            );
        }
        // Inside a moved Keitora home.
        let moved = TempDir::new("id-live-moved");
        let d = DataDir::from_settings(&homes(
            &user.0,
            &local.0,
            Some(moved.0.join("sub")),
            Some(moved.0.clone()),
        ));
        assert!(matches!(d, DataDir::None(Some(_))), "{d:?}");
        // A sibling whose name only starts the same is not inside.
        let sibling = user.0.join(".keitora-other");
        assert_eq!(
            DataDir::from_settings(&homes(&user.0, &local.0, Some(sibling.clone()), None)),
            DataDir::Given(sibling)
        );
    }

    #[test]
    fn a_parent_step_never_sneaks_a_data_folder_into_the_live_home() {
        let user = TempDir::new("id-dotdot");
        let local = TempDir::new("id-dotdot-local");
        let live = user.0.join(".keitora");
        std::fs::create_dir_all(&live).unwrap();
        // Through a folder that doesn't exist, then back up and in.
        let sneaky = user
            .0
            .join("missing")
            .join("..")
            .join(".keitora")
            .join("proj");
        assert!(matches!(
            DataDir::from_settings(&homes(&user.0, &local.0, Some(sneaky), None)),
            DataDir::None(Some(_))
        ));
        // And `.` steps change nothing.
        let dotted = live.join(".").join("x");
        assert!(is_within(&dotted, &live));
    }

    #[cfg(windows)]
    #[test]
    fn the_live_home_check_sees_through_case_and_verbatim_prefixes() {
        let user = TempDir::new("id-case");
        let live = user.0.join(".keitora");
        std::fs::create_dir_all(&live).unwrap();
        let upper = PathBuf::from(live.to_string_lossy().to_uppercase()).join("x");
        assert!(is_within(&upper, &live));
        let verbatim = PathBuf::from(format!(r"\\?\{}", live.join("y").display()));
        assert!(is_within(&verbatim, &live));
        assert!(!is_within(&user.0.join(".keitorax"), &live));
    }

    #[test]
    fn paths_fold_case_where_the_task_store_folds_them() {
        assert_eq!(FOLD_CASE, keitora_tasks::path_key::FOLD_CASE);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn two_spellings_of_one_mac_folder_give_one_lock_name() {
        let d = TempDir::new("id-case");
        let exe = d.0.join("a").join("keitora-app");
        let (lower, upper) = (d.0.join("data"), d.0.join("DATA"));
        assert_eq!(instance_name(&lower, &exe), instance_name(&upper, &exe));
        let other = d.0.join("data-2");
        assert_ne!(instance_name(&lower, &exe), instance_name(&other, &exe));
    }

    #[test]
    fn instance_names_are_stable_per_folder_and_build() {
        let d = TempDir::new("id-inst");
        let (data, exe) = (d.0.join("data"), d.0.join("a").join("keitora-app.exe"));
        let name = instance_name(&data, &exe);
        assert!(name.starts_with("keitora-app-"));
        assert_eq!(name.len(), "keitora-app-".len() + 16);
        assert_eq!(name, instance_name(&data, &exe));
        // Another build or another data folder gets its own.
        assert_ne!(
            name,
            instance_name(&data, &d.0.join("b").join("keitora-app.exe"))
        );
        assert_ne!(name, instance_name(&d.0.join("other"), &exe));
    }

    #[cfg(windows)]
    #[test]
    fn instance_names_ignore_case_and_verbatim_prefixes_on_windows() {
        let d = TempDir::new("id-inst-case");
        let (data, exe) = (d.0.join("data"), d.0.join("keitora-app.exe"));
        let upper = |p: &Path| PathBuf::from(p.to_string_lossy().to_uppercase());
        let verbatim = |p: &Path| PathBuf::from(format!(r"\\?\{}", p.display()));
        let name = instance_name(&data, &exe);
        assert_eq!(name, instance_name(&upper(&data), &upper(&exe)));
        assert_eq!(name, instance_name(&verbatim(&data), &exe));
    }
}
