//! The built fake's pane launch run under a Windows pseudo console, the way a terminal
//! pane runs it: its stdin and stdout are a console, not pipes. No herdr is involved: the
//! test owns the console and a bare env built from scratch.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process: they read their environment
#![cfg(windows)]

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keitora_test_home::{FakeSource, TestHome};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

const FAKE: &str = env!("CARGO_BIN_EXE_keitora-fake-agents");

/// The flags herdr's pseudo console is created with (its vendored `portable-pty`):
/// inherit the cursor, the resize quirk, and Win32 input mode.
const HERDR_FLAGS: u32 = 0x1 | 0x2 | 0x4;

const COLS: usize = 100;
const ROWS: usize = 30;

/// A bare Test home holding the fake agents in its `bin` (`bin\claude.exe` among them).
fn test_home(tmp: &Path) -> PathBuf {
    let th = TestHome::bare(&tmp.join("th")).unwrap();
    th.install_fake_agents(FakeSource::Exe(FAKE.into()))
        .unwrap();
    th.root().to_path_buf()
}

/// A bare pane's env, built from scratch: the system keys a console process needs (the
/// host's values), the Test home's own temp, user home and app data folders, its Keitora
/// homes and its `bin` as `PATH`. Nothing else of the host's, so no `HERDR_*` and no herdr.
fn pane_env(root: &Path) -> Vec<(String, OsString)> {
    let mut env: Vec<(String, OsString)> = keitora_core::run::env_names::SYSTEM_VARS
        .iter()
        .filter_map(|k| Some((k.to_string(), std::env::var_os(k)?)))
        .collect();
    let user = root.join("user");
    env.extend(
        [
            ("TEMP", root.join("tmp")),
            ("TMP", root.join("tmp")),
            ("USERPROFILE", user.clone()),
            ("HOME", user.clone()),
            ("APPDATA", user.join("AppData").join("Roaming")),
            ("LOCALAPPDATA", user.join("AppData").join("Local")),
            ("KEITORA_HOME", root.join("home")),
            ("KEITORA_CONFIG_HOME", root.join("config")),
            ("PATH", root.join("bin")),
        ]
        .map(|(k, v)| (k.to_string(), v.into_os_string())),
    );
    env
}

/// A Unicode environment block: `k=v` entries sorted by name, each and the block ending
/// in a NUL.
fn env_block(env: &[(String, OsString)]) -> Vec<u16> {
    let mut env = env.to_vec();
    env.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut block = Vec::new();
    for (k, v) in env {
        let mut entry = OsString::from(k);
        entry.push("=");
        entry.push(v);
        block.extend(entry.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// The screen a terminal shows for VT output: enough of the sequences a pseudo console
/// writes (cursor moves, erases) to tell what each row holds.
struct Screen {
    rows: Vec<Vec<char>>,
    row: usize,
    col: usize,
}

impl Screen {
    fn new() -> Self {
        Self {
            rows: vec![vec![' '; COLS]; ROWS],
            row: 0,
            col: 0,
        }
    }

    fn feed(&mut self, text: &str) {
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => match chars.next() {
                    Some('[') => {
                        let mut params = String::new();
                        let mut fin = None;
                        for c in chars.by_ref() {
                            if ('\x40'..='\x7e').contains(&c) {
                                fin = Some(c);
                                break;
                            }
                            params.push(c);
                        }
                        self.csi(&params, fin.unwrap_or(' '));
                    }
                    Some(']') => {
                        // An OSC (the title): up to BEL or ST.
                        while let Some(c) = chars.next() {
                            if c == '\x07' {
                                break;
                            }
                            if c == '\x1b' && chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                    _ => {}
                },
                '\r' => self.col = 0,
                '\n' => self.down(),
                '\x08' => self.col = self.col.saturating_sub(1),
                c if c < ' ' => {}
                c => {
                    if self.col >= COLS {
                        self.col = 0;
                        self.down();
                    }
                    self.rows[self.row][self.col] = c;
                    self.col += 1;
                }
            }
        }
    }

    fn down(&mut self) {
        if self.row + 1 == ROWS {
            self.rows.remove(0);
            self.rows.push(vec![' '; COLS]);
        } else {
            self.row += 1;
        }
    }

    fn csi(&mut self, params: &str, fin: char) {
        let private = params.starts_with('?');
        let nums: Vec<usize> = params
            .trim_start_matches('?')
            .split(';')
            .map(|p| p.parse().unwrap_or(0))
            .collect();
        let n = |i: usize, default: usize| match nums.get(i) {
            Some(&0) | None => default,
            Some(&v) => v,
        };
        if private {
            return;
        }
        match fin {
            'H' | 'f' => {
                self.row = (n(0, 1) - 1).min(ROWS - 1);
                self.col = (n(1, 1) - 1).min(COLS - 1);
            }
            'A' => self.row = self.row.saturating_sub(n(0, 1)),
            'B' => self.row = (self.row + n(0, 1)).min(ROWS - 1),
            'C' => self.col = (self.col + n(0, 1)).min(COLS - 1),
            'D' => self.col = self.col.saturating_sub(n(0, 1)),
            'G' => self.col = (n(0, 1) - 1).min(COLS - 1),
            'X' => {
                let end = (self.col + n(0, 1)).min(COLS);
                self.rows[self.row][self.col..end].fill(' ');
            }
            'K' => match nums.first().copied().unwrap_or(0) {
                0 => self.rows[self.row][self.col.min(COLS)..].fill(' '),
                1 => self.rows[self.row][..=self.col.min(COLS - 1)].fill(' '),
                _ => self.rows[self.row].fill(' '),
            },
            'J' => match nums.first().copied().unwrap_or(0) {
                0 => {
                    self.rows[self.row][self.col.min(COLS)..].fill(' ');
                    for r in self.row + 1..ROWS {
                        self.rows[r].fill(' ');
                    }
                }
                1 => {
                    for r in 0..self.row {
                        self.rows[r].fill(' ');
                    }
                }
                _ => self.rows.iter_mut().for_each(|r| r.fill(' ')),
            },
            _ => {}
        }
    }

    /// Each row's text, trailing blanks trimmed.
    fn lines(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|r| r.iter().collect::<String>().trim_end().to_string())
            .collect()
    }

    /// The cursor's row up to the cursor.
    fn cursor_row(&self) -> String {
        self.rows[self.row][..self.col.min(COLS)].iter().collect()
    }
}

/// A process running under its own pseudo console, its output gathered by a thread.
struct ConsoleRun {
    hpc: HPCON,
    process: HANDLE,
    input: Option<File>,
    output: Arc<Mutex<Vec<u8>>>,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl ConsoleRun {
    /// Start `exe` with `env` under a pseudo console created with `flags`. A cursor
    /// position query (`ESC[6n`, sent when it inherits the cursor) is answered `1;1`, as
    /// a terminal answers it.
    fn start(exe: &Path, env: &[(String, OsString)], flags: u32) -> Self {
        unsafe {
            let (mut in_read, mut in_write) = (HANDLE::default(), HANDLE::default());
            let (mut out_read, mut out_write) = (HANDLE::default(), HANDLE::default());
            CreatePipe(&mut in_read, &mut in_write, None, 0).unwrap();
            CreatePipe(&mut out_read, &mut out_write, None, 0).unwrap();
            let size = COORD {
                X: COLS as i16,
                Y: ROWS as i16,
            };
            let hpc = CreatePseudoConsole(size, in_read, out_write, flags).unwrap();
            // The pseudo console holds its own copies now.
            CloseHandle(in_read).unwrap();
            CloseHandle(out_write).unwrap();

            let mut bytes = 0usize;
            let _ = InitializeProcThreadAttributeList(
                LPPROC_THREAD_ATTRIBUTE_LIST(std::ptr::null_mut()),
                1,
                0,
                &mut bytes,
            );
            let mut list = vec![0u8; bytes];
            let attrs = LPPROC_THREAD_ATTRIBUTE_LIST(list.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(attrs, 1, 0, &mut bytes).unwrap();
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(hpc.0 as *const std::ffi::c_void),
                std::mem::size_of::<HPCON>(),
                None,
                None,
            )
            .unwrap();
            let mut info = STARTUPINFOEXW::default();
            info.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            // Null std handles, so the child takes the pseudo console's rather than this
            // test's own (redirected) ones.
            info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            info.lpAttributeList = attrs;

            let app: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
            let mut line: Vec<u16> = OsString::from(format!("\"{}\"", exe.display()))
                .encode_wide()
                .chain([0])
                .collect();
            let block = env_block(env);
            let mut proc_info = PROCESS_INFORMATION::default();
            CreateProcessW(
                PCWSTR(app.as_ptr()),
                PWSTR(line.as_mut_ptr()),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                Some(block.as_ptr().cast()),
                PCWSTR::null(),
                &info.StartupInfo,
                &mut proc_info,
            )
            .unwrap();
            DeleteProcThreadAttributeList(attrs);
            CloseHandle(proc_info.hThread).unwrap();

            let output = Arc::new(Mutex::new(Vec::new()));
            let mut out = File::from_raw_handle(out_read.0);
            let input = File::from_raw_handle(in_write.0);
            let mut answer = input.try_clone().unwrap();
            let sink = Arc::clone(&output);
            let reader = std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = out.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if buf[..n].windows(4).any(|w| w == b"\x1b[6n") {
                        let _ = answer.write_all(b"\x1b[1;1R");
                    }
                    sink.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            });
            Self {
                hpc,
                process: proc_info.hProcess,
                input: Some(input),
                output,
                reader: Some(reader),
            }
        }
    }

    fn type_text(&mut self, text: &str) {
        let input = self.input.as_mut().unwrap();
        input.write_all(text.as_bytes()).unwrap();
        input.flush().unwrap();
    }

    fn raw(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    fn screen(&self) -> Screen {
        let mut screen = Screen::new();
        screen.feed(&self.raw());
        screen
    }

    /// Wait up to `timeout` for `done` to hold on the screen; the screen either way.
    fn wait_for(&self, timeout: Duration, done: impl Fn(&Screen) -> bool) -> (bool, Screen) {
        let start = Instant::now();
        loop {
            let screen = self.screen();
            if done(&screen) {
                return (true, screen);
            }
            if start.elapsed() > timeout {
                return (false, screen);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for ConsoleRun {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(self.process, 0).0 != 0 {
                let _ = TerminateProcess(self.process, 1);
            }
            let _ = CloseHandle(self.process);
            drop(self.input.take());
            // Closing the console ends its output pipe, which ends the reader.
            ClosePseudoConsole(self.hpc);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// Type a line into a pane launch under a pseudo console created with `flags`; the
/// typed text must show on its own row with a fresh prompt under it, then `exit` ends it.
fn typed_line_shows(flags: u32) {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let env = pane_env(&root);
    assert!(
        !env.iter()
            .any(|(k, _)| k.to_ascii_uppercase().starts_with("HERDR_")),
        "a bare console run carries no herdr variable: {env:?}"
    );
    let mut run = ConsoleRun::start(&root.join("bin/claude.exe"), &env, flags);
    let wait = Duration::from_secs(10);

    let (ready, screen) = run.wait_for(wait, |s| {
        s.lines()
            .iter()
            .any(|l| l.contains("keitora fake agent: claude ready"))
            && s.cursor_row() == "claude>"
    });
    assert!(
        ready,
        "no banner and prompt: {:?}\nraw: {:?}",
        screen.lines(),
        run.raw()
    );

    run.type_text("echo x\r");
    // The smoke's check: a row that starts with the text (the console's echo of the typed
    // line, after the prompt, never does). The fake prints it as `echo` would, with a fresh
    // prompt under it.
    let (echoed, screen) = run.wait_for(wait, |s| {
        let lines = s.lines();
        s.cursor_row() == "claude>" && s.row > 0 && lines[s.row - 1].trim() == "x"
    });
    assert!(
        echoed,
        "the typed line never showed on its own row: {:?}\nraw: {:?}",
        screen.lines(),
        run.raw()
    );

    run.type_text("exit\r");
    let start = Instant::now();
    while unsafe { WaitForSingleObject(run.process, 0).0 } != 0 {
        assert!(
            start.elapsed() < wait,
            "exit didn't end it: {:?}",
            run.raw()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_typed_line_shows_on_its_own_row_under_a_bare_pseudo_console() {
    typed_line_shows(0);
}

#[test]
fn a_typed_line_shows_on_its_own_row_under_herdr_s_console() {
    typed_line_shows(HERDR_FLAGS);
}

/// A bracketed paste reaches the pane launch as sent (the console would strip its markers
/// and drop its newlines in its default mode), and is one prompt: echoed and answered line
/// by line, then a fresh prompt.
fn a_paste_is_one_prompt(flags: u32) {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let mut run = ConsoleRun::start(&root.join("bin/claude.exe"), &pane_env(&root), flags);
    let wait = Duration::from_secs(10);
    let (ready, _) = run.wait_for(wait, |s| s.cursor_row() == "claude>");
    assert!(ready, "no prompt: {:?}", run.raw());
    assert!(run.raw().contains("\u{1b}[?2004h"), "bracketed paste on");

    run.type_text("\u{1b}[200~first\nsecond\u{1b}[201~\r");
    let (answered, screen) = run.wait_for(wait, |s| {
        let lines = s.lines();
        s.cursor_row() == "claude>"
            && s.row >= 2
            && lines[s.row - 2].trim() == "first"
            && lines[s.row - 1].trim() == "second"
    });
    assert!(answered, "{:?}\nraw: {:?}", screen.lines(), run.raw());
    let log = std::fs::read_to_string(root.join("bin/claude.input")).unwrap();
    let bytes: Vec<u8> = log
        .split_whitespace()
        .map(|h| u8::from_str_radix(h, 16).unwrap())
        .collect();
    assert_eq!(bytes, b"\x1b[200~first\nsecond\x1b[201~\r");

    run.type_text("exit\r");
    let start = Instant::now();
    while unsafe { WaitForSingleObject(run.process, 0).0 } != 0 {
        assert!(
            start.elapsed() < wait,
            "exit didn't end it: {:?}",
            run.raw()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_paste_is_one_prompt_under_a_bare_pseudo_console() {
    a_paste_is_one_prompt(0);
}

#[test]
fn a_paste_is_one_prompt_under_herdr_s_console() {
    a_paste_is_one_prompt(HERDR_FLAGS);
}
