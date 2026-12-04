//! `keitora-perf`'s arguments, and which suites they select.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::gate::REGRESSION_PCT;
use crate::load::{needs_scratch, MAX_LOAD_TIMEOUT_S};
use crate::path::lookup;
use crate::suites::{all_mock_suites, live_suites, loaded_suites, mock_suites, Source, Suite};

/// Why `--load` needs `--confirm-quiet`.
const QUIET_RULE: &str = "--load needs --confirm-quiet: a loaded run is a quiet-machine run (no \
     agents, builds or games; see the quiet-window rule in tools/keitora-perf/README.md), and \
     only a person who has checked passes it";

/// Why `--live scratch` (panes on the stock live server) is refused.
const LIVE_SCRATCH_REMOVED: &str =
    "--live scratch was removed: panes need keitora-herdr (see tools/keitora-perf/README.md)";

/// The harness's command line.
#[derive(clap::Parser, Debug)]
#[command(
    name = "keitora-perf",
    about = "Rerun the app's perf baselines and fail on a regression.\n\
             Run from the repo root, after a release build with the perf feature \
             (scripts/perf.ps1 builds, then runs this).",
    after_help = "Exit: 0 pass, 1 a confirmed regression, 2 a broken run, a machine \
                  mismatch or bad usage.",
    args_override_self = true,
    color = clap::ColorChoice::Never
)]
struct Cli {
    /// Measured runs per suite.
    #[arg(long, value_name = "N", default_value_t = 5,
          value_parser = clap::value_parser!(u32).range(1..=20))]
    runs: u32,
    /// Discarded runs per suite first.
    #[arg(long, value_name = "N", default_value_t = 1,
          value_parser = clap::value_parser!(u32).range(0..=5))]
    warmup: u32,
    /// Only these suites, comma-separated (see --list).
    #[arg(long, value_name = "A,B")]
    only: Option<String>,
    /// Print the suites and exit.
    #[arg(long)]
    list: bool,
    /// The results folder.
    #[arg(long, value_name = "DIR", default_value = "target/keitora-perf/latest")]
    out: PathBuf,
    /// Write the medians to tools/keitora-perf/baselines.json.
    #[arg(long)]
    update_baselines: bool,
    /// The regression threshold in percent, for experiments.
    #[arg(long, value_name = "PCT", default_value_t = REGRESSION_PCT, value_parser = threshold)]
    threshold: f64,
    /// The per-run timeout in seconds.
    #[arg(long, value_name = "SECS", default_value_t = 180,
          value_parser = clap::value_parser!(u64).range(10..=3600))]
    timeout: u64,
    /// Don't re-run a regressed suite before failing.
    #[arg(long)]
    no_confirm: bool,
    /// The harness (default target/release/keitora-harness).
    #[arg(long, value_name = "PATH")]
    app: Option<PathBuf>,
    /// The baselines file (default tools/keitora-perf/baselines.json).
    #[arg(long, value_name = "PATH")]
    baselines: Option<PathBuf>,
    /// Also run the opt-in typing suite on a private keitora-herdr server, through the
    /// app's own guards (never by default).
    #[arg(long)]
    live: Option<Live>,
    /// The keitora-herdr for --live isolated-patched or scale-home.
    #[arg(long, value_name = "PATH", requires = "live")]
    herdr_patched_bin: Option<String>,
    /// The scale Test home for --live scale-home (default: $KEITORA_SCALE_HOME_DIR).
    #[arg(long, value_name = "DIR")]
    scale_home: Option<PathBuf>,
    /// With --live scale-home: churn the home's hooks and tasks at N changes a second
    /// beside every app run (keitora-test-home churn; never with --update-baselines).
    #[arg(long, value_name = "PER_SEC",
          value_parser = clap::value_parser!(u32).range(1..=50))]
    churn: Option<u32>,
    /// With --live scale-home on macOS or Linux, where no live snapshot brackets the run:
    /// run anyway. Only a person passes this.
    #[arg(long)]
    allow_unguarded_live: bool,
    /// Run the loaded suites (report-only) with this load beside every run:
    /// cpu:<N|cores|2xcores>, churn:<R>, mem:<G>, io or mixed (see keitora-loadgen).
    #[arg(long, value_name = "PROFILE")]
    load: Option<String>,
    /// With --load: the machine is quiet (no agents, builds or games). Only a person who
    /// checked passes this.
    #[arg(long)]
    confirm_quiet: bool,
    /// The load generator (default target/release/keitora-loadgen).
    #[arg(long, value_name = "PATH")]
    loadgen: Option<PathBuf>,
    /// The load generator's scratch folder, for the io and mixed profiles: an empty folder
    /// made for it.
    #[arg(long, value_name = "DIR")]
    load_scratch: Option<PathBuf>,
}

/// `--live`'s servers.
#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum Live {
    /// A private keitora-herdr server.
    IsolatedPatched,
    /// The scale Test home on its own keitora-herdr server.
    ScaleHome,
    #[value(hide = true)]
    Scratch,
}

/// `--threshold`: 1 to 100 percent.
fn threshold(v: &str) -> Result<f64, String> {
    match v.parse::<f64>() {
        Ok(n) if (1.0..=100.0).contains(&n) => Ok(n),
        _ => Err("wants 1 to 100".into()),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub runs: u32,
    pub warmup: u32,
    pub only: Option<Vec<String>>,
    pub list: bool,
    pub out: PathBuf,
    pub update: bool,
    pub threshold_pct: f64,
    pub timeout_s: u64,
    pub confirm: bool,
    pub app: Option<PathBuf>,
    pub baselines: Option<PathBuf>,
    pub live: Source,
    pub patched_bin: Option<String>,
    /// `--scale-home`, else `$KEITORA_SCALE_HOME_DIR`; only with `--live scale-home`.
    pub scale_home: Option<PathBuf>,
    /// `--churn`'s changes a second.
    pub churn: Option<u32>,
    pub allow_unguarded_live: bool,
    /// `--load`'s profile, as given (the load generator spells it canonically).
    pub load: Option<String>,
    /// `--loadgen`.
    pub loadgen: Option<PathBuf>,
    /// `--load-scratch`.
    pub load_scratch: Option<PathBuf>,
}

/// Why a command line doesn't run: clap's own answer (help included, with its exit code),
/// or a rule between flags.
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
    /// Print it as clap would (help to stdout) and give the exit code: 0 for help, 2
    /// otherwise.
    pub fn report(&self) -> u8 {
        match self {
            CliError::Clap(e) => {
                let _ = e.print();
                e.exit_code() as u8
            }
            CliError::Invalid(m) => {
                eprintln!("keitora-perf: {m}");
                2
            }
        }
    }
}

/// The options `args` (the command line without the program name) make, with
/// `--scale-home`'s default read from this process's environment.
pub fn parse_args(args: &[String]) -> Result<Options, CliError> {
    parse_args_with(args, |k| std::env::var_os(k))
}

/// How many `--live` values `args` give (`--live X` and `--live=X` alike).
fn live_count(args: &[String]) -> usize {
    args.iter()
        .filter(|a| *a == "--live" || a.starts_with("--live="))
        .count()
}

/// [`parse_args`] with the environment looked up through `env`.
pub fn parse_args_with(
    args: &[String],
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Options, CliError> {
    use clap::Parser as _;
    if live_count(args) > 1 {
        return Err(CliError::Invalid(
            "one --live per run: give --live once".into(),
        ));
    }
    let argv = std::iter::once("keitora-perf".to_string()).chain(args.iter().cloned());
    let c = Cli::try_parse_from(argv).map_err(CliError::Clap)?;
    let live = match c.live {
        None => Source::Mock,
        Some(Live::IsolatedPatched) => Source::IsolatedPatched,
        Some(Live::ScaleHome) => Source::ScaleHome,
        Some(Live::Scratch) => return Err(CliError::Invalid(LIVE_SCRATCH_REMOVED.into())),
    };
    let invalid = |m: &str| Err(CliError::Invalid(m.into()));
    let scale = live == Source::ScaleHome;
    if !scale {
        for (given, flag) in [
            (c.scale_home.is_some(), "--scale-home"),
            (c.churn.is_some(), "--churn"),
            (c.allow_unguarded_live, "--allow-unguarded-live"),
        ] {
            if given {
                return invalid(&format!("{flag} goes with --live scale-home"));
            }
        }
    }
    match &c.load {
        Some(profile) => {
            if c.update_baselines {
                return invalid(
                    "--load never updates baselines: the loaded suites are report-only (drop one of them)",
                );
            }
            // Listing runs nothing, so it needs no statement about the machine.
            if !c.confirm_quiet && !c.list {
                return invalid(QUIET_RULE);
            }
            if c.timeout > MAX_LOAD_TIMEOUT_S {
                return invalid(&format!(
                    "--load wants --timeout at most {MAX_LOAD_TIMEOUT_S} (the load generator stops 30 s after it, at most 900 s)"
                ));
            }
            if scale {
                return invalid("--load goes with the mock or --live isolated-patched");
            }
            if needs_scratch(profile) && c.load_scratch.is_none() {
                return invalid(&format!(
                    "--load {profile} writes files: give --load-scratch DIR (an empty folder made for it)"
                ));
            }
        }
        None => {
            for (given, flag) in [
                (c.confirm_quiet, "--confirm-quiet"),
                (c.loadgen.is_some(), "--loadgen"),
                (c.load_scratch.is_some(), "--load-scratch"),
            ] {
                if given {
                    return invalid(&format!("{flag} goes with --load"));
                }
            }
        }
    }
    if c.churn.is_some() && c.update_baselines {
        return invalid(
            "--churn never updates baselines: a churned run is not a baseline (drop one of them)",
        );
    }
    let scale_home = if scale {
        let dir = c.scale_home.or_else(|| {
            env(keitora_test_home::SCALE_HOME_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        });
        match dir {
            Some(d) => Some(d),
            None => {
                return invalid(&format!(
                    "--live scale-home needs a scale Test home: give --scale-home DIR or set {} \
                     (build it with `keitora-test-home create --world scale <DIR>`)",
                    keitora_test_home::SCALE_HOME_ENV
                ))
            }
        }
    } else {
        None
    };
    Ok(Options {
        runs: c.runs,
        warmup: c.warmup,
        only: c.only.map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        }),
        list: c.list,
        out: c.out,
        update: c.update_baselines,
        threshold_pct: c.threshold,
        timeout_s: c.timeout,
        confirm: !c.no_confirm,
        app: c.app,
        baselines: c.baselines,
        live,
        patched_bin: c.herdr_patched_bin,
        scale_home,
        churn: c.churn,
        allow_unguarded_live: c.allow_unguarded_live,
        load: c.load,
        loadgen: c.loadgen,
        load_scratch: c.load_scratch,
    })
}

/// The suites `o` selects, in run order: the default set (the mock's, then the live
/// source's that are not opt-in), or with `--only` any suite by name (an opt-in one
/// included). A live run that updates baselines must name only live suites with `--only`,
/// so it can never rewrite the mock's values from a run on a busier machine state; and the
/// scale-home resume suite, all information, is never a baseline.
pub fn select(o: &Options) -> Result<Vec<Suite>, String> {
    if o.load.is_some() {
        return select_loaded(o);
    }
    let named = o.only.is_some();
    let mut all = if named {
        all_mock_suites()
    } else {
        mock_suites()
    };
    let live = live_suites(o.live, o.patched_bin.as_deref());
    let is_live = !live.is_empty();
    all.extend(live.into_iter().filter(|s| named || !s.opt_in));
    // What an update may name: never a suite that is never baselined, nor (on a live run) a
    // mock one.
    let baselinable: Vec<&str> = all
        .iter()
        .filter(|s| s.baselined && (!is_live || s.source != Source::Mock))
        .map(|s| s.name)
        .collect();
    let chosen: Vec<Suite> = match &o.only {
        None => all,
        Some(names) => {
            for n in names {
                if !all.iter().any(|s| s.name == n) {
                    let known: Vec<&str> = all.iter().map(|s| s.name).collect();
                    return Err(format!(
                        "no suite {n:?}; known: {}{}",
                        known.join(", "),
                        if o.live == Source::Mock {
                            " (the live suites need --live)"
                        } else {
                            ""
                        }
                    ));
                }
            }
            all.into_iter()
                .filter(|s| names.iter().any(|n| n == s.name))
                .collect()
        }
    };
    if chosen.is_empty() {
        return Err("no suites selected".into());
    }
    if o.update && is_live && (!named || chosen.iter().any(|s| s.source == Source::Mock)) {
        return Err("--live with --update-baselines must name only live suites with --only".into());
    }
    if let Some(never) = chosen.iter().find(|s| o.update && !s.baselined) {
        return Err(format!(
            "{} is information only and has no baseline: with --update-baselines name only {}",
            never.name,
            baselinable.join(", ")
        ));
    }
    Ok(chosen)
}

/// `--load`'s suites: the loaded ones only (the isolated one with `--live isolated-patched`),
/// `--only` narrowing within them.
fn select_loaded(o: &Options) -> Result<Vec<Suite>, String> {
    let all = loaded_suites(o.live, o.patched_bin.as_deref());
    let Some(names) = &o.only else {
        return Ok(all);
    };
    for n in names {
        if !all.iter().any(|s| s.name == n) {
            let known: Vec<&str> = all.iter().map(|s| s.name).collect();
            return Err(format!(
                "no loaded suite {n:?}; with --load: {}{}",
                known.join(", "),
                if o.live == Source::Mock {
                    " (the isolated one needs --live isolated-patched)"
                } else {
                    ""
                }
            ));
        }
    }
    let chosen: Vec<Suite> = all
        .into_iter()
        .filter(|s| names.iter().any(|n| n == s.name))
        .collect();
    if chosen.is_empty() {
        return Err("no suites selected".into());
    }
    Ok(chosen)
}

/// `--out` made absolute against the working directory. The scrubber replaces the
/// out dir's spelling wherever it appears, so a short relative one (`--out x`) would
/// rewrite every `x` in the results.
pub fn absolute_out(out: &Path) -> Result<PathBuf, String> {
    std::path::absolute(out).map_err(|e| format!("--out {}: {e}", out.display()))
}

/// The display's refresh interval as a run reports it, wherever its report keeps it.
/// A value the app marked estimated (GPUI didn't know the interval, so it guessed
/// 60 Hz) is skipped: it says nothing about the display.
pub fn refresh_interval_ms(report: &Value) -> Option<f64> {
    ["", "tick_cost.", "drag."].iter().find_map(|prefix| {
        let estimated = format!("{prefix}refresh_interval_estimated");
        if crate::path::value_at(report, &estimated) == Some(&Value::Bool(true)) {
            return None;
        }
        lookup(report, &format!("{prefix}refresh_interval_ms"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suites::{SCALE_HOME_RESUME, SCALE_HOME_SUITES};
    use serde_json::json;

    fn parse(a: &[&str]) -> Result<Options, String> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map_err(|e| e.to_string())
    }

    #[test]
    fn the_defaults_are_five_runs_one_warmup_the_mock_and_ten_percent() {
        let o = parse(&[]).unwrap();
        assert_eq!((o.runs, o.warmup), (5, 1));
        assert_eq!(o.live, Source::Mock);
        assert_eq!(o.threshold_pct, 10.0);
        assert!(o.confirm && !o.update);
        assert_eq!(o.out, PathBuf::from("target/keitora-perf/latest"));
    }

    #[test]
    fn flags_parse() {
        let o = parse(&[
            "--runs",
            "3",
            "--warmup",
            "0",
            "--only",
            "board, rail-drag",
            "--update-baselines",
            "--timeout",
            "60",
            "--no-confirm",
            "--out",
            "D:/scratch/perf",
        ])
        .unwrap();
        assert_eq!((o.runs, o.warmup, o.timeout_s), (3, 0, 60));
        assert_eq!(
            o.only,
            Some(vec!["board".to_string(), "rail-drag".to_string()])
        );
        assert!(o.update && !o.confirm);
        assert_eq!(o.out, PathBuf::from("D:/scratch/perf"));
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(parse(&["--runs", "0"]).is_err());
        assert!(parse(&["--runs", "x"]).is_err());
        assert!(parse(&["--runs"])
            .unwrap_err()
            .contains("a value is required"));
        assert!(parse(&["--threshold", "0.5"])
            .unwrap_err()
            .contains("wants 1 to 100"));
        assert!(parse(&["--live", "prod"]).is_err());
        assert!(parse(&["--bogus"]).is_err());
        let e = parse(&["--herdr-patched-bin", "h.exe"]).unwrap_err();
        assert!(
            e.contains("--herdr-patched-bin") && e.contains("--live"),
            "{e}"
        );
        assert!(parse(&["--live", "isolated-patched", "--herdr-patched-bin", "h.exe"]).is_ok());
    }

    #[test]
    fn live_scratch_is_gone_and_says_why() {
        assert_eq!(
            parse(&["--live", "scratch"]).unwrap_err(),
            "--live scratch was removed: panes need keitora-herdr (see tools/keitora-perf/README.md)"
        );
        let e = parse(&["--live", "prod"]).unwrap_err();
        assert!(
            e.contains("'prod'") && e.contains("isolated-patched") && !e.contains("scratch"),
            "{e}"
        );
    }

    #[test]
    fn a_repeated_flag_keeps_its_last_value_and_help_exits_zero() {
        assert_eq!(parse(&["--runs", "3", "--runs", "4"]).unwrap().runs, 4);
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let Err(CliError::Clap(help)) = parse_args(&args(&["--help"])) else {
            panic!("--help is clap's answer");
        };
        assert!(help.to_string().contains("--update-baselines"));
        assert_eq!(help.exit_code(), 0);
        let Err(CliError::Clap(bad)) = parse_args(&args(&["--bogus"])) else {
            panic!("an unknown flag is clap's answer");
        };
        assert_ne!(bad.exit_code(), 0);
    }

    #[test]
    fn the_default_selection_is_every_mock_suite_and_no_live_one() {
        let s = select(&parse(&[]).unwrap()).unwrap();
        assert_eq!(s.len(), mock_suites().len());
        assert!(s.iter().all(|s| s.source == Source::Mock));
    }

    #[test]
    fn opt_in_suites_are_not_default_but_selectable_with_only() {
        let opt_in: Vec<&str> = all_mock_suites()
            .iter()
            .filter(|s| s.opt_in)
            .map(|s| s.name)
            .collect();
        assert!(!opt_in.is_empty());
        let default = select(&parse(&[]).unwrap()).unwrap();
        for name in &opt_in {
            assert!(default.iter().all(|s| s.name != *name), "{name}");
            let only = select(&parse(&["--only", name]).unwrap()).unwrap();
            assert_eq!(only.len(), 1);
            assert_eq!(only[0].name, *name);
        }
        // Named next to a default suite, it keeps the table order.
        let two = select(&parse(&["--only", &format!("{},board", opt_in[0])]).unwrap()).unwrap();
        assert_eq!(two.len(), 2);
        assert_eq!(two[0].name, "board");
    }

    #[test]
    fn only_keeps_the_table_order_and_names_unknown_suites() {
        let s = select(&parse(&["--only", "rail-drag,board"]).unwrap()).unwrap();
        let names: Vec<_> = s.iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["board", "rail-drag"]);
        let e = select(&parse(&["--only", "focus-typing-isolated-patched"]).unwrap()).unwrap_err();
        assert!(e.contains("need --live"), "{e}");
    }

    #[test]
    fn a_live_run_adds_its_suite_and_may_update_only_that_one() {
        let o = parse(&["--live", "isolated-patched"]).unwrap();
        let s = select(&o).unwrap();
        assert_eq!(s.last().unwrap().name, "focus-typing-isolated-patched");
        let both = parse(&["--live", "isolated-patched", "--update-baselines"]).unwrap();
        assert_eq!(
            select(&both).unwrap_err(),
            "--live with --update-baselines must name only live suites with --only"
        );
        let one = parse(&[
            "--live",
            "isolated-patched",
            "--update-baselines",
            "--only",
            "focus-typing-isolated-patched",
        ])
        .unwrap();
        assert_eq!(select(&one).unwrap().len(), 1);
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// Parse with no environment at all: `$KEITORA_SCALE_HOME_DIR` unset.
    fn parse_bare(a: &[&str]) -> Result<Options, CliError> {
        parse_args_with(&args(a), |_| None)
    }

    const HOME: &str = "D:/scratch/scale";

    fn scale(extra: &[&str]) -> Options {
        let mut a = vec!["--live", "scale-home", "--scale-home", HOME];
        a.extend_from_slice(extra);
        parse_bare(&a).unwrap()
    }

    fn names(s: &[Suite]) -> Vec<&'static str> {
        s.iter().map(|s| s.name).collect()
    }

    #[test]
    fn scale_home_selects_four_suites_and_resume_only_with_only() {
        let o = scale(&[]);
        assert_eq!(o.scale_home, Some(PathBuf::from(HOME)));
        let s = select(&o).unwrap();
        let live: Vec<&str> = s
            .iter()
            .filter(|s| s.source == Source::ScaleHome)
            .map(|s| s.name)
            .collect();
        assert_eq!(live, SCALE_HOME_SUITES);
        assert!(s.iter().all(|s| s.name != SCALE_HOME_RESUME));
        // The mock suites still run by default, before the live ones.
        assert_eq!(s.len(), mock_suites().len() + 4);
        assert_eq!(s.last().unwrap().name, "session-start-scale-home");
        let r = select(&scale(&["--only", SCALE_HOME_RESUME])).unwrap();
        assert_eq!(names(&r), vec![SCALE_HOME_RESUME]);
        assert!(r[0].prepare.is_some());
    }

    #[test]
    fn update_baselines_without_only_refused_with_scale_home() {
        let e = select(&scale(&["--update-baselines"])).unwrap_err();
        assert_eq!(
            e,
            "--live with --update-baselines must name only live suites with --only"
        );
        let mixed = scale(&[
            "--update-baselines",
            "--only",
            "board,startup-scale-home-rail",
        ]);
        assert!(select(&mixed).is_err());
        let resume = scale(&["--update-baselines", "--only", SCALE_HOME_RESUME]);
        assert_eq!(
            select(&resume).unwrap_err(),
            format!(
                "{SCALE_HOME_RESUME} is information only and has no baseline: with --update-baselines name only {}",
                SCALE_HOME_SUITES.join(", ")
            )
        );
    }

    #[test]
    fn update_baselines_accepts_the_four_names() {
        let only = SCALE_HOME_SUITES.join(",");
        let o = scale(&["--update-baselines", "--only", &only]);
        assert_eq!(names(&select(&o).unwrap()), SCALE_HOME_SUITES);
    }

    #[test]
    fn churn_with_update_baselines_refused() {
        let line = [
            "--live",
            "scale-home",
            "--scale-home",
            HOME,
            "--churn",
            "4",
            "--update-baselines",
        ];
        let Err(e) = parse_bare(&line) else {
            panic!("refused");
        };
        assert!(matches!(e, CliError::Invalid(_)));
        assert!(e.to_string().contains("--churn"), "{e}");
        assert_eq!(e.report(), 2);
        assert_eq!(scale(&["--churn", "4"]).churn, Some(4));
        let base = ["--live", "scale-home", "--scale-home", HOME, "--churn"];
        for bad in ["0", "51"] {
            let mut a = base.to_vec();
            a.push(bad);
            assert!(parse_bare(&a).is_err(), "{bad}");
        }
    }

    #[test]
    fn missing_scale_home_flag_is_exit_2() {
        let Err(e) = parse_bare(&["--live", "scale-home"]) else {
            panic!("no home is refused");
        };
        assert!(
            e.to_string()
                .contains("keitora-test-home create --world scale"),
            "{e}"
        );
        assert_eq!(e.report(), 2);
        // The environment's default fills it; an empty value does not.
        let o = parse_args_with(&args(&["--live", "scale-home"]), |k| {
            (k == "KEITORA_SCALE_HOME_DIR").then(|| HOME.into())
        })
        .unwrap();
        assert_eq!(o.scale_home, Some(PathBuf::from(HOME)));
        assert!(parse_args_with(&args(&["--live", "scale-home"]), |_| Some("".into())).is_err());
    }

    #[test]
    fn scale_home_flags_go_only_with_live_scale_home() {
        for a in [
            &["--scale-home", HOME][..],
            &["--churn", "4"],
            &["--allow-unguarded-live"],
            &["--live", "isolated-patched", "--scale-home", HOME],
            &["--live", "isolated-patched", "--allow-unguarded-live"],
        ] {
            let Err(CliError::Invalid(e)) = parse_bare(a) else {
                panic!("{a:?} is refused");
            };
            assert!(e.contains("--live scale-home"), "{e}");
        }
        assert!(scale(&["--allow-unguarded-live"]).allow_unguarded_live);
        // Without scale-home the environment's home is never read.
        let o = parse_args_with(&args(&[]), |_| Some(HOME.into())).unwrap();
        assert_eq!(o.scale_home, None);
    }

    #[test]
    fn one_live_value_per_run() {
        for a in [
            &["--live", "scale-home", "--live", "isolated-patched"][..],
            &["--live=scale-home", "--live", "scale-home"],
        ] {
            let Err(CliError::Invalid(e)) = parse_bare(a) else {
                panic!("{a:?} is refused");
            };
            assert!(e.contains("one --live"), "{e}");
        }
        assert!(parse_bare(&["--live=scale-home", "--scale-home", HOME]).is_ok());
    }

    const LOAD: [&str; 3] = ["--load", "cpu:2xcores", "--confirm-quiet"];

    fn loaded(extra: &[&str]) -> Result<Options, CliError> {
        let mut a = LOAD.to_vec();
        a.extend_from_slice(extra);
        parse_bare(&a)
    }

    #[test]
    fn load_with_update_baselines_refused() {
        let Err(CliError::Invalid(e)) = loaded(&["--update-baselines"]) else {
            panic!("refused");
        };
        assert!(e.contains("--load never updates baselines"), "{e}");
        let Err(e) = loaded(&["--update-baselines", "--only", "focus-typing-mock-loaded"]) else {
            panic!("refused with --only too");
        };
        assert_eq!(e.report(), 2);
    }

    #[test]
    fn load_without_confirm_quiet_refused() {
        let Err(CliError::Invalid(e)) = parse_bare(&["--load", "cpu:4"]) else {
            panic!("refused");
        };
        assert!(
            e.contains("--confirm-quiet") && e.contains("quiet-window rule"),
            "{e}"
        );
        // And the load's own flags go only with it.
        for a in [
            &["--confirm-quiet"][..],
            &["--loadgen", "D:/scratch/lg.exe"],
            &["--load-scratch", "D:/scratch/lg"],
        ] {
            let Err(CliError::Invalid(e)) = parse_bare(a) else {
                panic!("{a:?} is refused");
            };
            assert!(e.ends_with("goes with --load"), "{e}");
        }
        // Listing the loaded suites runs nothing: no statement needed.
        let list = parse_bare(&["--load", "cpu:4", "--list"]).unwrap();
        assert!(list.list && list.load.is_some());
        // The profile reaches the runner as given, `:` and all.
        let o = loaded(&["--loadgen", "D:/scratch/lg.exe"]).unwrap();
        assert_eq!(o.load.as_deref(), Some("cpu:2xcores"));
        assert_eq!(o.loadgen, Some(PathBuf::from("D:/scratch/lg.exe")));
    }

    #[test]
    fn load_with_timeout_900_refused() {
        let Err(CliError::Invalid(e)) = loaded(&["--timeout", "900"]) else {
            panic!("refused");
        };
        assert!(e.contains("at most 870"), "{e}");
        assert!(loaded(&["--timeout", "871"]).is_err());
        assert_eq!(loaded(&["--timeout", "870"]).unwrap().timeout_s, 870);
        // Without --load the timeout is the plain range.
        assert_eq!(parse_bare(&["--timeout", "900"]).unwrap().timeout_s, 900);
    }

    #[test]
    fn load_scratch_required_for_writing_profiles() {
        for p in ["io", "mixed"] {
            let Err(CliError::Invalid(e)) = parse_bare(&["--load", p, "--confirm-quiet"]) else {
                panic!("{p} needs a scratch folder");
            };
            assert!(e.contains("--load-scratch"), "{e}");
            let o = parse_bare(&[
                "--load",
                p,
                "--confirm-quiet",
                "--load-scratch",
                "D:/scratch/lg",
            ])
            .unwrap();
            assert_eq!(o.load_scratch, Some(PathBuf::from("D:/scratch/lg")));
        }
        let Err(CliError::Invalid(e)) = loaded(&["--live", "scale-home", "--scale-home", HOME])
        else {
            panic!("no load on the scale home");
        };
        assert!(e.contains("isolated-patched"), "{e}");
    }

    #[test]
    fn load_selects_only_loaded_suites_and_isolated_only_with_live() {
        let s = select(&loaded(&[]).unwrap()).unwrap();
        assert_eq!(
            names(&s),
            ["focus-typing-mock-loaded", "focus-typing-scale-loaded"]
        );
        assert!(s.iter().all(Suite::is_report_only));
        let live = select(&loaded(&["--live", "isolated-patched"]).unwrap()).unwrap();
        assert_eq!(names(&live), crate::suites::LOADED_SUITES);
        assert!(live
            .iter()
            .all(|s| s.name != "focus-typing-isolated-patched"));
        // --only narrows within them, and names nothing else.
        let one = select(&loaded(&["--only", "focus-typing-scale-loaded"]).unwrap()).unwrap();
        assert_eq!(names(&one), ["focus-typing-scale-loaded"]);
        let e = select(&loaded(&["--only", "board"]).unwrap()).unwrap_err();
        assert!(e.contains("no loaded suite \"board\""), "{e}");
        let e = select(&loaded(&["--only", "focus-typing-isolated-redraw-loaded"]).unwrap())
            .unwrap_err();
        assert!(e.contains("--live isolated-patched"), "{e}");
        // Without --load no loaded suite is ever selected.
        let all = select(&parse_bare(&["--only", "board"]).unwrap()).unwrap();
        assert!(all.iter().all(|s| !s.is_report_only()));
        assert!(select(&parse_bare(&["--only", "focus-typing-mock-loaded"]).unwrap()).is_err());
    }

    #[test]
    fn the_refresh_interval_is_found_in_each_report_shape() {
        assert_eq!(
            refresh_interval_ms(&json!({"refresh_interval_ms": 4.167})),
            Some(4.167)
        );
        assert_eq!(
            refresh_interval_ms(&json!({"tick_cost": {"refresh_interval_ms": 4.1}})),
            Some(4.1)
        );
        assert_eq!(
            refresh_interval_ms(&json!({"drag": {"refresh_interval_ms": 6.9}})),
            Some(6.9)
        );
        assert_eq!(refresh_interval_ms(&json!({"startup": {}})), None);
    }

    #[test]
    fn an_estimated_refresh_interval_is_skipped() {
        let guessed = json!({"refresh_interval_ms": 16.667, "refresh_interval_estimated": true});
        assert_eq!(refresh_interval_ms(&guessed), None);
        let known = json!({"refresh_interval_ms": 4.167, "refresh_interval_estimated": false});
        assert_eq!(refresh_interval_ms(&known), Some(4.167));
        // A guess in one place doesn't hide a real value in another.
        let mixed = json!({
            "tick_cost": {"refresh_interval_ms": 16.667, "refresh_interval_estimated": true},
            "drag": {"refresh_interval_ms": 4.167}
        });
        assert_eq!(refresh_interval_ms(&mixed), Some(4.167));
    }

    #[test]
    fn the_out_dir_is_made_absolute_so_the_scrubber_never_matches_a_fragment() {
        let a = absolute_out(Path::new("x")).unwrap();
        assert!(a.is_absolute(), "{}", a.display());
        assert!(a.ends_with("x"));
        assert_eq!(a, std::env::current_dir().unwrap().join("x"));
        let abs = std::env::current_dir().unwrap().join("results");
        assert_eq!(absolute_out(&abs).unwrap(), abs);
    }
}
