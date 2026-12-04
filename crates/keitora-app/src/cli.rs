//! The shipping app's command line, parsed with clap (`keitora-app --help` lists it):
//!
//! ```text
//! keitora-app [--view focus|board|grid|rail] [--diff WORKTREE] [--theme MODE]
//!             [--reduced-motion] [--terminal-theme KEY] [--font-size N]
//!             [--present eager|vsync] [--updater mock|release|off] [--update-url URL]
//!             [--update-dry-run] [RUN]
//! keitora-app --stop-managed-server [RUN]          the installer's call
//!
//! RUN: --home --keitora-home --config-home --data-dir --user-home --herdr-home
//!      --herdr-bin --agents machine|DIR --pane-env stock|process
//! ```
//!
//! A run of the app is on a home: the installed build's is the user's own, and `--home DIR`
//! (or the other Run-settings flags, `keitora_core::run::RunArgs`) names another; a
//! development build given no home shows the demo data, with nothing saved. Its terminals
//! are the home's own server. The demo, screenshot, perf and smoke runs are
//! `keitora-harness`'s.
//!
//! `--updater` picks the app's self-updater (`updates::pick` has the defaults): the release
//! channel, the mock's simulation, or none. `--update-url` (or `KEITORA_UPDATE_URL`) reads
//! another manifest, a local mock release server included; `--update-dry-run` prints the
//! install command instead of running it, and skips the install guards.
//!
//! `--stop-managed-server` stops the managed server of the build beside the app, or of
//! `--herdr-bin`'s development build when it is given.

use keitora_app::config::{AppConfig, AppFlags, RunFlags, ViewChoice};
use keitora_core::run::RunArgs;

/// The help's summary: a run is on a home (the installed app's is the user's own) or on the
/// demo data.
const ABOUT: &str = "Keitora. Runs on your projects (the installed app) or the home --home \
     names; a development build given no home shows the demo data.";

/// The app's command line: its flags, and the installer's stop. No subcommands.
#[derive(clap::Parser, Debug)]
#[command(
    name = "keitora-app",
    version = keitora_app::boot::VERSION,
    about = ABOUT,
    args_override_self = true,
    color = clap::ColorChoice::Never
)]
pub(crate) struct Cli {
    #[command(flatten)]
    app: AppFlags,
    #[command(flatten)]
    home: RunFlags,
    /// Stop this install's managed terminal server and exit (the installer's call).
    #[arg(long)]
    stop_managed_server: bool,
}

/// What a command line asks of the app.
#[derive(Debug)]
pub struct Options {
    /// How the app runs.
    pub config: AppConfig,
    /// The Run settings' flags (`--home`, `--data-dir`, ...); `main` adds whether the build
    /// is installed and the identity's folder names.
    pub home: RunArgs,
    /// Stop this install's managed terminal server and exit (the installer runs it).
    pub stop_managed_server: bool,
}

/// Why a command line doesn't run: clap's own answer (help and version included, with its
/// exit code), or a rule between flags.
#[derive(Debug)]
pub enum CliError {
    Clap(clap::Error),
    Invalid(String),
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CliError::Clap(e) => write!(f, "{e}"),
            CliError::Invalid(m) => f.write_str(m),
        }
    }
}

impl CliError {
    /// Print it as clap would (help and version to stdout) and give the exit code: 0 for
    /// help and version, 2 otherwise.
    pub fn report(&self) -> i32 {
        match self {
            CliError::Clap(e) => {
                let _ = e.print();
                e.exit_code()
            }
            CliError::Invalid(m) => {
                eprintln!("keitora-app: {m}");
                2
            }
        }
    }
}

/// The options `args` (the command line without the program name) make.
pub fn parse_args(args: &[String]) -> Result<Options, CliError> {
    use clap::Parser as _;
    let argv = std::iter::once("keitora-app".to_string()).chain(args.iter().cloned());
    let cli = Cli::try_parse_from(argv).map_err(CliError::Clap)?;
    let o = Options {
        config: cli.app.config(),
        home: cli.home.into_run_args(),
        stop_managed_server: cli.stop_managed_server,
    };
    check(&o.config).map_err(CliError::Invalid)?;
    Ok(o)
}

/// The rules between the app's flags: the rail alone has no terminals and no diff view.
fn check(c: &AppConfig) -> Result<(), String> {
    if c.view == ViewChoice::Rail {
        if c.terminal_theme.is_some() || c.font_size.is_some() {
            return Err("the terminal flags need the focus view".into());
        }
        // The diff view lives in the focus view's shell.
        if c.diff.is_some() {
            return Err("--diff needs the focus or board view".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use keitora_app::config::{PresentMode, ThemeMode, UpdaterChoice, THEME_MODES};
    use keitora_core::run::{AgentDiscovery, PaneEnv};
    use keitora_terminal::themes::ThemeKey;

    use super::*;

    fn parse(a: &[&str]) -> Result<Options, String> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map_err(|e| e.to_string())
    }

    /// `--help` names the app, never "preview".
    #[test]
    fn the_help_names_the_app() {
        use clap::CommandFactory;
        use keitora_surfaces::brand::{names_preview, APP_NAME};
        let about = Cli::command().get_about().unwrap().to_string();
        assert!(about.starts_with(&format!("{APP_NAME}. ")), "{about}");
        assert!(!names_preview(&about), "{about}");
        // The app's identity and the text's are one.
        assert_eq!(APP_NAME, keitora_app::boot::APP_NAME);
    }

    /// The installer's stop keeps its spelling, with a development build's server named by
    /// `--herdr-bin`.
    #[test]
    fn the_shipping_cli_keeps_the_stop_managed_server_flag() {
        assert!(!parse(&[]).unwrap().stop_managed_server);
        let o = parse(&["--stop-managed-server", "--herdr-bin", "D:/x/h.exe"]).unwrap();
        assert!(o.stop_managed_server);
        assert_eq!(o.home.herdr_bin, Some(PathBuf::from("D:/x/h.exe")));
    }

    /// Every Run settings' flag reaches the Run settings' arguments.
    #[test]
    fn the_shipping_cli_accepts_the_run_settings_flags() {
        let o = parse(&[
            "--home",
            "D:/scratch/th",
            "--keitora-home",
            "D:/k",
            "--config-home",
            "D:/c",
            "--data-dir",
            "D:/d",
            "--user-home",
            "D:/u",
            "--herdr-home",
            "D:/h",
            "--herdr-bin",
            "D:/x/h.exe",
            "--agents",
            "machine",
            "--pane-env",
            "stock",
        ])
        .unwrap();
        let h = &o.home;
        assert_eq!(h.home_root, Some(PathBuf::from("D:/scratch/th")));
        assert_eq!(h.keitora_home, Some(PathBuf::from("D:/k")));
        assert_eq!(h.config_home, Some(PathBuf::from("D:/c")));
        assert_eq!(h.data_dir, Some(PathBuf::from("D:/d")));
        assert_eq!(h.user_home, Some(PathBuf::from("D:/u")));
        assert_eq!(h.herdr_home, Some(PathBuf::from("D:/h")));
        assert_eq!(h.herdr_bin, Some(PathBuf::from("D:/x/h.exe")));
        assert_eq!(h.agents, Some(AgentDiscovery::Machine));
        assert_eq!(h.pane_env, Some(PaneEnv::Stock));
        let o = parse(&["--agents", "D:/bin"]).unwrap();
        assert_eq!(
            o.home.agents,
            Some(AgentDiscovery::Only(PathBuf::from("D:/bin")))
        );
        assert!(parse(&["--pane-env", "registry"]).is_err());
    }

    /// The Run settings' flags go with the app's own, in any order.
    #[test]
    fn the_run_settings_flags_go_with_every_command() {
        let o = parse(&["--view", "board", "--home", "D:/th", "--theme", "light"]).unwrap();
        assert_eq!(o.config.view, ViewChoice::Board);
        assert_eq!(o.home.home_root, Some(PathBuf::from("D:/th")));
        assert_eq!(o.config.theme, Some(ThemeMode::Light));
    }

    /// No command line names a mode: the old mode commands and flags are unknown, and the
    /// home is the Run settings' alone.
    #[test]
    fn no_command_line_names_a_mode() {
        for bad in [
            &["live"][..],
            &["--live"],
            &["sandbox", "D:/scratch/sb"],
            &["--sandbox", "sb"],
            &["--live-home"],
            &["--real-account"],
            &["--backend", "real"],
            &["--terminals", "managed"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    fn clap_answer(a: &[&str]) -> clap::Error {
        match parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()) {
            Err(CliError::Clap(e)) => e,
            other => panic!("{a:?}: not clap's answer: {other:?}"),
        }
    }

    /// Help and the version are clap's answers, printed with exit code 0; an unknown flag
    /// exits 2, as a refused line always has.
    #[test]
    fn help_and_the_version_exit_zero_and_a_bad_line_two() {
        for a in [&["--help"][..], &["-h"], &["--version"]] {
            assert_eq!(clap_answer(a).exit_code(), 0, "{a:?}");
        }
        assert!(clap_answer(&["--version"])
            .to_string()
            .contains(keitora_app::boot::VERSION));
        assert_eq!(clap_answer(&["--nope"]).exit_code(), 2);
        // A rule between flags is the app's own refusal, exit 2 too.
        let rule = parse_args(&[
            "--view".into(),
            "rail".into(),
            "--diff".into(),
            "alpha".into(),
        ]);
        assert!(matches!(rule, Err(CliError::Invalid(_))));
    }

    /// The spelling another program uses stays: the installer's stop.
    #[test]
    fn the_installer_s_stop_keeps_its_spelling() {
        assert!(
            parse(&["--stop-managed-server"])
                .unwrap()
                .stop_managed_server
        );
    }

    #[test]
    fn the_installer_s_stop_flag_is_read() {
        assert!(!parse(&[]).unwrap().stop_managed_server);
        assert!(
            parse(&["--stop-managed-server"])
                .unwrap()
                .stop_managed_server
        );
        // A development build's server is stopped through its pin (the older spelling is
        // the harness's: `main`'s tests).
        let o = parse(&[
            "--stop-managed-server",
            "--herdr-bin",
            "D:/x/keitora-herdr.exe",
        ])
        .unwrap();
        assert_eq!(
            o.home.herdr_bin,
            Some(PathBuf::from("D:/x/keitora-herdr.exe"))
        );
    }

    /// A flag given twice keeps its last value, as it always has.
    #[test]
    fn a_repeated_flag_keeps_its_last_value() {
        let o = parse(&["--view", "rail", "--view", "board"]).unwrap();
        assert_eq!(o.config.view, ViewChoice::Board);
    }

    #[test]
    fn defaults_are_the_normal_scenario_in_dark() {
        let o = parse(&[]).unwrap();
        assert_eq!(o.config, AppConfig::default());
        assert_eq!(o.config.view, ViewChoice::Focus);
        assert_eq!(o.config.size(), (1280.0, 800.0));
        assert_eq!(o.config.terminal_theme_key(ThemeKey::Dark), "dark");
        assert_eq!(o.config.theme, None);
        assert_eq!(o.config.scenario, "normal");
        let rail = parse(&["--view", "rail"]).unwrap();
        assert_eq!(rail.config.size(), (304.0, 900.0));
        let board = parse(&["--view", "board"]).unwrap();
        assert_eq!(board.config.size(), (1280.0, 800.0));
    }

    /// Only the app's own run keeps state, and not with a font size it would overwrite.
    #[test]
    fn only_a_plain_run_persists() {
        assert!(parse(&[]).unwrap().config.persists());
        assert!(parse(&["--theme", "light", "--view", "board"])
            .unwrap()
            .config
            .persists());
        assert!(!parse(&["--font-size", "14"]).unwrap().config.persists());
    }

    #[test]
    fn the_terminal_flags_parse() {
        let o = parse(&["--terminal-theme", "nord", "--font-size", "16"]).unwrap();
        assert_eq!(
            o.config.terminal_theme_key(ThemeKey::Light),
            "nord",
            "the flag pins it"
        );
        assert_eq!(o.config.font_size, Some(16.0));
        assert_eq!(o.config.present, PresentMode::default());
        let o = parse(&["--present", "vsync"]).unwrap();
        assert_eq!(o.config.present, PresentMode::Vsync);
        let o = parse(&["--present", "eager"]).unwrap();
        assert_eq!(o.config.present, PresentMode::Eager);
        assert!(parse(&["--present", "tearing"]).is_err());
        assert_eq!(
            parse(&[])
                .unwrap()
                .config
                .terminal_theme_key(ThemeKey::Light),
            "light"
        );
        assert!(parse(&["--terminal-theme", "nope"]).is_err());
        assert!(parse(&["--font-size", "7"]).is_err());
        assert!(parse(&["--font-size", "33"]).is_err());
        assert!(parse(&["--view", "nope"]).is_err());
    }

    #[test]
    fn a_terminal_palette_is_named_in_any_case() {
        let o = parse(&["--terminal-theme", "NORD"]).unwrap();
        assert!(o
            .config
            .terminal_theme
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case("nord")));
        assert!(parse(&["--terminal-theme", "no-such-palette"]).is_err());
    }

    #[test]
    fn a_bad_number_says_once_what_the_flag_wants() {
        let e = parse(&["--font-size", "99"]).unwrap_err();
        assert!(e.contains("'99'") && e.contains("--font-size"), "{e}");
        assert!(e.contains("wants 8 to 32"), "{e}");
        assert_eq!(e.matches("font-size").count(), 1, "{e}");
    }

    #[test]
    fn the_terminal_flags_need_the_focus_view() {
        for flags in [
            &["--view", "rail", "--font-size", "14"][..],
            &["--view", "rail", "--terminal-theme", "nord"],
            &["--view", "rail", "--diff", "alpha"],
        ] {
            assert!(parse(flags).is_err(), "{flags:?}");
        }
        let o = parse(&["--view", "board", "--diff", "alpha"]).unwrap();
        assert_eq!(o.config.diff.as_deref(), Some("alpha"));
    }

    #[test]
    fn the_theme_takes_every_mode_name() {
        for mode in THEME_MODES {
            assert_eq!(
                parse(&["--theme", mode.as_str()]).unwrap().config.theme,
                Some(mode)
            );
        }
        assert_eq!(
            parse(&["--theme", "nord"]).unwrap().config.theme,
            Some(ThemeMode::Palette(keitora_terminal::themes::Palette::Nord))
        );
        let err = parse(&["--theme", "solarised"]).unwrap_err();
        assert!(err.contains("system, dark, light, ayu"), "{err}");
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(parse(&["--theme", "blue"]).is_err());
        assert!(parse(&["--updater"]).is_err());
        assert!(parse(&["--bogus"]).is_err());
    }

    #[test]
    fn the_updater_flags_are_read() {
        let o = parse(&[]).unwrap();
        assert_eq!(
            (
                o.config.updater,
                &o.config.update_url,
                o.config.update_dry_run
            ),
            (None, &None, false)
        );
        let o = parse(&[
            "--updater",
            "release",
            "--update-url",
            "http://127.0.0.1:9/latest.json",
            "--update-dry-run",
        ])
        .unwrap();
        assert_eq!(o.config.updater, Some(UpdaterChoice::Release));
        assert_eq!(
            o.config.update_url.as_deref(),
            Some("http://127.0.0.1:9/latest.json")
        );
        assert!(o.config.update_dry_run);
        assert_eq!(
            parse(&["--updater", "off"]).unwrap().config.updater,
            Some(UpdaterChoice::Off)
        );
        assert_eq!(
            parse(&["--updater", "mock"]).unwrap().config.updater,
            Some(UpdaterChoice::Mock)
        );
        assert!(parse(&["--updater", "github"]).is_err());
        // A plain run with an updater flag still persists.
        assert!(parse(&["--updater", "release"]).unwrap().config.persists());
    }
}
