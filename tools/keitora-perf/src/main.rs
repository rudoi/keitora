//! `keitora-perf`: run the app's perf suites, take medians, compare them with
//! `tools/keitora-perf/baselines.json`, and exit non-zero on a regression.
//!
//! The app is spawned once per run with `--perf-out`; its window is shown (frames
//! need one) and closes itself. Only the mock runs by default; `--live isolated-patched`
//! adds one typing suite on a private keitora-herdr server, through the app's own guards;
//! `--live scale-home` adds the scale Test home's suites, each run in a cleared environment
//! on the home's own server (see `keitora_perf::scale_home`). `--load <profile>
//! --confirm-quiet` runs the report-only loaded suites instead, with the load generator
//! started before and stopped after every run (see `keitora_perf::load`).
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use keitora_perf::baselines::{check_machine, machine_for_update, Baselines, BASELINES_PATH};
use keitora_perf::cli::{absolute_out, parse_args, refresh_interval_ms, select, Options};
use keitora_perf::load::{self, LoadRun, ProcessLoad};
use keitora_perf::report::{failed, judge_metric, make_info_lines, memory_source, render, Row};
use keitora_perf::scale_home::{self, ScaleHome};
use keitora_perf::suites::{
    self, check_run, is_memory_path, mock_suites, run_steps, Source, Step, Suite,
};
use keitora_probe::scrub::Scrubber;
use serde_json::{json, Value};

/// Marks a folder as this harness's, so `--out` never clears anyone else's.
const MARKER: &str = "keitora-perf.marker";

/// Why the harness stopped without a verdict (exit 2).
struct Broken(String);

impl From<String> for Broken {
    fn from(s: String) -> Self {
        Broken(s)
    }
}

/// Each suite's reports, kept in run order.
type Reports = BTreeMap<&'static str, Vec<Value>>;

/// What every app run is started with: the harness, the results folder, and for a
/// scale-home run the opened home and the churn's program and rate.
struct Runs<'a> {
    app: &'a Path,
    out: &'a Path,
    scale: Option<&'a ScaleHome>,
    churn: Option<(PathBuf, u32)>,
    /// `--load`: the load generator kept beside every run.
    load: Option<LoadSpec>,
    /// Each loaded run's load, in run order.
    loads: std::cell::RefCell<Vec<LoadRun>>,
}

/// The load generator and how it is started.
struct LoadSpec {
    program: PathBuf,
    profile: String,
    scratch: Option<PathBuf>,
}

/// One run of `suite`: plain, or with `--load` beside the load generator (started before,
/// its ready line read, the app run labelled with its canonical profile, then stopped on
/// every path).
fn run_one(runs: &Runs<'_>, suite: &Suite, tag: &str, timeout_s: u64) -> Result<Value, Broken> {
    let Some(spec) = &runs.load else {
        return run_once(runs, suite, tag, timeout_s);
    };
    let dir = runs.out.join(suite.name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let log = dir.join(format!("{tag}.loadgen.log"));
    let args = load::loadgen_args(&spec.profile, timeout_s, spec.scratch.as_deref());
    let (report, run) = load::loaded_run(
        || ProcessLoad::start(&spec.program, &args, &log),
        load::READY_TIMEOUT,
        load::STOP_GRACE,
        |profile| {
            run_once(
                runs,
                &suites::with_load_label(suite, profile),
                tag,
                timeout_s,
            )
            .map_err(|Broken(why)| why)
        },
    )
    .map_err(|why| format!("{} {tag}: {why} (load log: {})", suite.name, log.display()))?;
    runs.loads.borrow_mut().push(run);
    Ok(report)
}

/// The refusals in front of a scale-home run, in order: the bracket (or the unguarded
/// flag), the fork binary, the Test home's rails and registry, and the churn's program.
fn open_scale_home(opts: &Options) -> Result<(ScaleHome, Option<(PathBuf, u32)>), Broken> {
    let bracketed =
        scale_home::is_bracketed(std::env::var_os(scale_home::BRACKETED_ENV).as_deref());
    scale_home::live_guard(std::env::consts::OS, bracketed, opts.allow_unguarded_live)?;
    let bin = scale_home::resolve_fork_bin(opts.patched_bin.as_deref(), Path::is_file)?;
    let dir = opts
        .scale_home
        .as_deref()
        .ok_or_else(|| "--live scale-home needs --scale-home".to_string())?;
    let home = ScaleHome::open(dir, bin)?;
    let churn = match opts.churn {
        Some(n) => {
            let exe = std::env::current_exe()
                .map_err(|e| format!("--churn: can't find this runner's own path: {e}"))?;
            Some((scale_home::churn_program(&exe, Path::is_file)?, n))
        }
        None => None,
    };
    Ok((home, churn))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Help prints and exits 0; bad usage exits 2.
    let opts = match parse_args(&args) {
        Ok(o) => o,
        Err(e) => return ExitCode::from(e.report()),
    };
    let opts = match absolute_out(&opts.out) {
        Ok(out) => Options { out, ..opts },
        Err(e) => {
            eprintln!("keitora-perf: {e}");
            return ExitCode::from(2);
        }
    };
    match run(&opts) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(Broken(why)) => {
            eprintln!("keitora-perf: {why}");
            ExitCode::from(2)
        }
    }
}

/// `Ok(passed)`, or why there is no verdict.
fn run(opts: &Options) -> Result<bool, Broken> {
    let suites = select(opts)?;
    if opts.list {
        for line in load::list_lines(&suites) {
            println!("{line}");
        }
        return Ok(true);
    }
    if !Path::new("tools/keitora-perf/Cargo.toml").is_file() {
        return Err("run from the repo root".to_string().into());
    }
    let app = opts.app.clone().unwrap_or_else(|| {
        PathBuf::from(format!(
            "target/release/keitora-harness{}",
            std::env::consts::EXE_SUFFIX
        ))
    });
    if !app.is_file() {
        return Err(format!(
            "no harness at {}: build it first (scripts/perf.ps1 builds and runs)",
            app.display()
        )
        .into());
    }
    let baselines_path = opts
        .baselines
        .clone()
        .unwrap_or_else(|| PathBuf::from(BASELINES_PATH));
    let baselines = match std::fs::read_to_string(&baselines_path) {
        Ok(text) => Baselines::parse(&text)?,
        // Only a file that isn't there yet starts empty: any other read error
        // would have an update overwrite the real file with this run's values.
        Err(e) if opts.update && e.kind() == std::io::ErrorKind::NotFound => Baselines::empty(),
        Err(e) => {
            return Err(format!(
                "can't read {}: {e} (pass --update-baselines to create it)",
                baselines_path.display()
            )
            .into())
        }
    };
    let scale = if opts.live == Source::ScaleHome {
        Some(open_scale_home(opts)?)
    } else {
        None
    };
    let loadgen = match &opts.load {
        Some(_) => {
            let lg = opts.loadgen.clone().unwrap_or_else(load::default_loadgen);
            if !lg.is_file() {
                return Err(format!(
                    "no load generator at {}: build it first (scripts/perf.ps1 builds and runs)",
                    lg.display()
                )
                .into());
            }
            Some(lg)
        }
        None => None,
    };
    prepare_out(&opts.out)?;
    let scale_root = scale.as_ref().map(|(h, _)| h.root());
    let scrubbers = scrubbers(&opts.out, scale_root);
    let runs = Runs {
        app: &app,
        out: &opts.out,
        scale: scale.as_ref().map(|(h, _)| h),
        churn: scale.as_ref().and_then(|(_, c)| c.clone()),
        load: match (&opts.load, loadgen) {
            (Some(profile), Some(program)) => Some(LoadSpec {
                program,
                profile: profile.clone(),
                scratch: opts.load_scratch.clone(),
            }),
            _ => None,
        },
        loads: std::cell::RefCell::new(Vec::new()),
    };
    let result = measure(opts, &runs, &suites, baselines, &baselines_path, &scrubbers);
    // The run logs hold the app's raw stdout: scrub them however the run ended.
    scrub_logs(&opts.out, &suites, &scrubbers);
    result
}

/// Every suite's runs, the verdicts, the summary and (with `--update-baselines`)
/// the new baselines.
fn measure(
    opts: &Options,
    runs: &Runs<'_>,
    suites: &[Suite],
    mut baselines: Baselines,
    baselines_path: &Path,
    scrubbers: &[Scrubber],
) -> Result<bool, Broken> {
    if let Some(profile) = &opts.load {
        println!(
            "keitora-perf: --load {profile}: report-only loaded suites, the load generator \
             started before and stopped after every run."
        );
    }
    match opts.live {
        Source::Mock => {}
        Source::IsolatedPatched => println!(
            "keitora-perf: --live runs real panes on a private keitora-herdr server, \
             through the app's guards and teardown checks."
        ),
        Source::ScaleHome => println!(
            "keitora-perf: --live scale-home runs the scale Test home on its own keitora-herdr \
             server, in a cleared environment (no HERDR_* or XDG_*), with the server killed when \
             each run closes.{}",
            match &runs.churn {
                Some((_, n)) => format!(" Churn: {n} changes a second."),
                None => String::new(),
            }
        ),
    }

    let rounds = opts.warmup + opts.runs;
    println!(
        "keitora-perf: {} suites x ({} warm-up + {} runs), round-robin",
        suites.len(),
        opts.warmup,
        opts.runs
    );
    let mut reports = Reports::new();
    for round in 0..rounds {
        for s in suites {
            let tag = if round < opts.warmup {
                format!("warmup-{}", round + 1)
            } else {
                format!("run-{}", round + 1 - opts.warmup)
            };
            let report = run_one(runs, s, &tag, s.timeout_or(opts.timeout_s))?;
            if round >= opts.warmup {
                reports.entry(s.name).or_default().push(report);
            }
        }
    }

    let cpus = logical_cpus();
    let refresh = reports.values().flatten().find_map(refresh_interval_ms);
    let fingerprint = if opts.update {
        let every_suite = mock_suites()
            .iter()
            .all(|m| suites.iter().any(|s| s.name == m.name));
        Some(machine_for_update(
            baselines.machine(),
            cpus,
            refresh,
            every_suite,
        )?)
    } else {
        // Report-only suites compare no baseline: another machine is no reason to refuse.
        if load::needs_machine_check(suites) {
            if let Some(warning) = check_machine(baselines.machine(), cpus, refresh)? {
                println!("keitora-perf: {warning}");
            }
        }
        None
    };

    let mut rows = judge_all(suites, &reports, &baselines, opts.threshold_pct);
    if failed(&rows) && opts.confirm && !opts.update {
        let again: Vec<&Suite> = suites
            .iter()
            .filter(|s| rows.iter().any(|r| r.suite == s.name && r.fails()))
            .collect();
        let names: Vec<&str> = again.iter().map(|s| s.name).collect();
        println!(
            "keitora-perf: confirming {} with {} more runs each",
            names.join(", "),
            opts.runs
        );
        for round in 0..opts.runs {
            for s in &again {
                let tag = format!("confirm-{}", round + 1);
                let report = run_one(runs, s, &tag, s.timeout_or(opts.timeout_s))?;
                reports.entry(s.name).or_default().push(report);
            }
        }
        rows = judge_all(suites, &reports, &baselines, opts.threshold_pct);
    }

    println!();
    print!("{}", render(&rows, opts.threshold_pct));
    let all_reports: Vec<Value> = reports.values().flatten().cloned().collect();
    if let Some(source) = memory_source(&all_reports) {
        println!("keitora-perf: memory source: {source}");
    }
    let sha = git_sha();
    let load = load::summarize(&runs.loads.borrow());
    write_summary(
        opts,
        suites,
        &reports,
        &rows,
        RunFacts {
            cpus,
            refresh,
            sha: &sha,
            load: load.as_ref(),
        },
        scrubbers,
    )?;
    println!("keitora-perf: results in {}", opts.out.display());

    if opts.update {
        for line in make_info_lines(&rows) {
            println!("keitora-perf: {line}");
        }
        let n = opts.runs;
        // Never a report-only suite's row (a second guard: --load refuses an update).
        for r in load::baselined(&rows) {
            if let Some(median) = r.median {
                let source = format!("keitora-perf {sha}, median of {n} runs");
                baselines.set(&r.suite, &r.metric, median, &source);
                // A memory baseline records which definition it was measured with.
                let suite_reports = reports.get(r.suite.as_str()).map_or(&[][..], Vec::as_slice);
                if let (true, Some(mem)) = (is_memory_path(&r.metric), memory_source(suite_reports))
                {
                    baselines.set_memory_source(&r.suite, &r.metric, mem);
                }
            }
        }
        if let Some(m) = fingerprint.flatten() {
            baselines.set_machine(m);
        }
        std::fs::write(baselines_path, baselines.to_pretty())
            .map_err(|e| format!("can't write {}: {e}", baselines_path.display()))?;
        println!(
            "keitora-perf: baselines written to {}",
            baselines_path.display()
        );
        return Ok(true);
    }
    Ok(!failed(&rows))
}

/// Make `out` an empty folder of ours: an existing folder is cleared only when it
/// has the marker (or is empty).
fn prepare_out(out: &Path) -> Result<(), Broken> {
    if out.exists() {
        let ours = out.join(MARKER).is_file();
        let empty = std::fs::read_dir(out)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !ours && !empty {
            return Err(format!(
                "{} has files the harness didn't write; pick another --out",
                out.display()
            )
            .into());
        }
        std::fs::remove_dir_all(out).map_err(|e| format!("can't clear {}: {e}", out.display()))?;
    }
    std::fs::create_dir_all(out).map_err(|e| format!("can't create {}: {e}", out.display()))?;
    std::fs::write(out.join(MARKER), "keitora-perf results\n")
        .map_err(|e| format!("can't write to {}: {e}", out.display()))?;
    Ok(())
}

/// One run of `suite`: its report, checked. A non-zero exit, a timeout, no report
/// or a failed check is a broken run, never a slow one. A scale-home suite's run is
/// started in the home's cleared environment, after its prepare run, beside the churn.
fn run_once(runs: &Runs<'_>, suite: &Suite, tag: &str, timeout_s: u64) -> Result<Value, Broken> {
    let dir = runs.out.join(suite.name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let report_path = dir.join(format!("{tag}.json"));
    let log_path = dir.join(format!("{tag}.log"));
    let started = Instant::now();
    let code = if suite.source == Source::ScaleHome {
        let home = runs
            .scale
            .ok_or_else(|| format!("{}: a scale-home suite with no scale home open", suite.name))?;
        let env = home.env()?;
        let churn_log = dir.join(format!("{tag}-churn.log"));
        let mut churn = match &runs.churn {
            Some((program, n)) => {
                let args = scale_home::churn_args(*n, timeout_s, home.root());
                Some(spawn_logged(
                    scale_home::command(program, &args, &env),
                    &churn_log,
                )?)
            }
            None => None,
        };
        let result = run_steps(suite, |step| {
            let (args, log, what) = match step {
                Step::Prepare(a) => (
                    scale_home::harness_args(a, home.root(), home.bin(), None),
                    dir.join(format!("{tag}-prepare.log")),
                    format!("{tag} prepare"),
                ),
                Step::Measured => (
                    scale_home::harness_args(
                        &suite.args,
                        home.root(),
                        home.bin(),
                        Some(&report_path),
                    ),
                    log_path.clone(),
                    tag.to_string(),
                ),
            };
            let cmd = scale_home::command(runs.app, &args, &env);
            wait_run(cmd, suite.name, &what, &log, timeout_s)
        });
        // The churn child only, by its own handle, however the run ended.
        let mut churn_gone = None;
        if let Some(c) = churn.as_mut() {
            churn_gone = c.try_wait().ok().flatten();
            let _ = c.kill();
            let _ = c.wait();
        }
        let code = result?;
        if let Some(status) = churn_gone {
            return Err(Broken(format!(
                "{} {tag}: the churn child exited early ({status}); a run beside no churn is not a run (log: {})",
                suite.name,
                churn_log.display()
            )));
        }
        code
    } else {
        let mut cmd = Command::new(runs.app);
        cmd.args(&suite.args)
            .arg("--perf-out")
            .arg(&report_path)
            // The run's own flags decide motion; a stray env var must not.
            .env_remove("KEITORA_REDUCED_MOTION");
        wait_run(cmd, suite.name, tag, &log_path, timeout_s)?
    };
    let took = started.elapsed().as_secs_f64();
    let text = std::fs::read_to_string(&report_path).ok();
    let report = check_run(suite, code, text.as_deref()).map_err(|why| {
        format!(
            "{} {tag}: {why} (log: {}, report: {})",
            suite.name,
            log_path.display(),
            report_path.display()
        )
    })?;
    println!("  {:<24} {tag:<10} ok ({took:.1} s)", suite.name);
    Ok(report)
}

/// Start `cmd` with its output in `log_path` and no input.
fn spawn_logged(mut cmd: Command, log_path: &Path) -> Result<std::process::Child, String> {
    let log = File::create(log_path).map_err(|e| format!("can't create the run log: {e}"))?;
    let err_log = log
        .try_clone()
        .map_err(|e| format!("can't share the run log: {e}"))?;
    let program = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err_log))
        .spawn()
        .map_err(|e| format!("can't start {program}: {e}"))
}

/// Run `cmd` to its end within `timeout_s`: its exit code (`None` when a signal ended it).
/// A timeout kills this child only, by its own handle, and is a broken run.
fn wait_run(
    cmd: Command,
    suite: &str,
    tag: &str,
    log_path: &Path,
    timeout_s: u64,
) -> Result<Option<i32>, String> {
    let started = Instant::now();
    let mut child = spawn_logged(cmd, log_path)?;
    let timeout = Duration::from_secs(timeout_s);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code()),
            Ok(None) if started.elapsed() > timeout => {
                // This child only, by its own handle.
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{suite} {tag}: timed out after {timeout_s} s (log: {})",
                    log_path.display()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("{suite} {tag}: can't wait on the app: {e}")),
        }
    }
}

fn judge_all(
    suites: &[Suite],
    reports: &Reports,
    baselines: &Baselines,
    threshold_pct: f64,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for s in suites {
        let runs = reports.get(s.name).map(Vec::as_slice).unwrap_or(&[]);
        for m in &s.metrics {
            let row = judge_metric(s.name, m, runs, baselines, threshold_pct);
            rows.push(if s.is_report_only() {
                row.report_only()
            } else {
                row
            });
        }
    }
    rows
}

/// This machine's logical CPUs (0 if the OS won't say, which matches no baseline).
fn logical_cpus() -> u64 {
    std::thread::available_parallelism().map_or(0, |n| n.get() as u64)
}

/// The scrubbers for everything the harness writes: the username, the machine name,
/// the (absolute) out dir, the repo root, the isolated servers' root (the app's
/// stdout names their homes) and a scale-home run's Test home.
fn scrubbers(out: &Path, scale_root: Option<&Path>) -> Vec<Scrubber> {
    let repo = std::env::current_dir().unwrap_or_default();
    let isolated = std::env::temp_dir().join(keitora_probe::PERF_DIR);
    // Each scrubber also replaces the username, so the roots no other root lies under go
    // first, before a username inside them is rewritten.
    let mut s: Vec<Scrubber> = scale_root.map(Scrubber::for_process).into_iter().collect();
    s.extend([
        Scrubber::for_process(&isolated),
        Scrubber::for_process(out),
        Scrubber::for_process(&repo),
    ]);
    s
}

/// Whether `path` is a file the runner scrubs in place after the runs: a run log, or a run's
/// copy of the private server's trace. The trace's lines are event names, counter ticks and
/// numeric ids, but they are the fork's text, not the app's, so they get the same pass.
fn scrubbed_in_place(path: &Path) -> bool {
    path.extension().is_some_and(|x| x == "log") || keitora_probe::is_fork_trace(path)
}

/// Scrub every run log (and fork trace copy) in place. The per-run reports are already
/// scrubbed: the app writes them through the same boundary.
fn scrub_logs(out: &Path, suites: &[Suite], scrubbers: &[Scrubber]) {
    for s in suites {
        let Ok(entries) = std::fs::read_dir(out.join(s.name)) else {
            continue;
        };
        for p in entries.flatten().map(|e| e.path()) {
            if scrubbed_in_place(&p) {
                // Read as bytes: a log with a stray non-UTF-8 byte (a child's codepage
                // output) is still scrubbed, its bad bytes replaced, never skipped whole.
                if let Ok(bytes) = std::fs::read(&p) {
                    let t = String::from_utf8_lossy(&bytes);
                    let clean = scrubbers.iter().fold(t.to_string(), |t, s| s.scrub_str(&t));
                    if clean != t {
                        let _ = std::fs::write(&p, clean);
                    }
                }
            }
        }
    }
}

/// The short commit, with `-dirty` when the tree has changes.
fn git_sha() -> String {
    let git = |a: &[&str]| {
        Command::new("git")
            .args(a)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let sha = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into());
    match git(&["status", "--porcelain", "--untracked-files=no"]) {
        Some(s) if !s.is_empty() => format!("{sha}-dirty"),
        _ => sha,
    }
}

/// What the summary records about the invocation itself.
struct RunFacts<'a> {
    cpus: u64,
    refresh: Option<f64>,
    sha: &'a str,
    /// `--load`'s load, absent without it.
    load: Option<&'a LoadRun>,
}

/// `summary.json`: the facts, every run's values and the verdicts. Free text (the
/// app's args, which can carry a path) is scrubbed of the username, the machine
/// name, the out dir and the repo root; names from the suite table are not.
fn write_summary(
    opts: &Options,
    suites: &[Suite],
    reports: &Reports,
    rows: &[Row],
    facts: RunFacts<'_>,
    scrubbers: &[Scrubber],
) -> Result<(), Broken> {
    let RunFacts {
        cpus,
        refresh,
        sha,
        load,
    } = facts;
    let scrub = |mut v: Value| {
        for s in scrubbers {
            s.scrub_value(&mut v);
        }
        v
    };
    let suites_json: Vec<Value> = suites
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "report_only": s.is_report_only(),
                "args": scrub(json!(s.args)),
                "runs": reports.get(s.name).map_or(0, Vec::len),
            })
        })
        .collect();
    let rows_json: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "suite": r.suite,
                "metric": r.metric,
                "unit": r.unit,
                "gated": r.gated,
                "budget": r.budget,
                "budget_met": r.budget_met,
                "baseline": r.baseline,
                "median": r.median,
                "runs": r.runs,
                "spread_pct": r.spread_pct,
                "verdict": r.verdict_text(),
            })
        })
        .collect();
    let mut summary = json!({
        "app": "keitora-harness",
        "commit": sha,
        "os": std::env::consts::OS,
        "machine": {
            "logical_cpus": cpus,
            "refresh_interval_ms": refresh,
        },
        "runs_per_suite": opts.runs,
        "warmup_runs": opts.warmup,
        "threshold_pct": opts.threshold_pct,
        "updated_baselines": opts.update,
        "suites": suites_json,
        "metrics": rows_json,
        "failed": failed(rows),
    });
    load::add_load(&mut summary, load);
    let text = serde_json::to_string_pretty(&summary).unwrap_or_default() + "\n";
    std::fs::write(opts.out.join("summary.json"), text)
        .map_err(|e| format!("can't write the summary: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The run logs carry the app's raw stdout, which names the isolated servers' homes:
    /// the harness scrubs that root too.
    #[test]
    fn the_scrubbers_cover_the_isolated_server_root() {
        let out = std::env::temp_dir().join("keitora-perf-out");
        let home = std::env::temp_dir()
            .join(keitora_probe::PERF_DIR)
            .join("1700000000-42")
            .join("scratch");
        let line = format!("pane cwd {}", home.display());
        let clean = scrubbers(&out, None)
            .iter()
            .fold(line, |t, s| s.scrub_str(&t));
        assert!(clean.starts_with("pane cwd <run-root>"), "{clean}");
    }

    /// The fork trace a patched run copies beside its report is scrubbed with the logs;
    /// the reports themselves are left alone (the app already scrubbed them).
    #[test]
    fn scrub_logs_covers_the_fork_trace_copies() {
        assert!(scrubbed_in_place(Path::new("r0.log")));
        assert!(scrubbed_in_place(Path::new("r0.fork-trace.txt")));
        assert!(!scrubbed_in_place(Path::new("r0.json")));
        assert!(!scrubbed_in_place(Path::new("notes.txt")));

        let dir = tempfile::tempdir().unwrap();
        let suite = suites::loaded_suites(Source::IsolatedPatched, None)
            .into_iter()
            .last()
            .unwrap();
        let runs = dir.path().join(suite.name);
        std::fs::create_dir_all(&runs).unwrap();
        let secret = "D:/scratch/proj";
        let line = format!(
            "open {secret}/pane
"
        );
        for f in ["r0.log", "r0.fork-trace.txt", "r0.json"] {
            std::fs::write(runs.join(f), &line).unwrap();
        }
        let scrubber = Scrubber::none().with(secret, "<run-root>");
        scrub_logs(dir.path(), &[suite], &[scrubber]);
        let read = |f: &str| std::fs::read_to_string(runs.join(f)).unwrap();
        assert_eq!(
            read("r0.log"),
            "open <run-root>/pane
"
        );
        assert_eq!(
            read("r0.fork-trace.txt"),
            "open <run-root>/pane
"
        );
        assert_eq!(read("r0.json"), line, "reports are not rewritten");
    }

    /// A log with bytes that aren't UTF-8 is still scrubbed (the bad bytes replaced), and a
    /// file the scrubbers leave alone is never rewritten, bad bytes and all.
    #[test]
    fn scrub_logs_scrubs_a_log_that_is_not_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let suite = suites::loaded_suites(Source::IsolatedPatched, None)
            .into_iter()
            .last()
            .unwrap();
        let runs = dir.path().join(suite.name);
        std::fs::create_dir_all(&runs).unwrap();
        let secret = "D:/scratch/proj";
        let mut dirty = b"cp850 \x82t\xe9 ".to_vec();
        dirty.extend_from_slice(format!("open {secret}/pane").as_bytes());
        assert!(std::str::from_utf8(&dirty).is_err());
        std::fs::write(runs.join("r0.log"), &dirty).unwrap();
        let untouched = b"cp850 \x82t\xe9 nothing to scrub".to_vec();
        std::fs::write(runs.join("r1.log"), &untouched).unwrap();
        let scrubber = Scrubber::none().with(secret, "<run-root>");
        scrub_logs(dir.path(), &[suite], &[scrubber]);
        let clean = std::fs::read_to_string(runs.join("r0.log")).unwrap();
        assert!(!clean.contains(secret), "{clean}");
        assert!(clean.ends_with("open <run-root>/pane"), "{clean}");
        assert!(clean.contains('\u{fffd}'), "{clean}");
        assert_eq!(std::fs::read(runs.join("r1.log")).unwrap(), untouched);
    }

    /// A scale-home run's logs name the Test home: its root is scrubbed too.
    #[test]
    fn the_scrubbers_cover_the_scale_home_root() {
        let out = std::env::temp_dir().join("keitora-perf-out");
        let root = std::env::temp_dir().join("scale-home-root");
        let line = format!("registry {}", root.join("config").display());
        let all = scrubbers(&out, Some(&root));
        assert_eq!(all.len(), 4);
        let clean = all.iter().fold(line.clone(), |t, s| s.scrub_str(&t));
        assert!(!clean.contains("scale-home-root"), "{clean}");
        let without = scrubbers(&out, None)
            .iter()
            .fold(line, |t, s| s.scrub_str(&t));
        assert!(without.contains("scale-home-root"), "{without}");
    }
}
