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
    let mut forbidden = vec![DataLayout::new(data_dir).root, data_dir.to_path_buf()];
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
/// (`None`, not a plain `X:\` folder, or one holding a `;`) leaves every pane's `PATH` as it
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
                let usable = is_plain_drive_dir(&dir) && !dir.to_string_lossy().contains(';');
                usable.then(|| dir.to_str().map(str::to_string)).flatten()
            })
            .as_deref()
    }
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

/// The path's file name, lowercased.
fn file_name_lower(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

/// The stem a live agent's grammar is keyed on: the path's file name, lowercased, less a
/// trailing `.exe`, or `.cmd` or `.bat` (a batch shim, as npm installs a CLI); `None` for any
/// other file.
pub(crate) fn live_stem(path: &str) -> Option<String> {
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
fn plain_agent_text(exe: &Path) -> Result<&str, String> {
    let s = exe
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", exe.display()))?;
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

/// Whether the agent at `exe` (its text `s`) lies in `folder`: compared as written, then as
/// the file system names both ([`keitora_terminal::text::resolve_path`]: 8.3 short names, junctions
/// and links resolved), so no other spelling of a forbidden folder gets an agent past it.
/// Of a folder that doesn't exist, only the part that does is resolved.
fn lies_in(exe: &Path, s: &str, folder: &Path) -> bool {
    use keitora_terminal::text::resolve_path;
    is_under(s, &folder.to_string_lossy())
        || is_under(
            &resolve_path(exe).to_string_lossy(),
            &resolve_path(folder).to_string_lossy(),
        )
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
pub fn vet_live_agent<'a>(
    stems: &[&str],
    exe: &'a Path,
    forbidden: &[PathBuf],
) -> Result<LiveAgentPath<'a>, String> {
    let s = plain_agent_text(exe)?;
    let Some(stem) = live_stem(s) else {
        return Err(format!("{s} is not an .exe, a .cmd or a .bat"));
    };
    if s.contains(';') {
        return Err(format!(
            "{s} holds a `;`, which would split the pane's PATH"
        ));
    }
    if !stems.contains(&stem.as_str()) {
        return Err(format!("{s} is not {}", stems.join(" or ")));
    }
    if let Some(f) = forbidden.iter().find(|f| lies_in(exe, s, f)) {
        return Err(format!(
            "{s} lies in {}, which holds no user CLI",
            f.display()
        ));
    }
    if !exe.is_file() {
        return Err(format!("{s} is not a file"));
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
/// compares paths, dropped; only the entries of `base` that aren't UTF-8 left out).
pub fn pane_path_front(front: &[&str], base: Option<&OsStr>) -> String {
    let base = base.map_or(&[][..], OsStr::as_encoded_bytes);
    let entries = base
        .split(|&b| b == b';')
        .filter_map(|e| std::str::from_utf8(e).ok());
    let mut parts: Vec<&str> = Vec::new();
    for p in front.iter().copied().chain(entries) {
        let n = normalize_path(p);
        if !p.is_empty() && !parts.iter().any(|q| normalize_path(q) == n) {
            parts.push(p);
        }
    }
    parts.join(";")
}
