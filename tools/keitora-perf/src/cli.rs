//! `keitora-perf`'s arguments, and which suites they select.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::gate::REGRESSION_PCT;
use crate::path::lookup;
use crate::suites::{live_suite, mock_suites, Source, Suite};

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
    /// The keitora-herdr for --live isolated-patched.
    #[arg(long, value_name = "PATH", requires = "live")]
    herdr_patched_bin: Option<String>,
}

/// `--live`'s servers.
#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum Live {
    /// A private keitora-herdr server.
    IsolatedPatched,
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

/// The options `args` (the command line without the program name) make.
pub fn parse_args(args: &[String]) -> Result<Options, CliError> {
    use clap::Parser as _;
    let argv = std::iter::once("keitora-perf".to_string()).chain(args.iter().cloned());
    let c = Cli::try_parse_from(argv).map_err(CliError::Clap)?;
    let live = match c.live {
        None => Source::Mock,
        Some(Live::IsolatedPatched) => Source::IsolatedPatched,
        Some(Live::Scratch) => return Err(CliError::Invalid(LIVE_SCRATCH_REMOVED.into())),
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
    })
}

/// The suites `o` selects, in run order. A live run that updates baselines must
/// name only live suites with `--only`, so it can never rewrite the mock's values
/// from a run on a busier machine state.
pub fn select(o: &Options) -> Result<Vec<Suite>, String> {
    let mut all = mock_suites();
    let live = live_suite(o.live, o.patched_bin.as_deref());
    if let Some(l) = &live {
        all.push(l.clone());
    }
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
                            " (the live typing suites need --live)"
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
    if o.update && live.is_some() && chosen.iter().any(|s| s.source == Source::Mock) {
        return Err(
            "--live with --update-baselines must name only the live suite with --only".into(),
        );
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
        assert!(select(&both).is_err());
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
