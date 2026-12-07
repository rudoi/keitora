//! The only calls the move makes to the old app's server: its status, its panes, and its own
//! stop. A stop needs a [`StopPermit`], which only a fresh identity check and a journal
//! already saved as `StopSent` give.
//!
//! The call runs the old server's own `herdr` (never Keitora's bundled one, whose protocol
//! may differ), with an environment built from scratch that pins the old server's socket.
//!
//! ```compile_fail
//! use keitora_live::migrate::client::{MigrationCall, StopPermit};
//! let stop = MigrationCall::ServerStop(StopPermit { server: todo!() });
//! ```

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::identity::Checked;
use super::journal::{OnDisk, ServerRecord};
use crate::server::herdr::{run_bounded, HerdrEnv};

/// A stop of one server, allowed.
#[derive(Debug)]
pub struct StopPermit {
    server: ServerRecord,
}

impl StopPermit {
    /// Allowed when the server just checked is the one the journal on disk says is being
    /// stopped.
    pub fn new(checked: &Checked, journal: &OnDisk) -> Option<StopPermit> {
        let server = checked.record();
        journal.stop_sent_to(server).then(|| StopPermit {
            server: server.clone(),
        })
    }

    pub fn server(&self) -> &ServerRecord {
        &self.server
    }
}

#[derive(Debug)]
pub enum MigrationCall {
    Status,
    PaneList,
    ServerStop(StopPermit),
}

impl MigrationCall {
    pub fn argv(&self) -> &'static [&'static str] {
        match self {
            MigrationCall::Status => &["status", "server", "--json"],
            MigrationCall::PaneList => &["pane", "list"],
            MigrationCall::ServerStop(_) => &["server", "stop"],
        }
    }

    pub fn deadline(&self) -> Duration {
        Duration::from_secs(match self {
            MigrationCall::Status => 3,
            MigrationCall::PaneList => 5,
            MigrationCall::ServerStop(_) => 10,
        })
    }

    /// The server a stop is for.
    pub fn stops(&self) -> Option<&ServerRecord> {
        match self {
            MigrationCall::ServerStop(permit) => Some(permit.server()),
            _ => None,
        }
    }
}

/// Runs a call on the old server `server`; its output, or why it isn't one.
pub trait OldCli: Send + Sync {
    fn call(&self, server: &ServerRecord, call: MigrationCall) -> Result<String, String>;
}

/// The real calls.
pub struct RealCli {
    /// The old app's Keitora home.
    pub keitora_home: PathBuf,
    /// The variables the call runs with (this app's children's).
    pub vars: Vec<(OsString, OsString)>,
    /// The login shell's `PATH`, where a `herdr` an upgrade moved is found.
    pub login_path: Option<OsString>,
}

fn runnable(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == "herdr")
        && keitora_core::run::tools::is_executable_file(path)
}

/// The program to run: the old server's own, while it is there, else a `herdr` on `path`.
pub fn program(server: &ServerRecord, path: Option<&OsString>) -> Result<PathBuf, String> {
    if runnable(&server.program) {
        return Ok(server.program.clone());
    }
    path.into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("herdr"))
        .find(|p| runnable(p))
        .ok_or_else(|| "no herdr program to call the old server with".into())
}

impl RealCli {
    /// The command `call` runs as, on `server`, with `exe`.
    pub fn command(
        &self,
        server: &ServerRecord,
        exe: PathBuf,
        call: &MigrationCall,
    ) -> std::process::Command {
        let mut env = HerdrEnv::live_in(&self.keitora_home, &self.vars, exe);
        env.set_var("HERDR_SOCKET_PATH", server.api.clone().into_os_string());
        env.migration_command(call, &self.vars)
    }
}

impl OldCli for RealCli {
    fn call(&self, server: &ServerRecord, call: MigrationCall) -> Result<String, String> {
        let exe = program(server, self.login_path.as_ref())?;
        let label = call.argv().join(" ");
        let cmd = self.command(server, exe, &call);
        let out = run_bounded(cmd, &label, call.deadline()).map_err(|e| e.to_string())?;
        answer(&label, out.success, out.stdout, &out.stderr)
    }
}

/// A call's output, if it succeeded: exit 0, and for a status JSON that says it runs.
fn answer(label: &str, success: bool, stdout: String, stderr: &str) -> Result<String, String> {
    if !success {
        let said = stderr.trim();
        let said = said.get(..said.len().min(200)).unwrap_or_default();
        return Err(format!("`herdr {label}` failed: {said}"));
    }
    if label.starts_with("status") {
        let v: serde_json::Value = serde_json::from_str(stdout.trim())
            .map_err(|_| format!("`herdr {label}` answered no JSON"))?;
        if v.get("running").and_then(serde_json::Value::as_bool) != Some(true) {
            return Err(format!("`herdr {label}` didn't say it runs"));
        }
    }
    Ok(stdout)
}

// Only a Mac runs the move, and these calls name Unix programs.
#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsStr;

    use super::super::fakes::{FakeProcs, FakeSockets};
    use super::super::identity::{check, Verdict};
    use super::super::journal::{Journal, JournalFile, State};
    use super::*;

    fn checked() -> Checked {
        match check(
            &FakeSockets::serving(),
            &FakeProcs::with_old_server(),
            None,
            &[],
        ) {
            Verdict::Found(c) => c,
            other => panic!("{other:?}"),
        }
    }

    fn cli() -> RealCli {
        RealCli {
            keitora_home: "/Users/x/.keitora".into(),
            vars: vec![
                ("HOME".into(), "/Users/x".into()),
                ("PATH".into(), "/usr/bin".into()),
                ("HERDR_SOCKET_PATH".into(), "/elsewhere.sock".into()),
                ("HERDR_ENV".into(), "1".into()),
                ("KEITORA_PERF_X".into(), "1".into()),
            ],
            login_path: None,
        }
    }

    #[test]
    fn a_stop_is_allowed_only_for_the_server_the_journal_says_is_being_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let file = JournalFile::in_data(dir.path());
        let files = super::super::files::Disk;
        let c = checked();
        let mut j = Journal::new(State::Approved);
        j.server = Some(c.record().clone());
        j.backup = Some("1".into());
        let saved = file.save(&files, &j).unwrap();
        assert!(StopPermit::new(&c, &saved).is_none());
        j.state = State::StopSent;
        j.server.as_mut().unwrap().start_time += 1;
        let saved = file.save(&files, &j).unwrap();
        assert!(StopPermit::new(&c, &saved).is_none());
        j.server = Some(c.record().clone());
        let saved = file.save(&files, &j).unwrap();
        let permit = StopPermit::new(&c, &saved).unwrap();
        let stop = MigrationCall::ServerStop(permit);
        assert_eq!(stop.stops(), Some(c.record()));
    }

    #[test]
    fn each_call_has_its_exact_words_limit_and_environment() {
        let server = checked().record().clone();
        let c = cli();
        let words = |call: &MigrationCall| {
            let cmd = c.command(&server, "/opt/bin/herdr".into(), call);
            assert_eq!(cmd.get_program(), OsStr::new("/opt/bin/herdr"));
            let args: Vec<_> = cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let mut env: Vec<(String, Option<String>)> = cmd
                .get_envs()
                .map(|(k, v)| {
                    let v = v.map(|v| v.to_string_lossy().into_owned());
                    (k.to_string_lossy().into_owned(), v)
                })
                .collect();
            env.sort();
            (args.join(" "), env)
        };
        let (status, env) = words(&MigrationCall::Status);
        assert_eq!(status, "status server --json");
        assert_eq!(words(&MigrationCall::PaneList).0, "pane list");
        let set = |k: &str, v: &str| (k.to_string(), Some(v.to_string()));
        let config = "/Users/x/.keitora/herdr/config";
        let want = vec![
            set("HERDR_CONFIG_PATH", &format!("{config}/herdr/config.toml")),
            set("HERDR_SOCKET_PATH", &format!("{config}/herdr/herdr.sock")),
            set("HOME", "/Users/x"),
            set("PATH", "/usr/bin"),
            set("XDG_CONFIG_HOME", config),
            set("XDG_STATE_HOME", "/Users/x/.keitora/herdr/state"),
        ];
        // Nothing else: not this process's own, nor the stripped ones it was given.
        assert_eq!(env, want);
        assert_eq!(MigrationCall::Status.deadline(), Duration::from_secs(3));
        assert_eq!(MigrationCall::PaneList.deadline(), Duration::from_secs(5));
    }

    #[test]
    fn the_live_allowlist_still_refuses_a_stop() {
        assert!(crate::server::owned::classify(&["server", "stop"]).is_err());
        assert!(crate::server::herdr::check_argv(&["server", "stop"]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_program_is_the_server_s_own_else_one_on_the_login_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let make = |at: &Path, mode: u32| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(at, PermissionsExt::from_mode(mode)).unwrap();
        };
        let own = dir.path().join("old/herdr");
        let mut server = checked().record().clone();
        server.program = own.clone();
        let path: OsString =
            std::env::join_paths([dir.path().join("a"), dir.path().join("b")]).unwrap();
        assert!(program(&server, Some(&path)).is_err(), "neither");
        make(&dir.path().join("b/herdr"), 0o755);
        make(&dir.path().join("a/herdr"), 0o644);
        assert_eq!(
            program(&server, Some(&path)),
            Ok(dir.path().join("b/herdr"))
        );
        assert!(program(&server, None).is_err());
        make(&own, 0o755);
        assert_eq!(program(&server, Some(&path)), Ok(own));
        server.program = dir.path().join("b/keitora-herdr");
        make(&server.program, 0o755);
        assert_eq!(
            program(&server, Some(&path)),
            Ok(dir.path().join("b/herdr"))
        );
    }

    #[test]
    fn only_a_clean_answer_counts() {
        let ok = |label: &str, out: &str| answer(label, true, out.into(), "");
        assert_eq!(ok("pane list", "x"), Ok("x".into()));
        assert!(answer("pane list", false, String::new(), "{\"error\":{}}").is_err());
        assert!(ok(
            "status server --json",
            "{\"running\":true,\"version\":\"1\"}"
        )
        .is_ok());
        for bad in [
            "",
            "nope",
            "{}",
            "{\"running\":false}",
            "{\"result\":{\"running\":true}}",
            "{\"error\":{}}",
        ] {
            assert!(ok("status server --json", bad).is_err(), "{bad}");
        }
    }

    /// A real call to a program that never answers ends at its limit.
    #[cfg(unix)]
    #[test]
    fn a_call_that_never_ends_is_stopped_at_its_limit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("herdr");
        std::fs::write(&exe, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
        std::fs::set_permissions(&exe, PermissionsExt::from_mode(0o755)).unwrap();
        let mut server = checked().record().clone();
        server.program = exe;
        let started = std::time::Instant::now();
        let e = cli().call(&server, MigrationCall::Status).unwrap_err();
        assert!(e.contains("status server --json"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
