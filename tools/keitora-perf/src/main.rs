//! `keitora-perf`: run the app's perf suites, take medians, compare them with
//! `tools/keitora-perf/baselines.json`, and exit non-zero on a regression.
//!
//! The app is spawned once per run with `--perf-out`; its window is shown (frames
//! need one) and closes itself. Only the mock runs by default; `--live` adds one
//! typing suite on a private keitora-herdr server, through the app's own guards.
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use keitora_perf::baselines::{check_machine, machine_for_update, Baselines, BASELINES_PATH};
use keitora_perf::cli::{absolute_out, parse_args, refresh_interval_ms, select, Options};
use keitora_perf::path::lookup;
use keitora_perf::report::{failed, render, Row};
use keitora_perf::suites::{check_run, mock_suites, Source, Suite};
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
        for s in &suites {
            println!("{}  [{}]", s.name, s.args.join(" "));
            for m in &s.metrics {
                let gated = if m.gated { "gated" } else { "info" };
                println!("    {} ({}, {gated})", m.path, m.unit.label());
            }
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
    prepare_out(&opts.out)?;
    let scrubbers = scrubbers(&opts.out);
    let result = measure(opts, &app, &suites, baselines, &baselines_path, &scrubbers);
    // The run logs hold the app's raw stdout: scrub them however the run ended.
    scrub_logs(&opts.out, &suites, &scrubbers);
    result
}

/// Every suite's runs, the verdicts, the summary and (with `--update-baselines`)
/// the new baselines.
fn measure(
    opts: &Options,
    app: &Path,
    suites: &[Suite],
    mut baselines: Baselines,
    baselines_path: &Path,
    scrubbers: &[Scrubber],
) -> Result<bool, Broken> {
    if opts.live != Source::Mock {
        println!(
            "keitora-perf: --live runs real panes on a private keitora-herdr server, \
             through the app's guards and teardown checks."
        );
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
            let report = run_once(app, s, &opts.out, &tag, opts.timeout_s)?;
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
        if let Some(warning) = check_machine(baselines.machine(), cpus, refresh)? {
            println!("keitora-perf: {warning}");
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
                let report = run_once(app, s, &opts.out, &tag, opts.timeout_s)?;
                reports.entry(s.name).or_default().push(report);
            }
        }
        rows = judge_all(suites, &reports, &baselines, opts.threshold_pct);
    }

    println!();
    print!("{}", render(&rows, opts.threshold_pct));
    let sha = git_sha();
    write_summary(
        opts,
        suites,
        &reports,
        &rows,
        (cpus, refresh),
        &sha,
        scrubbers,
    )?;
    println!("keitora-perf: results in {}", opts.out.display());

    if opts.update {
        let n = opts.runs;
        for r in &rows {
            if let Some(median) = r.median {
                let source = format!("keitora-perf {sha}, median of {n} runs");
                baselines.set(&r.suite, &r.metric, median, &source);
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
/// or a failed check is a broken run, never a slow one.
fn run_once(
    app: &Path,
    suite: &Suite,
    out: &Path,
    tag: &str,
    timeout_s: u64,
) -> Result<Value, Broken> {
    let dir = out.join(suite.name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let report_path = dir.join(format!("{tag}.json"));
    let log_path = dir.join(format!("{tag}.log"));
    let log = File::create(&log_path).map_err(|e| format!("can't create the run log: {e}"))?;
    let err_log = log
        .try_clone()
        .map_err(|e| format!("can't share the run log: {e}"))?;
    let started = Instant::now();
    let mut child = Command::new(app)
        .args(&suite.args)
        .arg("--perf-out")
        .arg(&report_path)
        // The run's own flags decide motion; a stray env var must not.
        .env_remove("KEITORA_REDUCED_MOTION")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err_log))
        .spawn()
        .map_err(|e| format!("can't start {}: {e}", app.display()))?;
    let timeout = Duration::from_secs(timeout_s);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                // This child only, by its own handle.
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} {tag}: timed out after {timeout_s} s (log: {})",
                    suite.name,
                    log_path.display()
                )
                .into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                return Err(format!("{} {tag}: can't wait on the app: {e}", suite.name).into())
            }
        }
    };
    let took = started.elapsed().as_secs_f64();
    let text = std::fs::read_to_string(&report_path).ok();
    let report = check_run(suite, status.code(), text.as_deref()).map_err(|why| {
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
            let values: Vec<f64> = runs.iter().filter_map(|r| lookup(r, &m.path)).collect();
            rows.push(Row::judge(
                s.name,
                m,
                baselines.value(s.name, &m.path),
                values,
                threshold_pct,
            ));
        }
    }
    rows
}

/// This machine's logical CPUs (0 if the OS won't say, which matches no baseline).
fn logical_cpus() -> u64 {
    std::thread::available_parallelism().map_or(0, |n| n.get() as u64)
}

/// The scrubbers for everything the harness writes: the username, the machine name,
/// the (absolute) out dir, the repo root and the isolated servers' root (the app's
/// stdout names their homes).
fn scrubbers(out: &Path) -> [Scrubber; 3] {
    let repo = std::env::current_dir().unwrap_or_default();
    let isolated = std::env::temp_dir().join(keitora_probe::PERF_DIR);
    // Each scrubber also replaces the username, so the isolated root (no other root lies
    // under it) goes first, before a username inside it is rewritten.
    [
        Scrubber::for_process(&isolated),
        Scrubber::for_process(out),
        Scrubber::for_process(&repo),
    ]
}

/// Scrub every run log in place. The per-run reports are already scrubbed: the app
/// writes them through the same boundary.
fn scrub_logs(out: &Path, suites: &[Suite], scrubbers: &[Scrubber]) {
    for s in suites {
        let Ok(entries) = std::fs::read_dir(out.join(s.name)) else {
            continue;
        };
        for p in entries.flatten().map(|e| e.path()) {
            if p.extension().is_some_and(|x| x == "log") {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    let clean = scrubbers.iter().fold(t, |t, s| s.scrub_str(&t));
                    let _ = std::fs::write(&p, clean);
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

/// `summary.json`: the facts, every run's values and the verdicts. Free text (the
/// app's args, which can carry a path) is scrubbed of the username, the machine
/// name, the out dir and the repo root; names from the suite table are not.
fn write_summary(
    opts: &Options,
    suites: &[Suite],
    reports: &Reports,
    rows: &[Row],
    (cpus, refresh): (u64, Option<f64>),
    sha: &str,
    scrubbers: &[Scrubber],
) -> Result<(), Broken> {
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
                "baseline": r.baseline,
                "median": r.median,
                "runs": r.runs,
                "verdict": r.verdict_text(),
            })
        })
        .collect();
    let summary = json!({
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
        let clean = scrubbers(&out).iter().fold(line, |t, s| s.scrub_str(&t));
        assert!(clean.starts_with("pane cwd <run-root>"), "{clean}");
    }
}
