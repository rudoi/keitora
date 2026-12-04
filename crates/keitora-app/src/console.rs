//! Release builds are GUI-subsystem exes on Windows, so starting the app opens no console
//! window. The same exe still runs from a terminal (`--stop-managed-server`, the perf and
//! smoke runs). When its stdout or stderr isn't already a pipe or a file, it attaches to the
//! parent's console so that output reaches the terminal. A plain interactive run then lets
//! go of that console, so closing the terminal (or Ctrl+C in it) never closes the app.
//!
//! Debug builds stay console exes: their handles are always set and nothing here runs.
//! Elsewhere there is no console to attach: only `Set` exists.

/// What [`attach_parent`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Attach {
    /// stdout and stderr were already set (a console exe, a pipe or a file): nothing to do.
    Set,
    /// Attached to the parent's console; these std handles (`STD_*_HANDLE`) were opened on it.
    #[cfg(windows)]
    Attached(Vec<u32>),
    /// The parent has no console (a shortcut, Explorer, the installer): output goes nowhere.
    #[cfg(windows)]
    NoConsole,
}

/// Whether a std handle names something to write to.
#[cfg(windows)]
fn is_set(h: windows_sys::Win32::Foundation::HANDLE) -> bool {
    !h.is_null() && h != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE
}

/// Attach to the parent's console when stdout or stderr has nowhere to go, and point the
/// unset ones at it. Call it first thing in `main`, before anything prints.
#[cfg(windows)]
pub fn attach_parent() -> Attach {
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    let unset = |s| !is_set(unsafe { GetStdHandle(s) });
    let wanted: Vec<u32> = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .filter(|&s| unset(s))
        .collect();
    if wanted.is_empty() {
        return Attach::Set;
    }
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
        return Attach::NoConsole;
    }
    // The attach may already have filled them in; open the console only for the rest.
    let mut opened = Vec::new();
    for s in wanted.into_iter().filter(|&s| unset(s)) {
        if let Some(h) = open_conout() {
            unsafe { SetStdHandle(s, h) };
            opened.push(s);
        }
    }
    Attach::Attached(opened)
}

#[cfg(windows)]
fn open_conout() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let name: Vec<u16> = "CONOUT$".encode_utf16().chain([0]).collect();
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    is_set(h).then_some(h)
}

/// Let go of a console [`attach_parent`] attached to: close the handles it opened, clear
/// them (Rust's stdio treats a missing handle as a sink), and detach.
#[cfg(windows)]
pub fn release(attach: Attach) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Console::{FreeConsole, GetStdHandle, SetStdHandle};
    let Attach::Attached(opened) = attach else {
        return;
    };
    for s in opened {
        unsafe {
            let h = GetStdHandle(s);
            SetStdHandle(s, std::ptr::null_mut());
            if is_set(h) {
                CloseHandle(h);
            }
        }
    }
    unsafe { FreeConsole() };
}

#[cfg(not(windows))]
pub fn attach_parent() -> Attach {
    Attach::Set
}

#[cfg(not(windows))]
pub fn release(_attach: Attach) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test binary is a console exe (or runs with its output captured): its handles are
    /// set, so attaching does nothing and releasing that is a no-op.
    #[test]
    fn a_process_whose_output_is_set_stays_as_it_is() {
        let a = attach_parent();
        assert_eq!(a, Attach::Set);
        release(a);
        println!("stdout still works");
    }

    #[cfg(windows)]
    #[test]
    fn null_and_invalid_handles_are_unset() {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        assert!(!is_set(std::ptr::null_mut()));
        assert!(!is_set(INVALID_HANDLE_VALUE));
        assert!(is_set(1 as _));
    }

    /// Releasing anything but an attach must not detach this process from its console.
    #[test]
    fn releasing_without_an_attach_is_a_no_op() {
        #[cfg(windows)]
        release(Attach::NoConsole);
        release(Attach::Set);
        eprintln!("stderr still works");
    }

    /// Release builds are GUI exes on Windows; debug builds (tests, e2e, smoke) stay console
    /// exes, so scripts that read a debug build's output never depend on the attach.
    #[test]
    fn only_release_builds_drop_the_console() {
        let src = include_str!("main.rs");
        assert!(
            src.contains("#![cfg_attr(not(debug_assertions), windows_subsystem = \"windows\")]")
        );
    }
}
