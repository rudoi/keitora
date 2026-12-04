//! Pure decisions for agent CLI updates: version parsing and comparison, how a CLI was
//! installed and the command that updates it, the update assessment, the run's sentinel
//! line and its outcome, and the check schedule. Nothing here touches the machine.

use std::time::Duration;

use keitora_tasks::CliKind;
use serde::Serialize;

use crate::session::SessionKey;

/// Marker the update run echoes, followed by the update command's exit code.
pub const SENTINEL: &str = "__KEITORA_AGENT_UPDATE_DONE:";

/// How long a `latest_version` in Codex's own `version.json` is trusted.
const VERSION_JSON_MAX_AGE_HOURS: i64 = 24;

/// How the CLI executable was installed, judged from its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    Npm,
    Brew,
    Native,
    Unknown,
}

/// Where a CLI stands against its latest release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentUpdateState {
    /// No check has completed since launch.
    Unchecked,
    /// The CLI was not found on this machine.
    NotInstalled,
    /// The installed or latest version could not be determined.
    Unknown,
    UpToDate,
    /// `command` is what Keitora runs; `None` means only guidance can be shown.
    Available {
        installed: String,
        latest: String,
        command: Option<String>,
    },
    /// The user skipped `latest`; a newer release shows the banner again.
    Skipped {
        latest: String,
    },
}

/// How an update run ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunOutcome {
    Updated {
        from: Option<String>,
        to: String,
    },
    /// The command succeeded but the version did not change (a package manager that
    /// lags behind the release, for example).
    Unchanged {
        version: Option<String>,
    },
    Failed {
        code: i32,
        hint: Option<String>,
    },
    /// No exit line appeared before the watch gave up.
    TimedOut,
}

/// The per-CLI facts the install and update rules read.
struct CliInfo {
    /// The CLI's own install directory under the home directory, with a trailing `/`.
    native_dir: &'static str,
    npm: &'static str,
    brew: &'static str,
    /// The CLI's own updater, for a native install.
    native_update: &'static str,
    /// Whether Keitora runs `native_update` itself; otherwise it is only suggested.
    native_update_runs: bool,
    /// Whether a native update invokes the found executable by its path rather than
    /// the bare name: the installer's directory may be missing from the update pane's
    /// `PATH` (the Windows installer does not update the PATH of running processes).
    native_by_path: bool,
}

const CLAUDE_INFO: CliInfo = CliInfo {
    native_dir: ".claude/local/",
    npm: "npm install -g @anthropic-ai/claude-code@latest",
    brew: "brew upgrade --cask claude-code",
    native_update: "claude update",
    native_update_runs: true,
    native_by_path: false,
};

/// Codex's own updater could not be verified, so it is only suggested.
const CODEX_INFO: CliInfo = CliInfo {
    native_dir: ".codex/bin/",
    npm: "npm install -g @openai/codex@latest",
    brew: "brew upgrade --cask codex",
    native_update: "codex update",
    native_update_runs: false,
    native_by_path: false,
};

/// Antigravity ships its own installer and updater (`agy update`); there is no npm
/// or Homebrew package to suggest, so those commands are empty.
const ANTIGRAVITY_INFO: CliInfo = CliInfo {
    // Lower-case: `classify_path` compares against the normalized (lower-cased) path.
    native_dir: if cfg!(windows) {
        "appdata/local/agy/bin/"
    } else {
        ".local/bin/"
    },
    npm: "",
    brew: "",
    native_update: "agy update",
    native_update_runs: true,
    native_by_path: true,
};

fn info(cli: CliKind) -> &'static CliInfo {
    match cli {
        CliKind::Claude => &CLAUDE_INFO,
        CliKind::Codex => &CODEX_INFO,
        CliKind::Antigravity => &ANTIGRAVITY_INFO,
    }
}

/// The display name used in hints, from the provider spec.
pub fn cli_title(cli: CliKind) -> &'static str {
    cli.spec().title
}

/// Official install command for Antigravity on Windows (PowerShell).
const AGY_INSTALL_HINT_WINDOWS: &str = "irm https://antigravity.google/cli/install.ps1 | iex";
/// Official install command for Antigravity on macOS and Linux.
const AGY_INSTALL_HINT_UNIX: &str = "curl -fsSL https://antigravity.google/cli/install.sh | bash";

/// Official install one-liner for a CLI Keitora does not install itself, for this OS.
/// `Some` only for Antigravity.
pub fn install_hint(cli: CliKind) -> Option<&'static str> {
    match cli {
        CliKind::Antigravity => Some(if cfg!(windows) {
            AGY_INSTALL_HINT_WINDOWS
        } else {
            AGY_INSTALL_HINT_UNIX
        }),
        CliKind::Claude | CliKind::Codex => None,
    }
}

/// `/`-separated, lower-cased, without a trailing `/`.
fn normalize(path: &str) -> String {
    path.replace('\\', "/")
        .to_lowercase()
        .trim_end_matches('/')
        .to_string()
}

/// Classify how `cli` was installed from `exe_path` (as configured or discovered), the
/// path it resolves to once symlinks are followed (`resolved`; the same path when it
/// is no link or cannot be resolved) and the user's home directory. The resolved path
/// is classified first, since a launcher such as `/opt/homebrew/bin/codex` may link
/// into an npm `node_modules` tree; when it says nothing, the path as found is (a
/// native launcher links into a versions directory no rule knows).
pub fn install_kind(
    cli: CliKind,
    exe_path: &str,
    resolved: &str,
    home: Option<&str>,
) -> InstallKind {
    match classify_path(cli, resolved, home) {
        InstallKind::Unknown => classify_path(cli, exe_path, home),
        kind => kind,
    }
}

/// [`install_kind`] for one path. The first matching rule wins: npm-style paths, then
/// Homebrew, then the CLI's own native installer, else `Unknown`.
fn classify_path(cli: CliKind, exe_path: &str, home: Option<&str>) -> InstallKind {
    let path = normalize(exe_path);
    const NPM_MARKERS: [&str; 6] = [
        "/node_modules/",
        "/npm/",
        "/nvm/",
        "/nvm4w/",
        "/.nvm/",
        "/nodejs/",
    ];
    if NPM_MARKERS.iter().any(|m| path.contains(m)) {
        return InstallKind::Npm;
    }
    if path.starts_with("/opt/homebrew/")
        || path.contains("/caskroom/")
        || path.contains("/cellar/")
    {
        return InstallKind::Brew;
    }
    if let Some(home) = home.map(normalize).filter(|h| !h.is_empty()) {
        let local_bin = format!("{home}/.local/bin/{}", cli.spec().herdr_kind);
        if let Some(rest) = path.strip_prefix(&local_bin) {
            if rest.is_empty() || rest == ".exe" {
                return InstallKind::Native;
            }
        }
        if path.starts_with(&format!("{home}/{}", info(cli).native_dir)) {
            return InstallKind::Native;
        }
    }
    InstallKind::Unknown
}

/// What Keitora runs to update a CLI, kept structured until the update pane's shell is
/// known (each shell quotes and invokes a program differently).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCommand {
    /// The program: a found npm by its `/`-separated absolute path, or a bare name
    /// (`npm`, `brew`, `claude`, `codex`) looked up on `PATH`.
    pub program: String,
    /// Whether `program` is a path (an npm found beside the install) that must be quoted;
    /// a bare name is typed as is.
    pub program_is_path: bool,
    /// The rest of the command line, never quoted.
    pub args: &'static str,
    /// The install it updates through: `Npm` runs the CLI's npm package update, `Native` the
    /// CLI's own updater, `Brew` Homebrew's.
    pub kind: InstallKind,
}

impl UpdateCommand {
    /// The command as shown to the user (the dialog's "Running …" line and the wire
    /// `command`): the program, double-quoted only when it holds whitespace, then the
    /// arguments. Never typed into a shell.
    pub fn display(&self) -> String {
        let program = if self.program.chars().any(char::is_whitespace) {
            format!("\"{}\"", self.program)
        } else {
            self.program.clone()
        };
        join_args(program, self.args)
    }

    /// The command as typed into a shell: a path program quoted with `quote`, a bare one
    /// as is, then the arguments.
    fn typed_with(&self, quote: fn(&str) -> String) -> String {
        let program = if self.program_is_path {
            quote(&self.program)
        } else {
            self.program.clone()
        };
        join_args(program, self.args)
    }
}

/// `program` then `args`, space-separated (no trailing space without arguments).
fn join_args(program: String, args: &str) -> String {
    if args.is_empty() {
        program
    } else {
        format!("{program} {args}")
    }
}

/// How `cli` installed as some [`InstallKind`] is updated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCommands {
    /// What Keitora runs, or `None` when it only shows guidance (an unknown install, or
    /// a native install whose updater Keitora does not run).
    pub run: Option<UpdateCommand>,
    /// The command to show the user: what Keitora would run, else a suggestion for their
    /// own terminal. Written for a POSIX shell.
    pub guidance: String,
}

/// The update commands for `cli` installed as `kind`. `npm` is the npm that belongs
/// to an npm install (found beside it, see [`npm_candidates`]): it is invoked by its
/// absolute path, so the update lands in the same Node as the CLI rather than in
/// whichever `npm` comes first on `PATH`. Without one, the bare `npm` is used.
/// `exe` is the CLI's executable as found: a native install of a CLI whose updater
/// may be off the pane's `PATH` (Antigravity) runs it by that path.
pub fn update_commands(
    cli: CliKind,
    kind: InstallKind,
    npm: Option<&str>,
    exe: Option<&str>,
) -> UpdateCommands {
    let info = info(cli);
    let (cmd, runs) = match kind {
        InstallKind::Npm => (info.npm, true),
        InstallKind::Brew => (info.brew, true),
        InstallKind::Native => (info.native_update, info.native_update_runs),
        InstallKind::Unknown => (info.npm, false),
    };
    if cmd.is_empty() {
        // No package to update through: point at the official installer instead.
        return UpdateCommands {
            run: None,
            guidance: install_hint(cli).unwrap_or_default().to_string(),
        };
    }
    let (program, args) = cmd.split_once(' ').unwrap_or((cmd, ""));
    let command = match (kind, npm) {
        (InstallKind::Npm, Some(npm)) if program == "npm" => UpdateCommand {
            program: npm.replace('\\', "/"),
            program_is_path: true,
            kind,
            args,
        },
        (InstallKind::Native, _) if info.native_by_path && exe.is_some_and(|e| !e.is_empty()) => {
            UpdateCommand {
                program: exe.unwrap_or_default().replace('\\', "/"),
                program_is_path: true,
                kind,
                args,
            }
        }
        _ => UpdateCommand {
            program: program.to_string(),
            program_is_path: false,
            kind,
            args,
        },
    };
    UpdateCommands {
        guidance: command.typed_with(posix_quote),
        run: runs.then_some(command),
    }
}

/// `s` single-quoted for a POSIX shell: each `'` inside becomes `'\''`.
fn posix_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `s` single-quoted for fish, where a backslash escapes `\` and `'` inside single quotes.
fn fish_quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', r"\\").replace('\'', r"\'"))
}

/// `s` single-quoted for PowerShell, which reads the curly single quotes (U+2018, U+2019,
/// U+201A, U+201B) as `'` too: each of them inside is doubled.
fn powershell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// The family of shell the update pane runs, which decides how the update line is
/// written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellFamily {
    /// `pwsh` / `powershell`.
    PowerShell,
    /// `bash`, `zsh`, `sh` and the other POSIX shells.
    Posix,
    Fish,
    /// `cmd.exe`. Never classified by [`ShellFamily::classify`]: only a host that allows
    /// it reads it, through [`ShellFamily::classify_cmd`], and vets the command first
    /// ([`cmd_safe`]).
    Cmd,
}

impl ShellFamily {
    /// The family of a shell process named `name` (a bare name or a path, a login
    /// shell's `-zsh`, with or without `.exe`, any case); `None` for a shell it does not
    /// know.
    pub fn classify(name: &str) -> Option<ShellFamily> {
        let name = name.trim().to_lowercase();
        let base = name.rsplit(['/', '\\']).next().unwrap_or(&name);
        let base = base.strip_prefix('-').unwrap_or(base);
        let base = base.strip_suffix(".exe").unwrap_or(base);
        match base {
            "pwsh" | "powershell" => Some(ShellFamily::PowerShell),
            "bash" | "zsh" | "sh" | "dash" | "ksh" | "mksh" | "yash" | "ash" => {
                Some(ShellFamily::Posix)
            }
            "fish" => Some(ShellFamily::Fish),
            _ => None,
        }
    }

    /// `Some(Cmd)` when the shell process named `name` (a bare name or a path, with or
    /// without `.exe`, any case) is `cmd`; `None` otherwise.
    pub fn classify_cmd(name: &str) -> Option<ShellFamily> {
        let name = name.trim().to_lowercase();
        let base = name.rsplit(['/', '\\']).next().unwrap_or(&name);
        let base = base.strip_suffix(".exe").unwrap_or(base);
        (base == "cmd").then_some(ShellFamily::Cmd)
    }

    /// The family assumed when the pane's shell cannot be told: PowerShell on Windows
    /// (herdr's own choice there without `SHELL`), POSIX elsewhere.
    pub fn fallback(windows: bool) -> ShellFamily {
        if windows {
            ShellFamily::PowerShell
        } else {
            ShellFamily::Posix
        }
    }
}

/// Characters `cmd.exe` gives a meaning to on a typed line; a command holding any of them
/// is never typed into a `cmd` pane.
pub const CMD_METACHARS: [char; 10] = ['"', '%', '^', '&', '|', '<', '>', '!', '(', ')'];

/// Whether `cmd` can be typed into `cmd.exe` as is: neither its program nor its arguments
/// hold a [`CMD_METACHARS`] character or a control character.
pub fn cmd_safe(cmd: &UpdateCommand) -> bool {
    let safe = |s: &str| {
        !s.chars()
            .any(|c| CMD_METACHARS.contains(&c) || c.is_control())
    };
    safe(&cmd.program) && safe(cmd.args)
}

/// Whether `cmd` can be typed into a POSIX shell or fish, its program single-quoted: the
/// program holds no `'`, `\` or control character and the arguments no control character.
pub fn posix_safe(cmd: &UpdateCommand) -> bool {
    !cmd.program
        .chars()
        .any(|c| matches!(c, '\'' | '\\') || c.is_control())
        && !cmd.args.chars().any(char::is_control)
}

/// Where the npm that owns an npm-installed CLI may be, most likely first, each
/// `/`-separated (the caller keeps the first that exists): beside the executable as
/// found (an nvm or Node `bin` directory, or the Windows Node directory), beside the
/// path it resolves to, and with the Node prefix whose `node_modules` the resolved
/// path lies in. `npm.cmd` on Windows, else `npm`.
pub fn npm_candidates(exe_path: &str, resolved: &str, windows: bool) -> Vec<String> {
    let npm = if windows { "npm.cmd" } else { "npm" };
    npm_candidates_named(exe_path, resolved, windows, &[npm])
}

/// [`npm_candidates`] looking for each of `names` in turn in every directory (directory
/// order first, then `names` order), for a host whose npm is not the platform's usual
/// file.
pub fn npm_candidates_named(
    exe_path: &str,
    resolved: &str,
    windows: bool,
    names: &[&str],
) -> Vec<String> {
    let exe_path = exe_path.replace('\\', "/");
    let resolved = resolved.replace('\\', "/");
    let parent = |p: &str| p.rfind('/').map(|i| p[..i].to_string());
    let mut dirs: Vec<String> = [parent(&exe_path), parent(&resolved)]
        .into_iter()
        .flatten()
        .filter(|d| !d.is_empty())
        .collect();
    if let Some(i) = resolved.to_lowercase().find("/node_modules/") {
        let prefix = &resolved[..i];
        // unix: `<root>/lib/node_modules`, npm in `<root>/bin`; Windows:
        // `<prefix>/node_modules`, npm.cmd in `<prefix>` itself.
        dirs.push(if windows {
            prefix.to_string()
        } else {
            format!("{}/bin", prefix.strip_suffix("/lib").unwrap_or(prefix))
        });
    }
    let mut out: Vec<String> = Vec::new();
    for dir in dirs {
        for npm in names {
            let candidate = format!("{dir}/{npm}");
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    out
}

/// The update Keitora types for `cli` installed as `kind` ([`update_commands`]' run, with
/// its program by bare name), or `None` when it types none (a Homebrew install, an updater
/// Keitora only suggests).
pub fn typed_update(cli: CliKind, kind: InstallKind) -> Option<UpdateCommand> {
    match kind {
        InstallKind::Npm | InstallKind::Native => update_commands(cli, kind, None, None).run,
        InstallKind::Brew | InstallKind::Unknown => None,
    }
}

/// The kind of the update Keitora types as `program` (by bare name: its file stem) with
/// exactly `args`, for any CLI ([`typed_update`]): how a typed line that names its program
/// by path is checked. `None` for anything else.
pub fn typed_update_kind(program: &str, args: &str) -> Option<InstallKind> {
    CliKind::ALL
        .iter()
        .flat_map(|cli| [InstallKind::Npm, InstallKind::Native].map(|k| typed_update(*cli, k)))
        .flatten()
        .find(|t| t.program == program && t.args == args)
        .map(|t| t.kind)
}

/// Where npm on Windows installs global packages (its `prefix`, where it puts a CLI's
/// `<cli>.cmd`), for the npm in `npm_dir`, as npm resolves it from what it reads first:
/// `NPM_CONFIG_PREFIX` (`var`), the user's `~/.npmrc` (`user_home`), npm's own builtin
/// `<npm_dir>/node_modules/npm/npmrc` (the Node installer's says `${APPDATA}\npm`), else
/// `npm_dir` itself (beside `node.exe`, npm's own default). `read` reads a file's text;
/// `${VAR}` in a value is filled from `var` (an unknown one stays as written, and so
/// matches no folder). `/`-separated, no trailing separator.
pub fn npm_global_prefix(
    npm_dir: &str,
    user_home: Option<&str>,
    var: &dyn Fn(&str) -> Option<String>,
    read: &dyn Fn(&str) -> Option<String>,
) -> String {
    let npm_dir = npm_dir.replace('\\', "/");
    let npm_dir = npm_dir.trim_end_matches('/');
    let from_rc = |file: String| read(&file).as_deref().and_then(npmrc_prefix);
    let prefix = var("NPM_CONFIG_PREFIX")
        .filter(|v| !v.trim().is_empty())
        .or_else(|| user_home.and_then(|h| from_rc(format!("{h}/.npmrc"))))
        .or_else(|| from_rc(format!("{npm_dir}/node_modules/npm/npmrc")))
        .map(|p| fill_vars(&p, var))
        .unwrap_or_else(|| npm_dir.to_string());
    prefix.replace('\\', "/").trim_end_matches('/').to_string()
}

/// Where npm on Unix puts a global package's commands (`<prefix>/bin`), for the npm in
/// `npm_dir`, as npm resolves its prefix from what it reads first: `NPM_CONFIG_PREFIX` in
/// either case (`var`), the user's `~/.npmrc` (`user_home`), the `etc/npmrc` and then npm's
/// own builtin `lib/node_modules/npm/npmrc` beside `npm_dir`, else `npm_dir`'s parent. `read`
/// reads a file's text; a leading `~/` is the user's home and `${VAR}` is filled from `var`
/// (an unknown one stays as written, and so matches no folder). No trailing `/`.
pub fn npm_global_bin_unix(
    npm_dir: &str,
    user_home: Option<&str>,
    var: &dyn Fn(&str) -> Option<String>,
    read: &dyn Fn(&str) -> Option<String>,
) -> String {
    let parent = npm_dir
        .trim_end_matches('/')
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    let set = |v: String| Some(v.trim().to_string()).filter(|v| !v.is_empty());
    let from_rc = |file: String| read(&file).as_deref().and_then(npmrc_prefix).and_then(set);
    let prefix = var("npm_config_prefix")
        .and_then(set)
        .or_else(|| var("NPM_CONFIG_PREFIX").and_then(set))
        .or_else(|| user_home.and_then(|h| from_rc(format!("{h}/.npmrc"))))
        .or_else(|| from_rc(format!("{parent}/etc/npmrc")))
        .or_else(|| from_rc(format!("{parent}/lib/node_modules/npm/npmrc")))
        .map(|p| fill_vars(&p, var))
        .map(|p| match (p.strip_prefix("~/"), user_home) {
            (Some(rest), Some(home)) => format!("{home}/{rest}"),
            _ => p,
        })
        .unwrap_or_else(|| parent.to_string());
    format!("{}/bin", prefix.trim_end_matches('/'))
}

/// The `prefix` an npmrc's `text` sets, unquoted; the last one wins, as npm reads it.
fn npmrc_prefix(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            (k.trim() == "prefix").then(|| {
                let v = v.trim();
                v.strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(v)
                    .to_string()
            })
        })
        .rfind(|v| !v.is_empty())
}

/// `text` with each `${VAR}` that `var` knows replaced by its value.
fn fill_vars(text: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let Some(end) = rest[at..].find('}') else {
            break;
        };
        out.push_str(&rest[..at]);
        let name = &rest[at + 2..at + end];
        match var(name) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[at..=at + end]),
        }
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    out
}

/// `--version` output to its version: the first token of the first non-empty line that
/// starts with `N.N.N`. Reads `claude --version` (`"2.1.328 (Claude Code)"`) and
/// `agy --version` (a bare `"1.5.18"`).
pub fn parse_first_semver(stdout: &str) -> Option<String> {
    let line = stdout.lines().map(str::trim).find(|l| !l.is_empty())?;
    line.split_whitespace()
        .find(|tok| super::version::starts_with_semver(tok))
        .map(str::to_string)
}

/// Codex's `version.json` cache (`{"latest_version", "last_checked_at", …}`): the latest
/// version when it was checked less than a day before `now`, else `None`.
pub fn parse_codex_version_json(text: &str, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let latest = v.get("latest_version")?.as_str()?.trim();
    parse_version(latest)?;
    let checked = v.get("last_checked_at")?.as_str()?;
    let checked = chrono::DateTime::parse_from_rfc3339(checked).ok()?;
    let age = now.signed_duration_since(checked);
    let fresh = age < chrono::Duration::hours(VERSION_JSON_MAX_AGE_HOURS)
        && age > -chrono::Duration::hours(1);
    fresh.then(|| latest.to_string())
}

/// An Antigravity release manifest (`{"version":"1.5.18","url":…,"sha512":…}`) to its
/// `version`, validated as a semver.
pub fn parse_manifest_latest(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    parse_first_semver(v.get("version")?.as_str()?)
}

/// An npm registry `…/latest` document to its `version`.
pub fn parse_npm_latest(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let version = v.get("version")?.as_str()?.trim();
    parse_version(version)?;
    Some(version.to_string())
}

/// Lenient semver: surrounding space and a leading `v` are ignored, and a missing patch
/// (`1.2`) reads as `1.2.0`.
pub fn parse_version(s: &str) -> Option<semver::Version> {
    let s = s.trim();
    let s = s.strip_prefix('v').unwrap_or(s);
    semver::Version::parse(s).ok().or_else(|| {
        let mut parts = s.split('.');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(a), Some(b), None) => semver::Version::parse(&format!("{a}.{b}.0")).ok(),
            _ => None,
        }
    })
}

/// Assess one CLI. `found` is whether its executable was found; `command` is what
/// Keitora would run to update it.
pub fn assess(
    found: bool,
    installed: Option<&str>,
    latest: Option<&str>,
    skipped: Option<&str>,
    command: Option<String>,
) -> AgentUpdateState {
    if !found {
        return AgentUpdateState::NotInstalled;
    }
    let (Some(installed), Some(latest)) = (installed, latest) else {
        return AgentUpdateState::Unknown;
    };
    let (Some(have), Some(newest)) = (parse_version(installed), parse_version(latest)) else {
        return AgentUpdateState::Unknown;
    };
    if newest <= have {
        return AgentUpdateState::UpToDate;
    }
    if skipped.and_then(parse_version).is_some_and(|s| s == newest) {
        return AgentUpdateState::Skipped {
            latest: latest.to_string(),
        };
    }
    AgentUpdateState::Available {
        installed: installed.to_string(),
        latest: latest.to_string(),
        command,
    }
}

/// The line typed into the update pane, written for its shell `family`: the update,
/// then an echo of [`SENTINEL`] followed by the update's exit code. `windows`: the pane
/// runs on Windows, where PowerShell must call npm's `npm.cmd` (its `npm.ps1` is
/// blocked under the default execution policy).
pub fn render_run_line(cmd: &UpdateCommand, family: ShellFamily, windows: bool) -> String {
    // (quoting, what goes before the command, the exit-code variable)
    let (quote, prefix, exit): (fn(&str) -> String, &str, &str) = match family {
        ShellFamily::Posix => (posix_quote, "", "$?"),
        ShellFamily::Fish => (fish_quote, "", "$status"),
        // `$?` is true after a native command that exited 0 and after a function or alias
        // that succeeded (which leave `$LASTEXITCODE` alone); otherwise the native exit
        // code. Seeded so a command that never ran (not found) reports 1, not a stale 0.
        ShellFamily::PowerShell => (
            powershell_quote,
            "$LASTEXITCODE = 1; & ",
            "$(if ($?) {0} else {$LASTEXITCODE})",
        ),
        // cmd doesn't take the triple: its exit code is echoed after the program ran.
        ShellFamily::Cmd => return render_cmd_line(cmd),
    };
    let npm_cmd;
    let cmd = if family == ShellFamily::PowerShell
        && windows
        && !cmd.program_is_path
        && cmd.program == "npm"
    {
        npm_cmd = UpdateCommand {
            program: "npm.cmd".to_string(),
            ..cmd.clone()
        };
        &npm_cmd
    } else {
        cmd
    };
    format!(
        "{prefix}{}; echo \"{SENTINEL}{exit}\"",
        cmd.typed_with(quote)
    )
}

/// The update line for a `cmd.exe` pane: a path program double-quoted with its `/`
/// turned into `\`, a bare one as is, then the arguments, then `call echo` of the
/// sentinel and `%^ERRORLEVEL%` (the `call` makes cmd expand the code after the program
/// ran, not when the line was read). Only typed after the host vetted the command
/// ([`cmd_safe`]).
fn render_cmd_line(cmd: &UpdateCommand) -> String {
    let prog = if cmd.program_is_path {
        format!("\"{}\"", cmd.program.replace('/', "\\"))
    } else {
        cmd.program.clone()
    };
    if cmd.args.is_empty() {
        format!("{prog} & call echo {SENTINEL}%^ERRORLEVEL%")
    } else {
        format!("{prog} {} & call echo {SENTINEL}%^ERRORLEVEL%", cmd.args)
    }
}

/// Whether `screen` is codex's startup update screen (the only CLI with one): an
/// "Update available!" heading over "Update now" / "Skip" / "Skip until next
/// version" choices. The heading and both distinctive choices must all be present,
/// so transcript text that merely mentions an update rarely matches.
pub fn is_codex_update_screen(screen: &str) -> bool {
    screen.contains("Update available")
        && screen.contains("Skip until next version")
        && screen.contains("Update now")
}

/// The exit code from the last sentinel line in `history`. The echoed command line also
/// contains the marker, but it does not start a line and ends in the shell's exit-code
/// variable (`$?"`, `$status"`, `…$LASTEXITCODE})"`), so it never matches.
pub fn parse_sentinel(history: &str) -> Option<i32> {
    history.lines().rev().find_map(|line| {
        line.trim()
            .strip_prefix(SENTINEL)
            .and_then(|rest| rest.trim().parse::<i32>().ok())
    })
}

/// A hint for a failed run, from the pane's recent output.
pub fn failure_hint(cli: CliKind, history: &str) -> Option<String> {
    if history.contains("EBUSY") || history.contains("EPERM") {
        return Some(format!("close running {} sessions first", cli_title(cli)));
    }
    if history.contains("EACCES") {
        return Some(
            "needs elevated permissions; run the command with sudo in your own terminal"
                .to_string(),
        );
    }
    None
}

/// The outcome of a run that exited with `code`, given the version before and after.
pub fn run_outcome(
    cli: CliKind,
    code: i32,
    before: Option<&str>,
    after: Option<&str>,
    history: &str,
) -> RunOutcome {
    if code != 0 {
        return RunOutcome::Failed {
            code,
            hint: failure_hint(cli, history),
        };
    }
    match after {
        Some(to) if before != Some(to) => RunOutcome::Updated {
            from: before.map(str::to_string),
            to: to.to_string(),
        },
        _ => RunOutcome::Unchanged {
            version: after.or(before).map(str::to_string),
        },
    }
}

/// Watch polls at the fast interval before the watcher backs off.
const WATCH_FAST_POLLS: u32 = 10;
const WATCH_FAST: Duration = Duration::from_millis(500);
const WATCH_SLOW: Duration = Duration::from_secs(2);

/// The wait after the update pane's `poll`-th read (from 0): fast while a quick update
/// is likely to finish, then backed off.
pub fn watch_delay(poll: u32) -> Duration {
    if poll < WATCH_FAST_POLLS {
        WATCH_FAST
    } else {
        WATCH_SLOW
    }
}

/// Whether a periodic check is due `since_last` after the previous one, every `hours`
/// hours. `0` means checks run at app start only.
pub fn check_due(since_last: Duration, hours: u32) -> bool {
    hours != 0 && since_last >= Duration::from_secs(u64::from(hours) * 60 * 60)
}

/// The sessions among `keys` whose agent is `cli`, judged by `cli_of` (the launch a
/// spawn would use). Keys it cannot place are left out.
pub fn sessions_of(
    keys: impl IntoIterator<Item = SessionKey>,
    cli: CliKind,
    cli_of: impl Fn(&SessionKey) -> Option<CliKind>,
) -> Vec<SessionKey> {
    keys.into_iter()
        .filter(|k| !k.is_reserved() && cli_of(k) == Some(cli))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const HOME_WIN: &str = "C:\\Users\\x";
    const HOME_MAC: &str = "/Users/me";
    const HOME_LINUX: &str = "/home/u";

    #[test]
    fn claude_version_output_variants() {
        let cases: &[(&str, Option<&str>)] = &[
            ("2.1.328 (Claude Code)\n", Some("2.1.328")),
            ("\n  2.1.328 (Claude Code)", Some("2.1.328")),
            ("claude 2.2.0-beta.1", Some("2.2.0-beta.1")),
            ("Claude Code", None),
            ("", None),
            ("v2", None),
        ];
        for (out, want) in cases {
            assert_eq!(parse_first_semver(out).as_deref(), *want, "{out:?}");
        }
    }

    fn at(h: u32, m: u32) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(2026, 11, 18, h, m, 0).unwrap()
    }

    #[test]
    fn codex_version_json_trusted_only_when_fresh() {
        let doc = |checked: &str| {
            format!(
                r#"{{"latest_version":"0.163.0","last_checked_at":"{checked}","dismissed_version":null}}"#
            )
        };
        let now = at(12, 0);
        assert_eq!(
            parse_codex_version_json(&doc("2026-11-18T06:00:00.123456Z"), now).as_deref(),
            Some("0.163.0")
        );
        assert_eq!(
            parse_codex_version_json(&doc("2026-11-17T12:30:00Z"), now).as_deref(),
            Some("0.163.0")
        );
        assert_eq!(
            parse_codex_version_json(&doc("2026-11-17T11:59:00Z"), now),
            None,
            "older than a day"
        );
        assert_eq!(
            parse_codex_version_json(&doc("2026-11-19T12:00:00Z"), now),
            None,
            "far in the future"
        );
        assert_eq!(parse_codex_version_json(&doc("yesterday"), now), None);
        assert_eq!(
            parse_codex_version_json(r#"{"last_checked_at":"2026-11-18T06:00:00Z"}"#, now),
            None
        );
        assert_eq!(
            parse_codex_version_json(
                r#"{"latest_version":"soon","last_checked_at":"2026-11-18T06:00:00Z"}"#,
                now
            ),
            None
        );
        assert_eq!(parse_codex_version_json("not json", now), None);
    }

    #[test]
    fn npm_latest_document() {
        assert_eq!(
            parse_npm_latest(r#"{"name":"@openai/codex","version":"0.163.0"}"#).as_deref(),
            Some("0.163.0")
        );
        assert_eq!(parse_npm_latest(r#"{"version":"garbage"}"#), None);
        assert_eq!(parse_npm_latest(r#"{"name":"x"}"#), None);
        assert_eq!(parse_npm_latest("<html>"), None);
    }

    #[test]
    fn lenient_version_parsing() {
        let v = |s: &str| parse_version(s).map(|v| v.to_string());
        assert_eq!(v("0.163.0").as_deref(), Some("0.163.0"));
        assert_eq!(v(" v1.2.3 ").as_deref(), Some("1.2.3"));
        assert_eq!(v("1.2").as_deref(), Some("1.2.0"));
        assert_eq!(v("0.149.0-alpha.1").as_deref(), Some("0.149.0-alpha.1"));
        assert_eq!(v("1"), None);
        assert_eq!(v("x.y.z"), None);
    }

    #[test]
    fn install_kind_by_path() {
        use CliKind::{Claude, Codex};
        use InstallKind::*;
        let cases: &[(CliKind, &str, &str, InstallKind)] = &[
            // Windows
            (
                Codex,
                "C:\\Users\\x\\AppData\\Roaming\\npm\\codex.cmd",
                HOME_WIN,
                Npm,
            ),
            (Codex, "C:\\nvm4w\\nodejs\\codex.cmd", HOME_WIN, Npm),
            (
                Claude,
                "C:\\Users\\x\\.local\\bin\\claude.exe",
                HOME_WIN,
                Native,
            ),
            (
                Codex,
                "C:\\Users\\x\\.local\\bin\\codex.exe",
                HOME_WIN,
                Native,
            ),
            (
                Codex,
                "C:\\Users\\x\\.codex\\bin\\codex.exe",
                HOME_WIN,
                Native,
            ),
            (Claude, "C:\\Tools\\claude.exe", HOME_WIN, Unknown),
            // macOS
            (Codex, "/opt/homebrew/bin/codex", HOME_MAC, Brew),
            (
                Codex,
                "/usr/local/Caskroom/codex/0.163.0/codex",
                HOME_MAC,
                Brew,
            ),
            (
                Claude,
                "/usr/local/Cellar/claude-code/2.1.0/bin/claude",
                HOME_MAC,
                Brew,
            ),
            (Claude, "/Users/me/.local/bin/claude", HOME_MAC, Native),
            (Claude, "/Users/me/.claude/local/claude", HOME_MAC, Native),
            (
                Codex,
                "/Users/me/.nvm/versions/node/v22.0.0/bin/codex",
                HOME_MAC,
                Npm,
            ),
            (Codex, "/usr/local/bin/codex", HOME_MAC, Unknown),
            // An npm global under a brew node still lives in node_modules.
            (
                Codex,
                "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
                HOME_MAC,
                Npm,
            ),
            // Linux
            (Claude, "/home/u/.local/bin/claude", HOME_LINUX, Native),
            (
                Claude,
                "/home/u/.local/bin/claude-wrapper",
                HOME_LINUX,
                Unknown,
            ),
            (
                Codex,
                "/home/u/.npm-global/lib/node_modules/.bin/codex",
                HOME_LINUX,
                Npm,
            ),
            (Codex, "/usr/bin/codex", HOME_LINUX, Unknown),
            // The other CLI's native dir is not native for this one.
            (Codex, "/home/u/.claude/local/codex", HOME_LINUX, Unknown),
        ];
        for (cli, path, home, want) in cases {
            assert_eq!(
                install_kind(*cli, path, path, Some(home)),
                *want,
                "{cli:?} {path}"
            );
        }
        let native = "/home/u/.local/bin/claude";
        assert_eq!(
            install_kind(Claude, native, native, None),
            Unknown,
            "no home, no native rule"
        );
    }

    #[test]
    fn install_kind_follows_the_resolved_path() {
        use CliKind::{Claude, Codex};
        use InstallKind::*;
        let cases: &[(CliKind, &str, &str, InstallKind)] = &[
            // A brew-prefix launcher linking into an npm global is npm...
            (
                Codex,
                "/opt/homebrew/bin/codex",
                "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
                Npm,
            ),
            // ...and one linking into a cask is brew.
            (
                Codex,
                "/opt/homebrew/bin/codex",
                "/opt/homebrew/Caskroom/codex/0.163.0/codex",
                Brew,
            ),
            (
                Codex,
                "/usr/local/bin/codex",
                "/usr/local/lib/node_modules/@openai/codex/bin/codex.js",
                Npm,
            ),
            // A native launcher links into a versions dir no rule knows: the path as
            // found decides.
            (
                Claude,
                "/Users/me/.local/bin/claude",
                "/Users/me/.local/share/claude/versions/2.1.328",
                Native,
            ),
            (Codex, "/usr/bin/codex", "/opt/tools/codex", Unknown),
        ];
        for (cli, path, resolved, want) in cases {
            assert_eq!(
                install_kind(*cli, path, resolved, Some(HOME_MAC)),
                *want,
                "{cli:?} {path} -> {resolved}"
            );
        }
    }

    #[test]
    fn npm_is_looked_for_beside_the_cli_and_in_its_node_prefix() {
        assert_eq!(
            npm_candidates(
                "/Users/me/.nvm/versions/node/v22.0.0/bin/codex",
                "/Users/me/.nvm/versions/node/v22.0.0/lib/node_modules/@openai/codex/bin/codex.js",
                false,
            ),
            vec![
                "/Users/me/.nvm/versions/node/v22.0.0/bin/npm",
                "/Users/me/.nvm/versions/node/v22.0.0/lib/node_modules/@openai/codex/bin/npm",
            ],
            "the prefix bin is the launcher's own directory: listed once"
        );
        assert_eq!(
            npm_candidates(
                "/usr/local/bin/codex",
                "/opt/node/lib/node_modules/@openai/codex/bin/codex.js",
                false,
            ),
            vec![
                "/usr/local/bin/npm",
                "/opt/node/lib/node_modules/@openai/codex/bin/npm",
                "/opt/node/bin/npm",
            ]
        );
        assert_eq!(
            npm_candidates(
                "C:\\nvm4w\\nodejs\\codex.cmd",
                "C:\\nvm4w\\nodejs\\codex.cmd",
                true
            ),
            vec!["C:/nvm4w/nodejs/npm.cmd"]
        );
        assert_eq!(
            npm_candidates(
                "C:\\Users\\x\\AppData\\Roaming\\npm\\codex.cmd",
                "C:\\Users\\x\\AppData\\Roaming\\npm\\node_modules\\@openai\\codex\\bin\\codex.js",
                true,
            ),
            vec![
                "C:/Users/x/AppData/Roaming/npm/npm.cmd",
                "C:/Users/x/AppData/Roaming/npm/node_modules/@openai/codex/bin/npm.cmd",
            ]
        );
        assert!(npm_candidates("codex", "codex", false).is_empty());
    }

    #[test]
    fn an_npm_update_runs_the_installs_own_npm() {
        use CliKind::{Claude, Codex};
        use InstallKind::*;
        // Found: invoked by its quoted absolute path, with forward slashes.
        let cmds = update_commands(
            Codex,
            Npm,
            Some("/Users/me/.nvm/versions/node/v22.0.0/bin/npm"),
            None,
        );
        assert_eq!(
            cmds.run,
            Some(UpdateCommand {
                program: "/Users/me/.nvm/versions/node/v22.0.0/bin/npm".into(),
                program_is_path: true,
                kind: InstallKind::Npm,
                args: "install -g @openai/codex@latest",
            })
        );
        assert_eq!(
            cmds.guidance,
            "'/Users/me/.nvm/versions/node/v22.0.0/bin/npm' install -g @openai/codex@latest"
        );
        // Spaces and quotes survive the POSIX shell.
        let cmds = update_commands(
            Claude,
            Npm,
            Some("C:\\Program Files\\nodejs\\npm.cmd"),
            None,
        );
        assert_eq!(
            cmds.guidance,
            "'C:/Program Files/nodejs/npm.cmd' install -g @anthropic-ai/claude-code@latest"
        );
        assert_eq!(
            cmds.run.unwrap().program,
            "C:/Program Files/nodejs/npm.cmd",
            "forward slashes, unquoted until the shell is known"
        );
        assert_eq!(
            update_commands(Codex, Npm, Some("/opt/it's node/bin/npm"), None).guidance,
            r"'/opt/it'\''s node/bin/npm' install -g @openai/codex@latest"
        );
        // Not found: the bare npm on PATH.
        let cmds = update_commands(Codex, Npm, None, None);
        assert_eq!(
            cmds.run,
            Some(UpdateCommand {
                program: "npm".into(),
                program_is_path: false,
                kind: InstallKind::Npm,
                args: "install -g @openai/codex@latest",
            })
        );
        assert_eq!(cmds.guidance, "npm install -g @openai/codex@latest");
        // Other install kinds ignore it.
        assert_eq!(
            update_commands(Codex, Brew, Some("/x/npm"), None).run,
            Some(UpdateCommand {
                program: "brew".into(),
                program_is_path: false,
                kind: InstallKind::Brew,
                args: "upgrade --cask codex",
            })
        );
        assert_eq!(
            update_commands(Codex, Unknown, Some("/x/npm"), None).guidance,
            "npm install -g @openai/codex@latest"
        );
    }

    #[test]
    fn update_command_per_install_kind() {
        use CliKind::{Claude, Codex};
        use InstallKind::*;
        let cases: &[(CliKind, InstallKind, Option<&str>, &str)] = &[
            (
                Codex,
                Npm,
                Some("npm install -g @openai/codex@latest"),
                "npm install -g @openai/codex@latest",
            ),
            (
                Codex,
                Brew,
                Some("brew upgrade --cask codex"),
                "brew upgrade --cask codex",
            ),
            (Codex, Native, None, "codex update"),
            (Codex, Unknown, None, "npm install -g @openai/codex@latest"),
            (
                Claude,
                Npm,
                Some("npm install -g @anthropic-ai/claude-code@latest"),
                "npm install -g @anthropic-ai/claude-code@latest",
            ),
            (
                Claude,
                Brew,
                Some("brew upgrade --cask claude-code"),
                "brew upgrade --cask claude-code",
            ),
            (Claude, Native, Some("claude update"), "claude update"),
            (
                Claude,
                Unknown,
                None,
                "npm install -g @anthropic-ai/claude-code@latest",
            ),
        ];
        for (cli, kind, run, shown) in cases {
            let cmds = update_commands(*cli, *kind, None, None);
            assert_eq!(
                cmds.run.as_ref().map(UpdateCommand::display).as_deref(),
                *run,
                "{cli:?} {kind:?}"
            );
            assert_eq!(cmds.guidance, *shown, "{cli:?} {kind:?}");
        }
    }

    #[test]
    fn assessment_transitions() {
        let cmd = || Some("npm install -g @openai/codex@latest".to_string());
        assert_eq!(
            assess(false, None, Some("0.163.0"), None, cmd()),
            AgentUpdateState::NotInstalled
        );
        assert_eq!(
            assess(true, None, Some("0.163.0"), None, cmd()),
            AgentUpdateState::Unknown,
            "version probe failed"
        );
        assert_eq!(
            assess(true, Some("0.160.0"), None, None, cmd()),
            AgentUpdateState::Unknown,
            "offline"
        );
        assert_eq!(
            assess(true, Some("garbage"), Some("0.163.0"), None, cmd()),
            AgentUpdateState::Unknown
        );
        assert_eq!(
            assess(true, Some("0.163.0"), Some("0.163.0"), None, cmd()),
            AgentUpdateState::UpToDate
        );
        assert_eq!(
            assess(true, Some("0.164.0"), Some("0.163.0"), None, cmd()),
            AgentUpdateState::UpToDate,
            "ahead of the registry"
        );
        assert_eq!(
            assess(true, Some("0.149.0-alpha.1"), Some("0.149.0"), None, cmd()),
            AgentUpdateState::Available {
                installed: "0.149.0-alpha.1".into(),
                latest: "0.149.0".into(),
                command: cmd(),
            },
            "a pre-release is older than its release"
        );
        assert_eq!(
            assess(true, Some("0.160.0"), Some("0.163.0"), None, None),
            AgentUpdateState::Available {
                installed: "0.160.0".into(),
                latest: "0.163.0".into(),
                command: None,
            }
        );
        assert_eq!(
            assess(
                true,
                Some("0.160.0"),
                Some("0.163.0"),
                Some("0.163.0"),
                cmd()
            ),
            AgentUpdateState::Skipped {
                latest: "0.163.0".into()
            }
        );
        // A newer release than the skipped one re-arms the banner.
        assert_eq!(
            assess(
                true,
                Some("0.160.0"),
                Some("0.164.0"),
                Some("0.163.0"),
                cmd()
            ),
            AgentUpdateState::Available {
                installed: "0.160.0".into(),
                latest: "0.164.0".into(),
                command: cmd(),
            }
        );
        // A garbled skip is ignored.
        assert!(matches!(
            assess(true, Some("0.160.0"), Some("0.163.0"), Some("later"), cmd()),
            AgentUpdateState::Available { .. }
        ));
    }

    #[test]
    fn state_wire_shape() {
        assert_eq!(
            serde_json::to_value(AgentUpdateState::Available {
                installed: "0.160.0".into(),
                latest: "0.163.0".into(),
                command: None,
            })
            .unwrap(),
            serde_json::json!({"type": "available", "installed": "0.160.0", "latest": "0.163.0", "command": null})
        );
        assert_eq!(
            serde_json::to_value(AgentUpdateState::NotInstalled).unwrap(),
            serde_json::json!({"type": "not_installed"})
        );
        assert_eq!(
            serde_json::to_value(RunOutcome::Failed {
                code: 1,
                hint: None
            })
            .unwrap(),
            serde_json::json!({"type": "failed", "code": 1, "hint": null})
        );
        assert_eq!(
            serde_json::to_value(InstallKind::Npm).unwrap(),
            serde_json::json!("npm")
        );
    }

    fn bare(program: &str, args: &'static str) -> UpdateCommand {
        UpdateCommand {
            program: program.into(),
            program_is_path: false,
            kind: InstallKind::Npm,
            args,
        }
    }

    fn path(program: &str, args: &'static str) -> UpdateCommand {
        UpdateCommand {
            program: program.into(),
            program_is_path: true,
            kind: InstallKind::Npm,
            args,
        }
    }

    #[test]
    fn shell_names_classify_into_families() {
        use ShellFamily::*;
        let cases: &[(&str, Option<ShellFamily>)] = &[
            ("pwsh", Some(PowerShell)),
            ("pwsh.exe", Some(PowerShell)),
            ("powershell.exe", Some(PowerShell)),
            ("PowerShell.EXE", Some(PowerShell)),
            (
                "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
                Some(PowerShell),
            ),
            ("bash", Some(Posix)),
            ("bash.exe", Some(Posix)),
            ("C:/Program Files/Git/usr/bin/bash.exe", Some(Posix)),
            ("zsh", Some(Posix)),
            ("-zsh", Some(Posix)),
            ("/bin/zsh", Some(Posix)),
            ("/bin/-bash", Some(Posix)),
            ("sh", Some(Posix)),
            ("dash", Some(Posix)),
            ("ksh", Some(Posix)),
            ("mksh", Some(Posix)),
            ("yash", Some(Posix)),
            ("ash", Some(Posix)),
            ("fish", Some(Fish)),
            ("-fish", Some(Fish)),
            ("/opt/homebrew/bin/fish", Some(Fish)),
            ("cmd.exe", None),
            ("nu", None),
            ("elvish", None),
            ("xonsh", None),
            ("bashful", None),
            ("", None),
        ];
        for (name, want) in cases {
            assert_eq!(ShellFamily::classify(name), *want, "{name:?}");
        }
    }

    #[test]
    fn the_fallback_is_powershell_on_windows_and_posix_elsewhere() {
        assert_eq!(ShellFamily::fallback(true), ShellFamily::PowerShell);
        assert_eq!(ShellFamily::fallback(false), ShellFamily::Posix);
    }

    /// The POSIX line is exactly what was typed before the shell was detected.
    #[test]
    fn posix_rendering_is_unchanged() {
        for windows in [false, true] {
            assert_eq!(
                render_run_line(&bare("claude", "update"), ShellFamily::Posix, windows),
                "claude update; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\""
            );
            assert_eq!(
                render_run_line(
                    &bare("npm", "install -g @openai/codex@latest"),
                    ShellFamily::Posix,
                    windows
                ),
                "npm install -g @openai/codex@latest; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\""
            );
        }
        assert_eq!(
            render_run_line(
                &path("C:/x/npm.cmd", "install -g @openai/codex@latest"),
                ShellFamily::Posix,
                true
            ),
            "'C:/x/npm.cmd' install -g @openai/codex@latest; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\""
        );
        assert_eq!(
            render_run_line(
                &path("/opt/it's node/bin/npm", "install -g @openai/codex@latest"),
                ShellFamily::Posix,
                false
            ),
            r#"'/opt/it'\''s node/bin/npm' install -g @openai/codex@latest; echo "__KEITORA_AGENT_UPDATE_DONE:$?""#
        );
        // The same line the update commands' POSIX guidance gives, plus the sentinel.
        let cmds = update_commands(
            CliKind::Codex,
            InstallKind::Npm,
            Some("C:\\Program Files\\nodejs\\npm.cmd"),
            None,
        );
        assert_eq!(
            render_run_line(cmds.run.as_ref().unwrap(), ShellFamily::Posix, true),
            format!("{}; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\"", cmds.guidance)
        );
    }

    #[test]
    fn powershell_rendering_calls_the_program_and_reports_lastexitcode() {
        let ps = ShellFamily::PowerShell;
        assert_eq!(
            render_run_line(
                &path("C:/x/npm.cmd", "install -g @openai/codex@latest"),
                ps,
                true
            ),
            "$LASTEXITCODE = 1; & 'C:/x/npm.cmd' install -g @openai/codex@latest; \
             echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})\""
        );
        assert_eq!(
            render_run_line(
                &path(
                    "C:/Program Files/nodejs/npm.cmd",
                    "install -g @anthropic-ai/claude-code@latest"
                ),
                ps,
                true
            ),
            "$LASTEXITCODE = 1; & 'C:/Program Files/nodejs/npm.cmd' install -g \
             @anthropic-ai/claude-code@latest; echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})\""
        );
        assert_eq!(
            render_run_line(&bare("claude", "update"), ps, true),
            "$LASTEXITCODE = 1; & claude update; echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})\""
        );
        // A bare npm is npm.cmd only on Windows (npm.ps1 is blocked by default there).
        assert_eq!(
            render_run_line(&bare("npm", "install -g @openai/codex@latest"), ps, true),
            "$LASTEXITCODE = 1; & npm.cmd install -g @openai/codex@latest; \
             echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})\""
        );
        assert_eq!(
            render_run_line(&bare("npm", "install -g @openai/codex@latest"), ps, false),
            "$LASTEXITCODE = 1; & npm install -g @openai/codex@latest; \
             echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})\""
        );
        // A found npm path is never renamed.
        assert!(
            render_run_line(&path("/usr/bin/npm", "x"), ps, true).contains("& '/usr/bin/npm' x")
        );
        // POSIX and fish never rename npm.
        assert!(render_run_line(&bare("npm", "x"), ShellFamily::Posix, true).starts_with("npm x;"));
        assert!(render_run_line(&bare("npm", "x"), ShellFamily::Fish, true).starts_with("npm x;"));
    }

    #[test]
    fn powershell_quoting_doubles_straight_and_curly_single_quotes() {
        let line = |p: &str| render_run_line(&path(p, "x"), ShellFamily::PowerShell, true);
        assert!(line("C:/it's/npm.cmd").contains("& 'C:/it''s/npm.cmd' x;"));
        assert!(line("C:/a\u{2018}b\u{2019}c\u{201A}d\u{201B}e/npm.cmd").contains(
            "& 'C:/a\u{2018}\u{2018}b\u{2019}\u{2019}c\u{201A}\u{201A}d\u{201B}\u{201B}e/npm.cmd' x;"
        ));
        // `$`, backticks and double quotes are literal inside single quotes.
        assert!(line("C:/$x`y\"z/npm.cmd").contains("& 'C:/$x`y\"z/npm.cmd' x;"));
    }

    #[test]
    fn fish_rendering_quotes_its_way_and_reports_status() {
        let fish = ShellFamily::Fish;
        assert_eq!(
            render_run_line(&bare("claude", "update"), fish, false),
            "claude update; echo \"__KEITORA_AGENT_UPDATE_DONE:$status\""
        );
        assert_eq!(
            render_run_line(
                &path(
                    "/Users/me/my node/bin/npm",
                    "install -g @openai/codex@latest"
                ),
                fish,
                false
            ),
            "'/Users/me/my node/bin/npm' install -g @openai/codex@latest; \
             echo \"__KEITORA_AGENT_UPDATE_DONE:$status\""
        );
        assert_eq!(
            render_run_line(&path(r"/opt/it's\node/npm", "x"), fish, false),
            r#"'/opt/it\'s\\node/npm' x; echo "__KEITORA_AGENT_UPDATE_DONE:$status""#
        );
    }

    #[test]
    fn display_text_quotes_only_a_program_with_whitespace() {
        assert_eq!(bare("claude", "update").display(), "claude update");
        assert_eq!(
            path("C:/x/npm.cmd", "install -g @openai/codex@latest").display(),
            "C:/x/npm.cmd install -g @openai/codex@latest"
        );
        assert_eq!(
            path(
                "C:/Program Files/nodejs/npm.cmd",
                "install -g @openai/codex@latest"
            )
            .display(),
            "\"C:/Program Files/nodejs/npm.cmd\" install -g @openai/codex@latest"
        );
        assert_eq!(bare("brew", "").display(), "brew");
    }

    #[test]
    fn sentinel_parsing() {
        let typed = "$ claude update; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\"";
        let cases: &[(&str, Option<i32>)] = &[
            ("", None),
            (typed, None),
            (&format!("{typed}\nUpdating…"), None),
            (
                &format!("{typed}\nUpdated\n__KEITORA_AGENT_UPDATE_DONE:0\n$ "),
                Some(0),
            ),
            (
                &format!("{typed}\n  __KEITORA_AGENT_UPDATE_DONE:127  \r\n"),
                Some(127),
            ),
            ("__KEITORA_AGENT_UPDATE_DONE:-1", Some(-1)),
            // A wrapped command line can start a row with the marker; it still ends in `$?"`.
            ("__KEITORA_AGENT_UPDATE_DONE:$?\"", None),
            ("__KEITORA_AGENT_UPDATE_DONE:", None),
            ("__KEITORA_AGENT_UPDATE_DONE:1x", None),
            ("noise __KEITORA_AGENT_UPDATE_DONE:0", None),
            // The last exit line wins.
            (
                "__KEITORA_AGENT_UPDATE_DONE:1\n__KEITORA_AGENT_UPDATE_DONE:0",
                Some(0),
            ),
        ];
        for (text, want) in cases {
            assert_eq!(parse_sentinel(text), *want, "{text:?}");
        }
    }

    /// Each shell's echoed command line, whole or wrapped onto its own row, never reads
    /// as an exit line; the echo's output does.
    #[test]
    fn sentinel_parsing_ignores_every_shells_echoed_line() {
        let cmd = path("C:/x/npm.cmd", "install -g @openai/codex@latest");
        for (family, prompt) in [
            (ShellFamily::Posix, "$ "),
            (ShellFamily::Fish, "me@host ~> "),
            (ShellFamily::PowerShell, "PS C:\\Users\\x> "),
        ] {
            let line = render_run_line(&cmd, family, true);
            let typed = format!("{prompt}{line}");
            assert_eq!(parse_sentinel(&typed), None, "{typed}");
            // A wrapped row starting at the marker still ends in the variable.
            let tail = &line[line.find(SENTINEL).unwrap()..];
            assert_eq!(parse_sentinel(tail), None, "{tail}");
            assert_eq!(
                parse_sentinel(&format!(
                    "{typed}\nadded 1 package\n__KEITORA_AGENT_UPDATE_DONE:0\n{prompt}"
                )),
                Some(0),
                "{family:?}"
            );
            assert_eq!(
                parse_sentinel(&format!("{typed}\r\n__KEITORA_AGENT_UPDATE_DONE:1\r\n")),
                Some(1),
                "{family:?}"
            );
        }
        for wrapped in [
            "__KEITORA_AGENT_UPDATE_DONE:$status\"",
            "__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})\"",
        ] {
            assert_eq!(parse_sentinel(wrapped), None);
        }
    }

    #[test]
    fn failure_hints() {
        assert_eq!(
            failure_hint(CliKind::Codex, "npm error code EBUSY").as_deref(),
            Some("close running Codex sessions first")
        );
        assert_eq!(
            failure_hint(CliKind::Claude, "npm error code EPERM").as_deref(),
            Some("close running Claude sessions first")
        );
        assert_eq!(
            failure_hint(CliKind::Codex, "npm error code EACCES").as_deref(),
            Some("needs elevated permissions; run the command with sudo in your own terminal")
        );
        assert_eq!(failure_hint(CliKind::Codex, "ebusy, lowercase"), None);
        assert_eq!(failure_hint(CliKind::Codex, "network timeout"), None);
    }

    #[test]
    fn run_outcomes() {
        use CliKind::Codex;
        assert_eq!(
            run_outcome(Codex, 0, Some("0.160.0"), Some("0.163.0"), ""),
            RunOutcome::Updated {
                from: Some("0.160.0".into()),
                to: "0.163.0".into()
            }
        );
        assert_eq!(
            run_outcome(Codex, 0, None, Some("0.163.0"), ""),
            RunOutcome::Updated {
                from: None,
                to: "0.163.0".into()
            }
        );
        assert_eq!(
            run_outcome(Codex, 0, Some("0.160.0"), Some("0.160.0"), ""),
            RunOutcome::Unchanged {
                version: Some("0.160.0".into())
            }
        );
        assert_eq!(
            run_outcome(Codex, 0, Some("0.160.0"), None, ""),
            RunOutcome::Unchanged {
                version: Some("0.160.0".into())
            }
        );
        assert_eq!(
            run_outcome(Codex, 1, Some("0.160.0"), Some("0.160.0"), "EBUSY"),
            RunOutcome::Failed {
                code: 1,
                hint: Some("close running Codex sessions first".into())
            }
        );
    }

    #[test]
    fn watch_polls_fast_then_backs_off() {
        let ms = |n: u64| Duration::from_millis(n);
        assert_eq!(watch_delay(0), ms(500));
        assert_eq!(watch_delay(9), ms(500));
        assert_eq!(watch_delay(10), ms(2000));
        assert_eq!(watch_delay(500), ms(2000));
    }

    #[test]
    fn interval_schedule() {
        let h = |n: u64| Duration::from_secs(n * 60 * 60);
        assert!(!check_due(h(1000), 0), "0 means app start only");
        assert!(!check_due(h(5), 6));
        assert!(check_due(h(6), 6));
        assert!(check_due(h(7), 6));
        assert!(check_due(h(1), 1));
        assert!(!check_due(Duration::from_secs(3599), 1));
        assert!(check_due(h(168), 168));
    }

    #[test]
    fn sessions_of_filters_by_cli_and_drops_unplaced_and_reserved() {
        let key = |p: &str, w: &str| SessionKey {
            project: p.into(),
            worktree: w.into(),
        };
        let keys = vec![
            key("proj", "alpha"),
            key("proj", "bravo"),
            key("other-proj", "main"),
            SessionKey::agent_update(),
        ];
        let cli_of = |k: &SessionKey| match k.worktree.as_str() {
            "alpha" | "agent-update" => Some(CliKind::Codex),
            "bravo" => Some(CliKind::Claude),
            _ => None,
        };
        assert_eq!(
            sessions_of(keys.clone(), CliKind::Codex, cli_of),
            vec![key("proj", "alpha")]
        );
        assert_eq!(
            sessions_of(keys, CliKind::Claude, cli_of),
            vec![key("proj", "bravo")]
        );
    }

    #[test]
    fn parse_first_semver_reads_agy_output() {
        assert_eq!(parse_first_semver("1.5.18\n").as_deref(), Some("1.5.18"));
        assert_eq!(parse_first_semver("1.5.18").as_deref(), Some("1.5.18"));
        assert_eq!(parse_first_semver(""), None);
        assert_eq!(parse_first_semver("agy"), None);
    }

    #[test]
    fn parse_manifest_latest_reads_version() {
        assert_eq!(
            parse_manifest_latest(r#"{"version":"1.5.18","url":"u","sha512":"s"}"#).as_deref(),
            Some("1.5.18")
        );
    }

    #[test]
    fn parse_manifest_latest_rejects_bad_bodies() {
        for body in ["{}", r#"{"version":3}"#, r#"{"version":"x"}"#, "not json"] {
            assert_eq!(parse_manifest_latest(body), None, "{body:?}");
        }
    }

    #[test]
    fn install_kind_native_for_agy_windows_path() {
        #[cfg(windows)]
        {
            let exe = r"C:\Users\x\AppData\Local\agy\bin\agy.exe";
            assert_eq!(
                install_kind(CliKind::Antigravity, exe, exe, Some(HOME_WIN)),
                InstallKind::Native
            );
        }
        let exe = "/home/u/.local/bin/agy";
        assert_eq!(
            install_kind(CliKind::Antigravity, exe, exe, Some(HOME_LINUX)),
            InstallKind::Native
        );
    }

    #[test]
    fn agy_has_no_npm_or_brew_update() {
        let hint = install_hint(CliKind::Antigravity).unwrap();
        for kind in [InstallKind::Npm, InstallKind::Brew, InstallKind::Unknown] {
            let cmds = update_commands(
                CliKind::Antigravity,
                kind,
                None,
                Some("/home/u/.local/bin/agy"),
            );
            assert_eq!(cmds.run, None, "{kind:?}");
            assert_eq!(cmds.guidance, hint, "{kind:?}");
        }
    }

    #[test]
    fn agy_native_update_runs_the_found_exe_by_path() {
        let exe = "C:\\Users\\x\\AppData\\Local\\agy\\bin\\agy.exe";
        let cmds = update_commands(CliKind::Antigravity, InstallKind::Native, None, Some(exe));
        let run = cmds.run.clone().unwrap();
        assert_eq!(
            run,
            UpdateCommand {
                program: "C:/Users/x/AppData/Local/agy/bin/agy.exe".into(),
                program_is_path: true,
                kind: InstallKind::Native,
                args: "update",
            }
        );
        assert_eq!(
            cmds.guidance,
            "'C:/Users/x/AppData/Local/agy/bin/agy.exe' update"
        );
        assert_eq!(
            render_run_line(&run, ShellFamily::Posix, true),
            "'C:/Users/x/AppData/Local/agy/bin/agy.exe' update; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\""
        );
        assert_eq!(
            render_run_line(&run, ShellFamily::Fish, true),
            "'C:/Users/x/AppData/Local/agy/bin/agy.exe' update; echo \"__KEITORA_AGENT_UPDATE_DONE:$status\""
        );
        assert_eq!(
            render_run_line(&run, ShellFamily::PowerShell, true),
            "$LASTEXITCODE = 1; & 'C:/Users/x/AppData/Local/agy/bin/agy.exe' update; echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})\""
        );

        // A unix install path with a quote is escaped per shell.
        let odd = "/home/it's me/.local/bin/agy";
        let run = update_commands(CliKind::Antigravity, InstallKind::Native, None, Some(odd))
            .run
            .unwrap();
        assert_eq!(
            render_run_line(&run, ShellFamily::Posix, false),
            r#"'/home/it'\''s me/.local/bin/agy' update; echo "__KEITORA_AGENT_UPDATE_DONE:$?""#
        );
        assert_eq!(
            render_run_line(&run, ShellFamily::Fish, false),
            r#"'/home/it\'s me/.local/bin/agy' update; echo "__KEITORA_AGENT_UPDATE_DONE:$status""#
        );
        assert_eq!(
            render_run_line(&run, ShellFamily::PowerShell, false),
            r#"$LASTEXITCODE = 1; & '/home/it''s me/.local/bin/agy' update; echo "__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {0} else {$LASTEXITCODE})""#
        );
    }

    #[test]
    fn agy_native_update_without_an_exe_runs_agy_update() {
        let cmds = update_commands(CliKind::Antigravity, InstallKind::Native, None, None);
        assert_eq!(
            cmds.run,
            Some(UpdateCommand {
                program: "agy".into(),
                program_is_path: false,
                kind: InstallKind::Native,
                args: "update",
            })
        );
        assert_eq!(cmds.guidance, "agy update");
    }

    #[test]
    fn cli_titles_come_from_the_spec() {
        for cli in CliKind::ALL {
            assert_eq!(cli_title(cli), cli.spec().title);
        }
    }

    #[test]
    fn install_hint_is_only_for_antigravity() {
        assert_eq!(install_hint(CliKind::Claude), None);
        assert_eq!(install_hint(CliKind::Codex), None);
        assert!(install_hint(CliKind::Antigravity).is_some_and(|h| !h.is_empty()));
    }

    /// The codex startup update screen, as `pane read` returns it (scrubbed).
    const CODEX_UPDATE_SCREEN: &str = "  \u{2728} Update available! 0.160.0 -> 0.163.0

  Release notes: https://example.com/releases/latest

\u{203a} 1. Update now (runs `npm install -g @openai/codex`)
  2. Skip
  3. Skip until next version

  Press enter to continue
";

    /// An ordinary codex start screen.
    const CODEX_NORMAL_SCREEN: &str = ">_ OpenAI Codex (v0.160.0)

 model:     gpt-5   /model to change
 directory: ~/repos/proj

 To get started, describe a task or try one of these commands:
\u{203a}
";

    #[test]
    fn codex_update_screen_table() {
        let cases: &[(&str, &str, bool)] = &[
            ("update screen", CODEX_UPDATE_SCREEN, true),
            (
                "heading and skip-until only",
                "Update available!\n3. Skip until next version",
                false,
            ),
            (
                "heading and update-now only",
                "Update available!\n1. Update now",
                false,
            ),
            (
                "all three, anywhere on the screen",
                "Update available! 0.1.0 -> 0.2.0\n1. Update now\n3. Skip until next version",
                true,
            ),
            (
                "partial: heading only",
                "  Update available! 0.160.0 -> 0.163.0",
                false,
            ),
            (
                "partial: choices only",
                "1. Update now\n2. Skip\n3. Skip until next version",
                false,
            ),
            ("normal codex screen", CODEX_NORMAL_SCREEN, false),
            (
                "unrelated",
                "$ cargo build\n   Compiling proj v0.1.0",
                false,
            ),
            ("empty", "", false),
        ];
        for (label, screen, want) in cases {
            assert_eq!(is_codex_update_screen(screen), *want, "{label}");
        }
    }

    #[test]
    fn cmd_line_reports_the_exit_code_after_a_call_echo() {
        assert_eq!(
            render_run_line(
                &path("C:/sb/bin/npm/npm.exe", "install -g @openai/codex@latest"),
                ShellFamily::Cmd,
                true
            ),
            r#""C:\sb\bin\npm\npm.exe" install -g @openai/codex@latest & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%"#
        );
        assert_eq!(
            render_run_line(&path("C:/sb/bin/tool.exe", ""), ShellFamily::Cmd, false),
            r#""C:\sb\bin\tool.exe" & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%"#
        );
        assert_eq!(
            render_run_line(&bare("claude", "update"), ShellFamily::Cmd, true),
            "claude update & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%"
        );
        // The echoed command line starts with the prompt, never with the marker.
        assert_eq!(
            parse_sentinel(
                r#"C:\Users\x>"C:\sb\bin\tool.exe" & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%
__KEITORA_AGENT_UPDATE_DONE:3
"#
            ),
            Some(3)
        );
    }

    #[test]
    fn classify_cmd_reads_cmd_and_cmd_exe_only() {
        for name in [
            "cmd",
            "cmd.exe",
            "CMD.EXE",
            r"C:\Windows\System32\cmd.exe",
            "C:/Windows/System32/cmd.exe",
            " cmd.exe ",
        ] {
            assert_eq!(
                ShellFamily::classify_cmd(name),
                Some(ShellFamily::Cmd),
                "{name}"
            );
        }
        for name in ["pwsh.exe", "bash", "cmdx.exe", "xcmd", "cmd.com", "", "nu"] {
            assert_eq!(ShellFamily::classify_cmd(name), None, "{name}");
        }
    }

    #[test]
    fn classify_still_refuses_cmd() {
        for name in ["cmd", "cmd.exe", r"C:\Windows\System32\cmd.exe"] {
            assert_eq!(ShellFamily::classify(name), None, "{name}");
        }
    }

    #[test]
    fn posix_safe_refuses_what_a_single_quoted_path_cannot_hold() {
        assert!(posix_safe(&path(
            "/Users/me/a b/$x `y` é/npm",
            "install -g x"
        )));
        for program in ["/a'b/npm", "/a\\b/npm", "/a\nb/npm", "/a\u{1b}/npm"] {
            assert!(!posix_safe(&path(program, "update")), "{program:?}");
        }
        assert!(!posix_safe(&path("/a/npm", "install\nx")));
        // What it lets through is typed inside single quotes, in both shells.
        let cmd = path("/Users/me/a b/$x/claude", "update");
        for (family, exit) in [(ShellFamily::Posix, "$?"), (ShellFamily::Fish, "$status")] {
            assert_eq!(
                render_run_line(&cmd, family, false),
                format!("'/Users/me/a b/$x/claude' update; echo \"{SENTINEL}{exit}\"")
            );
        }
    }

    #[test]
    fn npm_on_unix_installs_where_its_config_says() {
        let home = "/Users/me";
        type Vars<'a> = &'a [(&'a str, &'a str)];
        let at = |npm_dir: &str, vars: Vars, files: Vars| {
            let get = |list: Vars, k: &str| {
                let hit = list.iter().find(|(n, _)| *n == k);
                hit.map(|(_, v)| v.to_string())
            };
            npm_global_bin_unix(npm_dir, Some(home), &|k| get(vars, k), &|f| get(files, f))
        };
        let brew = "/opt/homebrew/bin";
        assert_eq!(at(brew, &[], &[]), brew);
        assert_eq!(at("/opt/homebrew/bin/", &[], &[]), brew);
        let nvm = "/Users/me/.nvm/versions/node/v22.1.0/bin";
        assert_eq!(at(nvm, &[], &[]), nvm);
        for name in ["NPM_CONFIG_PREFIX", "npm_config_prefix"] {
            let global = [(name, "/Users/me/.npm-global/")];
            assert_eq!(at(brew, &global, &[]), "/Users/me/.npm-global/bin");
            assert_eq!(at(brew, &[(name, " ")], &[]), brew, "blank");
        }
        let rc = "/Users/me/.npmrc";
        let homes = [("HOME", home)];
        for text in [
            "prefix=~/.npm-global",
            "x=1\nprefix = \"${HOME}/.npm-global\"\n",
        ] {
            assert_eq!(
                at(brew, &homes, &[(rc, text)]),
                "/Users/me/.npm-global/bin",
                "{text}"
            );
        }
        assert_eq!(at(brew, &homes, &[(rc, "prefix=\n")]), brew, "blank");
        assert_eq!(
            at(brew, &[], &[(rc, "prefix=${NOPE}/g")]),
            "${NOPE}/g/bin",
            "matches no folder"
        );
        let builtin = ("/opt/homebrew/lib/node_modules/npm/npmrc", "prefix=/built");
        let global = ("/opt/homebrew/etc/npmrc", "prefix=/global");
        assert_eq!(at(brew, &[], &[builtin]), "/built/bin");
        assert_eq!(at(brew, &[], &[builtin, global]), "/global/bin");
        assert_eq!(
            at(brew, &[], &[builtin, global, (rc, "prefix=/mine")]),
            "/mine/bin"
        );
    }

    #[test]
    fn cmd_safe_refuses_each_metacharacter_and_percent() {
        assert!(cmd_safe(&path(
            "C:/sb/bin/npm/npm.exe",
            "install -g @openai/codex@latest"
        )));
        assert!(cmd_safe(&bare("npm", "")));
        for c in CMD_METACHARS {
            let program = format!("C:/sb/bin{c}/npm.exe");
            assert!(!cmd_safe(&path(&program, "x")), "program with {c:?}");
            let args: &'static str = Box::leak(format!("install {c} x").into_boxed_str());
            assert!(
                !cmd_safe(&path("C:/sb/bin/npm.exe", args)),
                "args with {c:?}"
            );
        }
        assert!(!cmd_safe(&bare("npm", "install %PATH%")));
        assert!(!cmd_safe(&bare("npm", "install\r\nx")));
        assert!(!cmd_safe(&bare("np\tm", "x")));
    }

    #[test]
    fn named_npm_candidates_keep_directory_then_name_order() {
        assert_eq!(
            npm_candidates_named(
                "C:/sb/bin/npm/codex.exe",
                "C:/sb/bin/npm/node_modules/@openai/codex/bin/codex.js",
                true,
                &["npm.cmd", "npm.exe"],
            ),
            vec![
                "C:/sb/bin/npm/npm.cmd",
                "C:/sb/bin/npm/npm.exe",
                "C:/sb/bin/npm/node_modules/@openai/codex/bin/npm.cmd",
                "C:/sb/bin/npm/node_modules/@openai/codex/bin/npm.exe",
            ],
            "the Windows prefix is the launcher's own directory: listed once"
        );
        // The platform default is the single usual name.
        for windows in [false, true] {
            let npm = if windows { "npm.cmd" } else { "npm" };
            assert_eq!(
                npm_candidates(
                    "/usr/local/bin/codex",
                    "/opt/node/lib/node_modules/x",
                    windows
                ),
                npm_candidates_named(
                    "/usr/local/bin/codex",
                    "/opt/node/lib/node_modules/x",
                    windows,
                    &[npm]
                )
            );
        }
    }

    #[test]
    fn each_run_args_names_its_program_and_nothing_else_does() {
        use CliKind::{Antigravity, Claude, Codex};
        use InstallKind::{Brew, Native, Npm};
        let typed = |cli, kind| typed_update(cli, kind).map(|t| (t.program, t.args, t.kind));
        assert_eq!(
            typed(Claude, Npm),
            Some((
                "npm".into(),
                "install -g @anthropic-ai/claude-code@latest",
                Npm
            ))
        );
        assert_eq!(
            typed(Claude, Native),
            Some(("claude".into(), "update", Native))
        );
        assert_eq!(
            typed(Codex, Npm),
            Some(("npm".into(), "install -g @openai/codex@latest", Npm))
        );
        // Codex's own updater is only suggested; Homebrew is never typed.
        assert_eq!(typed(Codex, Native), None);
        assert_eq!(typed(Claude, Brew), None);
        assert_eq!(
            typed_update_kind("brew", "upgrade --cask claude-code"),
            None
        );
        assert_eq!(
            typed_update_kind("npm", "install -g @openai/codex@latest"),
            Some(Npm)
        );
        assert_eq!(typed_update_kind("claude", "update"), Some(Native));
        // Another program, extra or altered words, and nothing at all.
        for (program, args) in [
            ("codex", "update"),
            ("claude", "install -g @anthropic-ai/claude-code@latest"),
            (
                "npm",
                "install -g @anthropic-ai/claude-code@latest --prefix D:/x",
            ),
            ("npm", "install -g @anthropic-ai/claude-code"),
            ("claude", " update"),
            ("claude", "update now"),
            ("npm", ""),
        ] {
            assert_eq!(typed_update_kind(program, args), None, "{program} {args:?}");
        }
        // Antigravity has no npm package, and its updater runs as `agy`.
        assert_eq!(typed(Antigravity, Npm), None);
        assert_eq!(typed_update_kind("agy", "update"), Some(Native));
        // Every command a run types for Claude or Codex names the program it runs.
        for cli in [Claude, Codex] {
            for kind in [Npm, Native] {
                if let Some(run) = update_commands(cli, kind, None, None).run {
                    assert_eq!(run.kind, kind, "{cli:?}");
                    assert_eq!(
                        typed_update_kind(&run.program, run.args),
                        Some(kind),
                        "{cli:?} {kind:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn npm_global_prefix_follows_npm_s_own_config_order() {
        use std::collections::HashMap;
        let vars: HashMap<&str, &str> = [("APPDATA", r"C:\Users\x\AppData\Roaming")].into();
        let var = |k: &str| vars.get(k).map(|v| v.to_string());
        let node = r"C:\Program Files\nodejs";
        let builtin = "C:/Program Files/nodejs/node_modules/npm/npmrc";
        let files = |entries: &[(&str, &str)]| -> HashMap<String, String> {
            entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let prefix = |files: &HashMap<String, String>, var: &dyn Fn(&str) -> Option<String>| {
            npm_global_prefix(node, Some("C:/Users/x"), var, &|f| files.get(f).cloned())
        };
        // The Node installer's builtin npmrc: `${APPDATA}\npm`.
        let installer = files(&[(builtin, "prefix=${APPDATA}\\npm\n")]);
        assert_eq!(prefix(&installer, &var), "C:/Users/x/AppData/Roaming/npm");
        // The user's own npmrc wins over it (quoted, the last one set).
        let user = files(&[
            (builtin, "prefix=${APPDATA}\\npm\n"),
            (
                "C:/Users/x/.npmrc",
                "; comment\nprefix = D:\\old\nprefix = \"D:\\npm-global\\\"\n",
            ),
        ]);
        assert_eq!(prefix(&user, &var), "D:/npm-global");
        // NPM_CONFIG_PREFIX wins over both.
        let env = |k: &str| (k == "NPM_CONFIG_PREFIX").then(|| r"E:\pfx".to_string());
        assert_eq!(prefix(&user, &env), "E:/pfx");
        // Nothing set: npm's own folder.
        assert_eq!(prefix(&HashMap::new(), &var), "C:/Program Files/nodejs");
        // An unknown variable stays as written.
        let unknown = files(&[(builtin, "prefix=${NOPE}\\npm")]);
        assert_eq!(prefix(&unknown, &var), "${NOPE}/npm");
    }
}
