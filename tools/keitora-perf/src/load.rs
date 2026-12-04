//! `--load`: the load generator kept beside each loaded run. Per run it is started, its
//! ready line read (its canonical profile kept), the app run with `--load-label <profile>`,
//! and it is stopped on every path (end of input, a grace period, then a kill by its own
//! handle). The process handling sits behind [`LoadChild`] so the flow is tested with a
//! fake child; nothing here starts a load in a test.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::report::Row;
use crate::suites::Suite;

/// How long the load generator may take to print its ready line.
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long it may take to stop after its input ends, before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(10);
/// Its deadline past the run's timeout, so it never stops before the app does.
pub const DEADLINE_MARGIN_S: u64 = 30;
/// The longest `--timeout` with `--load`: the load generator's deadline is the timeout
/// plus [`DEADLINE_MARGIN_S`], at most 900 s.
pub const MAX_LOAD_TIMEOUT_S: u64 = 870;
/// What the ready line starts with.
const READY_PREFIX: &str = "keitora-loadgen ready ";

/// The default load generator: the release build beside the harness.
pub fn default_loadgen() -> PathBuf {
    PathBuf::from(format!(
        "target/release/keitora-loadgen{}",
        std::env::consts::EXE_SUFFIX
    ))
}

/// Whether `profile` writes files (`io`, `mixed`), so it needs `--load-scratch`.
pub fn needs_scratch(profile: &str) -> bool {
    matches!(profile, "io" | "mixed")
}

/// The load generator's arguments for a run with `timeout_s`.
pub fn loadgen_args(profile: &str, timeout_s: u64, scratch: Option<&Path>) -> Vec<String> {
    let mut a = vec![
        "--profile".to_string(),
        profile.to_string(),
        "--seconds".to_string(),
        (timeout_s + DEADLINE_MARGIN_S).to_string(),
    ];
    if let Some(dir) = scratch {
        a.push("--scratch".into());
        a.push(dir.display().to_string());
    }
    a
}

/// The canonical profile a ready line names (`profile=<p>`), if it is one.
pub fn ready_profile(line: &str) -> Option<String> {
    line.trim_end()
        .strip_prefix(READY_PREFIX)?
        .split_whitespace()
        .find_map(|w| w.strip_prefix("profile="))
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

/// A started load generator.
pub trait LoadChild {
    /// Its stdout's lines until the ready line, at most `timeout`: the canonical profile, or
    /// why there was none (it exited, refused, or was too slow).
    fn wait_ready(&mut self, timeout: Duration) -> Result<String, String>;
    /// End its input, wait up to `grace` for it to exit, then kill it by its own handle and
    /// wait. Its exit code (`None` when killed or ended by a signal).
    fn stop(&mut self, grace: Duration) -> Option<i32>;
}

/// What a loaded run's load was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadRun {
    pub profile: String,
    pub loadgen_exit: Option<i32>,
}

/// One loaded run: start the load (`start`), wait for its ready line, run the app with the
/// canonical profile (`app`), and stop the load on every path. A load that never got ready
/// (a refusal's exit 3 included) is a broken run, and the app never starts.
pub fn loaded_run<C: LoadChild, T>(
    start: impl FnOnce() -> Result<C, String>,
    ready_timeout: Duration,
    stop_grace: Duration,
    app: impl FnOnce(&str) -> Result<T, String>,
) -> Result<(T, LoadRun), String> {
    let mut child = start()?;
    let profile = match child.wait_ready(ready_timeout) {
        Ok(p) => p,
        Err(why) => {
            let code = child.stop(Duration::ZERO);
            return Err(format!(
                "the load generator never got ready: {why} (exit {})",
                code.map_or("none".to_string(), |c| c.to_string())
            ));
        }
    };
    let result = app(&profile);
    let loadgen_exit = child.stop(stop_grace);
    result.map(|t| {
        (
            t,
            LoadRun {
                profile,
                loadgen_exit,
            },
        )
    })
}

/// The load of an invocation, for `summary.json`: the runs' profile and the first non-zero
/// exit among them (else the last).
pub fn summarize(runs: &[LoadRun]) -> Option<LoadRun> {
    let last = runs.last()?;
    let bad = runs.iter().find(|r| r.loadgen_exit != Some(0));
    Some(bad.unwrap_or(last).clone())
}

/// Put `"load": {"profile", "loadgen_exit"}` into `summary` with `--load` only.
pub fn add_load(summary: &mut Value, load: Option<&LoadRun>) {
    if let (Some(obj), Some(l)) = (summary.as_object_mut(), load) {
        obj.insert(
            "load".into(),
            json!({ "profile": l.profile, "loadgen_exit": l.loadgen_exit }),
        );
    }
}

/// Whether the machine fingerprint is checked: not when every suite is report-only (no
/// baseline is compared, so another machine is no reason to refuse).
pub fn needs_machine_check(suites: &[Suite]) -> bool {
    !suites.iter().all(Suite::is_report_only)
}

/// The rows a baseline update writes: never a report-only suite's.
pub fn baselined(rows: &[Row]) -> impl Iterator<Item = &Row> {
    rows.iter().filter(|r| !r.report_only)
}

/// `--list`'s lines: each suite (`[report-only]` after a loaded one's name) and its metrics.
pub fn list_lines(suites: &[Suite]) -> Vec<String> {
    let mut out = Vec::new();
    for s in suites {
        let mark = if s.is_report_only() {
            " [report-only]"
        } else {
            ""
        };
        out.push(format!("{}{mark}  [{}]", s.name, s.args.join(" ")));
        for m in &s.metrics {
            let gated = if m.gated { "gated" } else { "info" };
            let budget = match m.budget {
                Some(b) => format!(", budget {b}"),
                None => String::new(),
            };
            out.push(format!(
                "    {} ({}, {gated}{budget})",
                m.path,
                m.unit.label()
            ));
        }
    }
    out
}

/// The real load generator: a child process with piped stdin and stdout, its stderr in a
/// log, and a thread reading its stdout lines.
pub struct ProcessLoad {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl ProcessLoad {
    /// Start `program` with `args`, its stderr in `log`.
    pub fn start(program: &Path, args: &[String], log: &Path) -> Result<ProcessLoad, String> {
        let err = std::fs::File::create(log)
            .map_err(|e| format!("can't create {}: {e}", log.display()))?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(err))
            .spawn()
            .map_err(|e| format!("can't start {}: {e}", program.display()))?;
        let out = child
            .stdout
            .take()
            .ok_or("the load generator has no stdout")?;
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(ProcessLoad { child, lines })
    }
}

impl LoadChild for ProcessLoad {
    fn wait_ready(&mut self, timeout: Duration) -> Result<String, String> {
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("no ready line within {} s", timeout.as_secs()));
            }
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    if let Some(p) = ready_profile(&line) {
                        return Ok(p);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(format!("no ready line within {} s", timeout.as_secs()))
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("it exited before its ready line".into())
                }
            }
        }
    }

    fn stop(&mut self, grace: Duration) -> Option<i32> {
        // End of input: the load generator stops itself.
        drop(self.child.stdin.take());
        let end = Instant::now() + grace;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status.code(),
                Ok(None) if Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => break,
            }
        }
        // This child only, by its own handle.
        let _ = self.child.kill();
        self.child.wait().ok().and_then(|s| s.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Better;
    use crate::suites::{loaded_suites, mock_suites, Metric, Source, Unit};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A scripted load generator: its stdout lines (`None` ends them as an exit would), its
    /// exit code, and a log of what was asked of it.
    struct Fake {
        lines: Vec<Option<String>>,
        exit: Option<i32>,
        log: Rc<RefCell<Vec<String>>>,
    }

    impl LoadChild for Fake {
        fn wait_ready(&mut self, _timeout: Duration) -> Result<String, String> {
            self.log.borrow_mut().push("wait_ready".into());
            for line in self.lines.drain(..) {
                match line {
                    Some(l) => {
                        if let Some(p) = ready_profile(&l) {
                            return Ok(p);
                        }
                    }
                    None => return Err("it exited before its ready line".into()),
                }
            }
            Err("no ready line within 30 s".into())
        }

        fn stop(&mut self, grace: Duration) -> Option<i32> {
            self.log
                .borrow_mut()
                .push(format!("stop {}", grace.as_secs()));
            self.exit
        }
    }

    fn fake(lines: &[Option<&str>], exit: Option<i32>) -> (Fake, Rc<RefCell<Vec<String>>>) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let f = Fake {
            lines: lines.iter().map(|l| l.map(str::to_string)).collect(),
            exit,
            log: log.clone(),
        };
        (f, log)
    }

    const READY: &str = "keitora-loadgen ready profile=cpu:16 pid=42 seconds=210";

    #[test]
    fn load_flow_with_a_fake_loadgen() {
        // Ready: the canonical profile reaches the app, and the load stops after it.
        let (f, log) = fake(&[Some(READY)], Some(0));
        let mut seen = None;
        let (out, load) = loaded_run(
            || Ok(f),
            READY_TIMEOUT,
            STOP_GRACE,
            |p| {
                seen = Some(p.to_string());
                Ok::<_, String>("report")
            },
        )
        .unwrap();
        assert_eq!((out, seen.as_deref()), ("report", Some("cpu:16")));
        assert_eq!(
            load,
            LoadRun {
                profile: "cpu:16".into(),
                loadgen_exit: Some(0)
            }
        );
        assert_eq!(*log.borrow(), ["wait_ready", "stop 10"]);

        // The app timed out or a check failed: still stopped, and the run is broken.
        for why in [
            "timed out after 180 s",
            "the run is broken: env.load_profile",
        ] {
            let (f, log) = fake(&[Some("noise"), Some(READY)], Some(0));
            let e = loaded_run(
                || Ok(f),
                READY_TIMEOUT,
                STOP_GRACE,
                |_| Err::<(), _>(why.to_string()),
            )
            .unwrap_err();
            assert_eq!(e, why);
            assert_eq!(*log.borrow(), ["wait_ready", "stop 10"]);
        }

        // A refusal (exit 3, no ready line): a broken run, the app never starts, the child
        // is reaped at once.
        let (f, log) = fake(&[None], Some(3));
        let mut ran = false;
        let e = loaded_run(
            || Ok(f),
            READY_TIMEOUT,
            STOP_GRACE,
            |_| {
                ran = true;
                Ok::<_, String>(())
            },
        )
        .unwrap_err();
        assert!(!ran);
        assert!(e.contains("never got ready") && e.contains("exit 3"), "{e}");
        assert_eq!(*log.borrow(), ["wait_ready", "stop 0"]);

        // Too slow: killed, broken.
        let (f, _) = fake(&[Some("starting")], None);
        let e =
            loaded_run(|| Ok(f), READY_TIMEOUT, STOP_GRACE, |_| Ok::<_, String>(())).unwrap_err();
        assert!(
            e.contains("no ready line") && e.contains("exit none"),
            "{e}"
        );

        // Could not start at all.
        let e = loaded_run::<Fake, ()>(
            || Err("can't start target/release/keitora-loadgen".into()),
            READY_TIMEOUT,
            STOP_GRACE,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(e.contains("can't start"), "{e}");
    }

    #[test]
    fn the_ready_line_names_the_canonical_profile() {
        assert_eq!(ready_profile(READY).as_deref(), Some("cpu:16"));
        assert_eq!(
            ready_profile("keitora-loadgen ready profile=mixed pid=1 seconds=1\r").as_deref(),
            Some("mixed")
        );
        for other in [
            "",
            "keitora-loadgen refused: available RAM",
            "keitora-loadgen ready pid=1",
            "keitora-loadgen ready profile= pid=1",
            "x keitora-loadgen ready profile=io",
        ] {
            assert_eq!(ready_profile(other), None, "{other:?}");
        }
    }

    #[test]
    fn the_loadgen_runs_past_the_app_timeout_and_gets_its_scratch() {
        assert_eq!(
            loadgen_args("cpu:2xcores", 180, None),
            ["--profile", "cpu:2xcores", "--seconds", "210"]
        );
        assert_eq!(
            loadgen_args("io", MAX_LOAD_TIMEOUT_S, Some(Path::new("D:/scratch/lg"))),
            [
                "--profile",
                "io",
                "--seconds",
                "900",
                "--scratch",
                "D:/scratch/lg"
            ]
        );
        assert!(needs_scratch("io") && needs_scratch("mixed"));
        assert!(!needs_scratch("cpu:4") && !needs_scratch("mem:1") && !needs_scratch("iox"));
        assert!(default_loadgen()
            .to_string_lossy()
            .starts_with("target/release/keitora-loadgen"));
    }

    #[test]
    fn summary_json_load_object_only_with_load() {
        let mut without = json!({ "app": "keitora-harness" });
        add_load(&mut without, None);
        assert!(without.get("load").is_none(), "{without}");
        let runs = [
            LoadRun {
                profile: "cpu:16".into(),
                loadgen_exit: Some(0),
            },
            LoadRun {
                profile: "cpu:16".into(),
                loadgen_exit: None,
            },
            LoadRun {
                profile: "cpu:16".into(),
                loadgen_exit: Some(0),
            },
        ];
        let mut with = json!({ "app": "keitora-harness" });
        add_load(&mut with, summarize(&runs).as_ref());
        assert_eq!(
            with["load"],
            json!({ "profile": "cpu:16", "loadgen_exit": null })
        );
        assert_eq!(summarize(&runs[..1]).unwrap().loadgen_exit, Some(0));
        assert_eq!(summarize(&[]), None);
    }

    #[test]
    fn machine_check_skipped_when_all_report_only() {
        let loaded = loaded_suites(Source::Mock, None);
        assert!(!needs_machine_check(&loaded));
        let mock = mock_suites();
        assert!(needs_machine_check(&mock));
        let mut mixed = loaded.clone();
        mixed.push(mock[0].clone());
        assert!(needs_machine_check(&mixed));
    }

    #[test]
    fn report_only_suites_never_enter_baselines() {
        let metric = Metric {
            path: "runs[repeat=0].hops.t0_to_painted.p99".into(),
            unit: Unit::Ms,
            better: Better::Lower,
            gated: false,
            budget: Some(50.0),
            os_optional: false,
        };
        let gated = Row::judge("focus-typing-mock", &metric, None, vec![3.0], 10.0);
        let report =
            Row::judge("focus-typing-mock-loaded", &metric, None, vec![9.0], 10.0).report_only();
        let rows = [gated, report];
        let mut b = crate::baselines::Baselines::empty();
        for r in baselined(&rows) {
            b.set(&r.suite, &r.metric, r.median.unwrap(), "test");
        }
        assert_eq!(b.value("focus-typing-mock", &metric.path), Some(3.0));
        assert_eq!(b.value("focus-typing-mock-loaded", &metric.path), None);
    }

    #[test]
    fn list_marks_report_only() {
        let mut suites = loaded_suites(Source::Mock, None);
        suites.push(
            mock_suites()
                .into_iter()
                .find(|s| s.name == "board")
                .unwrap(),
        );
        let lines = list_lines(&suites);
        assert!(
            lines[0].starts_with("focus-typing-mock-loaded [report-only]  [perf typing"),
            "{lines:?}"
        );
        let board = lines.iter().find(|l| l.starts_with("board")).unwrap();
        assert!(!board.contains("[report-only]"), "{board}");
        assert!(lines
            .iter()
            .any(|l| l.contains("t0_to_painted.p99 (ms, info, budget 50)")));
    }
}
