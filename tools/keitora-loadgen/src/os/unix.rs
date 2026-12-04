//! macOS and Linux: the loadgen becomes its own process-group leader, so one group signal
//! reaches it and every churn child; the children stay in its group, and on Linux they are
//! started with a parent-death `SIGKILL`. The runner also kills and waits every child it
//! still holds on every exit path (see `workers::Children`).

use std::process::Command;

use super::Backend;

/// This process, as its own process group's leader.
pub struct Unix;

impl Backend for Unix {
    fn contain() -> std::io::Result<Self> {
        // SAFETY: plain libc calls on this process.
        unsafe {
            if libc::setpgid(0, 0) == 0 {
                return Ok(Unix);
            }
            let err = std::io::Error::last_os_error();
            // A session leader can't move, but it already leads its own group.
            if libc::getpgrp() == libc::getpid() {
                return Ok(Unix);
            }
            Err(err)
        }
    }

    #[cfg(target_os = "linux")]
    fn configure_child(cmd: &mut Command) {
        use std::os::unix::process::CommandExt;
        // SAFETY: `prctl` is async-signal-safe, so it may run between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn configure_child(_cmd: &mut Command) {
        // macOS has no parent-death signal: the group and the runner's own kill cover it.
    }
}
