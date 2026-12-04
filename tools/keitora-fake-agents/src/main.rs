//! `keitora-fake-agents`: the fake agent CLIs a run on a Test home launches instead of real
//! ones. A dev tool, never bundled. `keitora-test-home` copies this one binary into the
//! Test home's `bin` under each CLI's name, and the name it was started as picks its role:
//!
//! - `codex app-server`: the app-server handshake and a session import that succeeds with
//!   thread `mock-thread-1`.
//! - `codex exec resume … -o <file>`: writes a handoff summary to `<file>`.
//! - `codex --version`: `codex-cli 0.166.0`; `claude --version`: `2.0.0 (Claude Code)`;
//!   `agy --version`: `1.5.17`.
//! - those three first record the run in `<name>.record` beside itself, then check the
//!   no home or scratch variable ([`HOME_VARS`]) points outside the Test home, and exit
//!   [`EXIT_ENV`] otherwise;
//! - `codex`, `claude` or `agy` with any other arguments (a pane launch): prints
//!   `keitora fake agent: <name> ready` (holding the Test home's fake agent banner, which a
//!   pane smoke waits for) and a `<name>>` prompt, records its arguments and environment
//!   names in `<name>.record` beside itself, answers each line typed (ended by `\r`, `\n`
//!   or both) on its own row, followed by the prompt, and exits on `exit`: `echo <text>`
//!   prints `<text>` the way a shell does (so `<text>` starts its row, which is what the
//!   app's session smoke looks for), any other line is echoed as typed; every
//!   byte it reads is logged as hex to `<name>.input` beside itself (one line per read);
//! - a `claude` pane launch keeps Claude's transcripts in the Test home's own Claude home
//!   (`CLAUDE_CONFIG_DIR\projects\<encoded cwd>`, used only when `CLAUDE_CONFIG_DIR` is set
//!   and lies inside the Test home): no arguments writes a new `<id>.jsonl` and runs;
//!   `--resume <id>` runs only when `<id>.jsonl` is there and `--continue` only when any
//!   transcript is, else each exits [`EXIT_NO_CONVERSATION`] as real Claude does (the
//!   autonomy flags a launch adds are ignored there). Any other arguments, or no Claude
//!   home in the Test home, run as before and touch no transcript;
//! - a record holds the role, the arguments, every variable's name and the values of
//!   [`RECORDED_VALUES`] only (plus [`PANE_RECORDED_VALUES`] on a pane launch): the
//!   Test home's own folders, never another value, so no token is ever written;
//! - `npm`: records its arguments in `npm.record` beside itself and exits with the code in
//!   `KEITORA_FAKE_NPM_EXIT` (default 0), or 3 when an argument is `--exit-3`.
//!
//! - `KEITORA_FAKE_AGENT_MODE` picks how a pane launch draws (other roles ignore it):
//!   unset or empty is the line mode above; `redraw` redraws a four-row frame in place on
//!   every key, as a full-screen agent UI does ([`frame`]); any other value exits
//!   [`EXIT_USAGE`].
//!
//! It only runs inside a Test home (a folder above it holds the marker), never reads a
//! home folder but the Test home's own Claude home, and writes only beside itself, in that
//! Claude home, or where a flow inside the Test home asks.
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use keitora_tasks::path_key::{disk_key, is_within};
use serde_json::{json, Value};

mod hooks;

/// The marker file at a Test home's root (`keitora_test_home::MARKER`, which this crate
/// can't import; `tests/marker.rs` pins that the two agree).
const MARKER: &str = "keitora-test-home.toml";

/// Variables naming a home or scratch folder; each one that is set and non-empty must lie
/// inside the Test home's root.
const HOME_VARS: [&str; 11] = [
    "TEMP",
    "TMP",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "KEITORA_HOME",
    "KEITORA_CONFIG_HOME",
    "HERDR_HOME",
];

/// The autonomy flags `keitora_core::resume::agent_args` adds to a launch: Claude's and
/// Antigravity's, then Codex's two.
const AUTONOMY_FLAGS: [&str; 3] = [
    "--dangerously-skip-permissions",
    "--dangerously-bypass-approvals-and-sandbox",
    "--dangerously-bypass-hook-trust",
];

/// The variables whose values a record holds: path variables, never anything else.
const RECORDED_VALUES: [&str; 10] = [
    "USERPROFILE",
    "HOME",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "KEITORA_HOME",
    "KEITORA_CONFIG_HOME",
];

/// Recorded too on a pane launch: the paths the Test home's herdr server hands its panes,
/// where herdr's own binary lives, and the pane's `PATH` (what comes first on it).
const PANE_RECORDED_VALUES: [&str; 4] = [
    "HERDR_SOCKET_PATH",
    "HERDR_CONFIG_PATH",
    "HERDR_BIN_PATH",
    "PATH",
];

/// The variables a pane launch must see. Without `KEITORA_HOME` and `KEITORA_CONFIG_HOME`
/// it still runs, writing no hook rows.
const PANE_ENV: [&str; 1] = ["PATH"];

/// The version `codex --version` reports.
const CODEX_VERSION: &str = "codex-cli 0.166.0";
/// The version `claude --version` reports.
const CLAUDE_VERSION: &str = "2.0.0 (Claude Code)";
/// The version `agy --version` reports.
const AGY_VERSION: &str = "1.5.17";
/// The thread a successful import reports.
const THREAD_ID: &str = "mock-thread-1";
/// The import id the import request answers.
const IMPORT_ID: &str = "fake-import-1";

/// Started under a name with no role.
const EXIT_USAGE: u8 = 2;
/// A home or scratch variable points outside the Test home.
const EXIT_ENV: u8 = 64;
/// Not inside a Test home, or asked to write outside it.
const EXIT_OUTSIDE: u8 = 65;
/// An I/O failure.
const EXIT_IO: u8 = 66;
/// Claude was asked to resume or continue a conversation its transcripts don't hold.
const EXIT_NO_CONVERSATION: u8 = 1;

/// What the fake does for one run.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Role {
    AppServer,
    ExecResume {
        out: Option<String>,
    },
    /// `<name> --version` (`codex`, `claude` or `agy`).
    Version {
        name: String,
    },
    /// A pane launch of `name` (`codex`, `claude` or `agy`).
    Agent {
        name: String,
    },
    Npm,
    Unknown {
        name: String,
    },
}

/// The role of a run started as `stem` with `args` (without the program name). Leading
/// `-c <key=value>` overrides (every Codex launch sends one) are skipped.
fn role(stem: &str, args: &[String]) -> Role {
    let name = stem.to_ascii_lowercase();
    match name.as_str() {
        "npm" => Role::Npm,
        // Antigravity's `-c` is its continue, not a config override: no words are skipped.
        "claude" | "agy" => match args {
            [v] if v == "--version" => Role::Version { name },
            _ => Role::Agent { name },
        },
        "codex" => {
            let mut rest = args;
            while rest.len() >= 2 && (rest[0] == "-c" || rest[0] == "--config") {
                rest = &rest[2..];
            }
            match rest {
                [v] if v == "--version" => Role::Version { name },
                [first, ..] if first == "app-server" => Role::AppServer,
                [a, b, ..] if a == "exec" && b == "resume" => Role::ExecResume {
                    out: rest
                        .windows(2)
                        .find(|w| w[0] == "-o" || w[0] == "--output-last-message")
                        .map(|w| w[1].clone()),
                },
                _ => Role::Agent { name },
            }
        }
        _ => Role::Unknown { name },
    }
}

/// The nearest folder at or above `start` holding the Test home marker.
fn test_home_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|a| a.join(MARKER).is_file())
        .map(Path::to_path_buf)
}

/// Each [`HOME_VARS`] value in `vars` that lies outside the Test home at `root` (names
/// compared case-insensitively, Windows' rule; paths once canonical). A missing or extra
/// variable is no problem: a probe inherits the app's environment, and `PATH` is not
/// checked (what a launch ran is checked by the Test home's launcher).
fn env_problems(vars: &[(String, OsString)], root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for (k, v) in vars {
        if v.is_empty() || !HOME_VARS.iter().any(|n| n.eq_ignore_ascii_case(k)) {
            continue;
        }
        let path = Path::new(v);
        if !hooks::within(path, root) {
            out.push(format!(
                "{k} is {}, outside {}",
                path.display(),
                root.display()
            ));
        }
    }
    out
}

/// `args` without the autonomy flags ([`AUTONOMY_FLAGS`]) wherever they appear: they
/// change how an agent asks, not what it starts.
fn strip_autonomy(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|a| !AUTONOMY_FLAGS.contains(&a.as_str()))
        .cloned()
        .collect()
}

/// One run's record: its role, its arguments, every variable's name (sorted, case
/// ignored) and the value of each variable `values` names, keyed by that name. No other
/// value is ever written.
fn record_of(role: &str, args: &[String], vars: &[(String, OsString)], values: &[&str]) -> Value {
    let mut keys: Vec<String> = vars.iter().map(|(k, _)| k.clone()).collect();
    keys.sort_by_key(|k| k.to_ascii_lowercase());
    let mut kept = serde_json::Map::new();
    for name in values {
        if let Some((_, v)) = vars.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            kept.insert(
                name.to_string(),
                Value::from(v.to_string_lossy().into_owned()),
            );
        }
    }
    json!({ "role": role, "argv": args, "env": keys, "values": kept })
}

/// The variables of this process, without Windows' hidden `=C:` drive entries.
fn own_vars() -> Vec<(String, OsString)> {
    std::env::vars_os()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v))
        .filter(|(k, _)| !k.starts_with('='))
        .collect()
}

/// The app-server's answer to one JSON-RPC line, as the lines to write back. `codex_home`
/// is the home `initialize` reports.
fn app_server_reply(msg: &Value, codex_home: &str) -> Vec<Value> {
    let id = msg.get("id").cloned();
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(id) = id else {
        return Vec::new(); // a notification (`initialized`)
    };
    match method {
        "initialize" => vec![json!({
            "id": id,
            "result": { "userAgent": "keitora-fake-agents/0.166.0", "codexHome": codex_home },
        })],
        "externalAgentConfig/import" => vec![
            json!({ "id": id, "result": { "importId": IMPORT_ID } }),
            json!({
                "method": "externalAgentConfig/import/completed",
                "params": {
                    "importId": IMPORT_ID,
                    "itemTypeResults": [{
                        "itemType": "SESSIONS",
                        "successes": [{ "target": THREAD_ID }],
                        "failures": []
                    }]
                },
            }),
        ],
        _ => vec![json!({
            "id": id,
            "error": { "code": -32601, "message": format!("the fake agent has no {method}") },
        })],
    }
}

/// The handoff summary `exec resume` writes.
fn handoff_summary() -> Value {
    json!({
        "goal": "Continue the fake agent's session.",
        "key_decisions": ["the fake agent summarized this session"],
        "next_steps": ["carry on where the fake left off"],
        "open_files": [],
        "notes": "written by keitora-fake-agents",
    })
}

/// Append `line` to `file`.
fn append(file: &Path, line: &Value) -> Result<(), String> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|e| format!("open {}: {e}", file.display()))?;
    writeln!(f, "{line}").map_err(|e| format!("write {}: {e}", file.display()))
}

fn main() -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return fail(EXIT_IO, &format!("can't tell where it runs: {e}")),
    };
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let role = role(&stem, &args);
    if let Role::Unknown { name } = &role {
        return fail(
            EXIT_USAGE,
            &format!(
                "started as {name}; copy it in as codex, claude, agy or npm (.exe on Windows)"
            ),
        );
    }
    let Some(root) = test_home_root(&dir) else {
        return fail(
            EXIT_OUTSIDE,
            &format!("{} is not inside a Test home", dir.display()),
        );
    };
    match role {
        Role::AppServer | Role::ExecResume { .. } | Role::Version { .. } => {
            let vars = own_vars();
            let (name, what) = match &role {
                Role::AppServer => ("codex", "app-server"),
                Role::ExecResume { .. } => ("codex", "exec-resume"),
                Role::Version { name } => (name.as_str(), "version"),
                _ => unreachable!("matched above"),
            };
            let record = record_of(what, &args, &vars, &RECORDED_VALUES);
            if let Err(e) = append(&dir.join(format!("{name}.record")), &record) {
                return fail(EXIT_IO, &e);
            }
            let problems = env_problems(&vars, &root);
            if !problems.is_empty() {
                return fail(
                    EXIT_ENV,
                    &format!("not the Test home's env: {}", problems.join("; ")),
                );
            }
            match role {
                Role::Version { name } => {
                    let version = match name.as_str() {
                        "claude" => CLAUDE_VERSION,
                        "agy" => AGY_VERSION,
                        _ => CODEX_VERSION,
                    };
                    println!("{version}");
                    ExitCode::SUCCESS
                }
                Role::AppServer => app_server(),
                Role::ExecResume { out } => exec_resume(out.as_deref(), &root),
                _ => unreachable!("matched above"),
            }
        }
        Role::Agent { name } => {
            let mode = std::env::var(MODE_ENV).ok();
            match agent_mode(mode.as_deref()) {
                Ok(mode) => agent(&name, &args, &dir, &root, mode),
                Err(why) => fail(EXIT_USAGE, &why),
            }
        }
        Role::Npm => npm(&args, &dir),
        Role::Unknown { .. } => unreachable!("returned above"),
    }
}

/// Serve the app-server protocol on stdin until it closes.
fn app_server() -> ExitCode {
    let codex_home = std::env::var("CODEX_HOME").unwrap_or_default();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        for reply in app_server_reply(&msg, &codex_home) {
            if writeln!(stdout, "{reply}")
                .and_then(|_| stdout.flush())
                .is_err()
            {
                return ExitCode::SUCCESS; // the client went away
            }
        }
    }
    ExitCode::SUCCESS
}

/// Write the handoff summary to `out`, which must lie inside the Test home.
fn exec_resume(out: Option<&str>, root: &Path) -> ExitCode {
    let Some(out) = out else {
        return fail(EXIT_USAGE, "exec resume needs -o <file>");
    };
    let out = PathBuf::from(out);
    let parent = out.parent().and_then(|p| std::fs::canonicalize(p).ok());
    let root = std::fs::canonicalize(root).ok();
    let inside = matches!((&parent, &root), (Some(p), Some(r)) if p.starts_with(r));
    if !inside {
        return fail(
            EXIT_OUTSIDE,
            &format!("{} lies outside the Test home", out.display()),
        );
    }
    match std::fs::write(&out, handoff_summary().to_string()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(EXIT_IO, &format!("write {}: {e}", out.display())),
    }
}

/// A pane launch: record, announce, then echo typed lines until `exit`. A prompt
/// (`<name>>`, the cursor right after it) follows the banner and each echo, the way the
/// app's pane smoke tells a session is ready for typing.
fn agent(name: &str, args: &[String], dir: &Path, root: &Path, mode: AgentMode) -> ExitCode {
    let vars = own_vars();
    let values: Vec<&str> = RECORDED_VALUES
        .iter()
        .chain(&PANE_RECORDED_VALUES)
        .copied()
        .collect();
    let record = record_of("pane", args, &vars, &values);
    if let Err(e) = append(&dir.join(format!("{name}.record")), &record) {
        return fail(EXIT_IO, &e);
    }
    let missing: Vec<&str> = PANE_ENV
        .iter()
        .copied()
        .filter(|n| !vars.iter().any(|(k, _)| k.eq_ignore_ascii_case(n)))
        .collect();
    if !missing.is_empty() {
        return fail(
            EXIT_ENV,
            &format!("a pane launch without {}", missing.join(", ")),
        );
    }
    if name == "claude" {
        if let Err((code, why)) = claude_start(args, root) {
            return fail(code, &why);
        }
    }
    let input = match HexLog::open(std::io::stdin().lock(), &dir.join(format!("{name}.input"))) {
        Ok(input) => input,
        Err(e) => return fail(EXIT_IO, &e),
    };
    // Put back when the run ends, so a shell the fake returns to reads lines again.
    let raw = RawConsole::enter();
    let echo = raw.is_some();
    let mut stdout = std::io::stdout().lock();
    // Inside a Test home (the run found its root already) and in a worktree.
    let cwd = std::env::current_dir().unwrap_or_default();
    // The banner, then the prompt (line mode) or the first frame (redraw mode), whose last
    // row is the same prompt.
    if mode == AgentMode::Line {
        let _ = write!(
            stdout,
            "keitora fake agent: {name} ready\r\n{BRACKETED_PASTE_ON}{name}>"
        );
    } else {
        let _ = write!(
            stdout,
            "keitora fake agent: {name} ready\r\n{BRACKETED_PASTE_ON}{}",
            frame(name, "")
        );
    }
    let _ = stdout.flush();
    let mut hooks = hooks::Hooks::open(root, &cwd, name, hooks::HookLog::new(dir, name));
    hooks.start();
    if mode == AgentMode::Redraw {
        agent_redraw(name, input, &mut stdout, &mut hooks);
        return ExitCode::SUCCESS;
    }
    for Prompt { text, pasted } in Prompts::new(std::io::BufReader::new(input)) {
        // Only a typed `exit` exits: pasted, it is text like any other.
        if !pasted && text.trim() == "exit" {
            hooks.end();
            break;
        }
        // Control bytes (arrow keys, a stray escape) are shown as nothing, never acted on.
        let prompt = shown(&text);
        if echo {
            let _ = write!(stdout, "{}\r\n", prompt.replace('\n', "\r\n"));
        }
        let lines: Vec<&str> = prompt.split('\n').map(answer).collect();
        // A turn per prompt with something in it; an empty Enter records nothing.
        let turn = !prompt.trim().is_empty();
        if turn {
            hooks.prompt();
        }
        let _ = write!(stdout, "{}\r\n{name}>", lines.join("\r\n"));
        let _ = stdout.flush();
        if turn {
            hooks.stop(&lines.join("\n"));
        }
    }
    ExitCode::SUCCESS
}

/// The variable that picks how a pane launch draws.
const MODE_ENV: &str = "KEITORA_FAKE_AGENT_MODE";

/// How a pane launch draws what is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentMode {
    /// Whole lines, answered on their own rows (the default).
    Line,
    /// A four-row frame redrawn in place on every key.
    Redraw,
}

/// The mode `value` (the variable's value, `None` when unset) names: unset or empty is
/// line mode, `redraw` the redraw mode, anything else a usage error naming both.
fn agent_mode(value: Option<&str>) -> Result<AgentMode, String> {
    match value {
        None | Some("") => Ok(AgentMode::Line),
        Some("redraw") => Ok(AgentMode::Redraw),
        Some(other) => Err(format!(
            "{MODE_ENV}={other:?} is not a mode; accepted values: redraw, or unset/empty for line mode"
        )),
    }
}

/// The frame's inner width: the typed text's last this many characters show in its box.
const FRAME_TEXT: usize = 36;

/// The redraw mode's frame for `typed`: four rows joined by `\r\n`, no trailing newline
/// (the cursor ends after the last row). A box of 40 columns around the typed text's last
/// 36 characters, then the prompt row `<name>>` with the whole typed text, which keeps a
/// line-mode prompt's shape so a typing probe reads its echo the same way.
fn frame(name: &str, typed: &str) -> String {
    let edge = format!("+{}+", "-".repeat(FRAME_TEXT + 2));
    let count = typed.chars().count();
    let tail: String = typed
        .chars()
        .skip(count.saturating_sub(FRAME_TEXT))
        .collect();
    let boxed = format!("| {tail:<FRAME_TEXT$} |");
    format!("{edge}\r\n{boxed}\r\n{edge}\r\n{name}>{typed}")
}

/// One key's redraw: back up to the frame's first row and rewrite each of its rows over
/// an erased line, so the frame changes in place. Written as one buffer.
fn redraw(name: &str, typed: &str) -> String {
    let rows: Vec<String> = frame(name, typed)
        .split("\r\n")
        .map(|row| format!("\u{1b}[2K{row}"))
        .collect();
    format!("\u{1b}[3A\r{}", rows.join("\r\n"))
}

/// What one input byte (or a completed UTF-8 character) does to the redraw mode's line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Char(char),
    Backspace,
    /// Enter, and whether anything of the line it ends was pasted.
    Enter {
        pasted: bool,
    },
}

/// The redraw mode's keys, read one byte at a time: printable characters (UTF-8 decoded),
/// backspace (`0x7f`, `0x08`) and Enter (`\r`, or `\n` not right after a `\r`). Bracketed
/// paste markers are consumed and their contents typed, with line endings inside a paste
/// dropped; every other control byte is ignored.
struct Keys<R> {
    /// Read unbuffered, one byte per call, so each keystroke is handled as it arrives.
    input: R,
    after_cr: bool,
    pasting: bool,
    /// Whether anything of the line being typed was pasted.
    pasted: bool,
    /// Bytes read past an escape that was not a paste marker, still to handle, in order.
    back: std::collections::VecDeque<u8>,
}

impl<R: std::io::Read> Keys<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            after_cr: false,
            pasting: false,
            pasted: false,
            back: std::collections::VecDeque::new(),
        }
    }

    fn byte(&mut self) -> Option<u8> {
        match self.back.pop_front() {
            Some(b) => Some(b),
            None => {
                let mut one = [0u8; 1];
                loop {
                    match self.input.read(&mut one) {
                        Ok(0) => return None,
                        Ok(_) => return Some(one[0]),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => return None,
                    }
                }
            }
        }
    }

    /// After an ESC: `Some(opens)` for a paste marker, else `None` with every byte read
    /// after the ESC read again, in order, as usual.
    fn marker(&mut self) -> Option<bool> {
        let mut seen = Vec::new();
        while seen.len() < PASTE_START.len() {
            let b = self.byte()?;
            seen.push(b);
            if !PASTE_START.starts_with(&seen) && !PASTE_END.starts_with(&seen) {
                self.back.extend(seen);
                return None;
            }
        }
        Some(seen == PASTE_START)
    }

    /// The character whose first UTF-8 byte is `first`, reading the rest of it.
    fn char_from(&mut self, first: u8) -> Option<char> {
        let len = match first {
            0x00..=0x7f => 1,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => return None,
        };
        let mut buf = vec![first];
        for _ in 1..len {
            buf.push(self.byte()?);
        }
        std::str::from_utf8(&buf).ok()?.chars().next()
    }
}

impl<R: std::io::Read> Iterator for Keys<R> {
    type Item = Key;

    fn next(&mut self) -> Option<Key> {
        loop {
            let b = self.byte()?;
            let after_cr = std::mem::take(&mut self.after_cr);
            match b {
                0x1b => {
                    if let Some(opens) = self.marker() {
                        self.pasting = opens;
                        self.pasted |= opens;
                    }
                }
                b'\r' | b'\n' if self.pasting => {}
                b'\n' if after_cr => {}
                b'\r' | b'\n' => {
                    self.after_cr = b == b'\r';
                    let pasted = std::mem::take(&mut self.pasted);
                    return Some(Key::Enter { pasted });
                }
                0x7f | 0x08 => return Some(Key::Backspace),
                b if b < 0x20 => {}
                b => {
                    if let Some(c) = self.char_from(b).filter(|c| !c.is_control()) {
                        return Some(Key::Char(c));
                    }
                }
            }
        }
    }
}

/// The redraw mode's loop, after the banner and the first frame: every key redraws the
/// frame with one write; Enter answers as line mode does (hooks included) and draws a
/// fresh frame below; a typed `exit` ends it, as does the end of input.
fn agent_redraw(
    name: &str,
    input: impl std::io::Read,
    out: &mut impl Write,
    hooks: &mut hooks::Hooks,
) {
    let mut typed = String::new();
    for key in Keys::new(input) {
        match key {
            Key::Char(c) => typed.push(c),
            Key::Backspace => {
                typed.pop();
            }
            Key::Enter { pasted } => {
                if !pasted && typed.trim() == "exit" {
                    hooks.end();
                    return;
                }
                let reply = answer(&typed).to_string();
                let turn = !typed.trim().is_empty();
                if turn {
                    hooks.prompt();
                }
                let _ = write!(out, "\r\n{reply}\r\n{}", frame(name, ""));
                let _ = out.flush();
                if turn {
                    hooks.stop(&reply);
                }
                typed.clear();
                continue;
            }
        }
        let _ = out.write_all(redraw(name, &typed).as_bytes());
        let _ = out.flush();
    }
}

/// How a `claude` pane launch starts, from its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ClaudeStart {
    /// No arguments: a new conversation.
    Fresh,
    /// `--resume <id>`.
    Resume(String),
    /// `--continue`: the worktree's newest conversation.
    Continue,
    /// Anything else: runs as it always did, touching no transcript.
    Other,
}

impl ClaudeStart {
    fn of(args: &[String]) -> ClaudeStart {
        match args {
            [] => ClaudeStart::Fresh,
            [flag, id] if flag == "--resume" => ClaudeStart::Resume(id.clone()),
            [flag] if flag == "--continue" => ClaudeStart::Continue,
            _ => ClaudeStart::Other,
        }
    }
}

/// Claude's folder name for a cwd (already canonical, its verbatim prefix stripped): every
/// character but an ASCII letter or digit becomes a `-` (keitora-core's
/// `encode_project_dir`, copied: the fake never depends on keitora-core).
fn encode_project_dir(normalized: &str) -> String {
    normalized
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Whether `p` lies strictly inside `root`, once both are canonical (the path key the
/// hooks use). A path with a `..` part is never inside.
fn inside_root(root: &Path, p: &Path) -> bool {
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let (root, p) = (disk_key(root), disk_key(p));
    p != root && is_within(&p, &root)
}

/// The transcript folder of this run's cwd in the Test home's own Claude home, or `None`
/// when `CLAUDE_CONFIG_DIR` is unset or lies outside the Test home at `root` (no transcript
/// is then read or written).
fn transcript_dir(root: &Path) -> Option<PathBuf> {
    let config = PathBuf::from(std::env::var_os("CLAUDE_CONFIG_DIR")?);
    if config.as_os_str().is_empty() || !inside_root(root, &config) {
        return None;
    }
    let cwd = std::fs::canonicalize(std::env::current_dir().ok()?).ok()?;
    let cwd = cwd.to_string_lossy();
    let cwd = cwd.strip_prefix(r"\\?\").unwrap_or(&cwd);
    Some(config.join("projects").join(encode_project_dir(cwd)))
}

/// A UUID-shaped (`8-4-4-4-12` lower-case hex) conversation id, from the clock and this
/// process's id.
fn new_conversation_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = nanos ^ (u128::from(std::process::id()) << 96);
    let hex = format!("{:032x}", n);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// Whether `dir` holds any transcript (`*.jsonl`).
fn has_transcript(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let path = e.path();
            path.extension().and_then(|x| x.to_str()) == Some("jsonl") && path.is_file()
        })
    })
}

/// Start a `claude` pane launch over the Test home's Claude transcripts: a fresh start writes
/// its conversation's transcript; a resume or continue with nothing to come back to fails
/// (the exit code and message) the way real Claude does.
fn claude_start(args: &[String], root: &Path) -> Result<(), (u8, String)> {
    let start = ClaudeStart::of(&strip_autonomy(args));
    if start == ClaudeStart::Other {
        return Ok(());
    }
    let Some(dir) = transcript_dir(root) else {
        return Ok(());
    };
    match start {
        ClaudeStart::Fresh => {
            let id = new_conversation_id();
            let file = dir.join(format!("{id}.jsonl"));
            let line = json!({ "type": "summary", "sessionId": id });
            std::fs::create_dir_all(&dir)
                .map_err(|e| (EXIT_IO, format!("create {}: {e}", dir.display())))?;
            append(&file, &line).map_err(|e| (EXIT_IO, e))
        }
        ClaudeStart::Resume(id) => {
            if dir.join(format!("{id}.jsonl")).is_file() {
                Ok(())
            } else {
                Err((
                    EXIT_NO_CONVERSATION,
                    format!("No conversation found with session ID: {id}"),
                ))
            }
        }
        ClaudeStart::Continue => {
            if has_transcript(&dir) {
                Ok(())
            } else {
                Err((
                    EXIT_NO_CONVERSATION,
                    "No conversation found to continue".to_string(),
                ))
            }
        }
        ClaudeStart::Other => Ok(()),
    }
}

/// `text` without its control characters, but for `\n`.
fn shown(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect()
}

/// What a pane launch prints to turn bracketed paste on, as agents do.
const BRACKETED_PASTE_ON: &str = "\u{1b}[?2004h";

/// A Windows console read raw while it lives: VT sequences as typed (in its default mode
/// the console strips a bracketed paste's markers and drops the newlines inside it), no
/// line editing and no echo; Ctrl+C still ends the run. Its old mode is put back on drop.
/// The fake writes each prompt back itself while it reads raw.
#[cfg(windows)]
struct RawConsole {
    handle: windows::Win32::Foundation::HANDLE,
    was: windows::Win32::System::Console::CONSOLE_MODE,
}

#[cfg(windows)]
impl RawConsole {
    /// `None` when stdin isn't a console (a pipe in tests) or its mode can't be set.
    fn enter() -> Option<RawConsole> {
        use windows::Win32::System::Console::{
            GetConsoleMode, GetStdHandle, SetConsoleMode, CONSOLE_MODE, ENABLE_ECHO_INPUT,
            ENABLE_LINE_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, STD_INPUT_HANDLE,
        };
        // SAFETY: plain console calls on this process's own stdin handle.
        unsafe {
            let handle = GetStdHandle(STD_INPUT_HANDLE).ok()?;
            let mut was = CONSOLE_MODE(0);
            GetConsoleMode(handle, &mut was).ok()?;
            let raw =
                (was | ENABLE_VIRTUAL_TERMINAL_INPUT) & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT);
            SetConsoleMode(handle, raw).ok()?;
            Some(RawConsole { handle, was })
        }
    }
}

#[cfg(windows)]
impl Drop for RawConsole {
    fn drop(&mut self) {
        // SAFETY: the same handle the mode was read from.
        unsafe {
            let _ = windows::Win32::System::Console::SetConsoleMode(self.handle, self.was);
        }
    }
}

#[cfg(not(windows))]
struct RawConsole;

#[cfg(not(windows))]
impl RawConsole {
    fn enter() -> Option<RawConsole> {
        None
    }
}

/// What a pane launch prints for one typed line: `echo <text>` prints `<text>` as a shell
/// would, so it starts a row of its own; anything else is echoed as typed.
fn answer(line: &str) -> &str {
    line.strip_prefix("echo ").unwrap_or(line)
}

/// A reader that appends every byte it reads to a log, as hex: one line per read, each
/// byte two lower-case digits, space-separated. A pane launch logs its input this way to
/// `<name>.input` beside itself, so a test can tell what reached the agent and when.
struct HexLog<R> {
    inner: R,
    log: std::fs::File,
}

impl<R: std::io::Read> HexLog<R> {
    fn open(inner: R, file: &Path) -> Result<Self, String> {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .map_err(|e| format!("open {}: {e}", file.display()))?;
        Ok(Self { inner, log })
    }
}

/// `bytes` as one hex line: `65 63 0d`.
fn hex_line(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

impl<R: std::io::Read> std::io::Read for HexLog<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            // A log that can't be written never stops the agent.
            let _ = writeln!(self.log, "{}", hex_line(&buf[..n]));
            let _ = self.log.flush();
        }
        Ok(n)
    }
}

/// The prompts typed into a pane launch, each ended by Enter (`\r`, `\n` or `\r\n`)
/// outside a bracketed paste. A paste (`ESC[200~ … ESC[201~`) is part of the prompt being
/// typed, its line endings kept as `\n`; any other escape is kept as typed. Input that ends
/// mid-prompt (or mid-paste) yields what was typed.
struct Prompts<R> {
    bytes: std::io::Bytes<R>,
    /// The last prompt ended at `\r`: a `\n` right after it is part of that ending.
    after_cr: bool,
    /// A byte read past an escape that wasn't a paste marker, still to handle.
    back: Option<u8>,
}

/// One submitted prompt, and whether any of it was pasted.
#[derive(Debug, PartialEq, Eq)]
struct Prompt {
    text: String,
    pasted: bool,
}

const PASTE_START: &[u8] = b"[200~";
const PASTE_END: &[u8] = b"[201~";

impl<R: BufRead> Prompts<R> {
    fn new(input: R) -> Self {
        Self {
            bytes: input.bytes(),
            after_cr: false,
            back: None,
        }
    }

    fn byte(&mut self) -> Option<u8> {
        match self.back.take() {
            Some(b) => Some(b),
            None => self.bytes.next()?.ok(),
        }
    }

    /// After an ESC: whether it opens (or closes) a paste, or the bytes of a marker it began
    /// (kept as typed; the byte that broke the match is handled as usual, next).
    fn marker(&mut self) -> Result<bool, Vec<u8>> {
        let mut seen = Vec::new();
        while seen.len() < PASTE_START.len() {
            let Some(b) = self.byte() else {
                return Err(seen);
            };
            seen.push(b);
            if !PASTE_START.starts_with(&seen) && !PASTE_END.starts_with(&seen) {
                self.back = seen.pop();
                return Err(seen);
            }
        }
        Ok(seen == PASTE_START)
    }
}

impl<R: BufRead> Iterator for Prompts<R> {
    type Item = Prompt;

    fn next(&mut self) -> Option<Prompt> {
        let mut prompt = Vec::new();
        let mut pasting = false;
        let mut pasted = false;
        let mut paste_cr = false;
        let done = |p: &[u8], pasted: bool| Prompt {
            text: String::from_utf8_lossy(p).into_owned(),
            pasted,
        };
        loop {
            let Some(b) = self.byte() else {
                return (!prompt.is_empty()).then(|| done(&prompt, pasted));
            };
            match b {
                0x1b => match self.marker() {
                    Ok(opens) => {
                        pasting = opens;
                        pasted |= opens;
                        paste_cr = false;
                        self.after_cr = false;
                    }
                    Err(seen) => {
                        prompt.push(0x1b);
                        prompt.extend(seen);
                    }
                },
                b'\n' if pasting && paste_cr => paste_cr = false,
                b'\r' | b'\n' if pasting => {
                    paste_cr = b == b'\r';
                    prompt.push(b'\n');
                }
                b'\n' if self.after_cr && prompt.is_empty() => self.after_cr = false,
                b'\r' | b'\n' => {
                    self.after_cr = b == b'\r';
                    return Some(done(&prompt, pasted));
                }
                b => {
                    self.after_cr = false;
                    paste_cr = false;
                    prompt.push(b);
                }
            }
        }
    }
}

/// Record the arguments, then exit with the configured code.
fn npm(args: &[String], dir: &Path) -> ExitCode {
    if let Err(e) = append(&dir.join("npm.record"), &json!(args)) {
        return fail(EXIT_IO, &e);
    }
    let code = if args.iter().any(|a| a == "--exit-3") {
        3
    } else {
        std::env::var("KEITORA_FAKE_NPM_EXIT")
            .ok()
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(0)
    };
    ExitCode::from(code)
}

fn fail(code: u8, message: &str) -> ExitCode {
    eprintln!("keitora-fake-agents: {message}");
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_record_keeps_every_name_but_only_the_listed_values() {
        let vars: Vec<(String, OsString)> = [
            ("ANTHROPIC_API_KEY", "token-value"),
            ("userprofile", "C:/sb/user"),
            ("HERDR_SOCKET_PATH", "C:/sb/herdr/herdr.sock"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), OsString::from(v)))
        .collect();
        let rec = record_of("version", &strings(&["--version"]), &vars, &RECORDED_VALUES);
        assert_eq!(rec["role"], "version");
        assert_eq!(rec["argv"], json!(["--version"]));
        assert_eq!(
            rec["env"],
            json!(["ANTHROPIC_API_KEY", "HERDR_SOCKET_PATH", "userprofile"])
        );
        assert_eq!(rec["values"], json!({ "USERPROFILE": "C:/sb/user" }));
        assert!(!rec.to_string().contains("token-value"));
        let pane = record_of("pane", &[], &vars, &PANE_RECORDED_VALUES);
        assert_eq!(
            pane["values"],
            json!({ "HERDR_SOCKET_PATH": "C:/sb/herdr/herdr.sock" })
        );
    }

    #[test]
    fn the_file_name_picks_the_role() {
        assert_eq!(role("npm", &strings(&["install"])), Role::Npm);
        assert_eq!(
            role("claude", &strings(&["--version"])),
            Role::Version {
                name: "claude".into()
            }
        );
        assert_eq!(
            role("claude", &strings(&["--version", "x"])),
            Role::Agent {
                name: "claude".into()
            }
        );
        assert_eq!(
            role("CODEX", &strings(&["--version"])),
            Role::Version {
                name: "codex".into()
            }
        );
        assert_eq!(
            role("agy", &strings(&["--version"])),
            Role::Version { name: "agy".into() }
        );
        // Every pane launch of Antigravity, its `-c` continue included, is a pane launch.
        for args in [
            &[][..],
            &["-c"],
            &["--conversation", "0b9e6c3e-1f2a"],
            &["--dangerously-skip-permissions", "-c"],
        ] {
            assert_eq!(
                role("AGY", &strings(args)),
                Role::Agent { name: "agy".into() },
                "{args:?}"
            );
        }
        assert_eq!(
            role("keitora-fake-agents", &[]),
            Role::Unknown {
                name: "keitora-fake-agents".into()
            }
        );
    }

    #[test]
    fn codex_skips_config_overrides_before_its_subcommand() {
        let over = ["-c", "check_for_update_on_startup=false"];
        let app = [&over[..], &["app-server"]].concat();
        assert_eq!(role("codex", &strings(&app)), Role::AppServer);
        let exec = [
            &over[..],
            &[
                "exec",
                "resume",
                "--last",
                "sum up",
                "--output-schema",
                "s.json",
                "-o",
                "o.json",
            ],
        ]
        .concat();
        assert_eq!(
            role("codex", &strings(&exec)),
            Role::ExecResume {
                out: Some("o.json".into())
            }
        );
        assert_eq!(
            role("codex", &strings(&["resume", "abc"])),
            Role::Agent {
                name: "codex".into()
            }
        );
    }

    /// A bare Test home under `tmp`: its root, and the environment its launcher hands a run
    /// (the system keys, `PATH` led by `bin`, the profile and the Run settings' folders).
    fn launch_env(tmp: &Path) -> (PathBuf, Vec<(String, OsString)>) {
        let th = keitora_test_home::TestHome::bare(&tmp.join("th")).unwrap();
        let vars = th
            .launch_env()
            .unwrap()
            .into_iter()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v))
            .collect();
        (th.root().to_path_buf(), vars)
    }

    fn set(vars: &mut [(String, OsString)], name: &str, value: OsString) {
        for (k, v) in vars.iter_mut() {
            if k == name {
                *v = value.clone();
            }
        }
    }

    #[test]
    fn the_launch_env_passes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (root, vars) = launch_env(tmp.path());
        assert_eq!(env_problems(&vars, &root), Vec::<String>::new());
    }

    #[test]
    fn an_extra_variable_is_allowed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (root, mut extra) = launch_env(tmp.path());
        extra.push(("USERNAME".into(), "x".into()));
        extra.push(("ProgramFiles(x86)".into(), "C:/Program Files (x86)".into()));
        // A home variable with nothing in it names no folder.
        extra.push(("HERDR_HOME".into(), OsString::new()));
        assert_eq!(env_problems(&extra, &root), Vec::<String>::new());
    }

    #[test]
    fn a_missing_variable_is_allowed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (root, mut missing) = launch_env(tmp.path());
        missing.retain(|(k, _)| k != "CODEX_HOME" && k != "PATH" && k != "KEITORA_HOME");
        assert_eq!(env_problems(&missing, &root), Vec::<String>::new());
    }

    #[test]
    fn a_home_outside_the_test_home_fails() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (root, mut vars) = launch_env(tmp.path());
        let mut relative = vars.clone();
        set(
            &mut vars,
            "CODEX_HOME",
            tmp.path().join("u").join(".codex").into(),
        );
        // Names are matched as Windows matches them, whatever their case.
        vars.push(("herdr_home".into(), tmp.path().join("herdr").into()));
        let problems = env_problems(&vars, &root);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].starts_with("CODEX_HOME is"), "{problems:?}");
        assert!(problems[0].contains("outside"), "{problems:?}");
        assert!(problems[1].starts_with("herdr_home is"), "{problems:?}");
        // A relative folder is never inside.
        set(&mut relative, "TEMP", "tmp".into());
        assert_eq!(env_problems(&relative, &root).len(), 1);
    }

    #[test]
    fn strip_autonomy_drops_only_the_three_autonomy_flags() {
        let args = strings(&[
            "--dangerously-skip-permissions",
            "--resume",
            "abc",
            "--dangerously-bypass-approvals-and-sandbox",
            "--dangerously-bypass-hook-trust",
            "-c",
            "--dangerously-skip",
        ]);
        assert_eq!(
            strip_autonomy(&args),
            strings(&["--resume", "abc", "-c", "--dangerously-skip"])
        );
        assert!(strip_autonomy(&[]).is_empty());
    }

    #[test]
    fn claude_resume_with_the_skip_permissions_flag_is_still_a_resume() {
        for args in [
            &["--dangerously-skip-permissions", "--resume", "abc"][..],
            &["--resume", "abc", "--dangerously-skip-permissions"][..],
        ] {
            assert_eq!(
                ClaudeStart::of(&strip_autonomy(&strings(args))),
                ClaudeStart::Resume("abc".into()),
                "{args:?}"
            );
        }
    }

    #[test]
    fn claude_continue_with_the_skip_permissions_flag_is_still_a_continue() {
        let args = strings(&["--dangerously-skip-permissions", "--continue"]);
        assert_eq!(
            ClaudeStart::of(&strip_autonomy(&args)),
            ClaudeStart::Continue
        );
        let fresh = strings(&["--dangerously-skip-permissions"]);
        assert_eq!(ClaudeStart::of(&strip_autonomy(&fresh)), ClaudeStart::Fresh);
    }

    #[test]
    fn only_the_test_home_marker_finds_the_root() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = tmp.path().join("th");
        let old = tmp.path().join("old");
        for dir in [th.join("bin").join("npm"), old.join("bin")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(th.join(MARKER), "version = 1\n").unwrap();
        // The retired home's marker names no root.
        std::fs::write(old.join("keitora-sandbox.toml"), "version = 1\n").unwrap();
        assert_eq!(test_home_root(&th.join("bin").join("npm")), Some(th));
        assert_eq!(test_home_root(&old.join("bin")), None);
        assert_eq!(test_home_root(tmp.path()), None);
    }

    #[test]
    fn the_app_server_answers_the_handshake_and_one_import() {
        let init = app_server_reply(&json!({"id": 1, "method": "initialize"}), "H");
        assert_eq!(init[0]["result"]["codexHome"], "H");
        assert!(app_server_reply(&json!({"method": "initialized"}), "H").is_empty());
        let import = app_server_reply(
            &json!({"id": 2, "method": "externalAgentConfig/import"}),
            "H",
        );
        assert_eq!(import[0]["result"]["importId"], IMPORT_ID);
        assert_eq!(import[1]["params"]["importId"], IMPORT_ID);
        assert_eq!(
            import[1]["params"]["itemTypeResults"][0]["successes"][0]["target"],
            THREAD_ID
        );
        let other = app_server_reply(&json!({"id": 3, "method": "thread/start"}), "H");
        assert_eq!(other[0]["error"]["code"], -32601);
    }

    #[test]
    fn the_hex_log_appends_each_read_as_one_line_and_passes_the_bytes_on() {
        use std::io::Read;
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("claude.input");
        std::fs::write(&file, "00\n").unwrap();
        let mut log = HexLog::open(&b"echo x1\r"[..], &file).unwrap();
        let mut got = Vec::new();
        log.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"echo x1\r");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "00\n65 63 68 6f 20 78 31 0d\n",
            "appended after what was there"
        );
        assert_eq!(hex_line(&[]), "");
        assert_eq!(hex_line(&[0x1b, 0xff]), "1b ff");
    }

    #[test]
    fn claude_starts_from_its_exact_arguments() {
        assert_eq!(ClaudeStart::of(&[]), ClaudeStart::Fresh);
        assert_eq!(
            ClaudeStart::of(&strings(&["--resume", "abc"])),
            ClaudeStart::Resume("abc".into())
        );
        assert_eq!(
            ClaudeStart::of(&strings(&["--continue"])),
            ClaudeStart::Continue
        );
        for other in [
            &["--resume"][..],
            &["--continue", "x"][..],
            &["server"][..],
            &["--resume", "a", "b"][..],
        ] {
            assert_eq!(
                ClaudeStart::of(&strings(other)),
                ClaudeStart::Other,
                "{other:?}"
            );
        }
    }

    #[test]
    fn a_cwd_encodes_as_claude_names_its_folder() {
        assert_eq!(
            encode_project_dir(r"D:\repos\proj-wt\alpha"),
            "D--repos-proj-wt-alpha"
        );
    }

    #[test]
    fn a_conversation_id_is_uuid_shaped() {
        let id = new_conversation_id();
        let lens: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(lens, [8, 4, 4, 4, 12], "{id}");
        assert!(id
            .bytes()
            .all(|b| b == b'-' || b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }

    #[test]
    fn only_a_path_strictly_inside_the_root_is_inside() {
        if cfg!(windows) {
            let root = Path::new(r"C:\sb");
            assert!(inside_root(root, Path::new(r"C:\sb\user\.claude")));
            // Windows paths compare case-folded, with either separator.
            assert!(inside_root(root, Path::new(r"c:/SB/user")));
            assert!(!inside_root(root, Path::new(r"C:\sb")));
            assert!(!inside_root(root, Path::new(r"C:\sb2\user")));
            assert!(!inside_root(root, Path::new(r"C:\sb\..\x")));
            assert!(!inside_root(root, Path::new(r"C:\Users\me\.claude")));
        } else {
            let root = Path::new("/sb");
            assert!(inside_root(root, Path::new("/sb/user/.claude")));
            assert!(!inside_root(root, Path::new("/sb")));
            assert!(!inside_root(root, Path::new("/sb2/user")));
            assert!(!inside_root(root, Path::new("/sb/../x")));
            assert!(!inside_root(root, Path::new("/home/me/.claude")));
        }
    }

    #[test]
    fn echo_prints_its_text_and_any_other_line_comes_back_as_typed() {
        assert_eq!(answer("echo e2e-0123456789-1"), "e2e-0123456789-1");
        assert_eq!(answer("echo hi there"), "hi there");
        assert_eq!(answer("hello"), "hello");
        assert_eq!(answer("echoes"), "echoes");
        assert_eq!(answer(""), "");
    }

    fn typed(input: &str) -> Vec<String> {
        Prompts::new(input.as_bytes()).map(|p| p.text).collect()
    }

    #[test]
    fn a_typed_line_ends_at_a_carriage_return_a_newline_or_both() {
        assert_eq!(typed("a\rb\nc\r\nd"), ["a", "b", "c", "d"]);
        assert_eq!(typed("a\r\n\r\nb\r\r"), ["a", "", "b", ""]);
        assert_eq!(typed("\n"), [""]);
        assert!(typed("").is_empty());
    }

    #[test]
    fn a_bracketed_paste_is_part_of_one_prompt_with_its_newlines() {
        assert_eq!(typed("\x1b[200~a\nb\x1b[201~\r"), ["a\nb"]);
        assert_eq!(
            typed("say \x1b[200~one\r\ntwo\rthree\x1b[201~ now\rnext\r"),
            ["say one\ntwo\nthree now", "next"]
        );
        // `exit` inside a paste is text, not the exit.
        assert_eq!(typed("\x1b[200~exit\nx\x1b[201~\r"), ["exit\nx"]);
        // Any other escape is kept as typed; an unclosed paste ends with the input.
        assert_eq!(typed("a\x1b[Ab\r"), ["a\x1b[Ab"]);
        assert_eq!(typed("\x1b[200~a\nb"), ["a\nb"]);
        assert_eq!(typed("a\x1b[20"), ["a\x1b[20"]);
        // The byte that breaks a marker is handled as usual: Enter after Escape submits,
        // and a second escape can still open a paste.
        assert_eq!(typed("a\x1b\rb\r"), ["a\x1b", "b"]);
        assert_eq!(typed("\x1b\x1b[200~a\nb\x1b[201~\r"), ["\x1ba\nb"]);
        assert_eq!(typed("\x1b[20x\r"), ["\x1b[20x"]);
    }

    #[test]
    fn a_prompt_knows_whether_it_was_pasted() {
        let pasted: Vec<bool> = Prompts::new("exit\r\x1b[200~exit\x1b[201~\r".as_bytes())
            .map(|p| p.pasted)
            .collect();
        assert_eq!(pasted, [false, true]);
    }

    #[test]
    fn the_paste_markers_are_the_terminal_s() {
        let marker = |m: &[u8]| format!("\x1b{}", String::from_utf8_lossy(m));
        assert_eq!(marker(PASTE_START), keitora_terminal::paste::BRACKET_START);
        assert_eq!(marker(PASTE_END), keitora_terminal::paste::BRACKET_END);
    }

    #[test]
    fn control_bytes_are_shown_as_nothing() {
        assert_eq!(shown("ab\x1b[Dc\x7f\nd"), "ab[Dc\nd");
    }

    #[test]
    fn the_agent_mode_is_line_unless_redraw_and_anything_else_is_refused() {
        assert_eq!(agent_mode(None), Ok(AgentMode::Line));
        assert_eq!(agent_mode(Some("")), Ok(AgentMode::Line));
        assert_eq!(agent_mode(Some("redraw")), Ok(AgentMode::Redraw));
        let e = agent_mode(Some("Redraw")).unwrap_err();
        assert!(e.contains("redraw") && e.contains("unset"), "{e}");
    }

    #[test]
    fn a_frame_is_four_forty_column_rows_with_the_prompt_last() {
        let f = frame("claude", "ab");
        let rows: Vec<&str> = f.split("\r\n").collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], format!("+{}+", "-".repeat(38)));
        assert_eq!(rows[1], format!("| ab{} |", " ".repeat(34)));
        assert_eq!(rows[2], rows[0]);
        assert_eq!(rows[3], "claude>ab");
        assert!(rows[..3].iter().all(|r| r.chars().count() == 40));
        // A long line shows its last 36 characters in the box, all of it on the prompt row.
        let long: String = ('a'..='z').chain('A'..='Z').collect();
        let f = frame("x", &long);
        let rows: Vec<&str> = f.split("\r\n").collect();
        assert_eq!(rows[1], format!("| {} |", &long[long.len() - 36..]));
        assert_eq!(rows[3], format!("x>{long}"));
    }

    #[test]
    fn a_redraw_backs_up_three_rows_and_erases_each_row() {
        let r = redraw("claude", "a");
        assert!(r.starts_with("\u{1b}[3A\r\u{1b}[2K+"), "{r:?}");
        assert_eq!(r.matches("\u{1b}[2K").count(), 4);
        assert!(r.ends_with("\u{1b}[2Kclaude>a"), "{r:?}");
        assert!(!r.ends_with('\n'));
    }

    #[test]
    fn redraw_keys_decode_paste_backspace_and_enter() {
        let keys: Vec<Key> =
            Keys::new("a\x7f\x1b[200~b\nc\x1b[201~\r\nd\u{e9}\x01\r".as_bytes()).collect();
        assert_eq!(
            keys,
            [
                Key::Char('a'),
                Key::Backspace,
                Key::Char('b'),
                Key::Char('c'),
                Key::Enter { pasted: true },
                Key::Char('d'),
                Key::Char('\u{e9}'),
                Key::Enter { pasted: false },
            ]
        );
    }

    #[test]
    fn a_non_paste_escape_sequence_is_read_again_in_full() {
        // The ESC is dropped; the rest of an arrow key's bytes are typed as they came.
        let keys: Vec<Key> = Keys::new(b"\x1b[A\r".as_slice()).collect();
        assert_eq!(
            keys,
            [Key::Char('['), Key::Char('A'), Key::Enter { pasted: false }]
        );
    }

    #[test]
    fn the_summary_has_every_handoff_field() {
        let s = handoff_summary();
        for field in ["goal", "key_decisions", "next_steps", "open_files", "notes"] {
            assert!(s.get(field).is_some(), "{field}");
        }
    }
}
