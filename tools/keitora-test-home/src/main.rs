//! `keitora-test-home [create|env|check|reset] [options] [DIR]`: build, describe, check or
//! delete a Test home (default DIR: `<temp dir>/keitora-test-home`).
//!
//! - `create` (the default) `[--reset] [--fake <exe>] [--cli <exe>] [--world standard|tasks|bare]`:
//!   build the Test home from the World (`tasks`, the standard world with its task stores, by
//!   default) with the fake agents from `--fake`, else the `keitora-fake-agents` beside
//!   this binary (`.exe` on Windows), and the `keitora` CLI its hooks run from `--cli`, else the `keitora`
//!   beside this binary (copied into its `bin`, and named by its registry's `[cli] path`).
//!   Without either nothing is built, reset or reported. An existing Test home is not rebuilt
//!   (unless `--reset`): its fake agents and CLI are refreshed and it is re-checked.
//! - `env [--json|--lines]`: the command line and environment a run on it gets, as
//!   `{"root", "args", "env"}` JSON (the default) or `NAME=value` lines.
//! - `check` (or `open`): exit 0 when its rails pass, else 1 with the reasons.
//! - `reset`: delete it; only a folder holding the marker and clear of every real home.
//!
//! Exit codes: 0 ok, 1 refusal or failure, 2 bad usage. The rails run first: nothing is
//! read, written or printed for a folder that overlaps one of the user's real homes.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use keitora_surfaces::World;
use keitora_test_home::{
    built_fake_agents, built_keitora_cli, default_root, CliSource, FakeSource, LiveHomes, TestHome,
    MARKER,
};

const USAGE: &str = "usage: keitora-test-home [create|env|check|reset] [--reset] \
                     [--fake <exe>] [--cli <exe>] [--world standard|tasks|bare] [--json|--lines] [DIR]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    Create,
    Env,
    Check,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorldKind {
    Standard,
    Tasks,
    Bare,
}

#[derive(Debug, PartialEq, Eq)]
struct Opts {
    cmd: Cmd,
    reset: bool,
    fake: Option<PathBuf>,
    cli: Option<PathBuf>,
    world: WorldKind,
    lines: bool,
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
                    other => {
                        return Err(format!(
                            "--world takes standard, tasks or bare, not {other:?}"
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
    let dir = opts.dir.clone().unwrap_or_else(default_root);
    let root = std::path::absolute(&dir).unwrap_or(dir);
    // The rails first: nothing happens to a folder that overlaps a real home.
    if let Err(e) = LiveHomes::from_env().check(&root) {
        return fail(&e);
    }
    // It resolves the real homes only to keep clear of them, also when a test run built it.
    keitora_tasks::allow_live_paths();
    let done = match opts.cmd {
        Cmd::Create => create(&root, &opts),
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

fn fail(e: &str) -> ExitCode {
    eprintln!("keitora-test-home: {e}");
    ExitCode::FAILURE
}

/// Build (or refresh) the Test home at `root` and report it.
fn create(root: &Path, opts: &Opts) -> Result<(), String> {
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
