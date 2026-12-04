//! What the Mac tests share: short private folders, and child processes that end with the
//! test. A child is this test program again, running one ignored test that only waits for
//! its stdin to close, so it can't outlive the test whatever happens.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// A temporary folder with a short path (a socket path has at most 103 bytes), this user's
/// alone.
pub(crate) fn dir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::Builder::new()
        .prefix("kl-")
        .tempdir_in("/private/tmp")
        .expect("a temporary folder");
    std::fs::set_permissions(d.path(), PermissionsExt::from_mode(0o700)).unwrap();
    d
}

/// A copy of this test program in `folder`.
pub(crate) fn copied_program(folder: &Path, name: &str) -> PathBuf {
    let to = folder.join(name);
    std::fs::copy(std::env::current_exe().unwrap(), &to).unwrap();
    to
}

/// Selects [`waits_for_its_stdin`] in a child process; unset, it does nothing.
const WAIT: &str = "KEITORA_TEST_WAIT_CHILD";

/// Run in a child process by [`Kid`].
#[test]
#[ignore = "run in a child process by the Mac process tests"]
#[allow(clippy::disallowed_methods)] // a test child reads its own switch
fn waits_for_its_stdin() {
    if std::env::var_os(WAIT).is_none() {
        return;
    }
    // Tell the parent the program runs.
    eprintln!("ready");
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
}

/// A waiting child, ended and reaped when dropped.
pub(crate) struct Kid(Child);

impl Kid {
    pub(crate) fn start() -> Kid {
        Kid::of(&std::env::current_exe().unwrap())
    }

    /// A child running `exe`, a copy of this test program.
    pub(crate) fn of(exe: &Path) -> Kid {
        use std::io::{BufRead, BufReader};
        let mut child = Command::new(exe)
            .args([
                "server::mac::tests::waits_for_its_stdin",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(WAIT, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the child starts");
        let err = child.stderr.take().unwrap();
        let kid = Kid(child);
        let ready = BufReader::new(err)
            .lines()
            .map_while(Result::ok)
            .any(|l| l == "ready");
        assert!(ready, "the child never ran");
        kid
    }

    pub(crate) fn pid(&self) -> u32 {
        self.0.id()
    }

    /// End it; it stays a zombie until [`Kid::reap`].
    pub(crate) fn end(&mut self) {
        drop(self.0.stdin.take());
    }

    pub(crate) fn reap(&mut self) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while self.0.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < until, "the child never ended");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Kid {
    fn drop(&mut self) {
        // Our own child, not reaped by anyone else.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
