//! The app shell: what makes the app behave as one installed app: one
//! instance per data folder and build, the window's
//! saved placement, OS notifications for attention, the taskbar badge and the close guard.
//!
//! Only a plain focus or board run (`Options::persists`, not `--view rail`) is "the app"
//! and gets the instance lock, the saved placement, OS notifications and the badge.
//! Screenshot, seeded, demo and perf runs don't, so parallel worktrees and the perf harness
//! are unaffected, except that a focus `perf startup` run goes through the same
//! pre-window steps (under a lock name of its own, with nothing saved) so the harness's
//! first-frame metric measures them. The close guard is in every shown focus or board
//! window: closing one while the daemon holds live sessions asks first (the perf and
//! drive runs quit without closing, so they never ask).

pub mod badge;
pub mod brand;
pub mod close;
pub mod first_run;
pub mod home;
pub mod identity;
pub mod instance;
pub mod migrate;
pub mod notify;
pub mod window_state;

use std::path::{Path, PathBuf};

use gpui_kit::{AnyWindowHandle, App};

use crate::config::{AppConfig, ViewChoice};
use crate::logging;
use crate::state_file::{self, StateFile};
use identity::DataDir;
use instance::{Instance, Primary};

/// The updater's downloads, in the data folder.
pub const UPDATES_DIR: &str = "updates";

/// Which shell behaviours a run gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    /// Open at the saved placement (an empty one when measuring).
    pub restore: bool,
    /// Save the placement when the window closes.
    pub save_window: bool,
    /// Post attention as OS notifications (routed per `attention::route`).
    pub os_notifications: bool,
    /// Show the attention count on the taskbar button.
    pub badge: bool,
}

/// What a run does before its window opens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The single-instance name to take.
    pub lock: Option<String>,
    /// The state file, when the run persists.
    pub state: Option<PathBuf>,
    /// Why the data folder was refused, to print.
    pub refused: Option<String>,
    /// Where the updater keeps its downloads, when the run may update.
    pub updates_dir: Option<PathBuf>,
    pub features: Features,
    /// The run's log file, for the run that takes `lock`.
    pub log: Option<PathBuf>,
}

/// The run as the shell sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunKind {
    /// A plain run that keeps state (`Options::persists`).
    pub persists: bool,
    /// The rail alone (a dev view).
    pub rail_only: bool,
    /// A focus or board `perf startup` run.
    pub measures_startup: bool,
    /// The installed build (`home::installed`), not a development one.
    pub installed: bool,
}

impl RunKind {
    /// The run `config` makes; `measures_startup`: a `perf startup` run.
    pub fn of(config: &AppConfig, measures_startup: bool) -> Self {
        let rail_only = config.view == ViewChoice::Rail;
        RunKind {
            persists: config.persists(),
            rail_only,
            measures_startup: measures_startup && !rail_only,
            installed: home::installed(),
        }
    }
}

/// Which state file a run keeps, by its backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateChoice {
    /// The mock backend: `state.json` in the data folder.
    Mock,
    /// The real backend on the run's home: `state-live.json` beside it.
    Live,
}

impl StateChoice {
    /// The run's mode, as the log's start record names it.
    pub fn mode(&self) -> &'static str {
        match self {
            StateChoice::Mock => "mock",
            StateChoice::Live => "real-projects",
        }
    }
}

/// Plan a run's shell steps from its kind, data folder, state choice, executable and
/// process id.
pub fn plan(
    run: RunKind,
    data: &DataDir,
    choice: &StateChoice,
    exe: Option<&Path>,
    pid: u32,
) -> Plan {
    let mut p = Plan::default();
    if let DataDir::None(Some(why)) = data {
        p.refused = Some(why.clone());
    }
    if run.persists {
        p.state = match choice {
            StateChoice::Mock => data.dir().map(|d| d.join(state_file::FILE_NAME)),
            StateChoice::Live => data.dir().map(|d| d.join(state_file::LIVE_FILE_NAME)),
        };
    }
    if run.persists && !run.rail_only {
        // One app per state file and build: a mock run and a run on a home of the same
        // build never hand off to each other.
        p.lock = match (&p.state, exe) {
            (Some(state), Some(exe)) => Some(identity::instance_name(state, exe)),
            _ => None,
        };
        p.updates_dir = data.dir().map(|d| d.join(UPDATES_DIR));
        // The app's log, beside its state file and kept by the lock's holder alone. A
        // development build in the installed app's folder names it by its lock, so it never
        // rotates the installed app's file or another build's.
        p.log = p
            .state
            .as_deref()
            .zip(p.lock.as_deref())
            .and_then(|(state, lock)| {
                let build = (matches!(data, DataDir::Local { .. }) && !run.installed)
                    .then(|| &lock[lock.len().saturating_sub(8)..]);
                let name = logging::file_name(matches!(choice, StateChoice::Live), build);
                Some(state.parent()?.join(logging::LOGS_DIR).join(name))
            });
        p.features = Features {
            restore: p.state.is_some(),
            save_window: p.state.is_some(),
            os_notifications: true,
            badge: true,
        };
    } else if run.measures_startup {
        p.lock = Some(format!("keitora-perf-{pid}"));
        p.features.restore = true;
    }
    p
}

/// A run's shell after its pre-window steps.
pub struct Startup {
    pub state: StateFile,
    /// Where the updater keeps its downloads, when the run may update.
    pub updates_dir: Option<PathBuf>,
    /// The single-instance hold, when this run took one.
    pub primary: Option<Primary>,
    pub features: Features,
    /// The run's log file, when it holds the single-instance lock; `None` logs to stderr
    /// only.
    pub log: Option<PathBuf>,
    /// The run's mode, for the log.
    pub mode: &'static str,
}

/// How long a relaunched copy keeps trying to take the single-instance name once the copy
/// that started it has exited (or its wait ran out).
const RELAUNCH_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Call `f` until `still(&result)` is false or `deadline` passes, `pause` apart: the last
/// result either way (an error at once).
pub fn retry_while<T>(
    mut f: impl FnMut() -> std::io::Result<T>,
    still: impl Fn(&T) -> bool,
    deadline: std::time::Instant,
    pause: std::time::Duration,
) -> std::io::Result<T> {
    loop {
        let r = f()?;
        if !still(&r) || std::time::Instant::now() >= deadline {
            return Ok(r);
        }
        std::thread::sleep(pause);
    }
}

/// Do a run's pre-window steps. A later launch of the same app hands off to the first
/// and exits the process here.
///
/// `after`: the copy that relaunched this one and is quitting ([`crate::relaunch`]). This copy
/// waits for it to exit, then keeps trying the single-instance name for a while, rather
/// than handing off to it.
pub fn startup(
    run: RunKind,
    settings: &keitora_core::run::RunSettings,
    choice: StateChoice,
    after: Option<u32>,
) -> Startup {
    if let Some(pid) = after {
        if !crate::relaunch::wait_for_exit(pid, crate::relaunch::EXIT_WAIT) {
            eprintln!("keitora-app: the copy that relaunched this one hasn't exited yet");
        }
    }
    let data = DataDir::of(settings);
    let exe = std::env::current_exe().ok();
    let p = plan(run, &data, &choice, exe.as_deref(), std::process::id());
    if let Some(why) = &p.refused {
        eprintln!("keitora-app: {why}");
    }
    let primary = p.lock.as_deref().zip(data.dir()).and_then(|(name, dir)| {
        let deadline = std::time::Instant::now()
            + if after.is_some() {
                RELAUNCH_WAIT
            } else {
                std::time::Duration::ZERO
            };
        let taken = retry_while(
            || instance::acquire(name, dir),
            |i| matches!(i, Instance::Secondary),
            deadline,
            std::time::Duration::from_millis(50),
        );
        match taken {
            Ok(Instance::Primary(primary)) => Some(primary),
            Ok(Instance::Secondary) => {
                if let Err(e) = instance::hand_off(name, dir, instance::HAND_OFF_TIMEOUT) {
                    eprintln!("keitora-app: already running, but could not reach it: {e}");
                }
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("keitora-app: no single-instance check: {e}");
                None
            }
        }
    });
    Startup {
        log: p.log.filter(|_| primary.is_some()),
        mode: choice.mode(),
        state: p.state.map_or_else(StateFile::memory, StateFile::at),
        updates_dir: p.updates_dir,
        primary,
        features: p.features,
    }
}

/// Bring `window` to the front whenever a later launch asks, for as long as the app
/// lives; the task keeps `primary` (and so the instance's name) until then.
pub fn serve_requests(primary: Primary, window: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx| {
        // Move all of `primary` in: the loop reads only `requests`, and a closure captures
        // just the fields it uses, which would drop the name's mutex right here.
        let primary = primary;
        while let Ok(instance::Request::Activate) = primary.requests.recv().await {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The identity table (which `build.rs` and the bundle tool also include, so it holds no
    /// test of its own) names the product as user-facing text below the app does.
    #[test]
    fn the_app_table_matches_the_surfaces_brand_name() {
        assert_eq!(brand::MAIN.app_name, keitora_surfaces::brand::APP_NAME);
    }

    /// A relaunched copy keeps trying until the quitting copy lets the name go, and gives up
    /// at its deadline; a plain launch tries once.
    #[test]
    fn a_relaunch_retries_the_name_until_it_is_free_or_its_deadline_passes() {
        use std::time::{Duration, Instant};
        let pause = Duration::from_millis(1);
        let mut tries = 0;
        let got = retry_while(
            || {
                tries += 1;
                Ok(tries)
            },
            |&n| n < 3,
            Instant::now() + Duration::from_secs(5),
            pause,
        )
        .unwrap();
        assert_eq!(got, 3, "taken once free");
        let mut once = 0;
        let got = retry_while(
            || {
                once += 1;
                Ok(once)
            },
            |_| true,
            Instant::now(),
            pause,
        )
        .unwrap();
        assert_eq!(got, 1, "no deadline left: one try");
        let err = retry_while(
            || Err::<u8, _>(std::io::Error::other("no")),
            |_| true,
            Instant::now() + Duration::from_secs(5),
            pause,
        );
        assert!(err.is_err(), "an error at once");
    }

    const APP: RunKind = RunKind {
        persists: true,
        rail_only: false,
        measures_startup: false,
        installed: true,
    };

    fn local() -> DataDir {
        DataDir::Local {
            dir: PathBuf::from("/l/dispatch"),
        }
    }

    fn exe() -> PathBuf {
        PathBuf::from("/bin/keitora-app")
    }

    #[test]
    fn a_plain_run_is_the_app_with_every_behaviour() {
        let p = plan(APP, &local(), &StateChoice::Mock, Some(&exe()), 7);
        assert_eq!(p.state, Some(PathBuf::from("/l/dispatch/state.json")));
        assert_eq!(
            p.lock,
            Some(identity::instance_name(
                Path::new("/l/dispatch/state.json"),
                &exe()
            ))
        );
        assert_eq!(
            p.features,
            Features {
                restore: true,
                save_window: true,
                os_notifications: true,
                badge: true,
            }
        );
        assert_eq!(p.updates_dir, Some(PathBuf::from("/l/dispatch/updates")));
    }

    #[test]
    fn a_given_data_folder_keeps_its_state_there() {
        let data = DataDir::Given(PathBuf::from("/th/data"));
        let p = plan(APP, &data, &StateChoice::Live, Some(&exe()), 7);
        assert_eq!(p.state, Some(PathBuf::from("/th/data/state-live.json")));
        assert!(p.lock.is_some());
    }

    #[test]
    fn without_a_data_folder_the_app_runs_unlocked_and_unsaved() {
        let p = plan(
            APP,
            &DataDir::None(Some("refused".into())),
            &StateChoice::Mock,
            Some(&exe()),
            7,
        );
        assert_eq!((p.state, p.lock), (None, None));
        assert_eq!(p.refused.as_deref(), Some("refused"));
        assert!(!p.features.restore && !p.features.save_window);
        // Notifications and the badge need no data folder; the updater does.
        assert!(p.features.os_notifications && p.features.badge);
        assert_eq!(p.updates_dir, None);
    }

    #[test]
    fn the_rail_view_keeps_its_state_file_but_is_not_the_app() {
        let run = RunKind {
            rail_only: true,
            ..APP
        };
        let p = plan(run, &local(), &StateChoice::Mock, Some(&exe()), 7);
        assert!(p.state.is_some());
        assert_eq!(p.lock, None);
        assert_eq!(p.features, Features::default());
    }

    #[test]
    fn screenshot_seeded_and_perf_runs_get_nothing() {
        let run = RunKind {
            persists: false,
            ..APP
        };
        assert_eq!(
            plan(run, &local(), &StateChoice::Mock, Some(&exe()), 7),
            Plan::default()
        );
    }

    #[test]
    fn a_focus_startup_measurement_takes_its_own_lock_and_restores_nothing_saved() {
        let run = RunKind {
            persists: false,
            rail_only: false,
            measures_startup: true,
            installed: true,
        };
        let p = plan(run, &local(), &StateChoice::Mock, Some(&exe()), 42);
        assert_eq!(p.lock.as_deref(), Some("keitora-perf-42"));
        assert_eq!(p.state, None);
        assert_eq!(
            p.features,
            Features {
                restore: true,
                ..Features::default()
            }
        );
    }

    #[test]
    fn a_real_run_keeps_its_home_s_state_file_and_its_own_lock() {
        let mock = plan(APP, &local(), &StateChoice::Mock, Some(&exe()), 7);
        let live = plan(APP, &local(), &StateChoice::Live, Some(&exe()), 7);
        assert_eq!(
            live.state,
            Some(PathBuf::from("/l/dispatch/state-live.json"))
        );
        // Two state files, two apps.
        assert_ne!(mock.lock, live.lock);
        // Another home's data folder, another app.
        let other = plan(
            APP,
            &DataDir::Given(PathBuf::from("/th/data")),
            &StateChoice::Live,
            Some(&exe()),
            7,
        );
        assert_ne!(other.lock, live.lock);
    }

    #[test]
    fn the_app_logs_beside_its_state_file_named_for_its_mode() {
        let log = |choice: &StateChoice| plan(APP, &local(), choice, Some(&exe()), 7).log;
        assert_eq!(
            log(&StateChoice::Mock),
            Some(PathBuf::from("/l/dispatch/logs/keitora-app.log"))
        );
        assert_eq!(
            log(&StateChoice::Live),
            Some(PathBuf::from("/l/dispatch/logs/keitora-app-live.log"))
        );
    }

    #[test]
    fn a_development_build_in_the_installed_folder_keeps_its_own_log() {
        let dev = RunKind {
            installed: false,
            ..APP
        };
        let p = plan(dev, &local(), &StateChoice::Mock, Some(&exe()), 7);
        let lock = p.lock.unwrap();
        let name = p
            .log
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            name,
            format!("keitora-app-dev-{}.log", &lock[lock.len() - 8..])
        );
        // Another build's executable, another file.
        let other = plan(
            dev,
            &local(),
            &StateChoice::Mock,
            Some(Path::new("/w/keitora-app")),
            7,
        );
        assert_ne!(other.log.unwrap().file_name().unwrap(), name.as_str());
        // Its own throwaway folder holds only its own runs: the plain name.
        let given = DataDir::Given(PathBuf::from("/scratch/data"));
        let p = plan(dev, &given, &StateChoice::Mock, Some(&exe()), 7);
        assert_eq!(
            p.log,
            Some(PathBuf::from("/scratch/data/logs/keitora-app.log"))
        );
    }

    #[test]
    fn runs_without_the_lock_log_to_stderr_only() {
        let rail = RunKind {
            rail_only: true,
            ..APP
        };
        assert_eq!(
            plan(rail, &local(), &StateChoice::Mock, Some(&exe()), 7).log,
            None
        );
        let perf = RunKind {
            persists: false,
            measures_startup: true,
            ..APP
        };
        assert_eq!(
            plan(perf, &local(), &StateChoice::Mock, Some(&exe()), 7).log,
            None
        );
        assert_eq!(plan(APP, &local(), &StateChoice::Mock, None, 7).log, None);
    }

    #[test]
    fn the_mode_names_the_backend() {
        assert_eq!(StateChoice::Mock.mode(), "mock");
        assert_eq!(StateChoice::Live.mode(), "real-projects");
    }
}
