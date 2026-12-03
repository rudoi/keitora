// Keitora patch (patches/0002-early-directx-devices.patch): the DirectX devices
// are created on their own thread from the start of `WindowsPlatform::new`. This file is
// new; it is not part of upstream gpui-pre-windows.
//
// Upstream creates them in `run`, on the main thread, after the platform is built and
// before the app's launch callback. `D3D11CreateDevice` loads the GPU's user-mode driver,
// which costs about 200 ms on a desktop NVIDIA driver, and nothing else runs meanwhile.
// With the patch the devices are created while the platform builds the rest of itself
// (OLE, DirectWrite, the platform window, the drag-and-drop helper), and `run` takes the
// result, so that time comes off the first frame.
//
// Creating the devices off the main thread is what upstream already does after a device
// loss (the vsync thread recreates them and hands them over). If the early creation
// fails for any reason, `run` creates them again on the main thread as upstream does, so
// a failure is reported the same way.
//
// `KEITORA_GPUI_DEVICES=serial` restores upstream's behaviour.

use std::thread::JoinHandle;

use anyhow::Result;

use crate::DirectXDevices;

/// The environment variable whose value `serial` turns the early creation off.
pub(crate) const DEVICES_ENV: &str = "KEITORA_GPUI_DEVICES";

/// Whether the devices are created early: only for a platform that can show windows, and
/// unless `KEITORA_GPUI_DEVICES=serial`.
pub(crate) fn early_from_env(headless: bool, value: Option<&str>) -> bool {
    !headless && !value.is_some_and(|v| v.trim().eq_ignore_ascii_case("serial"))
}

/// Which path made the devices the platform holds, as `WindowsPlatform::debug_state`
/// reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    /// On their own thread, from the start of `WindowsPlatform::new`.
    Early,
    /// On the main thread, as upstream does: the early creation was off, or this is a
    /// later attach.
    Serial,
    /// On the main thread, after the early creation failed.
    Retried,
}

impl Made {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Made::Early => "early",
            Made::Serial => "serial",
            Made::Retried => "retried",
        }
    }
}

/// What `debug_state` reports before any devices were made (a headless platform).
pub(crate) const NOT_MADE: &str = "none";

/// The early result if it is a success, else whatever `create` makes now, with the path
/// that made it. `create` runs only when there was no early creation or it failed (an
/// error or a panicked thread).
pub(crate) fn resolve<T>(
    early: Option<Result<T>>,
    create: impl FnOnce() -> Result<T>,
) -> (Result<T>, Made) {
    match early {
        Some(Ok(value)) => (Ok(value), Made::Early),
        Some(Err(error)) => {
            log::warn!("creating the DirectX devices early failed, retrying: {error:#}");
            (create(), Made::Retried)
        }
        None => (create(), Made::Serial),
    }
}

/// The devices crossing from the thread that made them to the main thread.
struct Created(DirectXDevices);

// SAFETY: the D3D11 device and the DXGI factory and adapter are free-threaded. The
// immediate context isn't, but nothing touches it on the creating thread after it is
// made: it is handed over whole, as upstream's device-loss recovery hands over devices
// the vsync thread created.
unsafe impl Send for Created {}

/// The devices being created on their own thread, or nothing when the early creation is
/// off, and the path that made the devices last taken.
pub(crate) struct EarlyDevices {
    thread: Option<JoinHandle<Result<Created>>>,
    made: Option<Made>,
}

impl EarlyDevices {
    /// Start creating the devices when `early`; otherwise hold nothing.
    pub(crate) fn start(early: bool) -> Self {
        let thread = if early { spawn() } else { None };
        Self { thread, made: None }
    }

    /// The early devices if they were made, else devices made now on this thread. A
    /// second call makes new ones. Records the path that made them for `made_name`.
    pub(crate) fn take(&mut self) -> Result<DirectXDevices> {
        let early = self.thread.take().map(|handle| match handle.join() {
            Ok(result) => result.map(|created| created.0),
            Err(_) => Err(anyhow::anyhow!("the DirectX devices thread panicked")),
        });
        let (devices, made) = resolve(early, DirectXDevices::new);
        if devices.is_ok() {
            self.made = Some(made);
        }
        devices
    }

    /// Drop the early devices (the app starts headless): the thread is left to finish and
    /// its devices are released with it.
    pub(crate) fn discard(&mut self) {
        self.thread.take();
    }

    /// The path that made the devices last taken, or `NOT_MADE`.
    pub(crate) fn made_name(&self) -> &'static str {
        self.made.map_or(NOT_MADE, Made::name)
    }
}

/// Starts the thread that creates the devices, or nothing if it can't start.
fn spawn() -> Option<JoinHandle<Result<Created>>> {
    let spawned = std::thread::Builder::new()
        .name("DirectXDevices".to_owned())
        .spawn(|| DirectXDevices::new().map(Created));
    match spawned {
        Ok(handle) => Some(handle),
        Err(error) => {
            log::warn!("could not start the DirectX devices thread: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn early_unless_headless_or_serial() {
        assert!(early_from_env(false, None));
        assert!(early_from_env(false, Some("")));
        assert!(early_from_env(false, Some("early")));
        assert!(!early_from_env(false, Some("serial")));
        assert!(!early_from_env(false, Some(" Serial ")));
        assert!(!early_from_env(true, None));
        assert!(!early_from_env(true, Some("early")));
    }

    #[test]
    fn the_paths_are_named_for_debug_state() {
        assert_eq!(Made::Early.name(), "early");
        assert_eq!(Made::Serial.name(), "serial");
        assert_eq!(Made::Retried.name(), "retried");
    }

    #[test]
    fn an_early_success_is_used_and_nothing_is_created() {
        let created = Cell::new(false);
        let (got, made) = resolve(Some(Ok(7)), || {
            created.set(true);
            Ok(8)
        });
        assert_eq!(got.unwrap(), 7);
        assert_eq!(made, Made::Early);
        assert!(!created.get());
    }

    #[test]
    fn an_early_failure_creates_again() {
        let (got, made) = resolve(Some(Err(anyhow::anyhow!("no driver"))), || Ok(8));
        assert_eq!(got.unwrap(), 8);
        assert_eq!(made, Made::Retried, "reported as a retry, not as early");
    }

    #[test]
    fn a_failure_on_retry_is_the_error_reported() {
        let (got, _): (Result<i32>, _) = resolve(Some(Err(anyhow::anyhow!("early"))), || {
            Err(anyhow::anyhow!("again"))
        });
        assert_eq!(got.unwrap_err().to_string(), "again");
    }

    #[test]
    fn without_an_early_creation_the_devices_are_made_now() {
        let (got, made) = resolve(None, || Ok(8));
        assert_eq!(got.unwrap(), 8);
        assert_eq!(made, Made::Serial);
    }

    #[test]
    fn off_holds_no_thread_and_reports_nothing_made() {
        let early = EarlyDevices::start(false);
        assert!(early.thread.is_none());
        assert_eq!(early.made_name(), NOT_MADE);
    }
}
