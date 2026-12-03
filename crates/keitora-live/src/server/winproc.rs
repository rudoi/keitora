//! Small Windows process helpers: one process's image name (the sweep asks
//! whether a run's process is still alive), a walk over a Toolhelp process
//! snapshot, and a wait on a child's handle.

#![cfg(windows)]

use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// One process in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub parent: u32,
    /// The image's file name only (`szExeFile`), not its path.
    pub exe: String,
}

/// A Toolhelp snapshot handle, closed on drop.
struct Snapshot(HANDLE);

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once.
        unsafe { CloseHandle(self.0) };
    }
}

/// What opening one process by PID found.
enum Opened {
    /// Running, with this full image path.
    Running(String),
    /// Its process object is still around, but it has exited.
    Exited,
}

/// Open `pid` for a limited query: is it still running, and its image path.
/// `None` when it cannot be opened (gone, or not ours to read).
fn open_query(pid: u32) -> Option<Opened> {
    // SAFETY: a plain OpenProcess; a null result means no handle.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let handle = Snapshot(h);
    let mut code = 0u32;
    // SAFETY: a valid out-pointer; the handle is live.
    if unsafe { GetExitCodeProcess(handle.0, &mut code) } == 0 {
        return None;
    }
    if code != STILL_ACTIVE as u32 {
        return Some(Opened::Exited);
    }
    let mut buf = vec![0u16; 32_768];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` u16s; the handle is live.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
    };
    (ok != 0).then(|| Opened::Running(String::from_utf16_lossy(&buf[..len as usize])))
}

/// The image file name (`keitora-app.exe`) of running process `pid`, or
/// `None` when no such process runs. One process is opened by PID; only when
/// it cannot be opened does this walk a Toolhelp snapshot instead.
pub fn image_name(pid: u32) -> Option<String> {
    match open_query(pid) {
        Some(Opened::Running(path)) => Some(
            path.rsplit(['\\', '/'])
                .next()
                .unwrap_or(path.as_str())
                .to_string(),
        ),
        Some(Opened::Exited) => None,
        None => {
            let mut found = None;
            for_each_process(|p| {
                if p.pid == pid {
                    found = Some(p.exe.clone());
                }
            })
            .ok()?;
            found
        }
    }
}

/// Call `f` for every process in one Toolhelp snapshot.
pub fn for_each_process(mut f: impl FnMut(&ProcessEntry)) -> io::Result<()> {
    // SAFETY: a plain FFI call; checked against both failure values.
    let h = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        return Err(io::Error::last_os_error());
    }
    let snap = Snapshot(h);
    // SAFETY: an all-zero PROCESSENTRY32W is valid plain data; dwSize is set.
    let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: our live snapshot and a sized entry.
    let mut ok = unsafe { Process32FirstW(snap.0, &mut e) };
    while ok != 0 {
        let len = e
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(e.szExeFile.len());
        f(&ProcessEntry {
            pid: e.th32ProcessID,
            parent: e.th32ParentProcessID,
            exe: String::from_utf16_lossy(&e.szExeFile[..len]),
        });
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap.0, &mut e) };
    }
    Ok(())
}

/// Wait up to `timeout` for `child` to exit, on its handle (no polling).
/// `true` once it has exited.
pub fn wait_child(child: &Child, timeout: Duration) -> io::Result<bool> {
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: the child's handle is live while `child` is borrowed.
    match unsafe { WaitForSingleObject(child.as_raw_handle(), ms) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn the_snapshot_holds_this_process_and_its_parent() {
        let me = std::process::id();
        let mut found = None;
        for_each_process(|p| {
            if p.pid == me {
                found = Some(p.clone());
            }
        })
        .unwrap();
        let p = found.expect("this process is in the snapshot");
        assert!(p.exe.to_ascii_lowercase().ends_with(".exe"), "{}", p.exe);
        assert!(!p.exe.contains('\\'), "a file name, not a path");
    }

    #[test]
    fn image_name_opens_by_pid_and_falls_back_to_the_snapshot() {
        let me = std::process::id();
        let mut snap = None;
        for_each_process(|p| {
            if p.pid == me {
                snap = Some(p.exe.clone());
            }
        })
        .unwrap();
        // Opened by PID, it names the same file the snapshot does.
        let name = image_name(me).expect("this process runs");
        assert!(name.eq_ignore_ascii_case(&snap.unwrap()), "{name}");
        assert!(!name.contains('\\'));
        // The System process cannot be opened for a query: the snapshot names it.
        assert!(open_query(4).is_none());
        assert_eq!(image_name(4).as_deref(), Some("System"));
        // No process: nothing.
        assert_eq!(image_name(u32::MAX - 3), None);
    }

    #[test]
    fn wait_child_sees_an_exit_and_times_out_on_a_live_child() {
        let mut quick = Command::new("cmd.exe")
            .args(["/d", "/c", "exit", "0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert!(wait_child(&quick, Duration::from_secs(10)).unwrap());
        let _ = quick.wait();
        // `ping -n 3` takes about two seconds: still running after 10 ms.
        let mut slow = Command::new("ping.exe")
            .args(["-n", "3", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert!(!wait_child(&slow, Duration::from_millis(10)).unwrap());
        // Our own child, by handle.
        let _ = slow.kill();
        let _ = slow.wait();
    }
}
