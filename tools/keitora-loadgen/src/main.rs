//! `keitora-loadgen`: a contained, portable load generator for the perf runner's loaded
//! typing suites. A dev tool, never bundled.
//!
//! ```text
//! keitora-loadgen --profile <PROFILE> --seconds <S> [--scratch <DIR>]
//! ```
//!
//! Profiles: `cpu:<N|cores|2xcores>` busy threads (at most 4 x the logical CPUs),
//! `churn:<R>` spawns a second of this binary as a 20 ms child (50..=200, at most 64 alive;
//! never a system binary), `mem:<G>` GiB held resident, `io` two synced writers
//! rolling 64 files of 4 MiB in `--scratch`, and `mixed` (`cpu:<cores/2>` + `churn:50` +
//! `mem:1` + `io`).
//!
//! Safety: `--seconds` is required (1..=900) and is a hard deadline; with under 10 GiB of RAM
//! available, or a `mem` leaving under 6 GiB of it, it refuses before any load
//! starts; while `mem` grows it stops before the available RAM drops under 4 GiB. Everything
//! runs contained (a Job object on Windows, its own process group with its children killed
//! on every exit path elsewhere, and a parent-death signal for children on Linux); if that
//! can't be set up it runs nothing.
//!
//! Once every worker runs it prints exactly one line on stdout,
//! `keitora-loadgen ready profile=<canonical> pid=<pid> seconds=<S>`, and stops on end of
//! input or a `quit` line on stdin, or at the deadline: workers stop, children are waited
//! for, scratch files are removed.
//!
//! Exit: 0 a normal stop, 2 usage, 3 a safety refusal, 4 no containment, 1 a worker that
//! could not start.
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod os;
mod rules;
mod workers;

use os::{Backend, Os};
use rules::{
    check_seconds, parse_profile, ready_line, resolve, safety_refusal, scratch_refusal, Profile,
    Refusal, ScratchFacts, CHILD_SPIN_MAX_MS, GIB, SCRATCH_MARKER,
};
use workers::{Children, ChildrenGuard};

const EXIT_USAGE: u8 = 2;
const EXIT_REFUSED: u8 = 3;
const EXIT_UNCONTAINED: u8 = 4;
const EXIT_WORKER: u8 = 1;

/// The command line.
#[derive(clap::Parser, Debug)]
#[command(
    name = "keitora-loadgen",
    override_usage = "keitora-loadgen --profile <PROFILE> --seconds <S> [--scratch <DIR>]",
    about = "A contained load generator for the perf runner's loaded suites (a dev tool).",
    after_help = "Profiles: cpu:<N|cores|2xcores>, churn:<R> (50..=200), mem:<G> (GiB, up to 1024 and \
                  leaving 6 GiB available), io (needs --scratch), mixed (needs --scratch).\n\
                  Stops on end of input or a `quit` line on stdin, or after --seconds.\n\
                  Exit: 0 stopped, 2 usage, 3 refused as unsafe, 4 no containment.",
    color = clap::ColorChoice::Never
)]
struct Cli {
    /// The load profile.
    #[arg(
        long,
        value_name = "PROFILE",
        required_unless_present = "child_spin_ms"
    )]
    profile: Option<String>,
    /// The hard deadline, 1 to 900 seconds.
    #[arg(long, value_name = "S", required_unless_present = "child_spin_ms")]
    seconds: Option<u64>,
    /// An empty folder made for this (or one holding keitora-loadgen.marker), for io.
    #[arg(long, value_name = "DIR")]
    scratch: Option<PathBuf>,
    /// A churn child: spin this long, then exit.
    #[arg(long, hide = true, value_name = "MS", conflicts_with_all = ["profile", "seconds", "scratch"])]
    child_spin_ms: Option<u64>,
}

fn main() -> ExitCode {
    use clap::Parser as _;
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        // Help exits 0; a usage error exits 2.
        Err(e) => e.exit(),
    };
    if let Some(ms) = cli.child_spin_ms {
        workers::spin_for(ms.min(CHILD_SPIN_MAX_MS));
        return ExitCode::SUCCESS;
    }
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stopped::Usage(why)) => {
            eprintln!("keitora-loadgen: {why}");
            ExitCode::from(EXIT_USAGE)
        }
        Err(Stopped::Refused(why)) => {
            eprintln!("keitora-loadgen refused: {why}");
            ExitCode::from(EXIT_REFUSED)
        }
        Err(Stopped::Uncontained(why)) => {
            eprintln!("keitora-loadgen: no containment, nothing run: {why}");
            ExitCode::from(EXIT_UNCONTAINED)
        }
        Err(Stopped::Worker(why)) => {
            eprintln!("keitora-loadgen: {why}");
            ExitCode::from(EXIT_WORKER)
        }
    }
}

/// Why a run ended without a normal stop.
enum Stopped {
    Usage(String),
    Refused(String),
    Uncontained(String),
    Worker(String),
}

impl From<Refusal> for Stopped {
    fn from(r: Refusal) -> Self {
        match r {
            Refusal::Usage(m) => Stopped::Usage(m),
            Refusal::Unsafe(m) => Stopped::Refused(m),
        }
    }
}

/// This machine's logical CPUs.
fn logical_cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(1))
}

/// The available RAM, in bytes.
fn available_bytes() -> u64 {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    sys.available_memory()
}

/// What the `--scratch` check needs to know about `dir`.
fn scratch_facts(dir: &Path) -> ScratchFacts {
    let Ok(canonical) = std::fs::canonicalize(dir) else {
        return ScratchFacts::default();
    };
    let is_dir = canonical.is_dir();
    let entries = std::fs::read_dir(&canonical)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let holds_cwd = std::env::current_dir()
        .and_then(std::fs::canonicalize)
        .is_ok_and(|cwd| cwd.starts_with(&canonical));
    ScratchFacts {
        is_dir,
        entries,
        holds_cwd,
        free_bytes: os::free_bytes(&canonical).unwrap_or(0),
    }
}

/// Check `--scratch` for a profile that writes; the folder to write in.
fn checked_scratch(dir: &Path) -> Result<PathBuf, Stopped> {
    let facts = scratch_facts(dir);
    if let Some(why) = scratch_refusal(&dir.display().to_string(), &facts) {
        return Err(Stopped::Refused(why));
    }
    std::fs::canonicalize(dir).map_err(|e| Stopped::Refused(format!("--scratch: {e}")))
}

/// Read stdin until its end or a `quit` line, then set `stop`.
fn watch_stdin(stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(l) if l.trim() == "quit" => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        stop.store(true, Ordering::SeqCst);
    });
}

/// The checks, then the load until stop or the deadline.
fn run(cli: &Cli) -> Result<(), Stopped> {
    let spec = parse_profile(cli.profile.as_deref().unwrap_or_default())?;
    let seconds = check_seconds(cli.seconds.unwrap_or_default())?;
    let profile = resolve(spec, logical_cpus())?;
    let scratch = match (&cli.scratch, profile.io) {
        (None, true) => {
            return Err(Stopped::Usage(format!(
                "--profile {} writes files: give --scratch <DIR>",
                profile.canonical
            )))
        }
        (Some(dir), true) => Some(checked_scratch(dir)?),
        (_, false) => None,
    };
    let available = available_bytes() as f64 / GIB;
    if let Some(why) = safety_refusal(&profile, available) {
        return Err(Stopped::Refused(why));
    }
    // Contained before anything starts; never uncontained.
    let _contained = Os::contain().map_err(|e| Stopped::Uncontained(e.to_string()))?;
    if let Some(dir) = &scratch {
        std::fs::write(dir.join(SCRATCH_MARKER), "keitora-loadgen scratch\n")
            .map_err(|e| Stopped::Refused(format!("--scratch: can't write the marker: {e}")))?;
    }
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let stop = Arc::new(AtomicBool::new(false));
    watch_stdin(stop.clone());
    let children = Children::default();
    // Kills every churn child still held on any way out of here, a panic included.
    let _guard = ChildrenGuard(children.clone());
    let result = load(
        &profile,
        seconds,
        scratch.as_deref(),
        &children,
        &stop,
        deadline,
    );
    stop.store(true, Ordering::SeqCst);
    children.kill_all();
    if let Some(dir) = &scratch {
        workers::remove_ring_files(dir);
    }
    result
}

/// Start the workers, print the ready line once they all run, and hold the load until stop
/// or the deadline; then stop and join them.
fn load(
    p: &Profile,
    seconds: u64,
    scratch: Option<&Path>,
    children: &Children,
    stop: &Arc<AtomicBool>,
    deadline: Instant,
) -> Result<(), Stopped> {
    let (ready, ready_rx) = mpsc::channel();
    let mut threads = Vec::new();
    let mut expected = 0;
    if p.cpu > 0 {
        threads.extend(workers::cpu(p.cpu, stop, &ready));
        expected += 1;
    }
    if p.churn > 0 {
        threads.push(workers::churn(p.churn, children, stop, &ready));
        expected += 1;
    }
    if p.mem_gib > 0.0 {
        threads.push(workers::mem(p.mem_gib, available_bytes, stop, &ready));
        expected += 1;
    }
    if let (true, Some(dir)) = (p.io, scratch) {
        threads.extend(workers::io(dir, stop, &ready));
        expected += 1;
    }
    drop(ready);
    let mut outcome = Ok(());
    let mut up = 0;
    while up < expected {
        if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
            break;
        }
        match ready_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(())) => up += 1,
            Ok(Err(why)) => {
                outcome = Err(Stopped::Worker(why));
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                outcome = Err(Stopped::Worker(
                    "a worker ended before its load was on".into(),
                ));
                break;
            }
        }
    }
    if outcome.is_ok() && up == expected {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(
            out,
            "{}",
            ready_line(&p.canonical, std::process::id(), seconds)
        );
        let _ = out.flush();
        while !stop.load(Ordering::SeqCst) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            std::thread::sleep((deadline - now).min(Duration::from_millis(50)));
        }
    }
    stop.store(true, Ordering::SeqCst);
    for t in threads {
        let _ = t.join();
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_validation_marker_foreign_and_cwd() {
        let tmp = tempfile::TempDir::new().unwrap();
        // Empty: ours to use.
        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(checked_scratch(&empty).is_ok());
        // Holding our marker (and ring files): ours again.
        let marked = tmp.path().join("marked");
        std::fs::create_dir_all(&marked).unwrap();
        std::fs::write(marked.join(SCRATCH_MARKER), b"x").unwrap();
        std::fs::write(marked.join("lg-4.bin"), b"x").unwrap();
        assert!(checked_scratch(&marked).is_ok());
        // Someone else's file and no marker: refused.
        let foreign = tmp.path().join("foreign");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("notes.txt"), b"x").unwrap();
        let Err(Stopped::Refused(why)) = checked_scratch(&foreign) else {
            panic!("a foreign folder is refused");
        };
        assert!(why.contains("holds files"), "{why}");
        // The working directory and its parents: refused.
        let cwd = std::env::current_dir().unwrap();
        for dir in [cwd.clone(), cwd.parent().unwrap().to_path_buf()] {
            let Err(Stopped::Refused(why)) = checked_scratch(&dir) else {
                panic!("{} is refused", dir.display());
            };
            assert!(why.contains("working directory"), "{why}");
        }
        assert!(matches!(
            checked_scratch(&tmp.path().join("missing")),
            Err(Stopped::Refused(_))
        ));
        let facts = scratch_facts(&empty);
        assert!(facts.is_dir && facts.entries.is_empty() && !facts.holds_cwd);
        assert!(facts.free_bytes > 0);
    }
}
