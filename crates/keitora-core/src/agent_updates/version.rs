//! Version probes for agent CLIs: run `<exe> --version` (bounded, no console window) with
//! the executable's own directory first on `PATH`, and cache the answer per executable, a
//! miss for a while. Shared by the transfer code and
//! the app's own prober.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Global codex flags that turn off its startup update check. Without them a codex
/// that finds a newer release parks on an interactive "Update available" screen and
/// never becomes ready, which a launch would read as a failure. Unknown `-c` keys
/// are accepted silently, so a codex without this key is unaffected.
pub const CODEX_NO_UPDATE_CHECK: [&str; 2] = ["-c", "check_for_update_on_startup=false"];

/// The `PATH` a spawned CLI starts from, and its separator: the login-shell spawn path on
/// unix (runs the login shell the first time), the process `PATH` on Windows.
#[allow(clippy::disallowed_methods)] // removed when its last callers take the Run settings' spawn env
pub fn base_spawn_path() -> (Option<String>, char) {
    base_spawn_path_from(std::env::var_os("PATH"))
}

/// [`base_spawn_path`] with `path` as the `PATH` the app's children inherit (the Run
/// settings' spawn environment): the login-shell spawn path on unix, `path` on Windows.
pub fn base_spawn_path_from(path: Option<std::ffi::OsString>) -> (Option<String>, char) {
    #[cfg(unix)]
    {
        let _ = path;
        (keitora_tasks::unix_spawn_path(), ':')
    }
    #[cfg(not(unix))]
    {
        (path.map(|s| s.to_string_lossy().into_owned()), ';')
    }
}

/// `PATH` for running `exe`: its own directory first (an npm shim needs its `node`
/// alongside), then `base`. See [`compose_path`].
pub fn path_for_exe(exe: &str, base: Option<&str>, sep: char) -> Option<String> {
    let exe_dir = Path::new(exe)
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .filter(|d| !d.is_empty());
    compose_path(exe_dir.as_deref(), base, sep)
}

/// Executable directory first, then the entries of `base` in order; duplicates and empty
/// entries dropped. `None` when nothing is left.
pub fn compose_path(exe_dir: Option<&str>, base: Option<&str>, sep: char) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    let candidates = exe_dir
        .into_iter()
        .chain(base.into_iter().flat_map(|b| b.split(sep)));
    for entry in candidates {
        if !entry.is_empty() && !seen.contains(&entry) {
            seen.push(entry);
        }
    }
    if seen.is_empty() {
        None
    } else {
        Some(seen.join(&sep.to_string()))
    }
}

/// First non-empty line, last whitespace-separated token that starts with `N.N.N`
/// (`"codex-cli 0.166.0"` gives `"0.166.0"`; a pre-release suffix is kept).
pub fn parse_codex_version_output(stdout: &str) -> Option<String> {
    let line = stdout.lines().map(str::trim).find(|l| !l.is_empty())?;
    line.split_whitespace()
        .rev()
        .find(|tok| starts_with_semver(tok))
        .map(str::to_string)
}

/// Whether `tok` begins with `N.N.N` (a pre-release or build suffix may follow).
pub fn starts_with_semver(tok: &str) -> bool {
    let mut parts = tok.splitn(3, '.');
    let digits = |s: Option<&str>, trailing_ok: bool| match s {
        Some(s) => {
            let n = s.chars().take_while(char::is_ascii_digit).count();
            n > 0 && (trailing_ok || n == s.len())
        }
        None => false,
    };
    digits(parts.next(), false) && digits(parts.next(), false) && digits(parts.next(), true)
}

/// Per-exe version probe results: when probed and what was found.
pub type VersionCache = Mutex<HashMap<String, (Instant, Option<String>)>>;

/// Cache-aware version lookup: a `Some` is kept per exe until it is invalidated, a `None`
/// for [`keitora_tasks::DISCOVER_NONE_TTL`] (as CLI discovery does), then retried. `probe`
/// runs outside the lock.
pub fn cached_version_with(
    cache: &VersionCache,
    exe: &str,
    path: Option<&str>,
    now: Instant,
    probe: &dyn Fn(&str, Option<&str>) -> Option<String>,
) -> Option<String> {
    if let Some((at, found)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(exe) {
        match found {
            Some(v) => return Some(v.clone()),
            None if now.saturating_duration_since(*at) < keitora_tasks::DISCOVER_NONE_TTL => {
                return None
            }
            None => {}
        }
    }
    let found = probe(exe, path);
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(exe.to_string(), (now, found.clone()));
    found
}

/// Forget the cached version of `exe`, so the next lookup probes it again (after the
/// CLI was updated in place).
pub fn invalidate_version(cache: &VersionCache, exe: &str) {
    cache.lock().unwrap_or_else(|e| e.into_inner()).remove(exe);
}

/// A command that runs the CLI at `exe` with `args`. On Windows through
/// `cmd /C <short path>`: an npm `.cmd` shim can't be spawned directly, and the short path
/// keeps a space in the path from splitting the command. On unix the binary itself.
#[cfg(windows)]
pub fn cli_command(exe: &str, args: &[&str]) -> Command {
    let short = keitora_tasks::short_path(exe);
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").arg(short).args(args);
    cmd
}

/// See the Windows variant.
#[cfg(not(windows))]
pub fn cli_command(exe: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    cmd
}

/// Run `<exe> --version` (bounded to 5 s, no console window) with `PATH` set to `path`
/// when given, and parse its stdout with `parse`. `None` on any failure.
pub fn probe_cli_version(
    exe: &str,
    path: Option<&str>,
    parse: fn(&str) -> Option<String>,
) -> Option<String> {
    let mut cmd = cli_command(exe, &["--version"]);
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    run_version_command(cmd, parse)
}

/// Run an already built `--version` command (its program, arguments and environment the
/// caller's) bounded to 5 s with no console window, and parse its stdout with `parse`.
/// `None` on any failure. A host that must spawn a CLI directly under an exact
/// environment builds the command itself and runs it here.
pub fn run_version_command(mut cmd: Command, parse: fn(&str) -> Option<String>) -> Option<String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::procs::hide_window(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + VERSION_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    parse(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_puts_exe_dir_first_then_base_deduped() {
        assert_eq!(
            compose_path(Some("/opt/x/bin"), Some("/usr/bin:/opt/x/bin:/bin"), ':').as_deref(),
            Some("/opt/x/bin:/usr/bin:/bin")
        );
        assert_eq!(compose_path(None, None, ':'), None);
        assert_eq!(
            compose_path(Some(""), Some(":/a::/b:"), ':').as_deref(),
            Some("/a:/b")
        );
        assert_eq!(
            compose_path(Some("C:/x/bin"), Some("C:/win;C:/x/bin;;C:/tools"), ';').as_deref(),
            Some("C:/x/bin;C:/win;C:/tools")
        );
    }

    #[test]
    fn path_for_exe_leads_with_the_exe_dir() {
        assert_eq!(
            path_for_exe("/opt/x/bin/codex", Some("/usr/bin:/opt/x/bin"), ':').as_deref(),
            Some("/opt/x/bin:/usr/bin")
        );
        assert_eq!(
            path_for_exe("codex", Some("/usr/bin"), ':').as_deref(),
            Some("/usr/bin")
        );
    }

    #[test]
    fn parse_codex_version_output_variants() {
        assert_eq!(
            parse_codex_version_output("codex-cli 0.166.0\n").as_deref(),
            Some("0.166.0")
        );
        assert_eq!(
            parse_codex_version_output("\n  codex 0.149.0-alpha.1").as_deref(),
            Some("0.149.0-alpha.1")
        );
        assert_eq!(parse_codex_version_output("garbage here"), None);
        assert_eq!(parse_codex_version_output(""), None);
        assert_eq!(parse_codex_version_output("v1.2"), None);
    }

    #[test]
    fn a_found_version_is_kept_and_a_miss_retried_after_its_ttl() {
        let cache = VersionCache::default();
        let calls = std::cell::Cell::new(0);
        let probe = |_: &str, _: Option<&str>| {
            calls.set(calls.get() + 1);
            None
        };
        let t0 = Instant::now();
        assert_eq!(cached_version_with(&cache, "x", None, t0, &probe), None);
        assert_eq!(cached_version_with(&cache, "x", None, t0, &probe), None);
        assert_eq!(calls.get(), 1);
        let later = t0 + keitora_tasks::DISCOVER_NONE_TTL;
        let found = |_: &str, _: Option<&str>| Some("1.2.3".to_string());
        assert_eq!(
            cached_version_with(&cache, "x", None, later, &found).as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            cached_version_with(&cache, "x", None, later, &probe).as_deref(),
            Some("1.2.3")
        );
        invalidate_version(&cache, "x");
        assert_eq!(cached_version_with(&cache, "x", None, later, &probe), None);
    }

    #[test]
    fn a_probe_of_a_missing_exe_is_none() {
        assert_eq!(
            probe_cli_version("D:/scratch/no-such-cli.exe", None, |s| Some(s.to_string())),
            None
        );
    }

    #[test]
    fn a_built_version_command_that_cannot_spawn_is_none() {
        let cmd = Command::new("D:/scratch/no-such-cli.exe");
        assert_eq!(run_version_command(cmd, |s| Some(s.to_string())), None);
    }
}
