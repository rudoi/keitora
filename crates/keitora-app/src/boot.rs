//! The app's start. A bin captures its [`Launch`] first thing, builds the run's
//! [`AppConfig`] and Run settings from its command line, and calls [`run_app`]: it opens the
//! run's home (or shows the Demo world when the settings have none), starts GPUI and opens
//! the window.
//!
//! A scripted run (a screenshot, a perf run, a smoke) is a [`Scenario`]: the hooks the start
//! calls at its points (the platform made, the Demo world built, the window open) and the
//! exit code it reports. The app's own run has none.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{
    point, px, size, AnyWindowHandle, App, AppContext, Bounds, DisplayId, Entity, Task,
    TitlebarOptions, WindowBounds, WindowOptions,
};
use keitora_live::{Home, HostParts, LiveHost, OsOpener, ServerLanes};
use keitora_surfaces::clock::{Clock, SystemClock};
use keitora_surfaces::{Keitora, PaneSource, Timer, Updates, UpdatesOff};
use keitora_terminal::clip_image;
use keitora_terminal::opener::OpenerKind;
use keitora_terminal::source::mock::MockSource;
use keitora_terminal::themes::theme_or_default;
use keitora_updater::install::{DryRun, InstallerRunner, Pending, SpawnDetached};

use crate::config::{AppConfig, UpdaterChoice, ViewChoice};
use crate::focus::metrics::MetricsSource;
use crate::focus::{FocusOptions, View};
use crate::model::AppModel;
use crate::rail::{GpuiTimer, RailOptions};
use crate::startup_phases::{stamp, Stamped};
use crate::updates::Pick;
use crate::{
    a11y, assets, console, focus, logging, managed_stop, marquee, motion, pane_overlay_store, rail,
    relaunch, shell, start_failure, theme, toast, updates,
};
use keitora_core::run::{self, ProcessEnv, RunArgs, RunError, RunSettings};

pub use crate::focus::{FocusShell, Terminals};

/// The isolated-server seam a scripted run's private terminal server plugs into: a boot
/// hands back the source and the run that owns the server, and [`isolated::start`] makes
/// the panes' terminals from it.
pub use crate::focus::isolated;
pub use crate::rail::RailView;
pub use crate::shell::identity::{APP_NAME, VERSION};
pub use keitora_demo::Demo as DemoWorld;
pub use keitora_live::Live;

/// Whether the Demo world's ticker runs under a scripted run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TickPolicy {
    /// It ticks for as long as the app lives.
    #[default]
    Normal,
    /// Nothing ticks (the board's perf run moves the board itself).
    Off,
    /// It ticks, and the scenario gets its task ([`ScenarioCtx::ticker`]) to stop it.
    Custom,
}

/// What a scripted run is handed once the window is open.
pub struct ScenarioCtx {
    pub window: AnyWindowHandle,
    /// The App model every view follows.
    pub model: Entity<AppModel>,
    pub rail: Entity<RailView>,
    /// The focus view's shell; `None` for the rail alone.
    pub shell: Option<Entity<FocusShell>>,
    /// The Demo world (built in every run; the backend only when the run has no home).
    pub demo: DemoWorld,
    /// The Demo world's ticker, under [`TickPolicy::Custom`].
    pub ticker: Option<Task<()>>,
    /// Every Surface of the run's world.
    pub keitora: Keitora,
    /// The live world under them, on a home.
    pub live: Option<Arc<Live>>,
    /// The home's pane source, when its terminal server runs.
    pub pane_source: Option<Arc<PaneSource>>,
    /// The home's terminal server, when it runs.
    pub host: Option<LiveHost>,
    /// Whether motion is reduced in this run.
    pub reduced_motion: bool,
}

/// A scripted run of the app: the hooks the start calls, in order: [`Scenario::prepare`]
/// once the home is open, [`Scenario::init`] once the platform exists, [`Scenario::seed`] on
/// the Demo world, [`Scenario::terminals`] for a run with no home's server, and
/// [`Scenario::start`] once the window is open. [`Scenario::exit_code`] is the process's.
pub trait Scenario {
    /// The link opener on the run's real terminals: by default one that only records (an
    /// automated run never opens a browser or a file). Mock terminals always record.
    fn links(&self) -> OpenerKind {
        OpenerKind::Recording
    }
    /// A measured or smoke run: drawn at full rate when its window is in the background.
    fn unthrottled(&self) -> bool {
        false
    }
    /// Check the run's home (its server's lanes) before anything starts; an `Err` is
    /// printed and the run exits 2.
    fn prepare(&self, _lanes: Option<&ServerLanes>, _settings: &RunSettings) -> Result<(), String> {
        Ok(())
    }
    /// Right after the platform exists (globals a pose holds, the platform's frame facts).
    fn init(&self, _cx: &mut App) {}
    /// Whether the Demo world's ticker runs.
    fn ticks(&self) -> TickPolicy {
        TickPolicy::Normal
    }
    /// The static look: an offscreen window, never shown, nothing polled or ticked.
    fn static_look(&self) -> bool {
        false
    }
    /// Reduce motion (`Some(true)`) or keep it (`Some(false)`) whatever the settings say.
    fn reduce_motion(&self) -> Option<bool> {
        None
    }
    /// A focus or board `perf startup` run: it goes through the app's pre-window steps.
    fn measures_startup(&self) -> bool {
        false
    }
    /// Seed the Demo world before the views read it; an `Err` is printed and the app quits.
    fn seed(&self, _demo: &DemoWorld) -> Result<(), String> {
        Ok(())
    }
    /// The terminals of a run with no home's server; `None` is the scripted mock.
    fn terminals(&self, _settings: &RunSettings) -> Option<Terminals> {
        None
    }
    /// After the window opens.
    fn start(&self, ctx: ScenarioCtx, cx: &mut App);
    /// The process's exit code once the app has quit.
    fn exit_code(&self) -> i32 {
        0
    }
}

/// What a bin's start captured before anything else ran.
pub struct Launch {
    env: ProcessEnv,
    console: console::Attach,
    installed: bool,
    plain: bool,
}

impl Launch {
    /// Snapshot the process environment (the relaunch PID dropped from it) before any
    /// thread starts, and reattach to a parent console. `plain`: the command line had no
    /// arguments (the installed app's own launch). Nothing below `main` reads the
    /// environment: it reads the Run settings resolved from this.
    pub fn capture(plain: bool) -> Launch {
        let env = ProcessEnv::capture();
        let console = console::attach_parent();
        stamp("main");
        Launch {
            env,
            console,
            installed: shell::home::installed(),
            plain,
        }
    }

    /// The process environment.
    pub fn env(&self) -> &ProcessEnv {
        &self.env
    }

    /// Whether this is the installed build (release, with its bundled herdr).
    pub fn installed(&self) -> bool {
        self.installed
    }
}

/// The Run settings' arguments this build's identity brings: its data folder names.
pub fn identity_args() -> RunArgs {
    RunArgs {
        data_dir_name: shell::identity::DATA_DIR_NAME,
        app_version: shell::identity::VERSION,
        ..RunArgs::default()
    }
}

/// Resolve the Run settings `args` name on this build (`installed`) over `env`, with the
/// build identity's folder names.
pub fn resolve_settings(
    args: RunArgs,
    installed: bool,
    env: &ProcessEnv,
) -> Result<RunSettings, RunError> {
    let idents = identity_args();
    run::resolve(
        &RunArgs {
            installed,
            data_dir_name: idents.data_dir_name,
            app_version: idents.app_version,
            ..args
        },
        env,
    )
}

/// The shipping app's Run settings: what `args` name on this build (`installed`) over
/// `env`; a development build given no home runs on the demo data, with nothing saved.
pub fn app_settings(
    args: RunArgs,
    installed: bool,
    env: &ProcessEnv,
) -> Result<RunSettings, RunError> {
    match resolve_settings(args, installed, env) {
        Err(RunError::NeedsHome { .. }) => {
            eprintln!(
                "keitora-app: no home given (--home <dir>): the demo data, with nothing saved"
            );
            Ok(RunSettings::without_homes(env))
        }
        r => r,
    }
}

/// Stop this install's managed terminal server (of `pin`'s development build when given)
/// and give the exit code: the installer's call, no window.
pub fn stop_managed_server(settings: &RunSettings, pin: Option<PathBuf>) -> i32 {
    managed_stop::stop_installed(settings, pin)
}

/// The installed app's own launch could not resolve its Run settings (`cause`): the
/// start-failure window, never a console.
pub fn start_failure(launch: &Launch, config: &AppConfig, cause: String) -> ! {
    let demo = Arc::new(RunSettings::without_homes(&launch.env));
    run_start_failure(
        config,
        cause,
        FailedChoice {
            data_dir: shell::identity::DataDir::None(None),
            installed: launch.installed,
        },
        demo,
    )
}

/// The window's options; `restore` is a saved placement to open at instead of the
/// default (centred on the primary monitor at the view's size). `offscreen`: drawn without
/// ever showing; `unthrottled`: drawn at full rate when inactive.
fn window_options(
    config: &AppConfig,
    offscreen: bool,
    unthrottled: bool,
    restore: Option<(WindowBounds, Option<DisplayId>)>,
    cx: &App,
) -> WindowOptions {
    let (w, h) = config.size();
    let sz = size(px(w), px(h));
    // A screenshot never restores (only the app does), so it always lands here.
    let (bounds, display_id) = restore.unwrap_or_else(|| {
        let at = if offscreen {
            Bounds::new(point(px(0.), px(0.)), sz)
        } else {
            Bounds::centered(None, sz, cx)
        };
        (WindowBounds::Windowed(at), None)
    });
    let mut options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Keitora".into()),
            ..Default::default()
        }),
        window_bounds: Some(bounds),
        display_id,
        // A screenshot is drawn without ever showing the window.
        show: !offscreen,
        focus: !offscreen,
        ..Default::default()
    };
    // An unattended run measures at full rate even when the window isn't in front
    // (GPUI drops an inactive window to about 30 fps).
    if unthrottled {
        options.inactive_frame_interval = None;
    }
    options
}

/// The folders the home's terminal server stays clear of: the machine's real homes, less
/// the run's own data folder `data` (which holds the server).
fn server_clear_of(env: &ProcessEnv, data: &std::path::Path) -> Vec<std::path::PathBuf> {
    let real = run::real_homes(&run::OsDirs::current(), &|k| env.get(k));
    keitora_live::host::clear_of(real, data)
}

/// The terminal server's host from `build`, unless the app at `exe` runs from a place its
/// server must not run from ([`managed_stop::check_managed_location`]): then nothing is built.
fn located<T>(
    exe: Option<&std::path::Path>,
    build: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if let Some(exe) = exe {
        managed_stop::check_managed_location(exe)?;
    }
    build()
}

/// Whether attention posts OS notifications and the taskbar badge counts, for a run on the
/// real backend (`real`) that may or may not `defer` attention to another Keitora on the
/// same hook rows ([`run::Homes::defer_attention`]): only the real backend posts (the mock's
/// ticker finishes turns all the time), and a deferring run does neither.
fn attention(real: bool, defer: bool) -> (bool, bool) {
    (real && !defer, !defer)
}

/// The link opener of a run on real terminals (`real_terminals`) or the mock's, by the
/// scripted run `scenario` when there is one: the app's own run opens links on real
/// terminals, a scripted run as it says, and the mock's paths are fake.
pub fn link_opener(real_terminals: bool, scenario: Option<&dyn Scenario>) -> OpenerKind {
    match scenario {
        _ if !real_terminals => OpenerKind::Recording,
        Some(s) => s.links(),
        None => OpenerKind::Real,
    }
}

/// Run the app on `settings` (a home, or none: the Demo world) as `config` says, `scenario`
/// driving a scripted run; the process's exit code once it has quit.
pub fn run_app(
    launch: Launch,
    settings: Arc<RunSettings>,
    config: AppConfig,
    scenario: Option<Box<dyn Scenario>>,
) -> i32 {
    // Perf builds: the lower crates' named moments (the home, the server, the status file,
    // the first compute and poll) land in the startup phases. A stamp is skipped where the
    // process's age can't be read (off Windows), as every startup phase is.
    #[cfg(feature = "perf")]
    keitora_probe_counters::stamps::set_sink(Some(crate::startup_phases::stamp));
    let Launch {
        env,
        console,
        installed,
        plain,
    } = launch;
    let scenario: Option<Rc<dyn Scenario>> = scenario.map(Rc::from);
    let offscreen = scenario.as_ref().is_some_and(|s| s.static_look());
    let measured = scenario.as_ref().is_some_and(|s| s.unthrottled());
    let after_pid = settings.knobs.after_pid;
    let data_dir = shell::identity::DataDir::of(&settings);
    let local_data = matches!(data_dir, shell::identity::DataDir::Local { .. });
    // The first start carries over the desktop app's data before anything is chosen, when
    // the settings say so (by default, only on the user's own home).
    let mut first_run = settings
        .homes
        .as_ref()
        .filter(|h| h.first_run_import)
        .and_then(|_| shell::first_run::at_start(&data_dir, plain, installed, &|k| env.get(k)));
    // A run with homes opens its home first, its lanes fixed now: when a plain launch of the
    // installed app can't open it, the start-failure window opens instead, never the demo
    // data; any other run that can't is refused.
    let plain_installed = shell::home::applies(plain, installed);
    let real: Option<Home> = match settings.homes {
        None => None,
        Some(_) => match shell::home::start(
            plain_installed,
            shell::home::open(&data_dir, installed, &settings),
        ) {
            shell::home::Start::Run(home) => Some(home),
            shell::home::Start::Failed(e) => {
                eprintln!("keitora-app: your projects didn't open: {e}");
                run_start_failure(
                    &config,
                    e,
                    FailedChoice {
                        data_dir,
                        installed,
                    },
                    Arc::clone(&settings),
                );
            }
            shell::home::Start::Refused(e) => {
                eprintln!("keitora-app: {e}");
                std::process::exit(2);
            }
        },
    };
    // An interactive run on a home shows the home's own terminals; a screenshot of one keeps
    // the mock's, and the rail alone shows none.
    let managed = real.is_some() && !offscreen && config.view != ViewChoice::Rail;
    let defer = settings.homes.as_ref().is_some_and(|h| h.defer_attention);
    let (os_attention, taskbar_badge) = attention(real.is_some(), defer);
    // The app itself outlives the terminal it was started from.
    if config.persists() {
        console::release(console);
    }
    // The home's lanes, as its terminal server and a scripted run take them.
    let server_lanes = real.as_ref().and_then(Home::server_lanes);
    // A scripted run checks the home before anything starts.
    if let Some(s) = &scenario {
        if let Err(e) = s.prepare(server_lanes.as_ref(), &settings) {
            eprintln!("keitora-app: {e}");
            std::process::exit(2);
        }
    }
    // The development build's pin for the home's terminal server (`--herdr-bin`).
    let pin = settings.homes.as_ref().and_then(|h| h.herdr.bin.clone());
    // Whether an update's installer finds this home's server by itself: its bare
    // `--stop-managed-server` resolves the installed app's settings over the environment it
    // inherits from this run.
    let installer_stops_it = keitora_live::server::installed::installer_names_server(
        &settings,
        pin.as_deref(),
        resolve_settings(RunArgs::default(), true, &env)
            .ok()
            .as_ref(),
    );

    // Before the app starts: a later launch of the app hands off to the first and exits.
    // Real projects with no lane yet run no terminal server.
    let lanes_pending = real.as_ref().is_some_and(Home::lanes_pending);
    let choice = match real {
        None => shell::StateChoice::Mock,
        Some(_) => shell::StateChoice::Live,
    };
    let real_projects = real.as_ref().is_some_and(Home::real_projects);
    let measures_startup = scenario.as_ref().is_some_and(|s| s.measures_startup());
    let shell::Startup {
        state,
        updates_dir,
        primary,
        features,
        log,
        mode,
    } = shell::startup(
        shell::RunKind::of(&config, measures_startup),
        &settings,
        choice,
        after_pid,
    );
    // The logger starts once a later launch has handed off: the app's own log file, beside
    // its state file.
    let view = format!("{:?}", config.view).to_lowercase();
    logging::init(log.as_deref(), mode, &view, &settings.knobs);
    // The first start's hooks, through the real projects' home and its hook policy, once its
    // lanes are up; they stay pending for a later start on an empty real home (a start that
    // failed opened the start-failure window above and never gets here).
    if let Some(started) = first_run.as_mut() {
        let home = real
            .as_ref()
            .filter(|h| shell::first_run::hooks_due(h.real_projects(), h.lanes_pending()));
        if let Some(home) = home {
            started.finish_hooks(|| keitora_live::hooks::rewrite_all(home));
        }
        for (step, outcome) in &started.steps {
            logging::lifecycle(
                "first_run_migration",
                &[("step", step), ("outcome", outcome)],
            );
        }
    }

    // The home's own terminal server, for the real backend's sessions and the panes: built
    // here, after the hand-off to a running instance and from the home's lanes, and started
    // by the backend's session worker. A screenshot, the rail alone and a home with no lane
    // yet run none.
    let server_host: Option<Result<LiveHost, String>> = match (&server_lanes, &settings.homes) {
        (Some(lanes), Some(homes)) if managed && !lanes_pending => {
            let exe = std::env::current_exe().ok();
            Some(located(exe.as_deref(), || {
                keitora_live::host::home_host(
                    lanes,
                    pin.clone(),
                    &server_clear_of(&env, &homes.data_dir),
                    &settings,
                    exe.as_deref(),
                )
            }))
        }
        _ => None,
    };
    // Its server outlives the app unless the launch says otherwise.
    // The move from the old app's terminal server: on a Mac, for the one plain copy of the
    // installed app on its usual data, once its own server can start.
    let move_old = shell::migrate::Applies {
        mac: cfg!(target_os = "macos"),
        plain,
        installed,
        local: local_data,
        primary: primary.is_some(),
        host_ok: matches!(server_host, Some(Ok(_))),
        real: real_projects,
    }
    .all();
    let detached_server = matches!(server_host, Some(Ok(_)))
        && settings
            .homes
            .as_ref()
            .is_some_and(|h| h.server_life == keitora_core::run::ServerLife::Detached);

    // The self-updater. An applied update's installer is staged in `pending` and started
    // only once the app has quit for it, after `run` returns.
    let pending = Pending::default();
    let pick = updates::pick(
        config.updater,
        updates_dir.is_some(),
        !cfg!(debug_assertions),
        config.update_dry_run,
    );
    if config.updater == Some(UpdaterChoice::Release) && pick == Pick::Off {
        eprintln!("keitora-app: --updater release needs a plain run with a data folder");
    }
    let runner: Arc<dyn InstallerRunner> = if config.update_dry_run {
        Arc::new(DryRun)
    } else {
        Arc::new(SpawnDetached)
    };
    // The updates folder stays held (`_updates_held`) until the process exits.
    let (release, _updates_held) = match (pick, &updates_dir) {
        (Pick::Release, Some(dir)) => {
            let url = config
                .update_url
                .clone()
                .or_else(|| settings.knobs.update_url.clone());
            let exe = std::env::current_exe().unwrap_or_default();
            match updates::release_updater(dir, url, config.update_dry_run, exe, pending.clone()) {
                Ok((r, held)) => (Some(r), Some(held)),
                Err(e) => {
                    eprintln!("keitora-app: no updates in this instance: {e}");
                    (None, None)
                }
            }
        }
        _ => (None, None),
    };
    let quit_pending = pending.clone();
    let quit_runner = Arc::clone(&runner);
    let run_scenario = scenario.clone();

    // The platform (the D3D device, DirectComposition, DirectWrite) is created here.
    stamp("platform_start");
    // `KEITORA_A11Y=off`: no AccessKit adapter at all (a11y's kill switch).
    let app = if a11y::inaccessible(settings.knobs.a11y.as_deref()) {
        gpui_kit::Application::new_inaccessible(gpui_kit::platform::current_platform(false))
    } else {
        gpui_kit::application()
    };
    app.with_assets(assets::AppAssets)
        .stamped("platform_ready")
        .run(move |cx: &mut App| {
            let scenario = run_scenario;
            stamp("app_run");
            gpui_kit::init(cx);
            // Recorded as the app quits: on macOS `run` never returns.
            cx.on_app_quit(|_| {
                logging::lifecycle("exit", &[]);
                async {}
            })
            .detach();
            if let Some(s) = &scenario {
                s.init(cx);
            }
            stamp("gpui_init");
            rail::bind_keys(cx);
            focus::bind_keys(cx);
            if let Err(e) = assets::register_fonts(cx) {
                eprintln!("keitora-app: could not register the bundled fonts: {e}");
            }
            stamp("fonts");
            // The theme and the font size come from one read of the state file. `--theme`
            // is for this run only; System follows the OS from here on.
            let appearance = state.load_appearance();
            let mode = theme::start_mode(config.theme, state.persists(), appearance.theme);
            theme::apply(mode, theme::is_dark_appearance(cx.window_appearance()), cx);
            let app_key = cx.global::<theme::AppTheme>().key;
            stamp("theme");
            let reduced_env = settings.knobs.reduced_motion.as_deref();
            // A scripted run may hold the motion either way (a screenshot draws the static
            // look, or holds the pulses or a marquee at a pose).
            let reduce = scenario
                .as_ref()
                .and_then(|s| s.reduce_motion())
                .unwrap_or_else(|| {
                    motion::reduced_motion(
                        config.reduced_motion,
                        reduced_env,
                        motion::system_reduced_motion(),
                    )
                });
            cx.set_reduce_motion(reduce);
            // A held marquee screenshot asked for the marquee, whatever the switch says.
            if !cx.has_global::<marquee::HeldMarquee>()
                && marquee::switched_off(settings.knobs.marquee.as_deref())
            {
                cx.set_global(marquee::MarqueeOff);
            }

            let timer: Arc<dyn Timer> = Arc::new(GpuiTimer(cx.background_executor().clone()));
            let Some(mock) = DemoWorld::named(&config.scenario, Arc::clone(&timer)) else {
                eprintln!("keitora-app: unknown scenario {:?}", config.scenario);
                cx.quit();
                return;
            };
            if let Some(s) = &scenario {
                if let Err(e) = s.seed(&mock) {
                    eprintln!("keitora-app: {e}");
                    cx.quit();
                    return;
                }
            }
            // The app's identity: the taskbar groups the window under it, and Windows
            // attributes the app's notifications to it.
            if !offscreen {
                cx.set_app_identity(shell::identity::APP_ID, shell::identity::APP_NAME);
            }
            // The mock's scripted behaviour (the perf sampler) runs in every mode when the
            // mock is the backend, the offscreen and perf runs included; it schedules
            // nothing while idle.
            if real.is_none() {
                cx.background_executor()
                    .spawn(mock.scripts(Arc::clone(&timer)))
                    .detach();
            }
            // The mock's world ticks only when the mock is the backend, and a scripted run
            // may keep it still or hold its task.
            let ticks = scenario.as_ref().map_or(TickPolicy::Normal, |s| s.ticks());
            let ticker = (real.is_none()
                && !offscreen
                && config.window.tick_ms > 0
                && ticks != TickPolicy::Off)
                .then(|| {
                    let period = Duration::from_millis(config.window.tick_ms);
                    cx.background_executor().spawn(mock.ticker(timer, period))
                });
            let ticker = match ticker {
                Some(t) if ticks != TickPolicy::Custom => {
                    t.detach();
                    None
                }
                t => t,
            };
            let perf_mock = mock.clone();
            // The rail's clock is the mock's world clock, or the system's on the real
            // backend.
            let app_updates: Arc<dyn Updates> = match (&release, pick) {
                (Some(r), _) => Arc::new(r.clone()),
                (None, Pick::Mock) => Arc::new(mock.clone()),
                (None, _) => Arc::new(UpdatesOff::new(shell::identity::VERSION)),
            };
            if release.is_some() {
                cx.set_global(updates::UpdateQuit {
                    pending: quit_pending.clone(),
                    // The update may replace the bundled herdr the server runs: stop it first,
                    // whoever started it (it outlives the app), unless the staged build is the
                    // one it runs (Windows: the installer decides).
                    server: Box::new(managed_stop::HomeServer {
                        host: server_host.as_ref().and_then(|h| h.as_ref().ok().cloned()),
                        settings: (*settings).clone(),
                        pin: pin.clone(),
                        installer_stops_it,
                    }),
                    runner: Arc::clone(&quit_runner),
                });
                updates::schedule_checks(Arc::clone(&app_updates), state.clone(), cx);
            }
            // On a home the backend's sessions run on the home's server, and the panes
            // attach to them.
            let host: Option<HostParts> = match &server_host {
                Some(Ok(h)) => Some(HostParts::of(Arc::new(h.clone()))),
                _ => None,
            };
            // The live world, for a scripted run that needs more than its Surfaces.
            let mut live_world = None;
            let pane_timer: Arc<dyn Timer> = Arc::new(GpuiTimer(cx.background_executor().clone()));
            let live_host = server_host.as_ref().and_then(|h| h.as_ref().ok().cloned());
            let pane_port = live_host.as_ref().map(|h| h.server().stream_port());
            let user_home = rail_user_home(&settings, &mock);
            // Every Surface of the world, the updater included, for the views to take from.
            let (clock, keitora, pane_source): (Arc<dyn Clock>, Keitora, _) = match real {
                None => {
                    // The Demo's Surfaces, with this run's updater (the Demo's own
                    // simulation, or the release feed).
                    let keitora = Keitora {
                        updates: app_updates,
                        ..mock.keitora()
                    };
                    (Arc::new(mock.clone()), keitora, None)
                }
                Some(home) => {
                    let opener = Arc::new(OsOpener::new(
                        &settings.spawn_env,
                        settings
                            .homes
                            .as_ref()
                            .map(|h| h.data_dir.join("open-shell")),
                    ));
                    // While the move runs, the sessions wait for it (they are held).
                    let real = Arc::new(if move_old {
                        Live::open_held(home, opener, host)
                    } else {
                        Live::open(home, opener, host)
                    });
                    keitora_probe_counters::stamps::stamp("live_open");
                    let source = pane_port.and_then(|port| real.pane_source(port, pane_timer));
                    live_world = Some(Arc::clone(&real));
                    let keitora = real.keitora(app_updates);
                    (Arc::new(SystemClock), keitora, source)
                }
            };
            let run_source = pane_source.clone();
            let mut server_terminals = server_host.map(|h| match (h, pane_source) {
                (Ok(h), Some(source)) => focus::home_run::terminals(&h, source),
                (Ok(_), None) => {
                    Terminals::Failed("The home's terminal server has no sessions here".into())
                }
                (Err(e), _) => {
                    eprintln!("keitora-app: no terminal server for the home: {e}");
                    Terminals::Failed(format!("The terminal server did not start: {e}"))
                }
            });
            stamp("backend");
            let focus_keitora = keitora.clone();
            let overlay_keitora = keitora.clone();
            let rail_keitora = keitora.clone();
            // Only a plain run touches the state file (`shell::startup`): screenshots,
            // seeded runs and the perf runs keep their state in memory.
            let rail_opts = RailOptions {
                poll: !offscreen,
                state: state.clone(),
                expanded: config.window.expanded.clone(),
                hints: config.window.hints,
                user_home,
            };
            // The seed (open groups, lane numbers) lands in the store before the view.
            let overlay_clock = Arc::clone(&clock);
            let store = rail_opts.store(clock);
            // The App model, before any window content: every view follows it.
            let model = cx.new(|cx| AppModel::new(rail_keitora, store, &rail_opts, cx));
            let rail_model = model.clone();
            let new_rail = move |window: &mut gpui_kit::Window, cx: &mut App| {
                cx.new(|cx| {
                    let mut rail = RailView::new(rail_model, cx);
                    // A screenshot's window is never shown, so it never becomes active
                    // (which would release a `--hints` hint); it takes no input either.
                    if !offscreen {
                        rail.attach(window, cx);
                    }
                    rail
                })
            };
            let opened = match config.view {
                ViewChoice::Rail => gpui_kit::open_window(
                    window_options(&config, offscreen, measured, None, cx),
                    cx,
                    |window, cx| {
                        stamp("window_opened");
                        let rail = new_rail(window, cx);
                        rail.update(cx, |r, cx| r.host_toasts(window, cx));
                        rail
                    },
                )
                .map(|(handle, rail)| (handle, rail, None)),
                view @ (ViewChoice::Focus | ViewChoice::Board | ViewChoice::Grid) => {
                    // The home's server's terminals; else a scripted run's, else the mock.
                    let (terminals, real_terminals) = match server_terminals.take() {
                        Some(t) => (t, true),
                        None if lanes_pending => {
                            (Terminals::Failed(shell::home::NO_LANES.into()), true)
                        }
                        None if managed => (Terminals::Failed("no terminal server".into()), true),
                        None => match scenario.as_ref().and_then(|s| s.terminals(&settings)) {
                            Some(t) => (t, true),
                            None => (Terminals::Mock(MockSource::new()), false),
                        },
                    };
                    let links = link_opener(real_terminals, scenario.as_deref());
                    let guard_sessions = Arc::clone(&keitora.sessions);
                    let stored = appearance.font_size;
                    let focus_opts = FocusOptions {
                        terminals,
                        theme: theme_or_default(config.terminal_theme_key(app_key)),
                        theme_pinned: config.terminal_theme.is_some(),
                        font_size: config.font_size.unwrap_or(stored),
                        metrics: MetricsSource::Measured,
                        state: state.clone(),
                        send_f6: appearance.send_f6,
                        clip_dir: clip_image::clip_root(),
                        links: focus::links::LinkOpeners::for_kind(links),
                        keitora: focus_keitora,
                        view: match view {
                            ViewChoice::Board => View::Board,
                            ViewChoice::Grid => View::Grid,
                            _ => View::Focus,
                        },
                        present: config.present,
                        // The mock's ticker finishes turns all the time, and on the user's
                        // own home their own Keitora posts for the same hook rows: either way
                        // attention stays in the app.
                        os_notifications: features.os_notifications && os_attention,
                    };
                    // The saved placement, unless the run asked for a size.
                    let restore = (features.restore
                        && config.window.width.is_none()
                        && config.window.height.is_none())
                    .then(|| shell::window_state::open_bounds(state.load_window().as_ref(), cx))
                    .flatten();
                    let save_to = features.save_window.then(|| state.clone());
                    let open_diff = config.diff.clone();
                    // When the settings ask for it: a word about the keitora CLI if it isn't on
                    // PATH (computed before the window, from cheap file checks).
                    let cli_notice = settings
                        .homes
                        .as_ref()
                        .is_some_and(|h| h.cli_notice)
                        .then(|| keitora_live::cli_notice::for_this_app(&settings));
                    let shell_model = model.clone();
                    gpui_kit::open_window(
                        window_options(&config, offscreen, measured, restore, cx),
                        cx,
                        |window, cx| {
                            stamp("window_opened");
                            let rail = new_rail(window, cx);
                            // The app's perf lease and the updater's one store, read by the
                            // shell's overlays and banners.
                            let update_store = updates::init(Arc::clone(&keitora.updates), cx);
                            // An install may stop the home's server, which outlives the app: its
                            // terminals may restart, and the banner says so.
                            if detached_server {
                                update_store.update(cx, |u, cx| u.set_restarts_terminals(cx));
                            }
                            pane_overlay_store::init(overlay_keitora, overlay_clock, cx);
                            let shell = cx.new(|cx| {
                                FocusShell::new(shell_model, rail, focus_opts, window, cx)
                            });
                            if let Some(notice) = cli_notice.flatten() {
                                show_cli_notice(notice, cx);
                            }
                            if let Some(wt) = open_diff {
                                shell.update(cx, |s, cx| s.open_diff_on_start(wt, window, cx));
                            }
                            // Closing asks first while sessions are live; as the window goes
                            // it saves its placement, then closes the panes (and every Scratch
                            // pane).
                            shell::close::CloseGuard::install(
                                shell.clone(),
                                guard_sessions,
                                move |window, cx| {
                                    let Some(state) = &save_to else { return };
                                    let saved = shell::window_state::capture(window, cx);
                                    if let Err(e) = state.save_window(&saved) {
                                        eprintln!("keitora-app: could not save the window: {e}");
                                    }
                                },
                                window,
                                cx,
                            );
                            shell
                        },
                    )
                    .map(|(handle, shell)| {
                        let rail = shell.read(cx).rail().clone();
                        (handle, rail, Some(shell))
                    })
                }
            };
            let (handle, rail, shell) = match opened {
                Ok(opened) => opened,
                Err(e) => {
                    logging::lifecycle("window_open_failed", &[("error", &e.to_string())]);
                    eprintln!("keitora-app: could not open the window: {e}");
                    cx.quit();
                    return;
                }
            };
            // Attention goes to the OS, with clicks back to this window's rail.
            if features.os_notifications {
                shell::notify::handle_clicks(handle, model.clone(), cx);
            }
            // The taskbar badge counts the worktrees needing input (on the user's own home,
            // their own Keitora's badge already does).
            if features.badge && taskbar_badge {
                let count = model.read(cx).store().badge();
                let _ = handle.update(cx, |_, window, cx| shell::badge::enable(window, count, cx));
            }
            // The move runs once the window can ask its questions.
            #[cfg(target_os = "macos")]
            if let Some(live) = live_world.as_ref().filter(|_| move_old) {
                shell::migrate::start(live, cx);
            }
            // A later launch's hand-off brings this window to the front.
            if let Some(primary) = primary {
                shell::serve_requests(primary, handle, cx);
            }
            // macOS keeps a windowless app running; this one-window app quits with its window.
            if cfg!(target_os = "macos") {
                shell::close::quit_with_last_window(cx, |cx| cx.quit());
            }
            // The Mac's menu bar: the app, File, Edit, View and Window menus.
            #[cfg(target_os = "macos")]
            crate::app_menu::install(cx);
            // Old pasted images go (over a day old, or past the newest 50), on the
            // background executor once the window is open: the first frame doesn't wait
            // for the folder scan.
            if shell.is_some() && !offscreen {
                cx.background_executor()
                    .spawn(async {
                        let _ = clip_image::cleanup_clip_dir(
                            &clip_image::clip_root(),
                            std::time::SystemTime::now(),
                            clip_image::CLIP_MAX_AGE,
                            clip_image::CLIP_MAX_FILES,
                        );
                    })
                    .detach();
            }
            if let Some(s) = &scenario {
                s.start(
                    ScenarioCtx {
                        window: handle,
                        model,
                        rail,
                        shell,
                        demo: perf_mock,
                        ticker,
                        keitora,
                        live: live_world,
                        pane_source: run_source,
                        host: live_host,
                        reduced_motion: reduce,
                    },
                    cx,
                );
            }
        });
    // The app quit. If it quit for an update, start the installer now, then exit at once:
    // the installer finds this process gone and relaunches the app when it is done.
    updates::start_committed(&pending, &*runner);
    scenario.map_or(0, |s| s.exit_code())
}

/// What the installed Keitora's home was opened from, for the start-failure window's Retry
/// to open it again.
struct FailedChoice {
    data_dir: shell::identity::DataDir,
    installed: bool,
}

/// The installed Keitora's real projects didn't open (`cause`): the start-failure window
/// alone (`start_failure`), with no backend, terminal server or demo data, under the real
/// projects' single-instance name so a later launch brings it forward. A Retry that finds
/// the projects would open quits and starts a fresh copy (`relaunch`). `after`: the copy
/// that relaunched this one.
fn run_start_failure(
    config: &AppConfig,
    cause: String,
    from: FailedChoice,
    settings: Arc<RunSettings>,
) -> ! {
    let shell::Startup {
        state,
        primary,
        log,
        mode,
        ..
    } = shell::startup(
        shell::RunKind::of(config, false),
        &settings,
        shell::StateChoice::Live,
        settings.knobs.after_pid,
    );
    logging::init(log.as_deref(), mode, "start_failure", &settings.knobs);
    logging::lifecycle("start_failure", &[("reason", &cause)]);
    let again = std::rc::Rc::new(std::cell::Cell::new(false));
    let asked = again.clone();
    let config = config.clone();
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            if let Err(e) = assets::register_fonts(cx) {
                eprintln!("keitora-app: could not register the bundled fonts: {e}");
            }
            cx.set_app_identity(shell::identity::APP_ID, shell::identity::APP_NAME);
            let appearance = state.load_appearance();
            let mode = theme::start_mode(config.theme, state.persists(), appearance.theme);
            theme::apply(mode, theme::is_dark_appearance(cx.window_appearance()), cx);
            let FailedChoice {
                data_dir,
                installed,
            } = from;
            // The same opening as start-up's, each failure logged with its cause.
            let choice_settings = Arc::clone(&settings);
            let check: start_failure::Check = Arc::new(move || {
                shell::home::open(&data_dir, installed, &choice_settings)
                    .map(|_| ())
                    .inspect_err(|e| logging::lifecycle("start_failure", &[("reason", e)]))
            });
            // On a Mac `run` never returns, so the fresh copy starts from here; elsewhere it
            // starts once `run` has returned, below.
            let on_ready: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(move |cx| {
                if cfg!(target_os = "macos") {
                    logging::lifecycle("relaunch", &[]);
                    let started = relaunch::release_start_quit(
                        cx,
                        shell::instance::release,
                        |_| relaunch::spawn_after_this(),
                        |cx| cx.quit(),
                    );
                    if let Err(e) = started {
                        eprintln!("keitora-app: couldn't start again: {e}");
                    }
                } else {
                    asked.set(true);
                    cx.quit();
                }
            });
            // macOS keeps a windowless app running; this one quits with its window.
            if cfg!(target_os = "macos") {
                shell::close::quit_with_last_window(cx, |cx| cx.quit());
            }
            match gpui_kit::open_window(
                window_options(&config, false, false, None, cx),
                cx,
                |_, cx| cx.new(|_| start_failure::StartFailure::new(cause, check, on_ready)),
            ) {
                Ok((handle, _)) => {
                    if let Some(primary) = primary {
                        shell::serve_requests(primary, handle, cx);
                    }
                }
                Err(e) => {
                    eprintln!("keitora-app: no window: {e}");
                    cx.quit();
                }
            }
        });
    if again.get() {
        logging::lifecycle("relaunch", &[]);
        if let Err(e) = relaunch::spawn_after_this() {
            eprintln!("keitora-app: couldn't start again: {e}");
        }
    }
    std::process::exit(0)
}

/// Tell the user about the keitora CLI (see `keitora_live::cli_notice`): a
/// toast, with a Link action where a link can be made.
fn show_cli_notice(notice: keitora_live::cli_notice::CliNotice, cx: &mut gpui_kit::App) {
    use keitora_live::cli_notice::{toast_text, CliNotice};
    let (body, action) = toast_text(&notice);
    let mut t = toast::Toast::info(body);
    t.key = Some("keitora-cli".into());
    t.action = action.map(str::to_string);
    let handlers = match notice {
        CliNotice::OfferLink { src, link } => toast::Handlers {
            on_action: Some(std::rc::Rc::new(move |_, cx| {
                match keitora_core::hooks::cli_install::install_link_if_absent(&src, &link) {
                    Ok(made) => {
                        toast::show(cx, toast::Toast::info(format!("Linked {}", made.display())));
                    }
                    Err(e) => {
                        toast::error(cx, format!("Couldn't link the keitora CLI: {e}"));
                    }
                }
            })),
            on_click: None,
        },
        CliNotice::AddToPath { .. } => toast::Handlers::default(),
    };
    toast::show_with(cx, t, handlers);
}

/// The rail's `~` paths: the Run settings' user home, or the scenario's in a Demo run.
fn rail_user_home(settings: &RunSettings, mock: &DemoWorld) -> Option<String> {
    match &settings.homes {
        Some(h) => Some(h.user.home.display().to_string()),
        None => mock.user_home(),
    }
}

#[cfg(test)]
mod home_choice_tests {
    use std::path::Path;

    use super::*;

    /// The app's Run settings over `--home` (`None`: no home flag).
    fn app(home: Option<&Path>, env: &ProcessEnv) -> RunSettings {
        let args = RunArgs {
            home_root: home.map(Path::to_path_buf),
            ..RunArgs::default()
        };
        app_settings(args, false, env).unwrap()
    }

    /// The app given `--home` resolves that home; a development build's run given none
    /// shows the demo data. (The harness's runs: `keitora-harness`'s CLI tests.)
    #[test]
    fn only_a_run_that_takes_a_home_resolves_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("home");
        let env = ProcessEnv::of(Vec::new());
        assert!(app(None, &env).homes.is_none());
        let homes = app(Some(&root), &env).homes.expect("a home");
        assert!(homes.data_dir.starts_with(&root));
        assert!(!homes.first_run_import && !homes.defer_attention && !homes.cli_notice);
        assert_eq!(homes.managed_cli_base, None);
    }

    /// A run on a home hands the rail the Run settings' user home; a Demo run, the
    /// scenario's.
    #[test]
    fn the_store_reads_the_user_home_from_the_run_settings() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("home");
        let env = ProcessEnv::of(Vec::new());
        let timer: Arc<dyn Timer> = Arc::new(keitora_surfaces::ManualTimer::new());
        let mock = DemoWorld::named("normal", timer).unwrap();
        let s = app(Some(&root), &env);
        let want = s.homes.as_ref().unwrap().user.home.display().to_string();
        assert_ne!(Some(want.as_str()), mock.user_home().as_deref());
        let rail = RailOptions {
            user_home: rail_user_home(&s, &mock),
            ..RailOptions::in_memory(false)
        };
        let store = rail.store(Arc::new(keitora_surfaces::clock::FixedClock::new(0)));
        assert_eq!(store.snap.home.as_deref(), Some(want.as_str()));
        let demo = app(None, &env);
        assert_eq!(rail_user_home(&demo, &mock).as_deref(), Some("C:/Users/x"));
    }

    #[test]
    fn an_app_on_a_disk_image_or_translocated_starts_no_terminal_server() {
        for bad in [
            "/Volumes/Keitora/Keitora.app/Contents/MacOS/keitora-app",
            "/private/var/folders/x/AppTranslocation/y/d/Keitora.app/Contents/MacOS/keitora-app",
        ] {
            let r = located(Some(std::path::Path::new(bad)), || -> Result<(), String> {
                panic!("built for {bad}")
            });
            assert!(r.unwrap_err().contains("Applications"));
        }
        let ok = "/Applications/Keitora.app/Contents/MacOS/keitora-app";
        assert_eq!(located(Some(std::path::Path::new(ok)), || Ok(1)), Ok(1));
        assert_eq!(located(None, || Ok(1)), Ok(1));
    }

    /// A scripted run that opens links as `links` says (by default it records).
    struct Scripted(Option<OpenerKind>);

    impl Scenario for Scripted {
        fn links(&self) -> OpenerKind {
            self.0.unwrap_or(OpenerKind::Recording)
        }
        fn start(&self, _: ScenarioCtx, _: &mut App) {}
    }

    /// The app's own run opens links on real terminals; a scripted run records unless it
    /// asks for the real opener; the mock's terminals always record.
    #[test]
    fn only_real_terminals_open_links_and_a_scripted_run_records_by_default() {
        use OpenerKind::{Real, Recording};
        assert_eq!(link_opener(true, None), Real);
        assert_eq!(link_opener(true, Some(&Scripted(None))), Recording);
        assert_eq!(link_opener(true, Some(&Scripted(Some(Real)))), Real);
        for run in [
            None,
            Some(&Scripted(None) as &dyn Scenario),
            Some(&Scripted(Some(Real))),
        ] {
            assert_eq!(link_opener(false, run), Recording);
        }
    }

    /// Only the real backend posts OS notifications, and a run that defers attention (by
    /// default, on the user's own home) neither the notifications nor the badge: their own
    /// Keitora has them.
    #[test]
    fn attention_is_the_real_backend_s_unless_deferred() {
        assert_eq!(attention(true, false), (true, true));
        assert_eq!(attention(true, true), (false, false));
        assert_eq!(attention(false, false), (false, true));
    }
}
