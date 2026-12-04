//! The home a run opens: the installed build's is the user's own, and `--home` (or the other
//! Run-settings flags) names another. A development build is never the installed one, so a
//! `cargo run` given no home stays on the demo data.

use std::path::PathBuf;

use keitora_live::Home;

use crate::shell::identity::DataDir;

/// The terminals' place on real projects with no lane yet (a fresh install, or no worktree
/// on disk): lanes are fixed at start-up.
pub const NO_LANES: &str = "No terminals yet: none of your projects has a worktree here. Add \
     a project, or reconnect the drive a worktree is on; its terminal opens the next time \
     Keitora starts.";

/// Whether a home that doesn't open shows the start-failure window: only on a plain launch
/// (`plain`: no arguments) of the installed build (`installed`); any other run is refused
/// as a bad command line.
pub fn applies(plain: bool, installed: bool) -> bool {
    plain && installed
}

/// Whether this process is the installed build: a release build with the bundled
/// keitora-herdr beside it (never a `cargo run`, which is a debug build without one).
pub fn installed() -> bool {
    !cfg!(debug_assertions)
        && std::env::current_exe()
            .ok()
            .and_then(|exe| keitora_core::herdr_bundle::bundled_herdr_dir(&exe))
            .is_some()
}

/// Open this run's home: its data folder first (the installed app's own made if it isn't
/// there yet, as on a fresh install), then the home the Run settings `settings` name, its
/// lanes fixed now. Start-up and the start-failure window's Retry both run it.
pub fn open(
    data_dir: &DataDir,
    installed: bool,
    settings: &keitora_core::run::RunSettings,
) -> Result<Home, String> {
    prepare_data_folder(data_dir, installed)?;
    let home = Home::new(settings)?;
    keitora_probe_counters::stamps::stamp("home_open");
    Ok(home)
}

/// [`data_folder`], made when it is the installed app's own and isn't there yet (a fresh
/// install: nothing else has written it before the projects are chosen).
pub fn prepare_data_folder(data_dir: &DataDir, installed: bool) -> Result<PathBuf, String> {
    let data = data_folder(data_dir, installed)?;
    if matches!(data_dir, DataDir::Local { .. }) {
        std::fs::create_dir_all(&data)
            .map_err(|e| format!("can't make the data folder {}: {e}", data.display()))?;
    }
    Ok(data)
}

/// What a run on a home does with its opening.
#[derive(Debug, PartialEq, Eq)]
pub enum Start<T> {
    /// It opened.
    Run(T),
    /// The installed app's own launch couldn't open it: the start-failure window, with the
    /// cause and a Retry, never the demo data.
    Failed(String),
    /// A run with arguments: refused, as any bad argument.
    Refused(String),
}

/// What `chosen` comes to for a run that did (`plain_installed`, a plain launch of the
/// installed app) or didn't open the projects by itself.
pub fn start<T>(plain_installed: bool, chosen: Result<T, String>) -> Start<T> {
    match chosen {
        Ok(t) => Start::Run(t),
        Err(e) if plain_installed => Start::Failed(e),
        Err(e) => Start::Refused(e),
    }
}

/// The data folder a run on a home keeps its server in: the installed app's own, or (a
/// development build, which must never replace the installed app's server) a given one.
pub fn data_folder(data: &DataDir, installed: bool) -> Result<PathBuf, String> {
    match data {
        DataDir::Given(d) => Ok(d.clone()),
        DataDir::Local { dir, .. } if installed => Ok(dir.clone()),
        DataDir::Local { .. } => Err(format!(
            "a development build keeps its terminal server in a data folder of its own: give \
             it --home DIR (or set {})",
            crate::shell::identity::DATA_DIR_ENV
        )),
        DataDir::None(why) => Err(why
            .clone()
            .unwrap_or_else(|| "the app has no data folder for its terminal server".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_file::tests::TempDir;

    #[test]
    fn only_a_plain_launch_of_the_installed_build_shows_the_start_failure() {
        assert!(applies(true, true));
        assert!(!applies(false, true), "a launch with arguments");
        assert!(!applies(true, false), "a development build");
        // A test build is never the installed one.
        assert!(!installed());
    }

    /// A run opens the home its Run settings name, with a lane in every registered worktree
    /// on disk; a run with no data folder opens none.
    #[test]
    fn a_run_opens_the_home_its_settings_name_with_its_lanes() {
        use keitora_test_home::TestHome;
        let th = TestHome::temp(&keitora_surfaces::World::standard());
        let settings = th.run_settings().unwrap();
        let data = DataDir::of(&settings);
        assert_eq!(data, DataDir::Given(th.data()));
        let home = open(&data, false, &settings).unwrap();
        let server = home.server_lanes().expect("a home has sessions");
        assert!(!server.lanes.is_empty());
        assert!(server.lanes.iter().all(|l| l.dir.starts_with(th.root())));
        // The flags live in the home's own server home, never the machine's.
        assert_eq!(server.herdr_home, th.herdr_home());
        assert!(open(&DataDir::None(None), false, &settings).is_err());
    }

    /// A fresh install's data folder doesn't exist yet: the installed app makes it before
    /// choosing; a throwaway one must already be there.
    #[test]
    fn the_installed_app_makes_its_data_folder_on_a_fresh_install() {
        let tmp = TempDir::new("real-projects-fresh");
        let dir = tmp.0.join("Local").join("com.keitora.dispatch");
        let local = DataDir::Local { dir: dir.clone() };
        assert_eq!(prepare_data_folder(&local, true).unwrap(), dir);
        assert!(dir.is_dir());
        assert!(
            prepare_data_folder(&local, false).is_err(),
            "never a dev build's"
        );
        let missing = tmp.0.join("nope");
        assert_eq!(
            prepare_data_folder(&DataDir::Given(missing.clone()), false).unwrap(),
            missing
        );
        assert!(!missing.exists(), "a throwaway folder is the caller's");
    }

    /// The installed app's own launch never shows the demo data for the projects: a failure
    /// is the start-failure window. A run with arguments is refused.
    #[test]
    fn a_failed_start_is_the_window_for_a_plain_launch_and_a_refusal_otherwise() {
        let bad = || Err::<u8, String>("no".into());
        assert_eq!(start(true, bad()), Start::Failed("no".into()));
        assert_eq!(start(false, bad()), Start::Refused("no".into()));
        assert_eq!(start(true, Ok(1)), Start::Run(1));
        assert_eq!(start(false, Ok(1)), Start::Run(1));
    }

    #[test]
    fn a_development_build_needs_a_data_folder_of_its_own() {
        let local = DataDir::Local {
            dir: PathBuf::from(r"C:\Users\x\AppData\Local\keitora-app"),
        };
        assert!(data_folder(&local, true).is_ok(), "the installed app's own");
        assert!(data_folder(&local, false).is_err(), "never a dev build's");
        let throwaway = DataDir::Given(PathBuf::from(r"D:\scratch\data"));
        assert_eq!(
            data_folder(&throwaway, false).unwrap(),
            PathBuf::from(r"D:\scratch\data")
        );
        assert!(data_folder(&DataDir::None(None), true).is_err());
    }
}
