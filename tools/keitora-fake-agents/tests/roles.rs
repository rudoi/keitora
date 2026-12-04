//! The built fake run under each name, as flows and panes on a Test home run it.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process: they read their environment
#![cfg(windows)]

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use keitora_test_home::{FakeSource, TestHome};

const FAKE: &str = env!("CARGO_BIN_EXE_keitora-fake-agents");

/// A bare Test home with the fake agents installed in its `bin` (`codex.exe`,
/// `claude.exe`, `agy.exe` and `npm\{codex,npm}.exe`). Its root.
fn test_home(tmp: &Path) -> PathBuf {
    let th = TestHome::bare(&tmp.join("th")).unwrap();
    th.install_fake_agents(FakeSource::Exe(FAKE.into()))
        .unwrap();
    th.root().to_path_buf()
}

/// The environment a flow on the Test home at `root` spawns with: its launch environment.
fn launch_env(root: &Path) -> Vec<(String, OsString)> {
    TestHome::open(root)
        .unwrap()
        .launch_env()
        .unwrap()
        .into_iter()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v))
        .collect()
}

/// `env` with `name` set to `value`.
fn with(mut env: Vec<(String, OsString)>, name: &str, value: OsString) -> Vec<(String, OsString)> {
    env.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
    env.push((name.into(), value));
    env
}

/// Run `exe` with exactly `env`, feeding `stdin`.
fn run(exe: &Path, args: &[&str], env: &[(String, OsString)], stdin: &str) -> Output {
    run_in(None, exe, args, env, stdin)
}

/// [`run`] in `cwd` (the test's own folder when `None`).
fn run_in(
    cwd: Option<&Path>,
    exe: &Path,
    args: &[&str],
    env: &[(String, OsString)],
    stdin: &str,
) -> Output {
    let mut cmd = Command::new(exe);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    cmd.args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    // A run that refuses may exit before reading: a broken pipe is its answer.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

#[test]
fn codex_reports_its_version_under_the_launch_env() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let out = run(
        &root.join("bin/codex.exe"),
        &["--version"],
        &launch_env(&root),
        "",
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(stdout(&out).trim(), "codex-cli 0.166.0");
}

#[test]
fn agy_reports_its_version_under_the_launch_env() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let out = run(
        &root.join("bin/agy.exe"),
        &["--version"],
        &launch_env(&root),
        "",
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(stdout(&out).trim(), "1.5.17");
}

/// The flow guard holds a vetted exe open with read-only sharing (no write, no delete)
/// across its spawn. The fake still runs under that hold, in its own role and with its
/// own arguments, and the held file can't be replaced meanwhile.
#[test]
fn a_held_fake_still_runs_in_its_own_role() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/codex.exe");
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&exe)
        .unwrap();
    let out = run(&exe, &["--version"], &launch_env(&root), "");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(stdout(&out).trim(), "codex-cli 0.166.0");
    assert!(
        std::fs::write(&exe, b"swapped").is_err(),
        "held: no overwrite"
    );
    drop(held);
}

/// A flow's CLI runs under the launch env with extra variables or some missing (a probe
/// inherits the app's env), and refuses a home or scratch folder outside the Test home.
#[test]
fn codex_refuses_a_home_outside_the_test_home_and_allows_any_other_env() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/codex.exe");
    let extra = with(launch_env(&root), "USERNAME", "x".into());
    let out = run(&exe, &["--version"], &extra, "");
    assert!(out.status.success(), "{out:?}");
    let mut missing = launch_env(&root);
    missing.retain(|(k, _)| k != "CLAUDE_CONFIG_DIR" && k != "KEITORA_HOME");
    let out = run(&exe, &["--version"], &missing, "");
    assert!(out.status.success(), "{out:?}");
    let live = with(
        launch_env(&root),
        "CODEX_HOME",
        tmp.path().join("elsewhere").into_os_string(),
    );
    let out = run(&exe, &["exec", "resume", "--last", "-o", "x"], &live, "");
    assert_eq!(out.status.code(), Some(64), "{out:?}");
    assert!(stderr(&out).contains("CODEX_HOME is"), "{out:?}");
    let out = run(&exe, &["app-server"], &live, "");
    assert_eq!(out.status.code(), Some(64), "{out:?}");
}

#[test]
fn the_app_server_imports_to_the_mock_thread() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let input = concat!(
        r#"{"id":1,"method":"initialize","params":{}}"#,
        "\n",
        r#"{"method":"initialized","params":{}}"#,
        "\n",
        r#"{"id":2,"method":"externalAgentConfig/import","params":{}}"#,
        "\n",
    );
    let out = run(
        &root.join("bin/codex.exe"),
        &["-c", "check_for_update_on_startup=false", "app-server"],
        &launch_env(&root),
        input,
    );
    assert!(out.status.success(), "{out:?}");
    let lines: Vec<serde_json::Value> = stdout(&out)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0]["id"], 1);
    let home = PathBuf::from(lines[0]["result"]["codexHome"].as_str().unwrap());
    assert_eq!(home, root.join("user").join(".codex"));
    assert_eq!(lines[1]["id"], 2);
    let import_id = &lines[1]["result"]["importId"];
    assert_eq!(lines[2]["method"], "externalAgentConfig/import/completed");
    assert_eq!(&lines[2]["params"]["importId"], import_id);
    assert_eq!(
        lines[2]["params"]["itemTypeResults"][0]["successes"][0]["target"],
        "mock-thread-1"
    );
}

#[test]
fn exec_resume_writes_a_summary_inside_the_test_home_only() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/codex.exe");
    let out_file = root.join("data").join("transfer").join("summary.json");
    let args = [
        "exec",
        "resume",
        "mock-thread-1",
        "summarize",
        "--output-schema",
        "schema.json",
        "-o",
        out_file.to_str().unwrap(),
    ];
    let out = run(&exe, &args, &launch_env(&root), "");
    assert!(out.status.success(), "{out:?}");
    let summary: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out_file).unwrap()).unwrap();
    assert!(summary["goal"].as_str().is_some_and(|g| !g.is_empty()));
    assert!(summary["next_steps"].is_array());

    let outside = tmp.path().join("outside.json");
    let mut args = args;
    args[7] = outside.to_str().unwrap();
    let out = run(&exe, &args, &launch_env(&root), "");
    assert_eq!(out.status.code(), Some(65), "{out:?}");
    assert!(!outside.exists());
}

/// A pane's env on the Test home: its launch env (the server gets the same profile and
/// Keitora homes, and its panes inherit it), plus the Test home herdr's own paths and the
/// XDG dirs it hands its panes. Nothing of the host's but the system keys.
fn pane_env(root: &Path) -> Vec<(String, OsString)> {
    let app = root.join("herdr").join("config").join("keitora-herdr");
    let user = root.join("user");
    let mut env = launch_env(root);
    env.extend(
        [
            ("HERDR_SOCKET_PATH", app.join("herdr.sock")),
            ("HERDR_CONFIG_PATH", app.join("config.toml")),
            ("XDG_CONFIG_HOME", user.join(".config")),
            ("XDG_STATE_HOME", user.join(".local").join("state")),
        ]
        .map(|(k, v)| (k.to_string(), v.into_os_string())),
    );
    env
}

/// A pane launch under the Test home's env records the Test home's own user home, app
/// data and temp folders, never the host's.
#[test]
fn a_pane_launch_under_the_default_env_records_the_test_home_s_own_home() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let out = run(
        &root.join("bin/codex.exe"),
        &[],
        &pane_env(&root),
        "exit
",
    );
    assert!(out.status.success(), "{out:?}");
    let recs = records(&root, "codex");
    assert_eq!(recs.len(), 1, "{recs:?}");
    assert_eq!(recs[0]["role"], "pane");
    let values = recs[0]["values"].as_object().unwrap();
    let user = root.join("user");
    for (name, want) in [
        ("USERPROFILE", user.clone()),
        ("APPDATA", user.join("AppData").join("Roaming")),
        ("LOCALAPPDATA", user.join("AppData").join("Local")),
        ("TEMP", root.join("tmp")),
        ("TMP", root.join("tmp")),
    ] {
        let got = values
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| panic!("{name} not recorded: {values:?}"));
        assert!(
            inside(&root, got),
            "{name}={got} lies outside the Test home"
        );
        assert_eq!(norm(got), norm(&want.to_string_lossy()), "{name}");
        if let Some(theirs) = std::env::var_os(name) {
            assert_ne!(
                norm(&theirs.to_string_lossy()),
                norm(got),
                "{name} is the host's"
            );
        }
    }
}

#[test]
fn a_pane_launch_announces_records_and_echoes_until_exit() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let wt = worktree(&root);
    // Claude resumes only a conversation its transcripts hold.
    write_transcript(&root, &wt, "abc");
    for name in ["claude", "codex"] {
        let exe = root.join("bin").join(format!("{name}.exe"));
        let out = run_in(
            Some(&wt),
            &exe,
            &["--resume", "abc"],
            &pane_env(&root),
            "hello\r\nsecond line\nexit\nnot echoed\n",
        );
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            stdout(&out),
            format!(
                "keitora fake agent: {name} ready\n{PASTE_ON}{name}>hello\n{name}>second line\n{name}>"
            )
        );
        let record =
            std::fs::read_to_string(root.join("bin").join(format!("{name}.record"))).unwrap();
        let line: serde_json::Value = serde_json::from_str(record.lines().next().unwrap()).unwrap();
        assert_eq!(line["argv"], serde_json::json!(["--resume", "abc"]));
        let keys: Vec<&str> = line["env"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap())
            .collect();
        for key in ["KEITORA_HOME", "KEITORA_CONFIG_HOME", "PATH"] {
            assert!(keys.iter().any(|k| k.eq_ignore_ascii_case(key)), "{keys:?}");
        }
    }
}

/// Antigravity's pane launch: each of its launch lines (its continue `-c` too) announces,
/// records exactly its words and echoes until `exit`, touching no transcript.
#[test]
fn an_agy_pane_launch_announces_records_its_words_and_echoes_until_exit() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let wt = worktree(&root);
    let exe = root.join("bin").join("agy.exe");
    let lines: [&[&str]; 4] = [
        &[],
        &["-c"],
        &["--conversation", "0b9e6c3e-1f2a"],
        &["--dangerously-skip-permissions", "-c"],
    ];
    for args in lines {
        let out = run_in(Some(&wt), &exe, args, &pane_env(&root), "hi\nexit\n");
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert_eq!(
            stdout(&out),
            format!("keitora fake agent: agy ready\n{PASTE_ON}agy>hi\nagy>")
        );
    }
    let recs = records(&root, "agy");
    let argv: Vec<serde_json::Value> = recs.iter().map(|r| r["argv"].clone()).collect();
    let want: Vec<serde_json::Value> = lines.iter().map(|a| serde_json::json!(a)).collect();
    assert_eq!(argv, want);
    assert!(recs.iter().all(|r| r["role"] == "pane"), "{recs:?}");
    assert!(transcripts(&root, &wt).is_empty(), "no Claude transcript");
}

/// What a pane launch prints after its banner to turn bracketed paste on.
const PASTE_ON: &str = "\u{1b}[?2004h";

// ── Claude's transcripts, in the Test home's own Claude home only ───────────────────

/// A worktree folder inside the Test home, for a pane's cwd.
fn worktree(root: &Path) -> PathBuf {
    let wt = root.join("repos").join("proj");
    std::fs::create_dir_all(&wt).unwrap();
    wt
}

/// Claude's folder name for `cwd`: canonical, no verbatim prefix, every character but an
/// ASCII letter or digit a `-`.
fn encoded(cwd: &Path) -> String {
    let canonical = std::fs::canonicalize(cwd).unwrap();
    let text = canonical.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The Test home Claude home's transcript folder for `cwd`.
fn transcript_dir(root: &Path, cwd: &Path) -> PathBuf {
    root.join("user")
        .join(".claude")
        .join("projects")
        .join(encoded(cwd))
}

/// The ids of the transcripts in `cwd`'s folder, sorted.
fn transcripts(root: &Path, cwd: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(transcript_dir(root, cwd)) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("jsonl"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    ids.sort();
    ids
}

fn write_transcript(root: &Path, cwd: &Path, id: &str) {
    let dir = transcript_dir(root, cwd);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.jsonl")), "{}\n").unwrap();
}

/// `8-4-4-4-12` lower-case hex.
fn uuid_shaped(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.iter().map(|p| p.len()).collect::<Vec<_>>() == [8, 4, 4, 4, 12]
        && parts.iter().all(|p| {
            p.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_fresh_claude_writes_exactly_one_transcript() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let wt = worktree(&root);
    let exe = root.join("bin/claude.exe");
    let out = run_in(Some(&wt), &exe, &[], &pane_env(&root), "exit\n");
    assert!(out.status.success(), "{out:?}");
    assert!(stdout(&out).starts_with("keitora fake agent: claude ready"));
    let ids = transcripts(&root, &wt);
    assert_eq!(ids.len(), 1, "{ids:?}");
    assert!(uuid_shaped(&ids[0]), "{ids:?}");
    let text =
        std::fs::read_to_string(transcript_dir(&root, &wt).join(format!("{}.jsonl", ids[0])))
            .unwrap();
    let line: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(line["sessionId"], ids[0].as_str());
    // A second fresh start is a second conversation.
    let out = run_in(Some(&wt), &exe, &[], &pane_env(&root), "exit\n");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(transcripts(&root, &wt).len(), 2);
}

#[test]
fn claude_resumes_an_existing_conversation_and_refuses_a_missing_one() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let wt = worktree(&root);
    let exe = root.join("bin/claude.exe");
    write_transcript(&root, &wt, "abc-1");
    let out = run_in(
        Some(&wt),
        &exe,
        &["--resume", "abc-1"],
        &pane_env(&root),
        "exit\n",
    );
    assert!(out.status.success(), "{out:?}");
    assert!(stdout(&out).starts_with("keitora fake agent: claude ready"));

    let out = run_in(
        Some(&wt),
        &exe,
        &["--resume", "gone-1"],
        &pane_env(&root),
        "exit\n",
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        stderr(&out).contains("No conversation found with session ID: gone-1"),
        "{out:?}"
    );
    assert!(!stdout(&out).contains("ready"), "{out:?}");
    assert_eq!(transcripts(&root, &wt), ["abc-1"], "nothing new is written");
}

#[test]
fn claude_continues_only_when_the_worktree_has_a_conversation() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let wt = worktree(&root);
    let exe = root.join("bin/claude.exe");
    let out = run_in(Some(&wt), &exe, &["--continue"], &pane_env(&root), "exit\n");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        stderr(&out).contains("No conversation found to continue"),
        "{out:?}"
    );
    assert!(transcripts(&root, &wt).is_empty());

    write_transcript(&root, &wt, "abc-1");
    let out = run_in(Some(&wt), &exe, &["--continue"], &pane_env(&root), "exit\n");
    assert!(out.status.success(), "{out:?}");
    assert!(stdout(&out).starts_with("keitora fake agent: claude ready"));
    assert_eq!(transcripts(&root, &wt), ["abc-1"]);
}

/// Without `CLAUDE_CONFIG_DIR`, or with one outside the Test home, the fake reads and writes
/// no transcript and runs as it always did.
#[test]
fn claude_touches_no_transcript_without_its_test_home_claude_home() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let wt = worktree(&root);
    let exe = root.join("bin/claude.exe");
    let outside = tmp.path().join("outside").join(".claude");
    std::fs::create_dir_all(&outside).unwrap();
    let mut unset = pane_env(&root);
    unset.retain(|(k, _)| k != "CLAUDE_CONFIG_DIR");
    let mut elsewhere = unset.clone();
    elsewhere.push(("CLAUDE_CONFIG_DIR".into(), outside.clone().into_os_string()));
    for env in [&unset, &elsewhere] {
        for args in [&[][..], &["--resume", "gone-1"][..], &["--continue"][..]] {
            let out = run_in(Some(&wt), &exe, args, env, "exit\n");
            assert!(out.status.success(), "{args:?}: {out:?}");
            assert!(stdout(&out).starts_with("keitora fake agent: claude ready"));
        }
    }
    assert!(!root.join("user/.claude/projects").exists());
    assert_eq!(
        std::fs::read_dir(&outside).unwrap().count(),
        0,
        "nothing is written outside the Test home"
    );
}

/// Whether the output leaves a terminal where the app's session smoke would start typing.
/// Replicates `typing_start` in crates/keitora-app/src/focus/drive.rs (a crate this one can't use):
/// the cursor's row, trailing blanks trimmed, ends with `>` and the cursor sits right
/// after it. Plain output never moves the cursor back, so it ends the raw last row.
fn at_prompt(out: &str) -> bool {
    let last = out.rsplit('\n').next().unwrap_or_default();
    last.ends_with('>') && last.trim_end().len() == last.len()
}

#[test]
fn a_pane_launch_sits_at_a_prompt_after_its_banner_and_each_echo() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/claude.exe");
    let banner = run(&exe, &[], &pane_env(&root), "");
    assert!(banner.status.success(), "{banner:?}");
    let text = stdout(&banner);
    assert_eq!(
        text,
        format!("keitora fake agent: claude ready\n{PASTE_ON}claude>")
    );
    assert!(at_prompt(&text), "{text:?}");

    let echoed = run(&exe, &[], &pane_env(&root), "echo hi there\n");
    assert!(echoed.status.success(), "{echoed:?}");
    let text = stdout(&echoed);
    let rows: Vec<&str> = text.split('\n').collect();
    let at = rows
        .iter()
        .position(|r| r.ends_with("hi there") && !r.contains("echo"))
        .unwrap_or_else(|| panic!("the line never showed: {text:?}"));
    assert_eq!(rows.len(), at + 2, "the prompt follows the echo: {text:?}");
    assert!(at_prompt(&text), "{text:?}");
}

/// A terminal in raw mode hands over Enter as a bare `\r`: it ends a line as `\n` does,
/// and each echo still starts a row of its own and returns to its start.
#[test]
fn a_pane_launch_ends_a_line_at_a_bare_carriage_return() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/claude.exe");
    let out = run(
        &exe,
        &[],
        &pane_env(&root),
        "echo x1\recho x2\r\nexit\rnot echoed\r",
    );
    assert!(out.status.success(), "{out:?}");
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(
        raw,
        format!("keitora fake agent: claude ready\r\n{PASTE_ON}claude>x1\r\nclaude>x2\r\nclaude>")
    );
}

/// A pane launch logs every byte it reads, as hex, to `<name>.input` beside itself.
#[test]
fn a_pane_launch_logs_its_input_bytes_as_hex() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let out = run(
        &root.join("bin/claude.exe"),
        &[],
        &pane_env(&root),
        "echo x1\rexit\r",
    );
    assert!(out.status.success(), "{out:?}");
    let log = std::fs::read_to_string(root.join("bin/claude.input")).unwrap();
    let bytes: Vec<u8> = log
        .split_whitespace()
        .map(|h| u8::from_str_radix(h, 16).unwrap())
        .collect();
    assert_eq!(bytes, b"echo x1\rexit\r");
}

#[test]
fn a_pane_launch_without_the_pane_keys_fails() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let mut env = pane_env(&root);
    env.retain(|(k, _)| k != "PATH");
    let out = run(&root.join("bin/claude.exe"), &[], &env, "exit\n");
    assert_eq!(out.status.code(), Some(64), "{out:?}");
}

/// Without its Keitora homes a pane launch still runs: it only writes no hook rows.
#[test]
fn a_pane_launch_without_the_keitora_homes_runs_without_hooks() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let mut env = pane_env(&root);
    env.retain(|(k, _)| k != "KEITORA_HOME" && k != "KEITORA_CONFIG_HOME");
    let out = run(&root.join("bin/claude.exe"), &[], &env, "echo hi\nexit\n");
    assert!(out.status.success(), "{out:?}");
    assert!(stdout(&out).contains("hi"), "{out:?}");
    let why = std::fs::read_to_string(root.join("bin/claude.hooks")).unwrap_or_default();
    assert!(why.contains("no hooks: KEITORA_HOME is unset"), "{why:?}");
}

#[test]
fn npm_records_its_argv_beside_itself_and_exits_as_configured() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let npm = root.join("bin/npm/npm.exe");
    let env = pane_env(&root);
    let out = run(&npm, &["install", "-g", "@openai/codex@latest"], &env, "");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let mut seven = env.clone();
    seven.push(("KEITORA_FAKE_NPM_EXIT".into(), "7".into()));
    assert_eq!(run(&npm, &["view"], &seven, "").status.code(), Some(7));
    assert_eq!(run(&npm, &["--exit-3"], &seven, "").status.code(), Some(3));
    let record = std::fs::read_to_string(root.join("bin/npm/npm.record")).unwrap();
    let lines: Vec<serde_json::Value> = record
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines,
        [
            serde_json::json!(["install", "-g", "@openai/codex@latest"]),
            serde_json::json!(["view"]),
            serde_json::json!(["--exit-3"]),
        ]
    );
}

#[test]
fn the_fake_refuses_to_run_outside_a_test_home_or_under_another_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    // Beside the Test home, under its own env: no marker above it.
    let loose = tmp.path().join("loose");
    std::fs::create_dir_all(&loose).unwrap();
    std::fs::copy(FAKE, loose.join("npm.exe")).unwrap();
    let out = run(&loose.join("npm.exe"), &["install"], &pane_env(&root), "");
    assert_eq!(out.status.code(), Some(65), "{out:?}");
    assert!(!loose.join("npm.record").exists());

    std::fs::copy(FAKE, root.join("bin").join("gemini.exe")).unwrap();
    let out = run(&root.join("bin/gemini.exe"), &[], &pane_env(&root), "");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

// ── The record as the oracle of every CLI spawn on a Test home ───────────────────────

/// The variables a flow on the Test home at `root` spawns a CLI with: its launch env's.
fn spawned_keys(root: &Path) -> Vec<String> {
    launch_env(root).into_iter().map(|(k, _)| k).collect()
}

/// The records `<name>.record` beside the fakes holds, oldest first.
fn records(root: &Path, name: &str) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(root.join("bin").join(format!("{name}.record")))
        .unwrap_or_default();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// `p` comparable as text: no verbatim prefix, backslashes, lower case, no trailing slash.
fn norm(p: &str) -> String {
    let p = p.strip_prefix(r"\\?\").unwrap_or(p);
    p.replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn inside(root: &Path, value: &str) -> bool {
    let root = norm(&root.to_string_lossy());
    let value = norm(value);
    value == root || value.starts_with(&format!("{root}\\"))
}

/// Every way a flow spawn's record breaks the Test home's rules: a variable outside its
/// launch env or one missing from it, any `HERDR_*`, a `KEITORA_*` the launch env doesn't
/// set, the test process's own `USERPROFILE`/`APPDATA`/`LOCALAPPDATA`, a recorded path
/// outside the Test home, or a Keitora home not recorded at all. Empty when the spawn was
/// clean.
fn flow_record_problems(record: &serde_json::Value, root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let allowed = spawned_keys(root);
    let keys: Vec<&str> = record["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    for k in &keys {
        let up = k.to_ascii_uppercase();
        let herdr = up.starts_with("HERDR_");
        let known = allowed.iter().any(|n| n.eq_ignore_ascii_case(k));
        if herdr || (up.starts_with("KEITORA_") && !known) {
            out.push(format!("{k} reached a flow spawn"));
        } else if !known {
            out.push(format!("unexpected {k}"));
        }
    }
    for name in &allowed {
        if !keys.iter().any(|k| k.eq_ignore_ascii_case(name)) {
            out.push(format!("missing {name}"));
        }
    }
    let values = record["values"].as_object().unwrap();
    for (k, v) in values {
        let v = v.as_str().unwrap();
        if !inside(root, v) {
            out.push(format!("{k}={v} lies outside the Test home"));
        }
        if ["USERPROFILE", "APPDATA", "LOCALAPPDATA"].contains(&k.as_str()) {
            if let Some(theirs) = std::env::var_os(k) {
                if norm(&theirs.to_string_lossy()) == norm(v) {
                    out.push(format!("{k} is the parent's"));
                }
            }
        }
    }
    for name in ["KEITORA_HOME", "KEITORA_CONFIG_HOME"] {
        if !values.contains_key(name) {
            out.push(format!("{name} not recorded"));
        }
    }
    out
}

#[test]
fn claude_reports_its_version_and_records_exactly_the_allowlist() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let out = run(
        &root.join("bin/claude.exe"),
        &["--version"],
        &launch_env(&root),
        "",
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(stdout(&out).trim(), "2.0.0 (Claude Code)");
    let recs = records(&root, "claude");
    assert_eq!(recs.len(), 1, "{recs:?}");
    assert_eq!(recs[0]["role"], "version");
    assert_eq!(recs[0]["argv"], serde_json::json!(["--version"]));
    let mut keys: Vec<String> = recs[0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap().to_ascii_uppercase())
        .collect();
    keys.sort();
    let mut want: Vec<String> = spawned_keys(&root)
        .iter()
        .map(|k| k.to_ascii_uppercase())
        .collect();
    want.sort();
    assert_eq!(keys, want);
    assert_eq!(flow_record_problems(&recs[0], &root), Vec::<String>::new());
    // Path values only: the system variables' values are never written.
    let values = recs[0]["values"].as_object().unwrap();
    assert_eq!(values.len(), 10, "{values:?}");
    assert!(!values.contains_key("PATH") && !values.contains_key("SystemRoot"));
}

#[test]
fn every_flow_spawn_of_codex_records_only_the_test_home_s_env() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/codex.exe");
    let env = launch_env(&root);
    let summary = root.join("data").join("transfer").join("summary.json");
    let runs: [&[&str]; 3] = [
        &["--version"],
        &["app-server"],
        &["exec", "resume", "--last", "-o", summary.to_str().unwrap()],
    ];
    for args in runs {
        let out = run(&exe, args, &env, "");
        assert!(out.status.success(), "{args:?}: {out:?}");
    }
    let recs = records(&root, "codex");
    let roles: Vec<&str> = recs.iter().map(|r| r["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["version", "app-server", "exec-resume"]);
    for rec in &recs {
        assert_eq!(
            flow_record_problems(rec, &root),
            Vec::<String>::new(),
            "{rec}"
        );
    }
}

/// A spawn's environment.
type Env = Vec<(String, OsString)>;

/// The oracle catches each thing that must never reach a flow spawn. The fake records the
/// run first, then refuses it when a home lies outside the Test home (an extra variable
/// alone is no refusal: a probe inherits the app's env).
#[test]
fn the_record_catches_what_must_never_reach_a_flow_spawn() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/claude.exe");
    let host = |k: &str| std::env::var_os(k).unwrap_or_else(|| panic!("{k} is unset"));
    let env = || launch_env(&root);
    let cases: Vec<(&str, Option<i32>, Env)> = vec![
        (
            "HERDR_SOCKET_PATH reached",
            Some(0),
            with(env(), "HERDR_SOCKET_PATH", r"\\.\pipe\live-bogus".into()),
        ),
        (
            "KEITORA_PERF_LOG reached",
            Some(0),
            with(env(), "KEITORA_PERF_LOG", root.join("tmp").into_os_string()),
        ),
        (
            "USERPROFILE is the parent's",
            Some(64),
            with(env(), "USERPROFILE", host("USERPROFILE")),
        ),
        (
            "KEITORA_HOME=",
            Some(64),
            with(
                env(),
                "KEITORA_HOME",
                tmp.path().join("elsewhere").into_os_string(),
            ),
        ),
    ];
    for (want, code, env) in cases {
        let before = records(&root, "claude").len();
        let out = run(&exe, &["--version"], &env, "");
        assert_eq!(out.status.code(), code, "{want}: {out:?}");
        let recs = records(&root, "claude");
        assert_eq!(recs.len(), before + 1, "{want}: recorded first");
        let problems = flow_record_problems(recs.last().unwrap(), &root);
        assert!(
            problems.iter().any(|p| p.contains(want)),
            "{want}: {problems:?}"
        );
    }
}

/// A pane launch records the Test home herdr's own paths it was handed, and still no value
/// beyond the listed paths (a token's value is never written).
#[test]
fn a_pane_launch_records_its_herdr_paths_and_no_other_value() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let app = root.join("herdr").join("config").join("keitora-herdr");
    let mut env = pane_env(&root);
    env.retain(|(k, _)| {
        let up = k.to_ascii_uppercase();
        !up.starts_with("HERDR_") && up != "ANTHROPIC_API_KEY"
    });
    env.push((
        "HERDR_SOCKET_PATH".into(),
        app.join("herdr.sock").into_os_string(),
    ));
    env.push((
        "HERDR_CONFIG_PATH".into(),
        app.join("config.toml").into_os_string(),
    ));
    env.push(("ANTHROPIC_API_KEY".into(), "placeholder-token-value".into()));
    let out = run(&root.join("bin/claude.exe"), &[], &env, "exit\n");
    assert!(out.status.success(), "{out:?}");
    let recs = records(&root, "claude");
    assert_eq!(recs.len(), 1, "{recs:?}");
    let values = recs[0]["values"].as_object().unwrap();
    let get = |k: &str| values.get(k).and_then(|v| v.as_str()).map(PathBuf::from);
    assert_eq!(get("HERDR_SOCKET_PATH"), Some(app.join("herdr.sock")));
    assert_eq!(get("HERDR_CONFIG_PATH"), Some(app.join("config.toml")));
    assert_eq!(get("KEITORA_HOME"), Some(root.join("home")));
    let text = std::fs::read_to_string(root.join("bin/claude.record")).unwrap();
    assert!(!text.contains("placeholder-token-value"), "{text}");
    assert!(
        text.contains("ANTHROPIC_API_KEY"),
        "the name is still recorded"
    );
}

// ── The redraw mode (KEITORA_FAKE_AGENT_MODE=redraw) ────────────────────────────────

/// `env` with the redraw mode on.
fn redraw_env(root: &Path) -> Vec<(String, OsString)> {
    with(pane_env(root), "KEITORA_FAKE_AGENT_MODE", "redraw".into())
}

/// The redraw mode's frame for `typed`, as `claude` draws it.
fn frame(typed: &str) -> String {
    let edge = format!("+{}+", "-".repeat(38));
    format!("{edge}\r\n| {typed:<36} |\r\n{edge}\r\nclaude>{typed}")
}

/// One key's in-place redraw of [`frame`].
fn redrawn(typed: &str) -> String {
    let rows: Vec<String> = frame(typed)
        .split("\r\n")
        .map(|r| format!("\u{1b}[2K{r}"))
        .collect();
    format!("\u{1b}[3A\r{}", rows.join("\r\n"))
}

/// The raw bytes a redraw run writes for `stdin`.
fn redraw_run(stdin: &str) -> Output {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    run(&root.join("bin/claude.exe"), &[], &redraw_env(&root), stdin)
}

fn raw(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

const BANNER: &str = "keitora fake agent: claude ready\r\n";

#[test]
fn redraw_frame_for_empty_and_ab() {
    let empty = redraw_run("");
    assert!(empty.status.success(), "{empty:?}");
    assert_eq!(raw(&empty), format!("{BANNER}{PASTE_ON}{}", frame("")));
    assert!(at_prompt(&raw(&empty).replace("\r\n", "\n")));
    let ab = redraw_run("ab");
    assert!(ab.status.success(), "{ab:?}");
    assert_eq!(
        raw(&ab),
        format!(
            "{BANNER}{PASTE_ON}{}{}{}",
            frame(""),
            redrawn("a"),
            redrawn("ab")
        )
    );
}

#[test]
fn redraw_backspace() {
    let out = redraw_run("ab\x7fc\x08");
    assert!(out.status.success(), "{out:?}");
    let want: String = [
        frame(""),
        redrawn("a"),
        redrawn("ab"),
        redrawn("a"),
        redrawn("ac"),
        redrawn("a"),
    ]
    .concat();
    assert_eq!(raw(&out), format!("{BANNER}{PASTE_ON}{want}"));
}

#[test]
fn redraw_enter_answers_and_draws_a_new_frame() {
    let out = redraw_run("echo hi\r\nx");
    assert!(out.status.success(), "{out:?}");
    let text = raw(&out);
    // The answer as line mode prints it, then a fresh empty frame below, then the next key.
    let answered = format!(
        "{}\r\nhi\r\n{}{}",
        redrawn("echo hi"),
        frame(""),
        redrawn("x")
    );
    assert!(text.ends_with(&answered), "{text:?}");
    // `\r\n` is one Enter: no second answer.
    assert_eq!(text.matches("\r\nhi\r\n").count(), 1, "{text:?}");
}

#[test]
fn redraw_exit_ends() {
    let out = redraw_run("exit\rnot typed\r");
    assert!(out.status.success(), "{out:?}");
    let text = raw(&out);
    assert!(text.ends_with(&redrawn("exit")), "{text:?}");
    assert!(!text.contains("not typed"), "{text:?}");
    // Pasted, `exit` is text like any other.
    let pasted = redraw_run("\x1b[200~exit\x1b[201~\rafter\r");
    assert!(pasted.status.success(), "{pasted:?}");
    assert!(raw(&pasted).contains("\r\nexit\r\n"), "{pasted:?}");
    assert!(raw(&pasted).contains("\r\nafter\r\n"), "{pasted:?}");
}

#[test]
fn unknown_mode_exits_2_with_accepted_values() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let env = with(pane_env(&root), "KEITORA_FAKE_AGENT_MODE", "fancy".into());
    let out = run(&root.join("bin/claude.exe"), &[], &env, "exit\n");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = stderr(&out);
    assert!(err.contains("fancy") && err.contains("redraw"), "{err}");
    assert!(out.stdout.is_empty(), "{out:?}");
}

#[test]
fn unset_mode_is_line_mode_unchanged() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    let exe = root.join("bin/claude.exe");
    let line = format!("{BANNER}{PASTE_ON}claude>x1\r\nclaude>");
    let unset = run(&exe, &[], &pane_env(&root), "echo x1\rexit\r");
    assert_eq!(raw(&unset), line);
    let empty = with(pane_env(&root), "KEITORA_FAKE_AGENT_MODE", "".into());
    let out = run(&exe, &[], &empty, "echo x1\rexit\r");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(raw(&out), line);
}

#[test]
fn mode_ignored_for_non_agent_roles() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = test_home(tmp.path());
    for mode in ["redraw", "fancy"] {
        let env = with(launch_env(&root), "KEITORA_FAKE_AGENT_MODE", mode.into());
        let out = run(&root.join("bin/claude.exe"), &["--version"], &env, "");
        assert!(out.status.success(), "{mode}: {out:?}");
        assert_eq!(stdout(&out).trim(), "2.0.0 (Claude Code)");
        let npm = run(&root.join("bin/npm/npm.exe"), &["view"], &env, "");
        assert_eq!(npm.status.code(), Some(0), "{mode}: {npm:?}");
    }
}
