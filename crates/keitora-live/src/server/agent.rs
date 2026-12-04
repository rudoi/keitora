//! The user's own agent CLIs on the home's server: which may run ([`vet_live_agent`],
//! [`check_live_agent_path`], outside [`live_agent_forbidden`]), the exact tail each takes
//! ([`live_tail_ok`]), and the `PATH` an agent pane gets ([`agent_pane_path`], the managed
//! `keitora` CLI's folder first through [`CliDir`]).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use keitora_core::run::DataLayout;
use keitora_tasks::CliKind;

use crate::server::herdr::{is_under, normalize_path};
use crate::server::lifecycle::{refused, ServerError};
use crate::server::platform;

/// Which system's rules an agent's path, name and pane `PATH` are judged by. Both sets build
/// on every system, so each one's tests run everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Windows,
    Unix,
}

impl Flavor {
    /// The rules this build runs with ([`platform::current`]'s).
    pub(crate) fn host() -> Flavor {
        platform::current().flavor()
    }

    /// What separates the entries of a `PATH`.
    pub(crate) fn path_sep(self) -> char {
        match self {
            Flavor::Windows => ';',
            Flavor::Unix => ':',
        }
    }
}

/// Characters a Unix agent path may not hold, besides every control character: the typed
/// line quotes the path in `'`, fish reads `\` inside those quotes, and the two separators
/// end a line for some readers.
const UNIX_PATH_BAD: [char; 4] = ['\'', '\\', '\u{2028}', '\u{2029}'];

/// Characters a Unix `PATH` entry of a pane may not hold, besides every control character: a
/// login shell's startup files hand the whole `PATH` to `eval` inside `"` (macOS does, with
/// `path_helper`), where these would run as a command or end the text.
const UNIX_ENTRY_BAD: [char; 5] = ['"', '$', '`', '\\', '\''];

/// Whether `entry` can stand in a pane's `PATH` by `flavor`: on Unix an absolute folder no
/// shell reads anything into. (An empty entry would be the current folder.)
fn path_entry_ok(flavor: Flavor, entry: &str) -> bool {
    match flavor {
        Flavor::Windows => !entry.is_empty(),
        Flavor::Unix => {
            entry.starts_with('/')
                && !entry
                    .chars()
                    .any(|c| c == ':' || UNIX_ENTRY_BAD.contains(&c) || c.is_control())
        }
    }
}

/// A `PATH` entry as it compares with another: as Windows compares paths, or without case.
fn path_entry_key(flavor: Flavor, entry: &str) -> String {
    match flavor {
        Flavor::Windows => normalize_path(entry),
        Flavor::Unix => keitora_tasks::path_key::normalize_path(entry, false, true),
    }
}

/// Characters cmd.exe treats specially; an agent path holding one is refused.
pub const AGENT_METACHARS: [char; 10] = ['"', '%', '^', '&', '|', '<', '>', '!', '(', ')'];

/// The longest resume id a typed agent run carries.
pub const RESUME_ID_MAX: usize = 64;

/// Whether a path is `X:\…` (a drive path), judged on its text.
pub(crate) fn is_drive_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && &b[1..3] == br":\"
}

/// Whether `p` is a plain absolute `X:\…` folder path with no `.` or `..` part: the only
/// folders a live home's panes open in (a UNC path is not one).
pub fn is_plain_drive_dir(p: &Path) -> bool {
    let s = p.to_string_lossy();
    is_drive_path(&normalize_path(&s)) && !has_relative_part(&s)
}

/// The live CLIs a lane may run: each one's stem, the file name less `.exe`, `.cmd` or
/// `.bat`.
pub const LIVE_AGENT_STEMS: [&str; 3] = ["claude", "codex", "agy"];

/// The folders no live agent may lie in: the one set both vets of a live agent, the
/// backend's launcher and the terminal server ([`vet_live_agent`]), compare it against. They
/// are the run's data folder `data_dir` with its server's folder, the bundled herdr's folder
/// (`herdr_bin`'s), the app's own folder (`app_dir`), and the user's Keitora and herdr homes
/// under `user_home`. The agent CLIs' own homes (`~/.claude`, `~/.codex`, `CODEX_HOME`,
/// `CLAUDE_CONFIG_DIR`) are not on it: that is where a real CLI may be installed
/// (`~/.claude/local/claude.exe`).
pub fn live_agent_forbidden(
    data_dir: &Path,
    herdr_bin: Option<&Path>,
    app_dir: Option<&Path>,
    user_home: Option<&Path>,
) -> Vec<PathBuf> {
    live_agent_forbidden_in(Flavor::host(), data_dir, herdr_bin, app_dir, user_home)
}

/// [`live_agent_forbidden`] by `flavor`: on Unix the whole `.app` bundle around `app_dir` is
/// on it too.
fn live_agent_forbidden_in(
    flavor: Flavor,
    data_dir: &Path,
    herdr_bin: Option<&Path>,
    app_dir: Option<&Path>,
    user_home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut forbidden = vec![DataLayout::new(data_dir).root, data_dir.to_path_buf()];
    if flavor == Flavor::Unix {
        let bundle = app_dir.and_then(|d| {
            d.ancestors()
                .find(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        });
        forbidden.extend(bundle.map(Path::to_path_buf));
    }
    forbidden.extend(herdr_bin.and_then(Path::parent).map(Path::to_path_buf));
    forbidden.extend(app_dir.map(Path::to_path_buf));
    if let Some(home) = user_home {
        forbidden.push(home.join(".keitora"));
        forbidden.push(home.join(".herdr"));
    }
    forbidden
}

/// What a home needs to run the user's own agent CLI, for its vetting: the folders no live
/// agent may run from, and the server's own `PATH`, which an agent pane's `PATH` extends.
/// With it, an agent update pane may open in the user's home (`update_home`).
#[derive(Debug, Clone)]
pub struct LiveAgents {
    pub(crate) forbidden: Vec<PathBuf>,
    /// The server's own `PATH`, as the process has it (UTF-8 or not).
    pub(crate) server_path: Option<OsString>,
    /// The user's home, the one folder outside the lanes a pane may open in: a plain shell
    /// for an agent CLI's update ([`crate::server::Server::create`]).
    pub(crate) update_home: Option<PathBuf>,
}

impl LiveAgents {
    /// The folders a live agent may not lie in.
    pub fn forbidden(&self) -> &[PathBuf] {
        &self.forbidden
    }
}

/// The folder of the installed Keitora's managed `keitora` CLI copy, put first on every
/// pane's `PATH` so `keitora` runs in Keitora's terminals. `lookup` runs once, at the first create that gets past its checks (it may refresh the
/// copy), and its answer is kept for the server's life. A lookup that finds no usable folder
/// (`None`, not a folder a pane may open in, or one that can't stand in a `PATH`) leaves every pane's `PATH` as it
/// would be without it, and the pane still opens.
#[derive(Clone)]
pub struct CliDir {
    lookup: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    found: Arc<std::sync::OnceLock<Option<String>>>,
}

impl CliDir {
    /// A folder looked up by `lookup`, once.
    pub fn new(lookup: impl Fn() -> Option<PathBuf> + Send + Sync + 'static) -> CliDir {
        CliDir {
            lookup: Arc::new(lookup),
            found: Arc::default(),
        }
    }

    /// The folder, looked up on the first call.
    pub(crate) fn get(&self) -> Option<&str> {
        self.found
            .get_or_init(|| {
                let dir = (self.lookup)()?;
                cli_folder(platform::current(), &dir)
            })
            .as_deref()
    }
}

/// `dir` as a managed CLI folder's text, when `rules` let a pane's `PATH` start with it.
fn cli_folder(rules: &dyn platform::PlatformRules, dir: &Path) -> Option<String> {
    let flavor = rules.flavor();
    let usable = rules.is_lane(dir) && !dir.to_string_lossy().contains(flavor.path_sep());
    let s = usable.then(|| dir.to_str()).flatten()?;
    path_entry_ok(flavor, s).then(|| s.to_string())
}

impl std::fmt::Debug for CliDir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CliDir(..)")
    }
}

/// What follows the quoted agent path in a `pane run`: the pane's shell ends when the agent
/// does, so a dead agent is a closed pane, never a bare prompt that still looks live. A fixed
/// suffix the server appends, never caller text.
pub const AGENT_EXIT_SUFFIX: &str = " & exit";

/// What comes before the quoted agent path in a Mac's `pane run`: the agent takes the shell's
/// place, so the pane ends when the agent does.
pub const AGENT_EXEC_PREFIX: &str = "exec ";

/// A shell the Mac's typed line is written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentShell {
    Zsh,
    Bash,
    Fish,
}

impl AgentShell {
    /// The shell at `path`, by its file name (less the `-` of a login shell).
    pub fn of(path: &Path) -> Option<AgentShell> {
        let name = path.file_name()?.to_str()?;
        match name.strip_prefix('-').unwrap_or(name) {
            "zsh" => Some(AgentShell::Zsh),
            "bash" => Some(AgentShell::Bash),
            "fish" => Some(AgentShell::Fish),
            _ => None,
        }
    }
}

/// Whether the pane shell `shell` starts an agent, or why not.
pub(crate) fn unix_agent_shell(shell: &Path) -> Result<AgentShell, String> {
    AgentShell::of(shell).ok_or_else(|| {
        let name = shell.file_name().unwrap_or(shell.as_os_str());
        format!(
            "the pane's shell {} can't start an agent: set your login shell to zsh, bash or fish",
            name.to_string_lossy()
        )
    })
}

/// Whether the environment `vars` a shell starts with says UTF-8: the first of `LC_ALL`,
/// `LC_CTYPE` and `LANG` that is set decides.
pub(crate) fn says_utf8(vars: &[(OsString, OsString)]) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|want| {
            vars.iter()
                .find(|(k, v)| k == want && !v.is_empty())
                .and_then(|(_, v)| v.to_str())
        })
        .is_some_and(|v| {
            let v = v.to_ascii_lowercase();
            v.ends_with("utf-8") || v.ends_with("utf8")
        })
}

/// Whether `word` can follow an agent's path on a typed line: letters, digits, `_`, `.`, `=`
/// and `-` only, and no `=` first (zsh looks a program up for it).
fn tail_word_ok(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with('=')
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.=-".contains(&b))
}

/// The line that runs the agent at `path` with the words of `tail` in zsh, bash or fish:
/// `exec '<path>'`, then each word after one space. Nothing is escaped: a path or a word any
/// of the three could read as more than itself is refused.
pub fn unix_run_line(path: &str, tail: &[&str]) -> Result<String, String> {
    plain_unix_text(path)?;
    if let Some(bad) = tail.iter().find(|w| !tail_word_ok(w)) {
        return Err(format!("`{bad}` can't follow an agent's path"));
    }
    let mut line = format!("{AGENT_EXEC_PREFIX}'{path}'");
    for word in tail {
        line.push(' ');
        line.push_str(word);
    }
    Ok(line)
}

/// Whether `line` is one [`unix_run_line`] makes for a live CLI's own grammar
/// ([`live_tail_ok`]), byte for byte.
pub(crate) fn is_unix_run_line(line: &str) -> bool {
    let parts = line
        .strip_prefix(AGENT_EXEC_PREFIX)
        .and_then(|l| l.strip_prefix('\''))
        .and_then(|l| l.split_once('\''));
    let Some((path, rest)) = parts else {
        return false;
    };
    let words: Vec<&str> = match rest.strip_prefix(' ') {
        None if rest.is_empty() => Vec::new(),
        None => return false,
        Some(tail) => tail.split(' ').collect(),
    };
    live_stem_in(Flavor::Unix, path).is_some_and(|stem| live_tail_ok(&stem, &words))
        && unix_run_line(path, &words).is_ok_and(|l| l == line)
}

/// The path's file name, lowercased.
fn file_name_lower(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

/// The stem a live agent's grammar is keyed on: on Windows the path's file name, lowercased,
/// less a trailing `.exe`, or `.cmd` or `.bat` (a batch shim, as npm installs a CLI), and
/// `None` for any other file; on Unix the file name itself, as written.
pub(crate) fn live_stem_in(flavor: Flavor, path: &str) -> Option<String> {
    if flavor == Flavor::Unix {
        let name = path.rsplit('/').next().unwrap_or(path);
        return (!name.is_empty()).then(|| name.to_string());
    }
    let name = file_name_lower(path);
    name.strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".cmd"))
        .or_else(|| name.strip_suffix(".bat"))
        .map(str::to_string)
}

/// Whether `rest` is a tail a live lane's real CLI takes, word for word: exactly the line
/// `keitora_core::resume::agent_args` builds for it with hook trust on, for either
/// autonomy and a fresh start, a continue, or a resume of an id the server types
/// ([`resume_id`]). Any stem but [`LIVE_AGENT_STEMS`]' takes nothing, not even an empty tail.
pub fn live_tail_ok(stem: &str, rest: &[&str]) -> bool {
    use keitora_core::resume::{build_agent_args, ResumeDecision};
    let Some(cli) = LIVE_AGENT_STEMS
        .contains(&stem)
        .then(|| CliKind::from_name(stem))
        .flatten()
    else {
        return false;
    };
    let resumes = rest
        .iter()
        .filter(|w| resume_id(w))
        .map(|id| ResumeDecision::Resume {
            cli,
            id: (*id).to_string(),
        });
    [ResumeDecision::Fresh, ResumeDecision::Continue]
        .into_iter()
        .chain(resumes)
        .any(|d| {
            [false, true]
                .into_iter()
                .any(|autonomy| build_agent_args(cli, autonomy, &d) == rest)
        })
}

/// Whether `id` can follow a resume word: a safe session id (ASCII letters, digits, `-`
/// or `_`, the first a letter or digit) of 1 to [`RESUME_ID_MAX`] bytes, so it types into
/// `cmd.exe` as is and never reads as a flag.
pub fn resume_id(id: &str) -> bool {
    id.len() <= RESUME_ID_MAX && keitora_core::resume::is_safe_session_id(id)
}

/// Whether a path's text has a `.` or `..` part.
pub(crate) fn has_relative_part(path: &str) -> bool {
    path.split(['\\', '/'])
        .any(|part| part == "." || part == "..")
}

/// The checks every agent path passes: UTF-8, an absolute `X:\…` path (never a UNC or
/// `\\?\` one), no cmd metacharacter, no control character, and no `.` or `..` part. Gives
/// its text, or the reason it fails, starting with the path.
///
/// On Unix: UTF-8, an absolute path, no control character and none of [`UNIX_PATH_BAD`], no
/// `.` or `..` part, and no `:`.
fn plain_agent_text(flavor: Flavor, exe: &Path) -> Result<&str, String> {
    let s = exe
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", exe.display()))?;
    if flavor == Flavor::Unix {
        plain_unix_text(s)?;
        return Ok(s);
    }
    if !is_drive_path(s) {
        return Err(format!("{s} is not absolute"));
    }
    if s.chars()
        .any(|c| AGENT_METACHARS.contains(&c) || c.is_control())
    {
        return Err(format!("{s} holds a character cmd would read"));
    }
    if has_relative_part(s) {
        return Err(format!("{s} has a relative part"));
    }
    Ok(s)
}

/// The Unix half of [`plain_agent_text`].
pub(crate) fn plain_unix_text(s: &str) -> Result<(), String> {
    if !s.starts_with('/') {
        return Err(format!("{s} is not absolute"));
    }
    if s.chars()
        .any(|c| UNIX_PATH_BAD.contains(&c) || c.is_control())
    {
        return Err(format!("{s} holds a character the shell would read"));
    }
    if has_relative_part(s) {
        return Err(format!("{s} has a relative part"));
    }
    if s.contains(':') {
        return Err(format!(
            "{s} holds a `:`, which would split the pane's PATH"
        ));
    }
    Ok(())
}

/// Whether the agent at `exe` (its text `s`) lies in `folder`: compared as written, then as
/// the file system names both ([`keitora_terminal::text::resolve_path`]: 8.3 short names, junctions
/// and links resolved), so no other spelling of a forbidden folder gets an agent past it.
/// Of a folder that doesn't exist, only the part that does is resolved. On Unix both
/// spellings compare without case, and any folder above either file that is `folder` itself
/// (by device and inode) counts too.
fn lies_in(flavor: Flavor, exe: &Path, s: &str, folder: &Path) -> bool {
    use keitora_terminal::text::resolve_path;
    if flavor == Flavor::Unix {
        let key = |p: &str| keitora_tasks::path_key::normalize_path(p, false, true);
        let under = |p: &str, f: &str| keitora_tasks::path_key::is_within(&key(p), &key(f));
        let real = resolve_path(exe);
        return under(s, &folder.to_string_lossy())
            || under(
                &real.to_string_lossy(),
                &resolve_path(folder).to_string_lossy(),
            )
            || is_file_under(exe, folder)
            || is_file_under(&real, folder);
    }
    is_under(s, &folder.to_string_lossy())
        || is_under(
            &resolve_path(exe).to_string_lossy(),
            &resolve_path(folder).to_string_lossy(),
        )
}

/// Whether a folder above `file` is `folder` itself, whatever either is called.
fn is_file_under(file: &Path, folder: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        id(folder).is_some_and(|want| file.ancestors().skip(1).any(|a| id(a) == Some(want)))
    }
    #[cfg(not(unix))]
    {
        let _ = (file, folder);
        false
    }
}

/// A live agent's path that passed [`vet_live_agent`]: its text, and its CLI's stem (the
/// file name, lowercased, less `.exe`, `.cmd` or `.bat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveAgentPath<'a> {
    pub path: &'a str,
    pub stem: String,
}

/// Whether `exe` may run as a live agent whose stem is one of `stems`: a path every agent
/// path may be ([`plain_agent_text`]'s checks: UTF-8, `X:\…`, no cmd metacharacter or
/// control character, no `.` or `..` part) to an existing `.exe`, `.cmd` or `.bat` file named for
/// one of them, with no `;` (which would split the pane's `PATH`), outside every folder of
/// `forbidden` ([`live_agent_forbidden`]; compared as written and as the file system names
/// both). The reason it may not starts with the path. The terminal server
/// ([`check_live_agent_path`]) and the backend's launcher both vet a live agent with it,
/// so the launcher refuses first whatever the server would.
///
/// On Unix: an absolute path with no character the shell would read and no `:`, to a file the
/// user may run, named exactly for one of them (a link to such a file passes, its target held
/// to the same folders).
pub fn vet_live_agent<'a>(
    stems: &[&str],
    exe: &'a Path,
    forbidden: &[PathBuf],
) -> Result<LiveAgentPath<'a>, String> {
    vet_live_agent_in(Flavor::host(), stems, exe, forbidden)
}

/// [`vet_live_agent`] by `flavor`.
pub(crate) fn vet_live_agent_in<'a>(
    flavor: Flavor,
    stems: &[&str],
    exe: &'a Path,
    forbidden: &[PathBuf],
) -> Result<LiveAgentPath<'a>, String> {
    let s = plain_agent_text(flavor, exe)?;
    let Some(stem) = live_stem_in(flavor, s) else {
        return Err(match flavor {
            Flavor::Windows => format!("{s} is not an .exe, a .cmd or a .bat"),
            Flavor::Unix => format!("{s} is not {}", stems.join(" or ")),
        });
    };
    if flavor == Flavor::Windows && s.contains(';') {
        return Err(format!(
            "{s} holds a `;`, which would split the pane's PATH"
        ));
    }
    if !stems.contains(&stem.as_str()) {
        return Err(format!("{s} is not {}", stems.join(" or ")));
    }
    if let Some(f) = forbidden.iter().find(|f| lies_in(flavor, exe, s, f)) {
        return Err(format!(
            "{s} lies in {}, which holds no user CLI",
            f.display()
        ));
    }
    if !exe.is_file() {
        return Err(format!("{s} is not a file"));
    }
    if flavor == Flavor::Unix && !platform::mac_rules::is_executable(exe) {
        return Err(format!("{s} is not executable"));
    }
    Ok(LiveAgentPath { path: s, stem })
}

/// Check a live lane's agent path: [`vet_live_agent`] for `claude`, `codex` or `agy`
/// ([`LIVE_AGENT_STEMS`]) outside every folder `agents` forbids ([`live_agent_forbidden`]).
pub fn check_live_agent_path<'a>(
    agents: &LiveAgents,
    exe: &'a Path,
) -> Result<LiveAgentPath<'a>, ServerError> {
    vet_live_agent(&LIVE_AGENT_STEMS, exe, &agents.forbidden)
        .map_err(|why| refused(format!("the agent {why}")))
}

/// A live agent pane's `PATH`: the agent's folder `dir`, then each entry of the server's own
/// `base`, in order, empty entries and later repeats (compared as Windows compares paths)
/// dropped. A `base` that isn't all UTF-8 keeps every entry that is: only an entry that
/// can't be written into the server's create (whose words are text) is left out, never the
/// whole system `PATH`.
pub fn agent_pane_path(dir: &str, base: Option<&OsStr>) -> String {
    pane_path_front(&[dir], base)
}

/// A pane's `PATH`: `front`'s folders in order, then the server's own `base`, as
/// [`agent_pane_path`] joins them (empty entries and later repeats, compared as Windows
/// compares paths, dropped; only the entries of `base` that aren't UTF-8 left out). On Unix an
/// entry, front or not, that isn't absolute or that a login shell could read as more than a
/// folder is left out too: the agent still starts by its full path.
pub fn pane_path_front(front: &[&str], base: Option<&OsStr>) -> String {
    pane_path_front_in(Flavor::host(), front, base)
}

/// [`pane_path_front`] by `flavor`.
pub(crate) fn pane_path_front_in(flavor: Flavor, front: &[&str], base: Option<&OsStr>) -> String {
    let base = base.map_or(&[][..], OsStr::as_encoded_bytes);
    let sep = flavor.path_sep();
    let entries = base
        .split(|&b| char::from(b) == sep)
        .filter_map(|e| std::str::from_utf8(e).ok());
    let mut parts: Vec<&str> = Vec::new();
    for p in front.iter().copied().chain(entries) {
        let n = path_entry_key(flavor, p);
        if path_entry_ok(flavor, p) && !parts.iter().any(|q| path_entry_key(flavor, q) == n) {
            parts.push(p);
        }
    }
    parts.join(match flavor {
        Flavor::Windows => ";",
        Flavor::Unix => ":",
    })
}

#[cfg(test)]
mod tests {
    use super::Flavor::{Unix, Windows};
    use super::*;
    use crate::server::platform::{MacRules, PlatformRules, WindowsRules};

    /// Only the path's text decides, so these never touch a file.
    fn text(path: &str) -> Result<&str, String> {
        plain_agent_text(Unix, Path::new(path))
    }

    #[test]
    fn a_unix_agent_path_is_plain_and_absolute() {
        for ok in [
            "/Users/me/bin/claude",
            "/Users/me/My Tools/claude",
            "/Users/me/$HOME/claude",
            "/Users/me/`x`/claude",
            "/Users/me/é日/a;b&c|d!e*f~/claude",
        ] {
            assert_eq!(text(ok), Ok(ok));
        }
        for (bad, why) in [
            ("claude", "is not absolute"),
            ("~/x/claude", "is not absolute"),
            (r"C:\x\claude", "is not absolute"),
            ("", "is not absolute"),
            ("/a/../claude", "has a relative part"),
            ("/a/./claude", "has a relative part"),
            ("/it's/claude", "holds a character the shell would read"),
            (r"/a\b/claude", "holds a character the shell would read"),
            ("/a\nb/claude", "holds a character the shell would read"),
            ("/a\rb/claude", "holds a character the shell would read"),
            ("/a\tb/claude", "holds a character the shell would read"),
            ("/a\0b/claude", "holds a character the shell would read"),
            ("/a\u{1b}b/claude", "holds a character the shell would read"),
            ("/a\u{7f}b/claude", "holds a character the shell would read"),
            ("/a\u{85}b/claude", "holds a character the shell would read"),
            (
                "/a\u{2028}/claude",
                "holds a character the shell would read",
            ),
            (
                "/a\u{2029}/claude",
                "holds a character the shell would read",
            ),
            ("/a:b/claude", "would split the pane's PATH"),
        ] {
            let m = text(bad).unwrap_err();
            assert!(m.starts_with(bad) && m.ends_with(why), "{bad:?}: {m}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_unix_agent_path_that_is_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let p = Path::new(OsStr::from_bytes(b"/a/\xff/claude"));
        assert!(plain_agent_text(Unix, p).unwrap_err().ends_with("UTF-8"));
    }

    #[test]
    fn a_unix_agent_is_named_exactly_for_its_cli() {
        for ok in LIVE_AGENT_STEMS {
            let stem = live_stem_in(Unix, &format!("/Users/me/bin/{ok}")).unwrap();
            assert!(LIVE_AGENT_STEMS.contains(&stem.as_str()), "{ok}");
        }
        for bad in [
            "Claude",
            "claude.exe",
            "claude.cmd",
            "codex2",
            "npm",
            "agy ",
        ] {
            let path = format!("/Users/me/bin/{bad}");
            let m = vet_live_agent_in(Unix, &LIVE_AGENT_STEMS, Path::new(&path), &[]).unwrap_err();
            assert!(m.ends_with("is not claude or codex or agy"), "{m}");
        }
        assert!(vet_live_agent_in(Unix, &LIVE_AGENT_STEMS, Path::new("/a/"), &[]).is_err());
        assert_eq!(live_stem_in(Windows, r"C:\x\CLAUDE.CMD").unwrap(), "claude");
        assert_eq!(live_stem_in(Windows, "/Users/me/bin/claude"), None);
    }

    /// Every line a live CLI is run with: each CLI, both autonomies, every decision.
    fn every_tail() -> Vec<(CliKind, Vec<String>)> {
        use keitora_core::resume::{build_agent_args, ResumeDecision};
        let mut out = Vec::new();
        for cli in CliKind::ALL {
            let resume = ResumeDecision::Resume {
                cli,
                id: "abc-123_X".into(),
            };
            for d in [ResumeDecision::Fresh, ResumeDecision::Continue, resume] {
                for autonomy in [false, true] {
                    out.push((cli, build_agent_args(cli, autonomy, &d)));
                }
            }
        }
        out
    }

    #[test]
    fn a_unix_run_line_is_exec_the_quoted_path_and_the_words() {
        assert_eq!(
            unix_run_line("/Users/me/bin/claude", &[]).unwrap(),
            "exec '/Users/me/bin/claude'"
        );
        let odd = "/Users/me/a $HOME `x` é日!*~/codex";
        assert_eq!(
            unix_run_line(odd, &["resume", "abc-123"]).unwrap(),
            format!("exec '{odd}' resume abc-123")
        );
        for (cli, words) in every_tail() {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let path = format!("/Users/me/a $b/{}", cli.spec().binary);
            let line = unix_run_line(&path, &words).unwrap();
            let mut want = format!("exec '{path}'");
            for w in &words {
                want = format!("{want} {w}");
            }
            assert_eq!(line, want);
            assert!(is_unix_run_line(&line), "{line}");
        }
    }

    #[test]
    fn a_unix_run_line_is_refused_for_a_path_or_word_a_shell_could_read() {
        for bad in [
            "/a'b/claude",
            r"/a\b/claude",
            "/a\nb/claude",
            "claude",
            "/a:b/claude",
        ] {
            assert!(unix_run_line(bad, &[]).is_err(), "{bad:?}");
        }
        for bad in [
            "", "a b", "a;b", "$x", "a'b", "a\"b", "a\nb", "=ls", "a&", "~", "*", "é", "a/b",
        ] {
            assert!(unix_run_line("/b/claude", &[bad]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_a_line_built_whole_is_a_unix_run_line() {
        for bad in [
            "",
            "exec",
            "exec '/b/claude",
            "exec '/b/claude';ls",
            "exec '/b/claude' ; ls",
            "exec '/b/claude' & exit",
            "exec '/b/claude' ",
            "exec '/b/claude'  --continue",
            "exec  '/b/claude'",
            " exec '/b/claude'",
            "exec '/b/claude'--continue",
            "exec '/b/claude' --continue\n",
            "exec '/b/claude'\nls",
            "exec '/b/claude' --help",
            "exec '/b/claude' '--continue'",
            "exec '/b/it'\\''s/claude'",
            "exec '/b/../claude'",
            "exec '/b/a:c/claude'",
            "exec '/b/ls'",
            "exec '/b/Claude'",
            "exec 'claude'",
            "exec /b/claude",
            "exec \"/b/claude\"",
            "'/b/claude'",
            "\"C:\\x\\claude.exe\" & exit",
        ] {
            assert!(!is_unix_run_line(bad), "{bad:?}");
        }
        assert!(is_unix_run_line("exec '/b/claude' --continue"));
    }

    #[test]
    fn only_zsh_bash_and_fish_start_an_agent() {
        for (path, want) in [
            ("/bin/zsh", AgentShell::Zsh),
            ("-zsh", AgentShell::Zsh),
            ("/opt/homebrew/bin/fish", AgentShell::Fish),
            ("/bin/bash", AgentShell::Bash),
        ] {
            assert_eq!(unix_agent_shell(Path::new(path)), Ok(want), "{path}");
        }
        for bad in [
            "/bin/sh",
            "/bin/dash",
            "/usr/bin/pwsh",
            "nu",
            "ZSH",
            "/bin/ksh",
            "/",
            "--zsh",
        ] {
            let m = unix_agent_shell(Path::new(bad)).unwrap_err();
            assert!(
                m.ends_with("set your login shell to zsh, bash or fish"),
                "{m}"
            );
        }
        assert_eq!(
            unix_agent_shell(Path::new("/bin/dash")).unwrap_err(),
            "the pane's shell dash can't start an agent: set your login shell to zsh, bash or fish"
        );
    }

    #[test]
    fn the_first_locale_variable_that_is_set_decides() {
        let says = |pairs: &[(&str, &str)]| {
            let vars: Vec<(OsString, OsString)> =
                pairs.iter().map(|(k, v)| (k.into(), v.into())).collect();
            says_utf8(&vars)
        };
        assert!(says(&[("LANG", "en_US.UTF-8")]));
        assert!(says(&[("LC_CTYPE", "UTF-8"), ("LANG", "C")]));
        assert!(says(&[("LC_ALL", ""), ("LANG", "de_DE.utf8")]));
        assert!(!says(&[("LC_ALL", "C"), ("LANG", "en_US.UTF-8")]));
        assert!(!says(&[("LANG", "en_US.ISO8859-1")]));
        assert!(!says(&[("lang", "en_US.UTF-8")]));
        assert!(!says(&[]));
    }

    #[cfg(unix)]
    mod files {
        use super::*;
        use std::os::unix::fs::{symlink, PermissionsExt};

        fn file(path: &Path, mode: u32) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
            std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
        }

        fn vet(exe: &Path, forbidden: &[PathBuf]) -> Result<String, String> {
            vet_live_agent_in(Unix, &LIVE_AGENT_STEMS, exe, forbidden).map(|a| a.stem)
        }

        fn why(exe: &Path, forbidden: &[PathBuf]) -> String {
            let m = vet(exe, forbidden).unwrap_err();
            assert!(m.starts_with(exe.to_str().unwrap()), "{m}");
            m
        }

        #[test]
        fn an_agent_is_a_file_the_user_may_run() {
            let tmp = tempfile::tempdir().unwrap();
            let claude = tmp.path().join("bin").join("claude");
            assert!(why(&claude, &[]).ends_with("is not a file"));
            file(&claude, 0o755);
            assert_eq!(vet(&claude, &[]).unwrap(), "claude");
            file(&claude, 0o644);
            assert!(why(&claude, &[]).ends_with("is not executable"));
            let folder = tmp.path().join("codex");
            std::fs::create_dir(&folder).unwrap();
            assert!(why(&folder, &[]).ends_with("is not a file"));
        }

        #[test]
        fn a_link_passes_by_its_own_name_and_its_target_s_folder() {
            let tmp = tempfile::tempdir().unwrap();
            let target = tmp.path().join("lib").join("cli.js");
            file(&target, 0o755);
            let link = tmp.path().join("bin").join("codex");
            std::fs::create_dir(tmp.path().join("bin")).unwrap();
            symlink(&target, &link).unwrap();
            assert_eq!(vet(&link, &[]).unwrap(), "codex");
            let m = why(&link, &[tmp.path().join("lib")]);
            assert!(m.ends_with("which holds no user CLI"), "{m}");
            // A link out of a forbidden folder lies in it all the same.
            let m = why(&link, &[tmp.path().join("bin")]);
            assert!(m.ends_with("which holds no user CLI"), "{m}");
        }

        #[test]
        fn no_spelling_of_a_forbidden_folder_gets_an_agent_past_it() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("Data");
            let claude = dir.join("claude");
            file(&claude, 0o755);
            for f in [
                tmp.path().join("Data"),
                tmp.path().join("DATA"),
                tmp.path().into(),
            ] {
                let m = why(&claude, &[f]);
                assert!(m.ends_with("which holds no user CLI"), "{m}");
            }
            let m = why(
                &tmp.path().join("DATA").join("claude"),
                std::slice::from_ref(&dir),
            );
            assert!(m.ends_with("which holds no user CLI"), "{m}");
            let alias = tmp.path().join("alias");
            symlink(&dir, &alias).unwrap();
            assert!(why(&claude, std::slice::from_ref(&alias)).ends_with("no user CLI"));
            assert!(why(&alias.join("claude"), &[dir]).ends_with("no user CLI"));
            // A folder that only starts alike is another one.
            assert!(vet(&claude, &[tmp.path().join("Dat")]).is_ok());
            assert!(is_file_under(&claude, tmp.path()));
            assert!(!is_file_under(tmp.path(), &claude));
        }
    }

    #[test]
    fn the_whole_app_bundle_holds_no_agent_on_unix() {
        let data = Path::new("/Users/me/data");
        let app = Path::new("/Applications/Keitora.app/Contents/MacOS");
        let bundle = PathBuf::from("/Applications/Keitora.app");
        assert!(live_agent_forbidden_in(Unix, data, None, Some(app), None).contains(&bundle));
        assert!(!live_agent_forbidden_in(Windows, data, None, Some(app), None).contains(&bundle));
        let plain = live_agent_forbidden_in(Unix, data, None, Some(Path::new("/opt/k")), None);
        assert_eq!(
            plain,
            live_agent_forbidden_in(Windows, data, None, Some(Path::new("/opt/k")), None)
        );
    }

    #[test]
    fn a_unix_pane_path_holds_only_absolute_folders_no_shell_reads_into() {
        let path =
            |front: &[&str], base: &str| pane_path_front_in(Unix, front, Some(OsStr::new(base)));
        assert_eq!(
            path(
                &["/a/cli", "/a/bin"],
                "/usr/bin::/bin:/usr/bin/:.:bin:/USR/BIN:"
            ),
            "/a/cli:/a/bin:/usr/bin:/bin"
        );
        // macOS's startup files give a login shell's PATH to `eval`.
        assert_eq!(
            path(
                &["/a/$(x)", "/a/`x`"],
                "/b\"c:/d\\e:/f$g:/h'i:/j k:/l\tm:/é"
            ),
            "/j k:/é"
        );
        assert_eq!(path(&["/a:b"], "/c"), "/c");
        assert_eq!(pane_path_front_in(Unix, &["/a"], None), "/a");
    }

    #[cfg(unix)]
    #[test]
    fn a_unix_pane_path_loses_only_the_entry_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let base = OsStr::from_bytes(b"/usr/bin:/odd\xff:/bin");
        assert_eq!(
            pane_path_front_in(Unix, &["/a"], Some(base)),
            "/a:/usr/bin:/bin"
        );
    }

    #[test]
    fn a_windows_pane_path_is_the_agent_folder_then_the_server_s() {
        let path =
            |front: &str, base: &str| pane_path_front_in(Windows, &[front], Some(OsStr::new(base)));
        assert_eq!(
            path(
                r"D:\tools\bin",
                r"C:\Windows\System32;C:\Windows;;D:\tools\bin"
            ),
            r"D:\tools\bin;C:\Windows\System32;C:\Windows"
        );
        assert_eq!(
            path(
                r"C:\Users\x\.local\bin",
                r"C:\Windows;C:\Users\X\.local\bin\"
            ),
            r"C:\Users\x\.local\bin;C:\Windows"
        );
        assert_eq!(pane_path_front_in(Windows, &[r"D:\t"], None), r"D:\t");
        // Entries Unix would leave out stay.
        assert_eq!(path(r"D:\t", "rel;$x"), r"D:\t;rel;$x");
    }

    #[test]
    fn a_managed_folder_stands_in_a_path_or_is_left_out() {
        let unix = |p: &str| cli_folder(&MacRules, Path::new(p));
        assert_eq!(
            unix("/Users/me/data/pane-bin").unwrap(),
            "/Users/me/data/pane-bin"
        );
        for bad in ["/a:b", "/a$b", "rel", "/a/../b", "/a`b", ""] {
            assert_eq!(unix(bad), None, "{bad}");
        }
        let windows = |p: &str| cli_folder(&WindowsRules, Path::new(p));
        assert_eq!(windows(r"D:\k\bin").unwrap(), r"D:\k\bin");
        for bad in [r"D:\a;b", "/a/b", r"\\srv\a", r"D:\a\..\b"] {
            assert_eq!(windows(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_managed_folder_is_looked_up_once() {
        let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let seen = n.clone();
        let dir = CliDir::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        });
        assert_eq!((dir.get(), dir.get()), (None, None));
        assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn the_host_flavor_is_its_rules() {
        assert_eq!(MacRules.flavor(), Unix);
        assert_eq!(WindowsRules.flavor(), Windows);
        assert_eq!(Flavor::host(), platform::current().flavor());
    }
}
