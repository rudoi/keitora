//! The real OS behind [`super::IsolationOs`] and [`super::ServerProcess`].

use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::{Child, Command};
use std::time::UNIX_EPOCH;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_SEM_TIMEOUT, FILETIME,
    HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    QueryInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, OpenThread, QueryFullProcessImageNameW,
    ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_SUSPENDED, INFINITE,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    THREAD_SUSPEND_RESUME,
};

use super::{
    spawn_suspended_in_job, CpuSample, DirState, EntryFacts, ExitWaiter, IsolationError,
    IsolationOs, PipeProbe, ProcessFacts, ProcessTable, ServerProcess, SuspendedSpawn,
};
use crate::server::herdr::{normalize_path, CREATE_NO_WINDOW};
use crate::server::winproc::{for_each_process, wait_child};

/// The PID of the process serving the named pipe `name`, read by opening it for attributes
/// only (no data is sent); `None` when nothing serves it. A pipe whose instances are all busy
/// for the moment (a client just connected) is waited for, a few times.
pub fn pipe_server_pid(name: &str) -> Option<u32> {
    for _ in 0..PIPE_TRIES {
        match pipe_server_pid_once(name) {
            Err(ERROR_PIPE_BUSY) => {
                let w = wide(name);
                // SAFETY: a nul-terminated wide string; waits for an instance, connects none.
                unsafe { WaitNamedPipeW(w.as_ptr(), PIPE_WAIT_MS) };
            }
            Ok(pid) => return Some(pid),
            Err(_) => return None,
        }
    }
    None
}

const PIPE_TRIES: u32 = 5;
const PIPE_WAIT_MS: u32 = 200;

fn pipe_server_pid_once(name: &str) -> Result<u32, u32> {
    let w = wide(name);
    // SAFETY: a nul-terminated wide string; attributes-only access, no security attributes,
    // no template. The handle is closed below.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        // SAFETY: reads the calling thread's last error.
        return Err(unsafe { GetLastError() });
    }
    let mut pid = 0u32;
    // SAFETY: a live pipe handle and a valid out-pointer.
    let ok = unsafe { GetNamedPipeServerProcessId(h, &mut pid) };
    // SAFETY: closing the handle opened above.
    unsafe { CloseHandle(h) };
    if ok != 0 && pid != 0 {
        Ok(pid)
    } else {
        Err(0)
    }
}

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// An open process handle, closed on drop.
struct Proc(HANDLE);

impl Proc {
    fn open(pid: u32, access: u32) -> Option<Self> {
        // SAFETY: a plain OpenProcess; a null result means no handle.
        let h = unsafe { OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Self(h))
    }

    fn image(&self) -> Option<String> {
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` u16s; the handle is live.
        let ok = unsafe {
            QueryFullProcessImageNameW(self.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        };
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }

    fn facts(&self) -> Option<ProcessFacts> {
        let image = self.image()?;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: four valid FILETIME out-pointers; the handle is live.
        if unsafe { GetProcessTimes(self.0, &mut c, &mut e, &mut k, &mut u) } == 0 {
            return None;
        }
        let mut code = 0u32;
        // SAFETY: a valid out-pointer; the handle is live.
        if unsafe { GetExitCodeProcess(self.0, &mut code) } == 0 {
            return None;
        }
        Some(ProcessFacts {
            alive: code == STILL_ACTIVE as u32,
            image,
            start_time: (u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime),
            uid: None,
        })
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe { CloseHandle(self.0) };
    }
}

/// A process handle that only waits, handed to the exit-watch thread.
struct Waitable(Proc);

// SAFETY: a process handle may be waited on and closed from any thread.
unsafe impl Send for Waitable {}

impl Waitable {
    /// Block until the process exits; its exit code, if it can be read.
    fn wait(self) -> Option<i32> {
        // SAFETY: a live handle opened with PROCESS_SYNCHRONIZE.
        unsafe { WaitForSingleObject(self.0 .0, INFINITE) };
        let mut code = 0u32;
        // SAFETY: a valid out-pointer; the handle is live.
        let ok = unsafe { GetExitCodeProcess(self.0 .0, &mut code) } != 0;
        ok.then_some(code as i32)
    }
}

/// A waiter that blocks until process `pid` exits (its exit code, when readable); `None` when
/// it can't be opened (already gone). The handle pins the process, so a reused PID is never
/// mistaken for it.
pub fn process_exit_waiter(pid: u32) -> Option<super::ExitWaiter> {
    let p = Proc::open(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION)?;
    let w = Waitable(p);
    Some(Box::new(move || w.wait()))
}

/// The thread ids of `pid`, from a toolhelp thread snapshot.
fn threads_of(pid: u32) -> io::Result<Vec<u32>> {
    let mut out = Vec::new();
    // SAFETY: a toolhelp snapshot, walked with a correctly sized entry and
    // closed afterwards.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut e: THREADENTRY32 = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut ok = Thread32First(snap, &mut e);
        while ok != 0 {
            if e.th32OwnerProcessID == pid {
                out.push(e.th32ThreadID);
            }
            ok = Thread32Next(snap, &mut e);
        }
        CloseHandle(snap);
    }
    Ok(out)
}

/// `herdr server` started suspended into `job`.
struct WinSpawn<'a> {
    cmd: Command,
    job: &'a Job,
}

impl SuspendedSpawn for WinSpawn<'_> {
    type Child = Child;

    fn spawn_suspended(&mut self) -> io::Result<Child> {
        use std::os::windows::process::CommandExt;
        self.cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        self.cmd.spawn()
    }

    fn assign_to_job(&mut self, child: &mut Child) -> io::Result<()> {
        // SAFETY: both handles are live: the job is ours, the child's
        // handle is valid while `child` is.
        if unsafe { AssignProcessToJobObject(self.job.0, child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn resume(&mut self, child: &mut Child) -> io::Result<()> {
        // A process created suspended has exactly one thread, its main one.
        let threads = threads_of(child.id())?;
        let [tid] = threads[..] else {
            return Err(io::Error::other(format!(
                "expected one suspended thread, found {}",
                threads.len()
            )));
        };
        // SAFETY: a plain OpenThread; a null result means no handle.
        let h = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, tid) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a live thread handle opened for resume, closed after.
        let prev = unsafe { ResumeThread(h) };
        let err = io::Error::last_os_error();
        // SAFETY: we own the handle.
        unsafe { CloseHandle(h) };
        if prev == u32::MAX {
            return Err(err);
        }
        Ok(())
    }

    fn kill(&mut self, mut child: Child) {
        // Our own child, by handle.
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub struct RealOs;

impl IsolationOs for RealOs {
    fn read_file(&self, path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn write_file(&self, path: &Path, contents: &str) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, contents)
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    fn dir_state(&self, path: &Path) -> io::Result<DirState> {
        match std::fs::read_dir(path) {
            Ok(mut rd) => Ok(if rd.next().is_some() {
                DirState::NonEmpty
            } else {
                DirState::Empty
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DirState::Missing),
            Err(e) => Err(e),
        }
    }

    fn list_dir(&self, path: &Path) -> io::Result<Vec<EntryFacts>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(path)? {
            let e = e?;
            let md = std::fs::symlink_metadata(e.path())?;
            let ft = md.file_type();
            out.push(EntryFacts {
                name: e.file_name().to_string_lossy().into_owned(),
                is_dir: ft.is_dir() && !ft.is_symlink(),
                mtime_ns: md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos()),
                len: ft.is_file().then_some(md.len()),
            });
        }
        Ok(out)
    }

    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?.facts()
    }

    fn pipe_probe(&self, name: &str) -> PipeProbe {
        let w = wide(name);
        // SAFETY: a nul-terminated wide string; WaitNamedPipeW never
        // connects to or opens the pipe.
        let ok = unsafe { WaitNamedPipeW(w.as_ptr(), 1) };
        if ok != 0 {
            return PipeProbe::Present;
        }
        // SAFETY: reads the calling thread's last error.
        match unsafe { GetLastError() } {
            ERROR_FILE_NOT_FOUND => PipeProbe::Absent,
            ERROR_SEM_TIMEOUT => PipeProbe::Present,
            code => PipeProbe::Other(code),
        }
    }

    fn processes(&self, image_norm: &str) -> ProcessTable {
        let me = std::process::id();
        // Only a process whose snapshot file name matches is opened to
        // confirm its full image path.
        let base = image_norm.rsplit('\\').next().unwrap_or(image_norm);
        let mut table = ProcessTable::default();
        let _ = for_each_process(|p| {
            table.parents.push((p.pid, p.parent));
            let candidate = p.pid != 0 && p.pid != me && p.exe.eq_ignore_ascii_case(base);
            if candidate
                && Proc::open(p.pid, PROCESS_QUERY_LIMITED_INFORMATION)
                    .and_then(|h| h.image())
                    .is_some_and(|i| normalize_path(&i) == image_norm)
            {
                table.image_pids.push(p.pid);
            }
        });
        table
    }

    fn kill_pid(&self, pid: u32, image_norm: &str) -> io::Result<()> {
        let p = Proc::open(pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION)
            .ok_or_else(io::Error::last_os_error)?;
        // Re-check on this handle: a reused PID is never killed.
        if p.image().map(|i| normalize_path(&i)).as_deref() != Some(image_norm) {
            return Err(io::Error::other("image changed; not killed"));
        }
        // SAFETY: a live handle opened with PROCESS_TERMINATE.
        if unsafe { TerminateProcess(p.0, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn spawn_in_job(
        &self,
        mut cmd: Command,
        log_dir: &Path,
    ) -> Result<Box<dyn ServerProcess>, IsolationError> {
        let job = Job::new().map_err(|e| IsolationError::Spawn(format!("job: {e}")))?;
        let file = |name: &str| {
            File::create(log_dir.join(name)).map_err(|e| IsolationError::Spawn(e.to_string()))
        };
        cmd.stdout(file("server-stdout.log")?)
            .stderr(file("server-stderr.log")?);
        let child = spawn_suspended_in_job(&mut WinSpawn { cmd, job: &job })?;
        Ok(Box::new(JobChild { child, job }))
    }
}

/// A kill-on-close Job, closed (killing what is left) on drop.
struct Job(HANDLE);

// SAFETY: a job handle may be used from any thread.
unsafe impl Send for Job {}

impl Job {
    fn new() -> io::Result<Self> {
        crate::server::job::create_kill_on_close().map(Self)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: we own the handle; closing it kills what is left.
        unsafe { CloseHandle(self.0) };
    }
}

struct JobChild {
    child: Child,
    job: Job,
}

/// `JOBOBJECT_BASIC_PROCESS_ID_LIST` with room for 1024 PIDs.
#[repr(C)]
struct PidList {
    assigned: u32,
    listed: u32,
    ids: [usize; 1024],
}

impl ServerProcess for JobChild {
    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn exit_waiter(&self) -> io::Result<ExitWaiter> {
        // The child's own handle is open, so its PID names this process.
        let p = Proc::open(
            self.child.id(),
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
        )
        .ok_or_else(io::Error::last_os_error)?;
        let w = Waitable(p);
        Ok(Box::new(move || w.wait()))
    }

    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Ok(self.child.try_wait()?.map(|s| s.code().unwrap_or(-1)))
    }

    fn wait_exit(&mut self, timeout: std::time::Duration) -> io::Result<Option<i32>> {
        wait_child(&self.child, timeout)?;
        self.try_wait()
    }

    fn terminate_job(&mut self) -> io::Result<()> {
        // SAFETY: a live job handle we own.
        if unsafe { TerminateJobObject(self.job.0, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn job_pids(&self) -> io::Result<Vec<u32>> {
        let mut list = PidList {
            assigned: 0,
            listed: 0,
            ids: [0; 1024],
        };
        // SAFETY: `list` has the layout of JOBOBJECT_BASIC_PROCESS_ID_LIST
        // with a 1024-entry array, and its size is passed.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.0,
                JobObjectBasicProcessIdList,
                (&mut list as *mut PidList).cast(),
                std::mem::size_of::<PidList>() as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if list.assigned > list.listed {
            return Err(io::Error::other(format!(
                "{} processes in the job, {} listed",
                list.assigned, list.listed
            )));
        }
        Ok(list.ids[..list.listed as usize]
            .iter()
            .map(|&id| id as u32)
            .collect())
    }

    fn cpu(&self) -> io::Result<CpuSample> {
        let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: four valid FILETIME out-pointers; the child's handle is
        // live while `self.child` is.
        let ok =
            unsafe { GetProcessTimes(self.child.as_raw_handle(), &mut c, &mut e, &mut k, &mut u) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: zeroed plain-data struct, filled by the call; its size
        // is passed.
        let mut acct: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.0,
                JobObjectBasicAccountingInformation,
                (&mut acct as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(CpuSample {
            process: ft(k) + ft(u),
            job: (acct.TotalUserTime + acct.TotalKernelTime).max(0) as u64,
        })
    }
}
