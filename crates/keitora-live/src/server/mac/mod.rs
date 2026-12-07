//! The Mac server's operating system calls: what answers a socket and which process it is
//! ([`socket`]), what that process is, and how it is waited on and ended ([`process`]), how
//! a server is started ([`spawn`]), and all of it as one seam ([`MacServerOps`]).

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::server::herdr::{run_bounded, run_bounded_with_input, HerdrError, RawOutput};
use crate::server::isolation::{
    EndpointProbe, ExitWaiter, IsolationError, Peer, ProcessFacts, ProcessId, ServerProcess,
};
use crate::server::ops::ServerOps;
use crate::server::start_record;

pub mod process;
pub mod socket;
pub mod spawn;

/// The Mac server ops.
pub struct MacServerOps;

impl ServerOps for MacServerOps {
    fn endpoint_probe(&self, name: &str) -> EndpointProbe {
        socket::probe(Path::new(name))
    }

    fn endpoint_peer(&self, name: &str) -> Option<Peer> {
        socket::peer(Path::new(name))
    }

    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        process::facts(pid)
    }

    /// Only a small plain file: what is read is the start record.
    fn read_file(&self, path: &Path) -> io::Result<String> {
        start_record::read_plain(path)
    }

    fn write_file(&self, path: &Path, text: &str) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, text)
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    /// A socket is never deleted: only the server removes its own.
    fn remove(&self, path: &Path) -> io::Result<()> {
        use std::os::unix::fs::FileTypeExt;
        let removed = match std::fs::symlink_metadata(path) {
            Err(e) => Err(e),
            Ok(m) if m.file_type().is_socket() => {
                return Err(io::Error::other("a socket is never deleted"))
            }
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
            // A link is removed, never followed.
            Ok(_) => std::fs::remove_file(path),
        };
        match removed {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    fn spawn_kill_on_close(
        &self,
        cmd: Command,
        log_dir: &Path,
    ) -> Result<Box<dyn ServerProcess>, IsolationError> {
        spawn::kill_on_close(cmd, log_dir)
    }

    fn spawn_detached(&self, cmd: Command, log_dir: &Path) -> Result<u32, IsolationError> {
        spawn::detached(cmd, log_dir)
    }

    fn kill(&self, id: ProcessId, image: &Path) -> io::Result<()> {
        spawn::end(id, process::Expect::Program(image))
    }

    fn kill_recorded(&self, id: ProcessId, image: &Path) -> io::Result<()> {
        spawn::end(id, process::Expect::Reported(image))
    }

    fn exit_waiter(&self, id: ProcessId) -> io::Result<ExitWaiter> {
        process::exit_waiter(id)
    }

    fn kernel_path(&self, path: &Path) -> io::Result<PathBuf> {
        process::kernel_path(path)
    }

    fn runs_file(&self, pid: u32, image: &Path) -> bool {
        process::runs_file(pid, image)
    }

    fn user(&self) -> Option<u32> {
        Some(process::my_uid())
    }

    fn private_dir(&self, path: &Path) -> io::Result<()> {
        socket::private_dir(path)
    }

    fn check_private(&self, dir: &Path, sockets: &[&Path]) -> Result<(), String> {
        socket::check_private(dir, sockets)
    }

    fn replace_file(&self, path: &Path, text: &str) -> io::Result<()> {
        socket::replace_file(path, text)
    }

    fn run(&self, cmd: Command, label: &str, deadline: Duration) -> Result<RawOutput, HerdrError> {
        run_bounded(cmd, label, deadline)
    }

    fn run_with_input(
        &self,
        cmd: Command,
        label: &str,
        deadline: Duration,
        input: &[u8],
    ) -> Result<RawOutput, HerdrError> {
        run_bounded_with_input(cmd, label, deadline, Some(input))
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
pub(crate) mod tests;
