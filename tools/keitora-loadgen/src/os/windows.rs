//! Windows: the loadgen puts itself in a new Job object with `KILL_ON_JOB_CLOSE`; its churn
//! children inherit the Job. The handle is never closed by the loadgen: it closes when the
//! process ends (however it ends), and the system then kills whatever is still in the Job.

use std::process::Command;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};

use super::Backend;

/// The Job this process runs in, held open for the process's life.
pub struct Windows {
    _job: HANDLE,
}

/// A new Job object with `KILL_ON_JOB_CLOSE` (the same calls as the isolated server's).
/// The caller owns the handle; on failure nothing leaks.
fn create_kill_on_close() -> std::io::Result<HANDLE> {
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // SAFETY: plain Win32 calls with valid (null or owned) arguments; the info struct lives
    // on the stack for the duration of the call, and the handle is closed on failure.
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            CloseHandle(handle);
            return Err(err);
        }
        Ok(handle)
    }
}

impl Backend for Windows {
    fn contain() -> std::io::Result<Self> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let job = create_kill_on_close()?;
        // SAFETY: `job` is a valid Job handle; the current-process pseudo handle needs no
        // closing. Nested Jobs are allowed, so a parent's Job doesn't block this.
        let ok = unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: the handle this function created, closed once.
            unsafe { CloseHandle(job) };
            return Err(err);
        }
        Ok(Windows { _job: job })
    }

    fn configure_child(_cmd: &mut Command) {
        // The Job holds the children: nothing per child.
    }
}
