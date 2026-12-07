//! Every OS call the server makes, behind one trait so its tests run with fakes.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::server::herdr::{HerdrError, RawOutput};
use crate::server::isolation::{
    EndpointProbe, ExitWaiter, IsolationError, Peer, ProcessFacts, ProcessId, ServerProcess,
};

/// Every OS call the server makes. Tests replace it.
pub trait ServerOps: Send + Sync {
    /// Whether anything listens on the endpoint `name`. Windows: `WaitNamedPipeW(name, 1)`,
    /// which never opens the pipe. Mac: a connect that sends no byte.
    fn endpoint_probe(&self, name: &str) -> EndpointProbe;
    /// The process serving the endpoint `name`.
    fn endpoint_peer(&self, name: &str) -> Option<Peer>;
    /// `pid`'s facts; `None` when it is gone (Windows: or can't be opened).
    fn process(&self, pid: u32) -> Option<ProcessFacts>;
    fn read_file(&self, path: &Path) -> io::Result<String>;
    /// Create the parent dirs and write (replacing) `path`.
    fn write_file(&self, path: &Path, text: &str) -> io::Result<()>;
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    /// Delete a file or a folder; a missing one is fine.
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// Spawn `cmd` so that it ends with this process, even when this one crashes. Windows:
    /// suspended in a fresh kill-on-close Job, resumed once it is in. Mac: under a watcher.
    fn spawn_kill_on_close(
        &self,
        cmd: Command,
        log_dir: &Path,
    ) -> Result<Box<dyn ServerProcess>, IsolationError>;
    /// Spawn `cmd` detached (no Job, its own process group): it outlives this process.
    /// Gives its PID. Refused by an OS seam that can't start one.
    fn spawn_detached(&self, cmd: Command, log_dir: &Path) -> Result<u32, IsolationError> {
        let _ = (cmd, log_dir);
        Err(IsolationError::Spawn(
            "no detached server can be started here".into(),
        ))
    }
    /// End the process `id`, checking again right before that it still runs `image` (and, on
    /// a Mac, is this user's and started then): a reused PID is never ended. Refused by an OS
    /// seam that can't.
    fn kill(&self, id: ProcessId, image: &Path) -> io::Result<()> {
        let _ = (id, image);
        Err(io::Error::other("no process can be ended here"))
    }
    /// End the process `id`, a server adopted because its launch record named it with the
    /// bundled build's fingerprint rather than because it runs the file at the bundled path
    /// (an update replaced or moved that file). Checked again right before: it is this user's,
    /// started then, and the system still reports exactly `image` for it, as it did at the
    /// adoption (empty: no path could be read then, nor now). The file at `image` is not
    /// checked: it is no longer the one the process runs. Refused by an OS seam that can't.
    fn kill_recorded(&self, id: ProcessId, image: &Path) -> io::Result<()> {
        let _ = (id, image);
        Err(io::Error::other("no process can be ended here"))
    }
    /// A waiter that blocks until the process `id` exits (its exit code, when readable), for
    /// a detached server. Refused by an OS seam that can't wait on a process.
    fn exit_waiter(&self, id: ProcessId) -> io::Result<ExitWaiter> {
        let _ = id;
        Err(io::Error::other("no process can be waited on here"))
    }
    /// Wait up to `limit` for the process `id` to exit, on its [`ServerOps::exit_waiter`]:
    /// whether it did. The waiter's thread is left to finish on its own when it didn't.
    fn wait_exit(&self, id: ProcessId, limit: Duration) -> io::Result<bool> {
        let wait = self.exit_waiter(id)?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("home-server-exit".into())
            .spawn(move || {
                let _ = tx.send(wait());
            })?;
        Ok(rx.recv_timeout(limit).is_ok())
    }
    /// `path` as the system spells it when it reports a process's program.
    fn kernel_path(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(path.to_path_buf())
    }
    /// Whether `pid` runs the very file that is at `image` now, where a program's path can
    /// outlive it.
    fn runs_file(&self, pid: u32, image: &Path) -> bool {
        let _ = (pid, image);
        true
    }
    /// The user this process runs as, where an endpoint's peer has one.
    fn user(&self) -> Option<u32> {
        None
    }
    /// Make the folder `path`, for this user alone where the system has such folders.
    fn private_dir(&self, path: &Path) -> io::Result<()> {
        self.create_dir_all(path)
    }
    /// Whether `dir` is a real folder only this user can write in, with no link at any of
    /// `sockets`, where the system's endpoints are files.
    fn check_private(&self, dir: &Path, sockets: &[&Path]) -> Result<(), String> {
        let _ = (dir, sockets);
        Ok(())
    }
    /// [`ServerOps::write_file`], never leaving a half-written `path` behind where it can.
    fn replace_file(&self, path: &Path, text: &str) -> io::Result<()> {
        self.write_file(path, text)
    }
    /// Run a CLI call to its end under `deadline`.
    fn run(&self, cmd: Command, label: &str, deadline: Duration) -> Result<RawOutput, HerdrError>;
    /// [`ServerOps::run`] with `input` on the call's stdin. Refused by an OS seam that
    /// can't pass it.
    fn run_with_input(
        &self,
        cmd: Command,
        label: &str,
        deadline: Duration,
        input: &[u8],
    ) -> Result<RawOutput, HerdrError> {
        let _ = (cmd, deadline, input);
        Err(HerdrError::Spawn(format!(
            "{label}: no input can be passed here"
        )))
    }
    fn sleep(&self, d: Duration);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An OS seam that implements only what every seam must.
    struct Bare;

    impl ServerOps for Bare {
        fn endpoint_probe(&self, _: &str) -> EndpointProbe {
            EndpointProbe::Absent
        }
        fn endpoint_peer(&self, _: &str) -> Option<Peer> {
            None
        }
        fn process(&self, _: u32) -> Option<ProcessFacts> {
            None
        }
        fn read_file(&self, _: &Path) -> io::Result<String> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn write_file(&self, _: &Path, _: &str) -> io::Result<()> {
            Ok(())
        }
        fn create_dir_all(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn remove(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn spawn_kill_on_close(
            &self,
            _: Command,
            _: &Path,
        ) -> Result<Box<dyn ServerProcess>, IsolationError> {
            Err(IsolationError::Spawn("bare".into()))
        }
        fn run(&self, _: Command, label: &str, _: Duration) -> Result<RawOutput, HerdrError> {
            Err(HerdrError::Spawn(label.into()))
        }
        fn sleep(&self, _: Duration) {}
    }

    #[test]
    fn a_seam_without_detached_spawn_kill_wait_or_input_refuses_them() {
        let cmd = || Command::new("keitora-herdr");
        assert!(matches!(
            Bare.spawn_detached(cmd(), Path::new("logs")),
            Err(IsolationError::Spawn(_))
        ));
        let id = ProcessId {
            pid: 7,
            start_time: 1,
        };
        assert!(Bare.kill(id, Path::new("keitora-herdr")).is_err());
        assert!(Bare.exit_waiter(id).is_err());
        assert!(Bare.wait_exit(id, Duration::ZERO).is_err());
        assert!(matches!(
            Bare.run_with_input(cmd(), "pane send-text", Duration::ZERO, b"x"),
            Err(HerdrError::Spawn(m)) if m.contains("pane send-text")
        ));
    }

    #[test]
    fn a_seam_with_no_private_folders_uses_plain_ones_and_its_paths_as_they_are() {
        let p = Path::new("keitora-herdr");
        assert_eq!(Bare.kernel_path(p).unwrap(), p);
        assert!(Bare.runs_file(7, p));
        assert_eq!(Bare.user(), None);
        assert!(Bare.private_dir(p).is_ok());
        assert_eq!(Bare.check_private(p, &[p]), Ok(()));
        assert!(Bare.replace_file(p, "x").is_ok());
    }
}
