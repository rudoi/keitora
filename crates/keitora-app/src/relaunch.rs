//! Starting the app again once this copy has quit: the start-failure window's Retry, when the
//! user's real projects would now open.
//!
//! The fresh copy is spawned detached, after `run` returns, with [`AFTER_PID_ENV`] naming this
//! process. Its Run settings take the variable once, first thing, and drop it from its own
//! environment (`keitora_core::run::ProcessEnv::capture`), so nothing it starts inherits it.
//! Before taking the single-instance name it waits for this copy to exit ([`wait_for_exit`]): on Windows this copy's pipe stays served until the
//! process is gone, even once its mutex has been let go. It then still keeps trying the name
//! for a while ([`crate::shell::startup`]) rather than handing off to a copy that is quitting.

use std::time::Duration;

/// Names the copy a relaunched app waits out.
pub const AFTER_PID_ENV: &str = keitora_core::run::env_names::AFTER_PID;

/// How long a relaunched copy waits for the copy that started it to exit.
pub const EXIT_WAIT: Duration = Duration::from_secs(15);

/// Start a fresh copy of this app with no arguments (a plain launch), detached so it outlives
/// this one, told to wait this copy out.
pub fn spawn_after_this() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let pid = std::process::id().to_string();
    keitora_updater::install::spawn_detached(|| {
        let mut c = std::process::Command::new(&exe);
        c.env(AFTER_PID_ENV, &pid);
        c
    })
}

/// Start another copy from inside the app and quit, in the one safe order: let go of the
/// single-instance name first (so the new copy finds it free), then start the copy, then
/// quit. A copy that fails to start still quits this one; the error comes back.
pub fn release_start_quit<C>(
    cx: &mut C,
    release: impl FnOnce(),
    start: impl FnOnce(&mut C) -> std::io::Result<()>,
    quit: impl FnOnce(&mut C),
) -> Result<(), String> {
    release();
    let started = start(cx).map_err(|e| e.to_string());
    quit(cx);
    started
}

/// Wait up to `timeout` for process `pid` to exit; `true` once it has (or is already gone).
/// Elsewhere than Windows the single-instance name is let go before exit, so nothing waits.
#[cfg(windows)]
pub fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    // SAFETY: a plain OpenProcess; a null handle means the process is gone (or not ours).
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if h.is_null() {
        return true;
    }
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: the handle is live until closed below.
    let done = unsafe { WaitForSingleObject(h, ms) } == WAIT_OBJECT_0;
    // SAFETY: our own handle, closed once.
    unsafe { CloseHandle(h) };
    done
}

#[cfg(not(windows))]
pub fn wait_for_exit(_: u32, _: Duration) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    #[test]
    fn the_name_is_let_go_then_the_copy_starts_then_the_app_quits() {
        let calls = RefCell::new(Vec::new());
        let mut cx = ();
        let r = super::release_start_quit(
            &mut cx,
            || calls.borrow_mut().push("release"),
            |_| {
                calls.borrow_mut().push("start");
                Ok(())
            },
            |_| calls.borrow_mut().push("quit"),
        );
        assert_eq!(r, Ok(()));
        assert_eq!(*calls.borrow(), ["release", "start", "quit"]);
    }

    #[test]
    fn a_copy_that_fails_to_start_still_quits() {
        let calls = RefCell::new(Vec::new());
        let r = super::release_start_quit(
            &mut (),
            || calls.borrow_mut().push("release"),
            |_| Err(std::io::Error::other("no such program")),
            |_| calls.borrow_mut().push("quit"),
        );
        assert_eq!(r, Err("no such program".to_string()));
        assert_eq!(*calls.borrow(), ["release", "quit"]);
    }
    #[cfg(windows)]
    use super::*;
    use keitora_core::run::parse_after_pid;
    use std::ffi::OsStr;

    #[test]
    fn only_another_process_s_plain_pid_is_taken() {
        let own = 77;
        assert_eq!(parse_after_pid(Some(OsStr::new("1234")), own), Some(1234));
        for no in ["", "0", "77", "-5", "12a", " 12", "99999999999"] {
            assert_eq!(parse_after_pid(Some(OsStr::new(no)), own), None, "{no:?}");
        }
        assert_eq!(parse_after_pid(None, own), None);
    }

    /// A process that has exited is waited out at once; a running one until the timeout.
    #[cfg(windows)]
    #[test]
    fn the_wait_ends_when_the_process_has_exited() {
        // This test binary, asked for its help, exits at once.
        let mut gone = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--help")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        assert!(wait_for_exit(pid, Duration::from_millis(500)));
        // This test's own process is running: the wait times out.
        let started = std::time::Instant::now();
        assert!(!wait_for_exit(
            std::process::id(),
            Duration::from_millis(50)
        ));
        assert!(started.elapsed() >= Duration::from_millis(40));
    }
}
