//! Every OS call the server makes, behind one trait so its tests run with fakes.

use std::io;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::server::herdr::{HerdrError, RawOutput};
use crate::server::isolation::{
    ExitWaiter, IsolationError, PipeProbe, ProcessFacts, ServerProcess,
};

/// Every OS call the server makes. Tests replace it.
pub trait ServerOps: Send + Sync {
    /// `WaitNamedPipeW(name, 1)`; never opens the pipe.
    fn pipe_probe(&self, name: &str) -> PipeProbe;
    /// The PID serving the pipe `name`.
    fn pipe_server_pid(&self, name: &str) -> Option<u32>;
    fn process(&self, pid: u32) -> Option<ProcessFacts>;
    fn read_file(&self, path: &Path) -> io::Result<String>;
    /// Create the parent dirs and write (replacing) `path`.
    fn write_file(&self, path: &Path, text: &str) -> io::Result<()>;
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    /// Delete a file or a folder; a missing one is fine.
    fn remove(&self, path: &Path) -> io::Result<()>;
    /// Spawn `cmd` suspended in a fresh kill-on-close Job and resume it once it is in.
    fn spawn_in_job(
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
    /// End `pid`, re-checking on the handle it opens that its image is still `image`: a
    /// reused PID is never ended. Refused by an OS seam that can't.
    fn kill(&self, pid: u32, image: &Path) -> io::Result<()> {
        let _ = (pid, image);
        Err(io::Error::other("no process can be ended here"))
    }
    /// A waiter that blocks until `pid` exits (its exit code, when readable), for a server
    /// with no Job. Refused by an OS seam that can't wait on a process.
    fn exit_waiter(&self, pid: u32) -> io::Result<ExitWaiter> {
        let _ = pid;
        Err(io::Error::other("no process can be waited on here"))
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
        fn pipe_probe(&self, _: &str) -> PipeProbe {
            PipeProbe::Absent
        }
        fn pipe_server_pid(&self, _: &str) -> Option<u32> {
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
        fn spawn_in_job(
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
        assert!(Bare.kill(7, Path::new("keitora-herdr")).is_err());
        assert!(Bare.exit_waiter(7).is_err());
        assert!(matches!(
            Bare.run_with_input(cmd(), "pane send-text", Duration::ZERO, b"x"),
            Err(HerdrError::Spawn(m)) if m.contains("pane send-text")
        ));
    }
}
