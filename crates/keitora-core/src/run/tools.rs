//! Where a run finds its tools: the agent CLIs, the `keitora` CLI and the `PATH` a spawned
//! tool runs with, all from the environment and the profile the run was given
//! ([`ToolEnv`]), never the process's own. Also the pure helpers around them: `PATH`
//! searches, the CLI shipped beside the app and its mirror.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use keitora_tasks::CliKind;

use super::{SpawnEnv, UserDirs};

/// Where a run finds its tools: the `PATH`, the user's home and (on Windows) the app-data
/// folders it was given, the login shell's `PATH` (unix: asked when first wanted, kept once
/// it answers, asked again after a failure or when misses are forgotten) and the discovery
/// cache (a hit is kept, a miss for [`DISCOVER_NONE_TTL`]). Clones share the login answer
/// and the cache.
#[derive(Clone)]
pub struct ToolEnv {
    path: Option<OsString>,
    home: Option<PathBuf>,
    #[cfg_attr(not(windows), allow(dead_code))]
    app_data: Option<PathBuf>,
    #[cfg_attr(not(windows), allow(dead_code))]
    local_app_data: Option<PathBuf>,
    login: Arc<LoginProbe>,
    cache: Arc<CliCache>,
}

/// The login shell's `PATH`, asked the first time it is wanted. An answer is kept; a
/// failure is not, so the next caller asks again. One probe runs at a time: a caller that
/// waited on one takes its answer.
struct LoginProbe {
    probe: Box<dyn Fn() -> Result<String, String> + Send + Sync>,
    state: Mutex<LoginState>,
    /// Held while the shell is asked.
    asking: Mutex<()>,
}

#[derive(Default)]
struct LoginState {
    /// The last answer the shell gave.
    found: Option<String>,
    /// Misses were forgotten since `found` came: discovery asks the shell again (everyone
    /// else keeps reading `found` meanwhile).
    stale: bool,
    /// How many probes have finished, and the last failure's reason.
    asked: u64,
    last_error: String,
}

impl LoginProbe {
    fn state(&self) -> MutexGuard<'_, LoginState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The login shell's `PATH`: the kept answer, else (or, with `refresh`, when it is
    /// stale) a new probe's. A failed probe whose answer is wanted keeps an older answer
    /// when there is one.
    fn answer(&self, refresh: bool) -> Result<String, String> {
        let kept = |s: &LoginState| s.found.clone().ok_or_else(|| s.last_error.clone());
        let fresh_enough = |s: &LoginState| s.found.is_some() && !(refresh && s.stale);
        let seen = {
            let s = self.state();
            if fresh_enough(&s) {
                return kept(&s);
            }
            s.asked
        };
        let _turn = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let s = self.state();
            // A probe that finished while this call waited answers it too.
            if fresh_enough(&s) || s.asked != seen {
                return kept(&s);
            }
        }
        let answer = (self.probe)();
        let mut s = self.state();
        s.asked += 1;
        match answer {
            Ok(path) => {
                s.found = Some(path);
                s.stale = false;
            }
            Err(e) => s.last_error = e,
        }
        kept(&s)
    }
}

impl std::fmt::Debug for ToolEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolEnv")
            .field("path", &self.path)
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

impl ToolEnv {
    /// The tools of a run whose children inherit `spawn` and whose profile is `user`'s. On
    /// unix the login shell is asked, with `spawn`'s variables and within
    /// [`super::login_env::PROBE_LIMIT`], the first time its `PATH` is needed.
    pub fn new(spawn: &SpawnEnv, user: &UserDirs) -> ToolEnv {
        #[cfg(unix)]
        let probe = {
            let pairs = spawn.pairs().to_vec();
            move || login_path_of(&pairs)
        };
        #[cfg(not(unix))]
        let probe = || Err("no login shell to ask off unix".to_string());
        ToolEnv::with_probe(
            spawn.path().map(OsStr::to_os_string),
            Some(user.home.clone()),
            spawn.get("APPDATA").map(PathBuf::from),
            spawn.get("LOCALAPPDATA").map(PathBuf::from),
            probe,
        )
    }

    /// Tools from their parts: the children's `PATH`, the user's home, Windows' `APPDATA`
    /// and `LOCALAPPDATA`, and how to ask the login shell for its `PATH` (`None`: it gave
    /// none, asked again next time).
    pub fn from_parts(
        path: Option<OsString>,
        home: Option<PathBuf>,
        app_data: Option<PathBuf>,
        local_app_data: Option<PathBuf>,
        login: impl Fn() -> Option<String> + Send + Sync + 'static,
    ) -> ToolEnv {
        ToolEnv::with_probe(path, home, app_data, local_app_data, move || {
            login().ok_or_else(|| "the login shell gave no PATH".to_string())
        })
    }

    fn with_probe(
        path: Option<OsString>,
        home: Option<PathBuf>,
        app_data: Option<PathBuf>,
        local_app_data: Option<PathBuf>,
        probe: impl Fn() -> Result<String, String> + Send + Sync + 'static,
    ) -> ToolEnv {
        ToolEnv {
            path,
            home,
            app_data,
            local_app_data,
            login: Arc::new(LoginProbe {
                probe: Box::new(probe),
                state: Mutex::default(),
                asking: Mutex::new(()),
            }),
            cache: Arc::default(),
        }
    }

    /// The `PATH` the run's children inherit.
    pub fn path(&self) -> Option<&OsStr> {
        self.path.as_deref()
    }

    /// The login shell's `PATH`: asked on the first call (which may take as long as the
    /// probe's limit, so never on the app's setup thread), then remembered. A failure is
    /// not remembered: the next call asks again.
    pub fn login_path(&self) -> Option<String> {
        self.login_answer().ok()
    }

    /// [`ToolEnv::login_path`], or why the login shell's `PATH` is not known: the one
    /// answer a Mac server's [`super::login_env::LoginPath`] takes too, so a run whose shell
    /// answers asks it once.
    pub fn login_answer(&self) -> Result<String, String> {
        self.login.answer(false)
    }

    /// The absolute path of the `cli` executable: on unix the login shell's `PATH`, then the
    /// usual install folders (Antigravity's installer folder first); on Windows the install
    /// folders and npm's shims, then the given `PATH`. `None` when it is nowhere.
    #[cfg(unix)]
    pub fn discover_cli(&self, cli: CliKind) -> Option<String> {
        let home = self.home.as_deref();
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        // Asks the shell again once misses were forgotten (a folder added to the login
        // `PATH` since is then searched).
        let on_login = |name: &str| {
            let path = self.login.answer(true).ok()?;
            find_in_path(&path, name)
        };
        match cli {
            // The install folders are fallbacks for when the login shell didn't expose it
            // (unusual configs).
            CliKind::Claude => on_login("claude")
                .or_else(|| first_executable(&claude_unix_candidates(home)))
                .map(text),
            CliKind::Codex => on_login("codex")
                .or_else(|| first_executable(&codex_unix_candidates(home)))
                .map(text),
            // Only `agy`, never `antigravity` (that name is the IDE launcher). The installer's
            // `~/.local/bin/agy` comes before the login `$PATH`.
            CliKind::Antigravity => first_executable(&agy_unix_candidates(home))
                .or_else(|| on_login("agy"))
                .map(text),
        }
    }

    /// The absolute path of the `cli` executable. Windows: a GUI-launched `PATH` is
    /// unreliable, so the install folders come first: the native installer's
    /// (`~/.local/bin`, Claude's `~/.claude/local`), npm's global shims under `APPDATA` and
    /// `LOCALAPPDATA`, the nvm-for-windows shim for Codex and the Antigravity installer's
    /// folder; then a PATHEXT-style search of the given `PATH`. `None` when it is nowhere
    /// (callers then run the bare name, which `cmd.exe /C` resolves if it is on `PATH`).
    #[cfg(windows)]
    pub fn discover_cli(&self, cli: CliKind) -> Option<String> {
        let home = self.home.as_deref();
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let npm = |name: &str| -> Vec<PathBuf> {
            [&self.app_data, &self.local_app_data]
                .into_iter()
                .flatten()
                .map(|dir| dir.join("npm").join(name))
                .collect()
        };
        let (candidates, names) = match cli {
            CliKind::Claude => {
                let mut v = Vec::new();
                if let Some(h) = home {
                    v.push(h.join(".local").join("bin").join("claude.exe"));
                    v.push(h.join(".claude").join("local").join("claude.exe"));
                }
                v.extend(npm("claude.cmd"));
                (v, ["claude.cmd", "claude.exe", "claude.bat"])
            }
            CliKind::Codex => {
                let mut v = Vec::new();
                if let Some(h) = home {
                    v.push(h.join(".local").join("bin").join("codex.exe"));
                }
                v.extend(npm("codex.cmd"));
                // nvm-for-windows' shim (`/c/nvm4w/nodejs/codex` in a bash), in native form.
                v.push(PathBuf::from(r"C:\nvm4w\nodejs\codex.cmd"));
                (v, ["codex.cmd", "codex.exe", "codex.bat"])
            }
            // Only `agy`, never `antigravity` (that name is the IDE launcher).
            CliKind::Antigravity => (
                agy_windows_candidates(self.local_app_data.as_deref(), home),
                ["agy.exe", "agy.cmd", "agy.bat"],
            ),
        };
        if let Some(found) = first_executable(&candidates) {
            return Some(text(&found));
        }
        let path = self.path.as_ref()?;
        find_on_path_windows(&path.to_string_lossy(), &names).map(|p| text(&p))
    }

    /// [`ToolEnv::discover_cli`] through this value's cache: a hit is kept, a miss for
    /// [`DISCOVER_NONE_TTL`], so an install made mid-session is found without asking on
    /// every call.
    pub fn discover_cli_cached(&self, cli: CliKind) -> Option<String> {
        discover_cached_with(&self.cache, cli, std::time::Instant::now(), &|c| {
            self.discover_cli(c)
        })
    }

    /// Forget every remembered miss, so the next [`ToolEnv::discover_cli_cached`] asks again
    /// (an agent installed moments ago is then found), and on unix asks the login shell
    /// again (a folder added to its `PATH` since is then searched). Hits are kept; until
    /// the shell answers again, everything else keeps its last answer.
    pub fn forget_misses(&self) {
        drop_misses(&self.cache);
        self.login.state().stale = true;
    }

    /// The `keitora` CLI on the `PATH` a user's tools see: the login shell's on unix (a CLI
    /// the user installed is expected there), the given `PATH` on Windows.
    pub fn keitora_on_path(&self) -> Option<String> {
        #[cfg(unix)]
        let found = keitora_in_path(&self.login_path()?);
        #[cfg(windows)]
        let found = keitora_in_path(&self.path.as_ref()?.to_string_lossy());
        found.map(|p| p.to_string_lossy().into_owned())
    }

    /// The `PATH` herdr, its panes and a spawned CLI run with on unix: the login shell's
    /// `PATH`, then the usual extra folders (Homebrew, `/usr/local/bin`, `~/.local/bin`),
    /// then the given `PATH`, without duplicates. A Dock-launched app has only a short
    /// `PATH`, which would leave `gh`, `claude` and friends unfindable. Asks the login
    /// shell until it answers (see [`ToolEnv::login_path`]).
    pub fn unix_spawn_path(&self) -> Option<String> {
        let inherited = self.path.as_ref().map(|s| s.to_string_lossy());
        compose_spawn_path(
            &keitora_tasks::extra_path_dirs(self.home.as_deref()),
            self.login_path().as_deref(),
            inherited.as_deref(),
        )
    }
}

/// The login shell's `PATH`, asked as a Mac server asks it
/// ([`super::login_env::login_shell_env`]: the account's shell, else `SHELL`, else zsh, with
/// `SHELL` set to it in `env`; bounded), or why no shell answered.
#[cfg(unix)]
fn login_path_of(env: &[(OsString, OsString)]) -> Result<String, String> {
    use super::login_env::{account_shell, login_shell_env, shell_path, PROBE_LIMIT};
    let (shell, env) = login_shell_env(account_shell(), env)?;
    let path = shell_path(&shell, PROBE_LIMIT, &env)?;
    Ok(path.to_string_lossy().into_owned())
}

/// True if `p` is an existing regular file with any execute bit set (a directory
/// of that name is not).
#[cfg(unix)]
pub fn is_executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// True if `p` is an existing regular file. Windows has no execute bit.
#[cfg(windows)]
pub fn is_executable_file(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// First existing `dir\name` across a `;`-separated Windows `PATH`, trying each
/// `name` (PATHEXT-style: e.g. `foo.exe`, `foo.cmd`, `foo.bat`) within a dir before
/// moving on. Pure (takes the PATH string explicitly) so it is unit-testable
/// without touching the process environment. Shared by
/// [`ToolEnv::keitora_on_path`] and [`ToolEnv::discover_cli`] so their search semantics
/// can't drift.
#[cfg(windows)]
fn find_on_path_windows(path: &str, names: &[&str]) -> Option<PathBuf> {
    find_on_windows_path(path, names, false, is_executable_file)
}

/// [`find_on_path_windows`] for any caller, judged on text alone: the first `dir\name`
/// across a `;`-separated Windows `path` where `is_file` finds one, trying each of `names`
/// within a dir before moving on. Each entry is trimmed and loses one pair of surrounding
/// quotes (a quoted `PATH` entry is still searched). With `drive_only`, an entry that isn't
/// a drive path (`X:\` or `X:/`: `.`, a relative folder, `D:node`, a UNC share) is skipped,
/// so nothing in the folder a shell happens to start in is ever picked.
pub fn find_on_windows_path(
    path: &str,
    names: &[&str],
    drive_only: bool,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let is_drive = |e: &str| {
        let b = e.as_bytes();
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
    };
    path.split(';')
        .map(|e| {
            let e = e.trim();
            e.strip_prefix('"')
                .and_then(|e| e.strip_suffix('"'))
                .unwrap_or(e)
        })
        .filter(|e| !e.is_empty() && (!drive_only || is_drive(e)))
        .flat_map(|dir| names.iter().map(move |n| Path::new(dir).join(n)))
        .find(|cand| is_file(cand))
}

/// First executable named `name` in a colon-separated `path` list. `which`-style.
/// Unix-only (`:`-separated PATH); the Windows PATH search (`;` + PATHEXT) is
/// `find_on_path_windows`.
#[cfg(unix)]
fn find_in_path(path: &str, name: &str) -> Option<PathBuf> {
    path.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(name))
        .find(|cand| is_executable_file(cand))
}

/// Antigravity's (`agy`) state dir under `home`: `<home>/.gemini/antigravity-cli`
/// (its `settings.json`, `conversations/` and `brain/` live there).
pub fn agy_state_dir(home: &Path) -> PathBuf {
    home.join(".gemini").join("antigravity-cli")
}

/// `keitora` in a PATH list as this OS searches it: `;`-separated with `.exe`, `.cmd`
/// and `.bat` tried in each folder on Windows, `:`-separated elsewhere. Pure apart from
/// the file probes, for callers holding their own PATH.
pub fn keitora_in_path(path: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        find_on_path_windows(path, &["keitora.exe", "keitora.cmd", "keitora.bat"])
    }
    #[cfg(unix)]
    {
        find_in_path(path, "keitora")
    }
}

/// Well-known unix install locations for `claude`, in priority order: the
/// [`keitora_tasks::USUAL_TOOL_DIRS`], then `<home>/.local/bin` and Claude's own
/// `<home>/.claude/local`. A `None` home drops the last two.
#[cfg_attr(not(unix), allow(dead_code))]
fn claude_unix_candidates(home: Option<&Path>) -> Vec<PathBuf> {
    let mut v = usual_dirs_with("claude");
    if let Some(home) = home {
        v.push(home.join(".local/bin/claude"));
        v.push(home.join(".claude/local/claude"));
    }
    v
}

/// `name` in each of the [`keitora_tasks::USUAL_TOOL_DIRS`].
#[cfg_attr(not(unix), allow(dead_code))]
fn usual_dirs_with(name: &str) -> Vec<PathBuf> {
    keitora_tasks::USUAL_TOOL_DIRS
        .iter()
        .map(|d| Path::new(d).join(name))
        .collect()
}

/// unix install location for `agy`: `<home>/.local/bin/agy`. A `None` home gives an empty list.
#[cfg_attr(not(unix), allow(dead_code))]
fn agy_unix_candidates(home: Option<&Path>) -> Vec<PathBuf> {
    home.map(|h| vec![h.join(".local").join("bin").join("agy")])
        .unwrap_or_default()
}

/// Windows install locations for `agy`, in priority order: `<local_app_data>/agy/bin/agy.exe`
/// (the official installer, which does not update the PATH of running processes), then
/// `<home>/.local/bin/agy.exe`. A `None` input drops its entry.
#[cfg_attr(not(windows), allow(dead_code))]
fn agy_windows_candidates(local_app_data: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(lad) = local_app_data {
        v.push(lad.join("agy").join("bin").join("agy.exe"));
    }
    if let Some(h) = home {
        v.push(h.join(".local").join("bin").join("agy.exe"));
    }
    v
}

/// Well-known unix install locations for `codex`, in priority order: the
/// [`keitora_tasks::USUAL_TOOL_DIRS`], then `<home>/.local/bin`. A `None` home drops the last
/// entry.
#[cfg_attr(not(unix), allow(dead_code))]
fn codex_unix_candidates(home: Option<&Path>) -> Vec<PathBuf> {
    let mut v = usual_dirs_with("codex");
    if let Some(h) = home {
        v.push(h.join(".local/bin/codex"));
    }
    v
}

/// The first candidate that is an executable file ([`is_executable_file`]).
fn first_executable(cands: &[PathBuf]) -> Option<PathBuf> {
    cands.iter().find(|p| is_executable_file(p)).cloned()
}

type CliCache =
    std::sync::Mutex<std::collections::HashMap<CliKind, (std::time::Instant, Option<String>)>>;

/// How long a failed discovery is remembered before the probe runs again.
pub const DISCOVER_NONE_TTL: std::time::Duration = std::time::Duration::from_secs(30);

fn discover_cached_with(
    cache: &CliCache,
    cli: CliKind,
    now: std::time::Instant,
    probe: &dyn Fn(CliKind) -> Option<String>,
) -> Option<String> {
    {
        let map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, found)) = map.get(&cli) {
            match found {
                Some(_) => return found.clone(),
                None if now.saturating_duration_since(*at) < DISCOVER_NONE_TTL => return None,
                None => {}
            }
        }
    }
    let found = probe(cli);
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(cli, (now, found.clone()));
    found
}

fn drop_misses(cache: &CliCache) {
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, (_, found)| found.is_some());
}

/// True if `a` and `b` name the same path (on Windows case-insensitively and with
/// either separator, as its file system treats them). Lexical: no file-system access.
pub fn same_file_name(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
        norm(a) == norm(b)
    } else {
        a == b
    }
}

/// The `keitora` CLI shipped beside the running app executable `current_exe`. Prefers the
/// packaged sidecar `keitora-cli` (unambiguous); otherwise a dev-build `keitora` — but ONLY
/// when a sibling `keitora-app` is also present (on a pre-rename branch `keitora` is the GUI
/// app, not the CLI) and never the running executable itself. Names carry the platform exe
/// suffix. The canonical resolver: the Windows PATH mirror, the CLI installer and the session
/// hooks all go through it rather than re-deriving the guards. Pure apart from stat calls.
pub fn bundled_cli(current_exe: &Path) -> Option<PathBuf> {
    let dir = current_exe.parent()?;
    let exe = std::env::consts::EXE_SUFFIX;
    let usable = |p: &Path| is_executable_file(p) && !same_file_name(p, current_exe);
    let sidecar = dir.join(format!("keitora-cli{exe}"));
    if usable(&sidecar) {
        return Some(sidecar);
    }
    let dev = dir.join(format!("keitora{exe}"));
    // `is_file()` (not `exists()`) so a directory named `keitora-app` can't satisfy the marker.
    if usable(&dev) && dir.join(format!("keitora-app{exe}")).is_file() {
        return Some(dev);
    }
    None
}

/// True if the mirror at `dst` is missing or differs from `src` by length or modified time.
/// Stat-only (no hashing): [`mirror_file`] copies the source's modified time onto the copy,
/// so equal stats mean the copy came from this source. Unreadable `dst` → true; unreadable
/// `src` → false (nothing to refresh from).
pub fn mirror_is_stale(src: &Path, dst: &Path) -> bool {
    let Ok(d) = std::fs::metadata(dst) else {
        return true;
    };
    let Ok(s) = std::fs::metadata(src) else {
        return false;
    };
    if s.len() != d.len() {
        return true;
    }
    match (s.modified(), d.modified()) {
        (Ok(sm), Ok(dm)) => sm != dm,
        // modified-time unavailable on this fs → lengths matched, treat as fresh.
        _ => false,
    }
}

/// Copy `src` over `dst` without ever leaving a half-written `dst`: copy to a per-call unique
/// temp sibling (carrying `src`'s modified time), then rename it into place. Windows will not
/// replace an exe that is running, but it does let one be renamed, so on a failed rename the
/// old `dst` is moved aside first; leftovers from earlier moves are swept best-effort on the
/// next call. Creates `dst`'s parent dir. Calls within one process are serialized; another
/// process's in-flight files are protected by their unique names and the sweep's age floor.
pub fn mirror_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    static MIRROR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = MIRROR_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    mirror_file_unlocked(src, dst)
}

fn mirror_file_unlocked(src: &Path, dst: &Path) -> std::io::Result<()> {
    let ctx =
        |what: String, e: std::io::Error| std::io::Error::new(e.kind(), format!("{what}: {e}"));
    let dir = dst
        .parent()
        .ok_or_else(|| std::io::Error::other(format!("{} has no parent dir", dst.display())))?;
    let name = dst
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| std::io::Error::other(format!("{} has no file name", dst.display())))?;
    std::fs::create_dir_all(dir).map_err(|e| ctx(format!("creating {}", dir.display()), e))?;
    sweep_moved_aside(dir, &name, MOVED_ASIDE_MIN_AGE);
    let suffix = mirror_suffix();
    let tmp = dir.join(format!("{name}.refresh-{suffix}"));
    let copied = std::fs::copy(src, &tmp).and_then(|_| {
        let mtime = std::fs::metadata(src)?.modified()?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)?
            .set_modified(mtime)
    });
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&tmp);
        return Err(ctx(
            format!("copying {} -> {}", src.display(), tmp.display()),
            e,
        ));
    }
    if std::fs::rename(&tmp, dst).is_ok() {
        return Ok(());
    }
    let aside = dir.join(format!("{name}.old-{suffix}"));
    if let Err(e) = std::fs::rename(dst, &aside) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ctx(format!("moving {} aside", dst.display()), e));
    }
    if let Err(e) = std::fs::rename(&tmp, dst) {
        let _ = std::fs::rename(&aside, dst);
        let _ = std::fs::remove_file(&tmp);
        return Err(ctx(format!("replacing {}", dst.display()), e));
    }
    let _ = std::fs::remove_file(&aside); // still running → swept next time
    Ok(())
}

/// Moved-aside copies younger than this may belong to another process's in-flight
/// [`mirror_file`] (it renames back on a failed replace), so the sweep leaves them.
const MOVED_ASIDE_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// A temp-name suffix unique per [`mirror_file`] call: pid (across processes), a process-wide
/// counter (across calls in this process), and the clock's nanos (across pid reuse).
fn mirror_suffix() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{}-{seq}-{nanos}", std::process::id())
}

/// Best-effort removal of `<name>.old-*` files left in `dir` by [`mirror_file`], skipping any
/// modified within `min_age` (or whose age can't be read).
fn sweep_moved_aside(dir: &Path, name: &str, min_age: std::time::Duration) {
    let prefix = format!("{name}.old-");
    keitora_probe_counters::inc(keitora_probe_counters::Counter::DirRead);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(&prefix) {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age >= min_age);
        if old_enough {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Pure core of [`unix_spawn_path`]: the dirs of `login` (in the user's own order,
/// so their version-manager shims keep winning), then the `extra` dirs, then
/// `inherited`, without duplicates. `None` when all three are empty.
fn compose_spawn_path(
    extra: &[String],
    login: Option<&str>,
    inherited: Option<&str>,
) -> Option<String> {
    let mut dirs: Vec<String> = login
        .unwrap_or("")
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    dirs.extend(extra.iter().cloned());
    let path = keitora_tasks::prepend_path_dirs(&dirs, inherited);
    (!path.is_empty()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// A tools value with the given `PATH` (the login shell's too) and home, asking nothing
    /// of the process.
    fn given(path: Option<&Path>, home: &Path) -> ToolEnv {
        let p = path.map(|p| p.as_os_str().to_os_string());
        let login = p.clone().map(|p| p.to_string_lossy().into_owned());
        ToolEnv::from_parts(p, Some(home.to_path_buf()), None, None, move || {
            login.clone()
        })
    }

    #[test]
    fn discovery_reads_the_given_path_and_home_never_the_process() {
        let tmp = TempDir::new().unwrap();
        let bin = tmp.path().join("bin");
        let home = tmp.path().join("home");
        let local = home.join(".local").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        let claude = bin.join(if cfg!(windows) {
            "claude.cmd"
        } else {
            "claude"
        });
        mk_exe(&claude);
        let agy = local.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        mk_exe(&agy);
        let tools = given(Some(&bin), &home);
        let text = |p: &Path| Some(p.to_string_lossy().into_owned());
        assert_eq!(tools.discover_cli(CliKind::Claude), text(&claude));
        assert_eq!(tools.discover_cli(CliKind::Antigravity), text(&agy));
        // No PATH and an empty home: nothing, whatever the process's own PATH holds.
        let empty = tmp.path().join("empty");
        let bare = given(None, &empty);
        assert_eq!(bare.discover_cli(CliKind::Antigravity), None);
        assert_eq!(bare.keitora_on_path(), None);
    }

    #[test]
    fn forgetting_misses_finds_a_new_install_and_keeps_hits() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let local = home.join(".local").join("bin");
        std::fs::create_dir_all(&local).unwrap();
        let tools = given(None, &home);
        assert_eq!(tools.discover_cli_cached(CliKind::Antigravity), None);
        let agy = local.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        mk_exe(&agy);
        let clone = tools.clone();
        assert_eq!(
            clone.discover_cli_cached(CliKind::Antigravity),
            None,
            "a recent miss is remembered, by clones too"
        );
        tools.forget_misses();
        let found = Some(agy.to_string_lossy().into_owned());
        assert_eq!(clone.discover_cli_cached(CliKind::Antigravity), found);
        std::fs::remove_file(&agy).unwrap();
        tools.forget_misses();
        assert_eq!(tools.discover_cli_cached(CliKind::Antigravity), found);
    }

    #[test]
    fn the_login_shell_is_asked_once_across_clones() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let tools = ToolEnv::from_parts(None, None, None, None, move || {
            count.fetch_add(1, Ordering::SeqCst);
            Some("/x".into())
        });
        let clone = tools.clone();
        assert_eq!(asked.load(Ordering::SeqCst), 0, "not asked until wanted");
        assert_eq!(tools.login_path().as_deref(), Some("/x"));
        assert_eq!(clone.login_path().as_deref(), Some("/x"));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    /// A login probe answering `answers` in turn (then `None`), counting the asks.
    fn scripted(
        answers: Vec<Option<&'static str>>,
    ) -> (ToolEnv, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let tools = ToolEnv::from_parts(None, None, None, None, move || {
            let n = count.fetch_add(1, Ordering::SeqCst);
            answers.get(n).copied().flatten().map(str::to_string)
        });
        (tools, asked)
    }

    #[test]
    fn a_failed_login_answer_is_asked_again_and_a_success_is_kept() {
        use std::sync::atomic::Ordering;
        let (tools, asked) = scripted(vec![None, None]);
        assert_eq!(tools.login_path(), None);
        assert!(tools.login_answer().is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 2, "the failure was not kept");
        // The second ask answered: kept from here on.
        let (tools, asked) = scripted(vec![None, Some("/x")]);
        assert_eq!(tools.login_path(), None);
        assert_eq!(tools.login_path().as_deref(), Some("/x"));
        assert_eq!(tools.clone().login_path().as_deref(), Some("/x"));
        assert_eq!(
            tools.unix_spawn_path().map(|p| p.starts_with("/x:")),
            Some(true)
        );
        assert_eq!(asked.load(Ordering::SeqCst), 2, "a success is reused");
    }

    #[test]
    fn forgetting_misses_has_discovery_ask_the_login_shell_again() {
        use std::sync::atomic::Ordering;
        let (tools, asked) = scripted(vec![Some("/old"), Some("/new"), None]);
        assert_eq!(tools.login.answer(true).as_deref(), Ok("/old"));
        assert_eq!(tools.login.answer(true).as_deref(), Ok("/old"));
        assert_eq!(
            asked.load(Ordering::SeqCst),
            1,
            "not asked again before a forget"
        );
        tools.forget_misses();
        assert_eq!(
            tools.login_path().as_deref(),
            Some("/old"),
            "everything but discovery keeps the last answer"
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(tools.login.answer(true).as_deref(), Ok("/new"));
        assert_eq!(tools.login_path().as_deref(), Some("/new"));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        // A refresh that fails keeps the last answer, and is tried again on the next need.
        tools.forget_misses();
        assert_eq!(tools.login.answer(true).as_deref(), Ok("/new"));
        assert_eq!(tools.login.answer(true).as_deref(), Ok("/new"));
        assert_eq!(asked.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn one_login_probe_runs_at_a_time() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (running, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (r, m) = (Arc::clone(&running), Arc::clone(&most));
        let tools = ToolEnv::from_parts(None, None, None, None, move || {
            let now = r.fetch_add(1, Ordering::SeqCst) + 1;
            m.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            r.fetch_sub(1, Ordering::SeqCst);
            None
        });
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let tools = tools.clone();
                std::thread::spawn(move || tools.login_path())
            })
            .collect();
        for t in threads {
            assert_eq!(t.join().unwrap(), None);
        }
        assert_eq!(most.load(Ordering::SeqCst), 1);
    }

    /// A CLI in a folder the login shell's `PATH` gained after launch is found once misses
    /// are forgotten.
    #[cfg(unix)]
    #[test]
    fn a_cli_on_a_login_path_added_since_is_found_after_forgetting_misses() {
        let tmp = TempDir::new().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        let codex = new.join("codex");
        mk_exe(&codex);
        let answers = Mutex::new(vec![
            new.to_string_lossy().into_owned(),
            old.to_string_lossy().into_owned(),
        ]);
        let home = tmp.path().join("home");
        let tools = ToolEnv::from_parts(None, Some(home), None, None, move || {
            answers.lock().unwrap().pop()
        });
        if tools.discover_cli_cached(CliKind::Codex).is_some() {
            return; // this machine has one in the usual folders: nothing to tell apart
        }
        tools.forget_misses();
        assert_eq!(
            tools.discover_cli_cached(CliKind::Codex),
            Some(codex.to_string_lossy().into_owned())
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_spawn_path_puts_the_login_path_first_then_the_extras_then_the_given_one() {
        let tools = ToolEnv::from_parts(
            Some("/bin:/login/bin".into()),
            Some(PathBuf::from("/home/u")),
            None,
            None,
            || Some("/login/bin".into()),
        );
        assert_eq!(
            tools.unix_spawn_path().as_deref(),
            Some("/login/bin:/opt/homebrew/bin:/usr/local/bin:/home/u/.local/bin:/bin")
        );
    }

    #[test]
    fn a_run_s_tools_take_its_path_and_profile() {
        let spawn = SpawnEnv::new(vec![("PATH".into(), "/given".into())]);
        let user = UserDirs {
            home: PathBuf::from("/home/u"),
            claude_config: PathBuf::from("/home/u/.claude"),
            codex_home: PathBuf::from("/home/u/.codex"),
            antigravity_config: None,
            ubt_log: None,
        };
        let tools = ToolEnv::new(&spawn, &user);
        assert_eq!(tools.path(), Some(OsStr::new("/given")));
        assert_eq!(tools.home.as_deref(), Some(Path::new("/home/u")));
    }

    #[test]
    fn codex_unix_candidates_order_and_home() {
        let with = codex_unix_candidates(Some(Path::new("/home/u")));
        assert_eq!(
            with,
            vec![
                PathBuf::from("/opt/homebrew/bin/codex"),
                PathBuf::from("/usr/local/bin/codex"),
                PathBuf::from("/home/u/.local/bin/codex"),
            ]
        );
        assert_eq!(codex_unix_candidates(None).len(), 2);
    }

    #[test]
    fn agy_unix_candidates_is_home_local_bin() {
        assert_eq!(
            agy_unix_candidates(Some(Path::new("/home/u"))),
            vec![Path::new("/home/u").join(".local").join("bin").join("agy")]
        );
        assert!(agy_unix_candidates(None).is_empty());
    }

    #[test]
    fn agy_windows_candidates_prefers_localappdata_then_home() {
        let lad = Path::new("C:/Users/x/AppData/Local");
        let home = Path::new("C:/Users/x");
        let lad_exe = lad.join("agy").join("bin").join("agy.exe");
        let home_exe = home.join(".local").join("bin").join("agy.exe");
        assert_eq!(
            agy_windows_candidates(Some(lad), Some(home)),
            vec![lad_exe.clone(), home_exe.clone()]
        );
        assert_eq!(agy_windows_candidates(Some(lad), None), vec![lad_exe]);
        assert_eq!(agy_windows_candidates(None, Some(home)), vec![home_exe]);
        assert!(agy_windows_candidates(None, None).is_empty());
    }

    #[test]
    fn agy_candidates_never_name_the_ide_launcher() {
        let home = Path::new("/home/u");
        let all = agy_unix_candidates(Some(home))
            .into_iter()
            .chain(agy_windows_candidates(Some(Path::new("/lad")), Some(home)));
        for c in all {
            let name = c.file_name().unwrap().to_string_lossy().into_owned();
            assert!(
                name != "antigravity" && name != "antigravity.exe",
                "IDE launcher candidate {c:?}"
            );
            assert!(
                name == "agy" || name == "agy.exe",
                "unexpected candidate {c:?}"
            );
        }
    }

    #[test]
    fn first_executable_picks_first_match() {
        let tmp = TempDir::new().unwrap();
        let cands: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| tmp.path().join(n)).collect();
        assert_eq!(first_executable(&cands), None);
        mk_exe(&cands[2]);
        mk_exe(&cands[1]);
        assert_eq!(first_executable(&cands), Some(cands[1].clone()));
    }

    #[test]
    fn claude_unix_candidates_order_and_home() {
        assert_eq!(
            claude_unix_candidates(Some(Path::new("/home/u"))),
            vec![
                PathBuf::from("/opt/homebrew/bin/claude"),
                PathBuf::from("/usr/local/bin/claude"),
                Path::new("/home/u").join(".local/bin/claude"),
                Path::new("/home/u").join(".claude/local/claude"),
            ]
        );
        assert_eq!(claude_unix_candidates(None).len(), 2);
    }

    #[test]
    fn invalidating_misses_reprobes_misses_and_keeps_hits() {
        use std::cell::Cell;
        use std::time::Instant;
        let cache = CliCache::default();
        let now = Instant::now();
        let calls = Cell::new(0);
        let probe = |c: CliKind| {
            calls.set(calls.get() + 1);
            (c == CliKind::Codex).then(|| "/x/codex".to_string())
        };
        assert_eq!(
            discover_cached_with(&cache, CliKind::Antigravity, now, &probe),
            None
        );
        assert!(discover_cached_with(&cache, CliKind::Codex, now, &probe).is_some());
        assert_eq!(calls.get(), 2);

        // Within the miss TTL, nothing is probed again.
        discover_cached_with(&cache, CliKind::Antigravity, now, &probe);
        assert_eq!(calls.get(), 2);

        drop_misses(&cache);
        let found = |_c: CliKind| {
            calls.set(calls.get() + 1);
            Some("/x/agy".to_string())
        };
        assert_eq!(
            discover_cached_with(&cache, CliKind::Antigravity, now, &found).as_deref(),
            Some("/x/agy"),
            "a dropped miss is probed again"
        );
        assert_eq!(
            discover_cached_with(&cache, CliKind::Codex, now, &found).as_deref(),
            Some("/x/codex"),
            "a hit survives invalidation"
        );
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn discover_cli_cached_caches_some_and_expires_none() {
        use std::cell::Cell;
        use std::time::{Duration, Instant};
        let cache = CliCache::default();
        let base = Instant::now();

        // A miss is remembered for the TTL, then re-probed.
        let calls = Cell::new(0);
        let missing = |_c: CliKind| {
            calls.set(calls.get() + 1);
            None
        };
        assert_eq!(
            discover_cached_with(&cache, CliKind::Codex, base, &missing),
            None
        );
        let soon = base + Duration::from_secs(10);
        assert_eq!(
            discover_cached_with(&cache, CliKind::Codex, soon, &missing),
            None
        );
        assert_eq!(calls.get(), 1);
        let later = base + Duration::from_secs(31);
        assert_eq!(
            discover_cached_with(&cache, CliKind::Codex, later, &missing),
            None
        );
        assert_eq!(calls.get(), 2);

        // A hit is kept for good, whatever the clock says.
        let found = |_c: CliKind| {
            calls.set(calls.get() + 1);
            Some("/x/codex".to_string())
        };
        let expired = later + Duration::from_secs(31);
        let got = discover_cached_with(&cache, CliKind::Codex, expired, &found);
        assert_eq!(got.as_deref(), Some("/x/codex"));
        assert_eq!(calls.get(), 3);
        let far = expired + Duration::from_secs(3600);
        let again = discover_cached_with(&cache, CliKind::Codex, far, &missing);
        assert_eq!(again.as_deref(), Some("/x/codex"));
        assert_eq!(calls.get(), 3);

        // Other CLIs have their own slot.
        assert_eq!(
            discover_cached_with(&cache, CliKind::Claude, far, &missing),
            None
        );
        assert_eq!(calls.get(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn keitora_on_path_reads_the_login_path() {
        let tmp = TempDir::new().unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = format!("/nonexistent-dir:{}", bin.display());
        let tools = ToolEnv::from_parts(None, None, None, None, move || Some(path.clone()));
        assert_eq!(tools.keitora_on_path(), None);
        mk_exe(&bin.join("keitora"));
        assert_eq!(
            tools.keitora_on_path(),
            Some(bin.join("keitora").to_string_lossy().into_owned())
        );
        let none = ToolEnv::from_parts(None, None, None, None, || None);
        assert_eq!(none.keitora_on_path(), None);
    }

    #[cfg(unix)]
    #[test]
    fn find_in_path_returns_first_executable_match() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let bin1 = tmp.path().join("bin1");
        let bin2 = tmp.path().join("bin2");
        std::fs::create_dir_all(&bin1).unwrap();
        std::fs::create_dir_all(&bin2).unwrap();

        // A non-executable claude in bin1 must be skipped; the executable in bin2 wins.
        std::fs::write(bin1.join("claude"), b"#!/bin/sh\n").unwrap();
        let exe = bin2.join("claude");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = format!("{}:{}", bin1.display(), bin2.display());
        assert_eq!(find_in_path(&path, "claude"), Some(exe));
        // Empty path segments are ignored; a missing name yields None.
        assert_eq!(find_in_path("::", "claude"), None);
    }

    #[cfg(unix)]
    #[test]
    fn executable_predicate_rejects_a_directory_and_a_plain_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("herdr");
        std::fs::create_dir_all(&dir).unwrap();
        let plain = tmp.path().join("plain");
        std::fs::write(&plain, b"x").unwrap();
        let exe = tmp.path().join("exe");
        std::fs::write(&exe, b"x").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!is_executable_file(&dir));
        assert!(!is_executable_file(&plain));
        assert!(is_executable_file(&exe));
    }

    #[cfg(unix)]
    #[test]
    fn compose_spawn_path_orders_login_extra_inherited_without_duplicates() {
        let extra = vec!["/opt/homebrew/bin".to_string(), "/usr/bin".to_string()];
        // The user's shims lead their login PATH and must stay ahead of Homebrew.
        let got = compose_spawn_path(
            &extra,
            Some("/u/.asdf/shims:/usr/bin:/opt/homebrew/bin:/login/bin"),
            Some("/bin:/login/bin"),
        );
        assert_eq!(
            got.as_deref(),
            Some("/u/.asdf/shims:/usr/bin:/opt/homebrew/bin:/login/bin:/bin")
        );
        // An extra dir the login PATH lacks follows it, ahead of the process PATH.
        let got = compose_spawn_path(&extra, Some("/login/bin"), Some("/bin"));
        assert_eq!(
            got.as_deref(),
            Some("/login/bin:/opt/homebrew/bin:/usr/bin:/bin")
        );
        assert_eq!(
            compose_spawn_path(&extra, None, None).as_deref(),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(compose_spawn_path(&[], None, None), None);
        assert_eq!(compose_spawn_path(&[], Some("::"), Some("")), None);
    }

    // Windows binary resolution, shared by `keitora_on_path` and `discover_cli`.
    #[cfg(windows)]
    #[test]
    fn is_executable_file_windows_is_any_regular_file() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("keitora.exe");
        std::fs::write(&f, b"MZ").unwrap();
        assert!(
            is_executable_file(&f),
            "an existing regular file is runnable"
        );
        assert!(
            !is_executable_file(&tmp.path().join("missing.exe")),
            "a missing file is not runnable"
        );
        assert!(
            !is_executable_file(tmp.path()),
            "a directory is not a runnable file"
        );
    }

    #[cfg(windows)]
    #[test]
    fn find_on_path_windows_dir_then_ext_order() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let path = format!("{};{}", a.display(), b.display());
        let names = ["claude.cmd", "claude.exe", "claude.bat"];

        // Match only in the second dir → found there.
        std::fs::write(b.join("claude.cmd"), b"@echo off").unwrap();
        assert_eq!(
            find_on_path_windows(&path, &names),
            Some(b.join("claude.cmd"))
        );

        // A match in the first dir wins, regardless of its extension rank.
        std::fs::write(a.join("claude.exe"), b"MZ").unwrap();
        assert_eq!(
            find_on_path_windows(&path, &names),
            Some(a.join("claude.exe")),
            "the first PATH dir with any matching name wins"
        );

        // Empty segments ignored; no match → None.
        assert_eq!(find_on_path_windows(";;", &names), None);
    }

    /// Quoted entries are searched; with `drive_only` a relative entry (`.`, `..\bin`,
    /// `D:node`) or a share is skipped, and the first drive entry holding a name wins.
    #[test]
    fn find_on_windows_path_unquotes_and_skips_relative_entries() {
        let files = [
            Path::new(r"D:\node\").join("npm.cmd"),
            Path::new(r"C:\other").join("npm.exe"),
            Path::new(r"C:\Program Files\nodejs").join("npm.cmd"),
            Path::new(".").join("npm.cmd"),
            Path::new("D:node").join("npm.cmd"),
            Path::new(r"\\srv\share").join("npm.cmd"),
        ];
        let is_file = |p: &Path| files.iter().any(|f| f == p);
        let names = ["npm.cmd", "npm.exe"];
        let find = |path: &str| find_on_windows_path(path, &names, true, is_file);
        assert_eq!(
            find(r".;C:\Windows;D:\node\;C:\other"),
            Some(files[0].clone())
        );
        assert_eq!(find(r";.;..\bin;C:\other"), Some(files[1].clone()));
        assert_eq!(
            find(r#".;"C:\Program Files\nodejs";C:\other"#),
            Some(files[2].clone())
        );
        for relative in [".", "", "D:node", r"\\srv\share"] {
            assert_eq!(find(relative), None, "{relative}");
        }
        // Without `drive_only` a relative entry is searched, as discovery always has.
        assert_eq!(
            find_on_windows_path(".", &names, false, is_file),
            Some(files[3].clone())
        );
    }

    fn named(dir: &Path, name: &str) -> PathBuf {
        dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }

    /// Write an executable stand-in (exec bit set on unix).
    fn mk_exe(p: &Path) {
        std::fs::write(p, b"bin").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Give `p` a distinct, fixed modified time so staleness is deterministic.
    fn set_mtime(p: &Path, secs: u64) {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        std::fs::OpenOptions::new()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    // Prefer the bundled `keitora-cli`, fall back to a dev `keitora` ONLY behind the
    // `keitora-app` rename guard, and never hand out the running exe.
    #[test]
    fn bundled_cli_prefers_sidecar_then_guarded_dev() {
        let tmp = TempDir::new().unwrap();
        let d = tmp.path();
        let app = named(d, "keitora-app");
        mk_exe(&app);
        // No CLI beside the app -> nothing.
        assert_eq!(bundled_cli(&app), None);
        // A bare dev `keitora` is trusted only with the `keitora-app` marker present (it is).
        let dev = named(d, "keitora");
        mk_exe(&dev);
        assert_eq!(bundled_cli(&app), Some(dev.clone()));
        // The packaged sidecar wins over the dev build when both exist.
        let sidecar = named(d, "keitora-cli");
        mk_exe(&sidecar);
        assert_eq!(bundled_cli(&app), Some(sidecar));
    }

    #[test]
    fn bundled_cli_rejects_unmarked_dev_build_and_the_running_exe() {
        let tmp = TempDir::new().unwrap();
        let d = tmp.path();
        // Pre-rename build: the GUI itself is `keitora`, with no marker and no CLI beside it.
        let gui = named(d, "keitora");
        mk_exe(&gui);
        assert_eq!(bundled_cli(&gui), None);
        // Even with a marker, the running exe is never returned as the CLI.
        mk_exe(&named(d, "keitora-app"));
        assert_eq!(bundled_cli(&gui), None);
        // A non-executable sidecar is ignored on unix (it would fail the hook guard).
        // Its own dir, so the marked dev `keitora` above can't be picked up as the fallback.
        #[cfg(unix)]
        {
            let tmp2 = TempDir::new().unwrap();
            let d2 = tmp2.path();
            let other = named(d2, "other-app");
            std::fs::write(named(d2, "keitora-cli"), b"cli").unwrap();
            assert_eq!(bundled_cli(&other), None);
        }
    }

    #[test]
    fn mirror_is_stale_on_missing_or_size_change() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("keitora-cli.exe");
        let dst = tmp.path().join("keitora.exe");
        std::fs::write(&src, b"MZ-v1").unwrap();
        // dst missing -> stale.
        assert!(mirror_is_stale(&src, &dst));
        // identical copy -> fresh.
        std::fs::copy(&src, &dst).unwrap();
        set_mtime(&src, 1_000_000_000);
        set_mtime(&dst, 1_000_000_000);
        assert!(!mirror_is_stale(&src, &dst));
        // same length, different mtime -> stale.
        set_mtime(&src, 2_000_000_000);
        assert!(mirror_is_stale(&src, &dst));
        // different length -> stale.
        std::fs::write(&src, b"MZ-version-two-longer").unwrap();
        assert!(mirror_is_stale(&src, &dst));
        // unreadable src with a dst present -> nothing to refresh from.
        assert!(!mirror_is_stale(&tmp.path().join("missing.exe"), &dst));
    }

    #[test]
    fn mirror_file_carries_mtime_and_leaves_no_temp_files() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src.exe");
        let dst = tmp.path().join("bin").join("keitora.exe");
        std::fs::write(&src, b"V1").unwrap();
        set_mtime(&src, 1_500_000_000);
        // Creates the parent dir, copies, and the copy reads as fresh.
        mirror_file(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"V1");
        assert!(!mirror_is_stale(&src, &dst));
        // Replaces a stale copy of the same length (mtime only).
        std::fs::write(&src, b"V2").unwrap();
        set_mtime(&src, 1_600_000_000);
        assert!(mirror_is_stale(&src, &dst));
        mirror_file(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"V2");
        let names: Vec<_> = std::fs::read_dir(dst.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("keitora.exe")]);
    }

    #[test]
    fn mirror_file_sweeps_leftover_moved_aside_copies() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src.exe");
        let dst = tmp.path().join("keitora.exe");
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dst, b"old").unwrap();
        let leftover = tmp.path().join("keitora.exe.old-1234");
        std::fs::write(&leftover, b"older").unwrap();
        set_mtime(&leftover, 1_000_000_000);
        mirror_file(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"new");
        assert!(!leftover.exists());
    }

    #[test]
    fn mirror_sweep_spares_recent_moved_aside_copies() {
        // A fresh `.old-*` may be another process's in-flight move-aside: keep it.
        let tmp = TempDir::new().unwrap();
        let fresh = tmp.path().join("keitora.exe.old-99-0-1");
        let stale = tmp.path().join("keitora.exe.old-98-0-1");
        let unrelated = tmp.path().join("other.exe.old-1");
        for p in [&fresh, &stale, &unrelated] {
            std::fs::write(p, b"x").unwrap();
        }
        set_mtime(&stale, 1_000_000_000);
        set_mtime(&unrelated, 1_000_000_000);
        sweep_moved_aside(tmp.path(), "keitora.exe", MOVED_ASIDE_MIN_AGE);
        assert!(fresh.exists());
        assert!(!stale.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn mirror_suffix_is_unique_per_call() {
        let a = mirror_suffix();
        let b = mirror_suffix();
        assert_ne!(a, b);
        assert!(a.starts_with(&format!("{}-", std::process::id())));
    }

    #[test]
    fn mirror_file_concurrent_calls_in_one_process_all_succeed() {
        let tmp = TempDir::new().unwrap();
        let dst = tmp.path().join("bin").join("keitora.exe");
        let srcs: Vec<_> = (0..8)
            .map(|i| {
                let p = tmp.path().join(format!("src{i}.exe"));
                std::fs::write(&p, format!("V{i}")).unwrap();
                p
            })
            .collect();
        std::thread::scope(|s| {
            for src in &srcs {
                let dst = &dst;
                s.spawn(move || mirror_file(src, dst).unwrap());
            }
        });
        let body = std::fs::read_to_string(&dst).unwrap();
        assert!(body.starts_with('V'));
        let names: Vec<_> = std::fs::read_dir(dst.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("keitora.exe")]);
    }
}
