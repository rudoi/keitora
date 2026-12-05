//! Stock herdr and the bundled keitora-herdr side by side, each in its own isolated home,
//! never seeing each other: separate sockets and pipes, separate config dirs, each server's
//! status naming its own socket and build, a pane on one absent from the other, panes that
//! name their own server's binary, and only the bundled build passing its exact build gate.
//!
//! Ignored by default. It runs only with `KEITORA_SEPARATION_STOCK_BIN` (a copy of a stock
//! `herdr.exe` with its `conpty\` beside it, outside `~\.herdr`) and
//! `KEITORA_SEPARATION_FORK_BIN` (a built `keitora-herdr.exe` with its `conpty\`), and skips
//! when either is unset. Both servers start only through the isolated guards
//! (`keitora_harness::isolated`): their own `<temp>\keitora-perf\kgp-<id>` homes, their
//! own Jobs, the live server's identity and shared state checked before and after, teardown
//! by Job and by PID only. The live server is only read (`pane list`, before and after), so
//! this test also needs a stock herdr installed and its live server running (the isolated
//! runs themselves treat a stock server as optional). Nothing here runs `integration install`.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use keitora_core::herdr_bundle::{judge_bundled, BundledVerdict};
use keitora_harness::isolated::{
    live_herdr_env, live_target, new_run_id, Guards, IsolatedServer, PERF_DIR,
};
use keitora_live::server::herdr::{configure_command, HerdrClient};
use keitora_live::server::owned::OwnedPanes;
use keitora_terminal::text::resolve_path;

const STOCK_ENV: &str = "KEITORA_SEPARATION_STOCK_BIN";
const FORK_ENV: &str = "KEITORA_SEPARATION_FORK_BIN";
const WAIT: Duration = Duration::from_secs(20);

struct Side {
    bin: PathBuf,
    guards: Arc<Guards>,
    server: IsolatedServer,
    client: HerdrClient,
}

impl Side {
    #[allow(clippy::disallowed_methods)] // a test reads its own environment
    fn start(bin: PathBuf) -> Side {
        let home = std::env::temp_dir().join(PERF_DIR).join(new_run_id());
        let vars: Vec<_> = std::env::vars_os().collect();
        let live_env = live_herdr_env(&vars).ok();
        let guards =
            Arc::new(Guards::for_process(bin.clone(), home, Vec::new(), live_env).expect("guards"));
        let server = guards.clone().start().expect("isolated start");
        let client = HerdrClient::new(Arc::new(server.runner()), OwnedPanes::new());
        Side {
            bin,
            guards,
            server,
            client,
        }
    }

    fn home(&self) -> &Path {
        &self.guards.target().home
    }

    /// This server's own CLI with its isolated env (test-only: the library's client never
    /// sends input, and reads only panes its ledger admitted). Its stdout, or the error.
    fn cli(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.cli_raw(args);
        if ok {
            out
        } else {
            format!("<{args:?} failed: {}>", err.trim())
        }
    }

    /// The same, with the exit status and both outputs.
    fn cli_raw(&self, args: &[&str]) -> (bool, String, String) {
        // The env and binary the guards started this server with.
        let mut cmd = Command::new(&self.guards.target().bin);
        cmd.args(args);
        self.guards.iso_env().apply(&mut cmd);
        configure_command(&mut cmd);
        let out = cmd.output().expect("the isolated CLI");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Run `text` in `pane`.
    fn run_in(&self, pane: &str, text: &str) {
        let out = self.cli(&["pane", "run", pane, text]);
        assert!(!out.starts_with('<'), "{out}");
    }

    /// The pane's recent text once it contains `marker`.
    fn read_until(&self, pane: &str, marker: &str) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let text = self.cli(&["pane", "read", pane, "--source", "recent", "--lines", "200"]);
            if text.contains(marker) || Instant::now() >= deadline {
                return text;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// The value printed after `key=` on a line of `text`.
fn printed(text: &str, key: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix(&format!("{key}=")))
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty() && !v.contains('%'))
}

/// The first `where` result naming `exe`: a line between the `WHERE-START` and `WHERE-END`
/// markers (the echoed command line and the `BIN=` line are outside them).
fn first_hit(text: &str, exe: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .skip_while(|l| *l != "WHERE-START")
        .take_while(|l| *l != "WHERE-END")
        .find(|l| l.to_ascii_lowercase().ends_with(exe))
        .map(str::to_string)
}

fn same_file(a: &str, b: &Path) -> bool {
    resolve_path(Path::new(a)) == resolve_path(b)
}

#[test]
#[ignore = "starts an isolated stock herdr and an isolated keitora-herdr; needs both binaries"]
#[allow(clippy::disallowed_methods)] // a test reads its own environment
fn stock_herdr_and_keitora_herdr_never_see_each_other() {
    let (Some(stock_bin), Some(fork_bin)) =
        (std::env::var_os(STOCK_ENV), std::env::var_os(FORK_ENV))
    else {
        eprintln!("skipped: {STOCK_ENV} and {FORK_ENV} must both be set");
        return;
    };
    // The live server, read only: its panes before and after.
    let vars: Vec<_> = std::env::vars_os().collect();
    let live = live_target(&vars).expect("the live target").client();
    let live_before = live.pane_list().expect("live pane list");

    let stock = Side::start(PathBuf::from(stock_bin));
    let fork = Side::start(PathBuf::from(fork_bin));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&stock, &fork)));

    let mut clean = true;
    for (name, side) in [("stock", stock), ("fork", fork)] {
        match side.server.teardown() {
            Ok(r) => {
                eprintln!(
                    "{name} teardown: killed {:?} job_left {} left_running {} live_changes {} shared_state_changes {} live_leaks {}",
                    r.killed, r.job_left, r.left_running, r.live_changes, r.shared_state_changes, r.live_leaks
                );
                clean &= (
                    r.job_left,
                    r.left_running,
                    r.live_changes,
                    r.shared_state_changes,
                    r.live_leaks,
                ) == (0, 0, 0, 0, 0);
            }
            Err(e) => {
                eprintln!("{name} teardown FAILED: {e}");
                clean = false;
            }
        }
    }
    let live_after = live.pane_list().expect("live pane list");
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    assert!(
        clean,
        "a teardown left something behind or the live server changed"
    );
    assert_eq!(live_before, live_after, "the live server's panes changed");
}

fn check(stock: &Side, fork: &Side) {
    // Separate homes, sockets and pipes.
    let (s, f) = (stock.guards.iso_sockets(), fork.guards.iso_sockets());
    assert_ne!(stock.home(), fork.home());
    assert_ne!(s.pipes(), f.pipes());

    // Each status names its own socket and build; only the fork passes the bundled gate.
    let s_up = stock.client.server_up().expect("stock status");
    let f_up = fork.client.server_up().expect("fork status");
    eprintln!("stock: {s_up:?}\nfork: {f_up:?}");
    let s_ver = s_up.version.clone().expect("stock version");
    let f_ver = f_up.version.clone().expect("fork version");
    assert!(!s_ver.contains("keitora"), "{s_ver}");
    assert!(f_ver.contains("-keitora."), "{f_ver}");
    assert_ne!(s_up.socket, f_up.socket);
    assert!(matches!(
        judge_bundled(&s_ver, s_up.protocol.unwrap_or(0)),
        BundledVerdict::BuildMismatch { .. }
    ));
    assert_eq!(
        judge_bundled(&f_ver, f_up.protocol.unwrap_or(0)),
        BundledVerdict::Ok,
        "the fork binary is the pinned build"
    );

    // A pane on each; neither server lists the other's.
    let cwd = |side: &Side| {
        let d = side.home().join("scratch");
        std::fs::create_dir_all(&d).unwrap();
        d.to_string_lossy().into_owned()
    };
    let s_pane = stock
        .client
        .workspace_create(&cwd(stock))
        .expect("stock pane");
    let f_pane = fork.client.workspace_create(&cwd(fork)).expect("fork pane");
    let ids = |side: &Side| -> Vec<String> {
        side.client
            .pane_list()
            .expect("pane list")
            .into_iter()
            .map(|p| p.pane_id)
            .collect()
    };
    let (s_ids, f_ids) = (ids(stock), ids(fork));
    // Pane ids may coincide (each server numbers its own); each lists exactly its one pane.
    assert!(s_ids.contains(&s_pane.pane_id));
    assert!(f_ids.contains(&f_pane.pane_id));
    assert_eq!(
        (s_ids.len(), f_ids.len()),
        (1, 1),
        "each server holds only its own pane"
    );

    // Each pane names its own server's binary; keitora-herdr resolves first only in the fork's.
    let probe = r#"cmd /c "echo BIN=%HERDR_BIN_PATH%& echo WHERE-START& where keitora-herdr herdr& echo WHERE-END""#;
    stock.run_in(&s_pane.pane_id, probe);
    fork.run_in(&f_pane.pane_id, probe);
    let s_text = stock.read_until(&s_pane.pane_id, "WHERE-END");
    let f_text = fork.read_until(&f_pane.pane_id, "WHERE-END");
    eprintln!("stock pane:\n{s_text}\nfork pane:\n{f_text}");
    let s_bin = printed(&s_text, "BIN").expect("stock HERDR_BIN_PATH");
    let f_bin = printed(&f_text, "BIN").expect("fork HERDR_BIN_PATH");
    assert!(same_file(&s_bin, &stock.bin), "{s_bin}");
    assert!(same_file(&f_bin, &fork.bin), "{f_bin}");
    let f_first =
        first_hit(&f_text, "keitora-herdr.exe").expect("keitora-herdr on the fork pane's PATH");
    assert!(same_file(&f_first, &fork.bin), "{f_first}");
    assert_eq!(
        first_hit(&s_text, "keitora-herdr.exe"),
        None,
        "no keitora-herdr on a stock pane's PATH"
    );

    // Separate config dirs, and the fork never fetched an agent-detection catalog.
    assert!(stock.home().join("config").join("herdr").is_dir());
    assert!(fork.home().join("config").join("keitora-herdr").is_dir());
    // (The isolated harness puts both servers' socket and config file under `config\herdr`;
    // the app's managed home keeps them under `config\keitora-herdr` instead.)
    assert!(!fork
        .home()
        .join("state")
        .join("keitora-herdr")
        .join("agent-detection")
        .exists());

    // The fork's self-update is refused, before any network.
    let (ok, out, err) = fork.cli_raw(&["update"]);
    let said = err + &out;
    assert!(!ok, "{said}");
    assert!(said.contains("self-update is disabled"), "{said}");

    // Close the test's panes (each on its own server).
    stock.client.pane_close(&s_pane.pane_id).ok();
    fork.client.pane_close(&f_pane.pane_id).ok();
}
