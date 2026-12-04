//! `keitora-test-home [create|env|check|reset|churn] [options] [DIR]`: build, describe, check or
//! delete a Test home (default DIR: `<temp dir>/keitora-test-home`).
//!
//! - `create` (the default) `[--reset] [--fake <exe>] [--cli <exe>] [--world standard|tasks|bare]`:
//!   build the Test home from the World (`tasks`, the standard world with its task stores, by
//!   default) with the fake agents from `--fake`, else the `keitora-fake-agents` beside
//!   this binary (`.exe` on Windows), and the `keitora` CLI its hooks run from `--cli`, else the `keitora`
//!   beside this binary (copied into its `bin`, and named by its registry's `[cli] path`).
//!   Without either nothing is built, reset or reported. An existing Test home is not rebuilt
//!   (unless `--reset`): its fake agents and CLI are refreshed and it is re-checked.
//!   `--world scale` builds the live-shaped scale world (11 projects, 62 worktrees, wide
//!   trees): its root is `DIR`, else `KEITORA_SCALE_HOME_DIR`, never a default under the
//!   temp dir, and the volume holding it needs 2 GiB free before anything is created.
//! - `churn [--per-sec N] [--seconds S] [DIR]`: write hook and task changes into a scale
//!   Test home's task stores at N (1..=50, default 4) a second for S seconds (default 60,
//!   0 = until killed), then print `{"writes": n, "renames": m}`.
//! - `env [--json|--lines]`: the command line and environment a run on it gets, as
//!   `{"root", "args", "env"}` JSON (the default) or `NAME=value` lines.
//! - `check` (or `open`): exit 0 when its rails pass, else 1 with the reasons.
//! - `reset`: delete it; only a folder holding the marker and clear of every real home.
//!
//! Exit codes: 0 ok, 1 refusal or failure, 2 bad usage. The rails run first: nothing is
//! read, written or printed for a folder that overlaps one of the user's real homes.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use keitora_surfaces::World;
use keitora_test_home::{
    built_fake_agents, built_keitora_cli, check_free_space, default_root, free_space_of, CliSource,
    FakeSource, FreeSpace, LiveHomes, ScaleSummary, TestHome, MARKER, SCALE_HOME_ENV,
    SCALE_MIN_FREE_BYTES,
};

const USAGE: &str = "usage: keitora-test-home [create|env|check|reset] [--reset] \
                     [--fake <exe>] [--cli <exe>] [--world standard|tasks|bare|scale] \
                     [--json|--lines] [DIR]\n       \
                     keitora-test-home churn [--per-sec N] [--seconds S] [DIR]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    Create,
    Env,
    Check,
    Reset,
    Churn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorldKind {
    Standard,
    Tasks,
    Bare,
    Scale,
}

#[derive(Debug, PartialEq, Eq)]
struct Opts {
    cmd: Cmd,
    reset: bool,
    fake: Option<PathBuf>,
    cli: Option<PathBuf>,
    world: WorldKind,
    lines: bool,
    per_sec: Option<u32>,
    seconds: Option<u64>,
    dir: Option<PathBuf>,
}

/// The options in `args` (without the program name), or what is wrong with them.
fn parse(args: &[String]) -> Result<Opts, String> {
    let mut opts = Opts {
        cmd: Cmd::Create,
        reset: false,
        fake: None,
        cli: None,
        world: WorldKind::Tasks,
        lines: false,
        per_sec: None,
        seconds: None,
        dir: None,
    };
    let mut rest = args.iter();
    let mut first = true;
    while let Some(arg) = rest.next() {
        let was_first = std::mem::take(&mut first);
        match arg.as_str() {
            "create" if was_first => opts.cmd = Cmd::Create,
            "env" if was_first => opts.cmd = Cmd::Env,
            "check" | "open" if was_first => opts.cmd = Cmd::Check,
            "reset" if was_first => opts.cmd = Cmd::Reset,
            "churn" if was_first => opts.cmd = Cmd::Churn,
            "--per-sec" => {
                let n = rest.next().ok_or("--per-sec needs a number")?;
                match n.parse::<u32>() {
                    Ok(n) if (1..=50).contains(&n) => opts.per_sec = Some(n),
                    _ => return Err(format!("--per-sec takes 1 to 50, not {n}")),
                }
            }
            "--seconds" => {
                let n = rest.next().ok_or("--seconds needs a number")?;
                let n = n
                    .parse::<u64>()
                    .map_err(|_| format!("--seconds takes a whole number, not {n}"))?;
                opts.seconds = Some(n);
            }
            "--reset" => opts.reset = true,
            "--json" => opts.lines = false,
            "--lines" => opts.lines = true,
            "--fake" => {
                let path = rest.next().ok_or("--fake needs a path")?;
                opts.fake = Some(PathBuf::from(path));
            }
            "--cli" => {
                let path = rest.next().ok_or("--cli needs a path")?;
                opts.cli = Some(PathBuf::from(path));
            }
            "--world" => {
                opts.world = match rest.next().map(String::as_str) {
                    Some("standard") => WorldKind::Standard,
                    Some("tasks") => WorldKind::Tasks,
                    Some("bare") => WorldKind::Bare,
                    Some("scale") => WorldKind::Scale,
                    other => {
                        return Err(format!(
                            "--world takes standard, tasks, bare or scale, not {other:?}"
                        ))
                    }
                }
            }
            a if a.starts_with('-') => return Err(format!("unknown flag {a}")),
            a if opts.dir.is_none() => opts.dir = Some(PathBuf::from(a)),
            a => return Err(format!("unexpected {a}")),
        }
    }
    let create_only =
        opts.reset || opts.fake.is_some() || opts.cli.is_some() || opts.world != WorldKind::Tasks;
    if create_only && opts.cmd != Cmd::Create {
        return Err("--reset, --fake, --cli and --world go with create".into());
    }
    if (opts.per_sec.is_some() || opts.seconds.is_some()) && opts.cmd != Cmd::Churn {
        return Err("--per-sec and --seconds go with churn".into());
    }
    Ok(opts)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let opts = match parse(&args) {
        Ok(opts) => opts,
        Err(e) => {
            eprintln!("keitora-test-home: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    // The scale home's root, when no DIR names it: the one variable this tool reads.
    #[allow(clippy::disallowed_methods)]
    let scale_env = std::env::var_os(SCALE_HOME_ENV);
    let dir = match root_dir(&opts, scale_env) {
        Ok(dir) => dir,
        Err(e) => return fail(&e),
    };
    let root = std::path::absolute(&dir).unwrap_or(dir);
    // The rails first: nothing happens to a folder that overlaps a real home.
    if let Err(e) = LiveHomes::from_env().check(&root) {
        return fail(&e);
    }
    // It resolves the real homes only to keep clear of them, also when a test run built it.
    keitora_tasks::allow_live_paths();
    let done = match opts.cmd {
        Cmd::Create => create(&root, &opts, &free_space_of),
        Cmd::Churn => churn(&root, &opts),
        Cmd::Env => TestHome::open(&root).and_then(|th| env(&th, opts.lines)),
        Cmd::Check => TestHome::open(&root).map(|th| {
            println!("Test home ok    {}", th.root().display());
        }),
        Cmd::Reset => TestHome::reset(&root).map(|()| {
            println!("deleted         {}", root.display());
        }),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e),
    }
}

/// The folder the command works on: `DIR`, else for the scale world (and churn, which runs
/// on one) `KEITORA_SCALE_HOME_DIR`, else the default Test home. Creating the scale world
/// with neither is refused: it never defaults under the temp dir.
fn root_dir(opts: &Opts, env: Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    let env = env.filter(|v| !v.is_empty()).map(PathBuf::from);
    match (&opts.dir, opts.cmd, opts.world) {
        (Some(dir), ..) => Ok(dir.clone()),
        (None, Cmd::Create, WorldKind::Scale) => {
            env.ok_or_else(|| format!("give a DIR or set {SCALE_HOME_ENV}"))
        }
        (None, Cmd::Churn, _) => Ok(env.unwrap_or_else(default_root)),
        (None, ..) => Ok(default_root()),
    }
}

fn fail(e: &str) -> ExitCode {
    eprintln!("keitora-test-home: {e}");
    ExitCode::FAILURE
}

/// Build (or refresh) the Test home at `root` and report it.
fn create(
    root: &Path,
    opts: &Opts,
    free: &dyn Fn(&Path) -> Result<FreeSpace, String>,
) -> Result<(), String> {
    let started = Instant::now();
    let scale = opts.world == WorldKind::Scale;
    // The scale world is big: its volume is checked before anything is created or reset.
    if scale && (opts.reset || !root.join(MARKER).is_file()) {
        check_free_space(root, SCALE_MIN_FREE_BYTES, free)?;
    }
    // First: a Test home without its fake agents launches no agent, and one without the
    // keitora CLI has every launch refused (its hooks have nothing to run), so none is
    // built, reset or reported ready without them.
    let fake = fake_exe(opts.fake.clone())?;
    let cli = cli_exe(opts.cli.clone())?;
    let exists = root.join(MARKER).is_file();
    if exists && opts.reset {
        TestHome::reset(root)?;
    }
    let th = if exists && !opts.reset {
        println!(
            "keitora-test-home: {} already exists (--reset rebuilds it)",
            root.display()
        );
        TestHome::open(root)?
    } else {
        match opts.world {
            WorldKind::Bare => TestHome::bare(root)?,
            WorldKind::Standard => TestHome::create(root, &World::standard())?,
            WorldKind::Tasks => TestHome::create(root, &World::standard().with_tasks())?,
            WorldKind::Scale => TestHome::create(root, &World::scale())?,
        }
    };
    // Refreshed from the build every time (the copy is repeatable).
    th.install_fake_agents(FakeSource::Exe(fake))?;
    th.install_keitora_cli(CliSource::Exe(cli))?;
    let th = TestHome::open(th.root())?;
    println!("Test home       {}", th.root().display());
    println!("registry        {}", th.registry().display());
    println!("KEITORA_HOME    {}", th.home().display());
    println!("fake agents     {}", th.bin().display());
    println!("keitora CLI     {}", th.keitora_cli().display());
    println!(
        "its env         keitora-test-home env {}",
        th.root().display()
    );
    let root = th.root().display();
    if cfg!(windows) {
        println!("run the app     pwsh scripts/test-home.ps1 -Dir {root} -Launch app");
    } else {
        println!("run the app     scripts/test-home.sh --dir {root} --launch app");
    }
    if scale {
        let got = th.scale_summary()?;
        println!("scale home      {got}");
        println!("elapsed         {:.1}s", started.elapsed().as_secs_f64());
        let want = ScaleSummary::expected();
        if got != want {
            return Err(format!("the scale home holds {got}, expected {want}"));
        }
    }
    Ok(())
}

/// Churn the Test home at `root` as `opts` say, then print the totals as one JSON line.
fn churn(root: &Path, opts: &Opts) -> Result<(), String> {
    let th = TestHome::open(root)?;
    let totals = th.churn(opts.per_sec.unwrap_or(4), opts.seconds.unwrap_or(60))?;
    println!(
        "{}",
        serde_json::json!({"writes": totals.writes, "renames": totals.renames})
    );
    Ok(())
}

/// The fake agents to install: `--fake`'s file, else the build's beside this binary (or
/// beside its `deps` folder).
fn fake_exe(fake: Option<PathBuf>) -> Result<PathBuf, String> {
    match fake {
        Some(fake) if fake.is_file() => Ok(fake),
        Some(fake) => Err(format!("--fake {} is not a file", fake.display())),
        None => built_fake_agents(),
    }
}

/// The `keitora` CLI to install: `--cli`'s file, else the build's beside this binary (or
/// beside its `deps` folder).
fn cli_exe(cli: Option<PathBuf>) -> Result<PathBuf, String> {
    match cli {
        Some(cli) if cli.is_file() => Ok(cli),
        Some(cli) => Err(format!("--cli {} is not a file", cli.display())),
        None => built_keitora_cli(),
    }
}

/// Print the launch command line and environment of `th`.
fn env(th: &TestHome, lines: bool) -> Result<(), String> {
    let vars = th.launch_env()?;
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    if lines {
        for (k, v) in &vars {
            println!("{}={}", text(k), text(v));
        }
        return Ok(());
    }
    let env: serde_json::Map<String, serde_json::Value> = vars
        .iter()
        .map(|(k, v)| (text(k), serde_json::Value::from(text(v))))
        .collect();
    let args: Vec<String> = th.launch_args().iter().map(|a| text(a)).collect();
    let out = serde_json::json!({
        "root": text(th.root().as_os_str()),
        "args": args,
        "env": env,
    });
    println!("{out}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_test_home::KEITORA_CLI_EXE;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn create_is_the_default_command_over_the_tasks_world() {
        let o = parse(&[]).unwrap();
        assert_eq!(o.cmd, Cmd::Create);
        assert_eq!(o.world, WorldKind::Tasks);
        assert_eq!(o.dir, None);
        let o = parse(&strings(&["--reset", "--world", "bare", "D:/scratch/th"])).unwrap();
        assert_eq!(o.cmd, Cmd::Create);
        assert!(o.reset);
        assert_eq!(o.world, WorldKind::Bare);
        assert_eq!(o.dir, Some(PathBuf::from("D:/scratch/th")));
    }

    #[test]
    fn each_command_reads_its_own_options() {
        let o = parse(&strings(&["env", "--lines", "th"])).unwrap();
        assert_eq!((o.cmd, o.lines), (Cmd::Env, true));
        assert_eq!(parse(&strings(&["check"])).unwrap().cmd, Cmd::Check);
        assert_eq!(parse(&strings(&["open"])).unwrap().cmd, Cmd::Check);
        assert_eq!(parse(&strings(&["reset", "th"])).unwrap().cmd, Cmd::Reset);
        let o = parse(&strings(&["create", "--fake", "f.exe", "--cli", "k.exe"])).unwrap();
        assert_eq!(o.fake, Some(PathBuf::from("f.exe")));
        assert_eq!(o.cli, Some(PathBuf::from("k.exe")));
    }

    #[test]
    fn a_cli_that_is_not_a_file_is_refused_before_anything_is_built() {
        let tmp = tempfile::TempDir::new().unwrap();
        let missing = tmp.path().join(KEITORA_CLI_EXE);
        let err = cli_exe(Some(missing.clone())).unwrap_err();
        assert!(err.contains("is not a file"), "{err}");
        std::fs::write(&missing, b"cli binary").unwrap();
        assert_eq!(cli_exe(Some(missing.clone())).unwrap(), missing);
    }

    #[test]
    fn world_scale_parses() {
        let o = parse(&strings(&["--world", "scale", "D:/scratch/scale-home"])).unwrap();
        assert_eq!(o.world, WorldKind::Scale);
        assert_eq!(o.dir, Some(PathBuf::from("D:/scratch/scale-home")));
        assert_eq!(
            root_dir(&o, None).unwrap(),
            PathBuf::from("D:/scratch/scale-home")
        );
    }

    #[test]
    fn scale_without_dir_or_env_refuses() {
        let o = parse(&strings(&["--world", "scale"])).unwrap();
        let err = root_dir(&o, None).unwrap_err();
        assert!(err.contains("KEITORA_SCALE_HOME_DIR"), "{err}");
        assert!(root_dir(&o, Some("".into())).is_err());
        assert_eq!(
            root_dir(&o, Some("D:/scratch/scale-home".into())).unwrap(),
            PathBuf::from("D:/scratch/scale-home")
        );
        // The other worlds keep their default root.
        let o = parse(&[]).unwrap();
        assert_eq!(root_dir(&o, None).unwrap(), default_root());
    }

    #[test]
    fn scale_free_space_check_refuses_with_a_fake_free_space_function() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("scale");
        let o = parse(&strings(&["--world", "scale"])).unwrap();
        let low = |_: &Path| -> Result<FreeSpace, String> { Ok(("V:/".into(), 1024)) };
        let err = create(&root, &o, &low).unwrap_err();
        assert!(err.contains("V:/") && err.contains("1024"), "{err}");
        assert!(err.contains(&SCALE_MIN_FREE_BYTES.to_string()), "{err}");
        assert!(!root.exists(), "nothing is created");
    }

    #[test]
    fn churn_flags_are_only_valid_with_churn() {
        let o = parse(&strings(&[
            "churn",
            "--per-sec",
            "10",
            "--seconds",
            "0",
            "th",
        ]))
        .unwrap();
        assert_eq!(
            (o.cmd, o.per_sec, o.seconds),
            (Cmd::Churn, Some(10), Some(0))
        );
        for bad in [
            &["--per-sec", "4"][..],
            &["create", "--seconds", "5"],
            &["env", "--per-sec", "4"],
            &["churn", "--per-sec", "0"],
            &["churn", "--per-sec", "51"],
            &["churn", "--seconds", "x"],
            &["churn", "--reset"],
        ] {
            assert!(parse(&strings(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn churn_refuses_a_non_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let o = parse(&strings(&["churn", "--seconds", "1"])).unwrap();
        assert!(churn(tmp.path(), &o).is_err());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn bad_usage_is_refused() {
        for bad in [
            &["--fake"][..],
            &["--cli"],
            &["env", "--cli", "k.exe"],
            &["--world", "huge"],
            &["--nope"],
            &["a", "b"],
            &["env", "--reset"],
            &["reset", "--fake", "f.exe"],
            // A command word only leads.
            &["th", "env"],
        ] {
            assert!(parse(&strings(bad)).is_err(), "{bad:?}");
        }
    }
}
