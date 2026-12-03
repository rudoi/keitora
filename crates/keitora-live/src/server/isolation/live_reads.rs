//! The live machine as the gate reads it ([`crate::server::gate::LiveReads`]): the old
//! herdr's markers and process from the OS, its pipe probed without opening it, `status`
//! and `pane list` through the read-only live client, and cmd's `AutoRun` from the
//! registry.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::server::gate::LiveReads;
use crate::server::herdr::{PaneInfo, ServerStatus};
use crate::server::isolation::{Marker, PipeProbe, ProcessFacts};

/// The live machine as it is: markers and the process read from the OS, the pipe probed
/// without opening it, `status` and `pane list` through the read-only live client (nothing
/// else can reach the live server through it), `AutoRun` read from the registry.
pub struct RealLiveReads {
    sockets: crate::server::isolation::SocketPaths,
    /// The read-only client, or why there is none (no stock herdr to run it as): only
    /// `status` and `pane list` need it, so a machine without one is still read.
    client: Result<crate::server::herdr::HerdrClient, String>,
}

impl RealLiveReads {
    /// Over the old herdr of the Keitora home `keitora_home` (the run's, from its Run
    /// settings), the client run as `pinned_exe` (the user's Keitora's herdr; discovered when
    /// unset), its env the Run settings' child environment `vars` less the herdr variables
    /// it inherits. With no stock herdr to run it as, the reads that need no client still
    /// work, and `status` and `pane list` fail.
    pub fn new(
        keitora_home: &Path,
        pinned_exe: Option<PathBuf>,
        vars: &[(OsString, OsString)],
    ) -> Result<RealLiveReads, String> {
        let client = crate::server::herdr::HerdrTarget::live_with(keitora_home, pinned_exe, vars)
            .map(|t| t.client())
            .map_err(|e| e.to_string());
        Ok(RealLiveReads {
            sockets: crate::server::isolation::SocketPaths::live(keitora_home),
            client,
        })
    }
}

impl RealLiveReads {
    fn client(&self) -> Result<&crate::server::herdr::HerdrClient, String> {
        self.client.as_ref().map_err(String::clone)
    }
}

impl LiveReads for RealLiveReads {
    fn markers(&self) -> (Option<Marker>, Option<Marker>) {
        use crate::server::isolation::{parse_marker, IsolationOs, RealOs};
        let read = |p: &Path| RealOs.read_file(p).ok().and_then(|t| parse_marker(&t).ok());
        (read(&self.sockets.api), read(&self.sockets.client))
    }

    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        use crate::server::isolation::{IsolationOs, RealOs};
        RealOs.process(pid)
    }

    fn pipe_probe(&self) -> PipeProbe {
        use crate::server::isolation::{pipe_name, IsolationOs, RealOs};
        RealOs.pipe_probe(&pipe_name(&self.sockets.api))
    }

    fn live_api_socket(&self) -> PathBuf {
        self.sockets.api.clone()
    }

    fn status(&self) -> Result<ServerStatus, String> {
        self.client()?.server_up().map_err(|e| e.to_string())
    }

    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String> {
        self.client()?.pane_list_strict().map_err(|e| e.to_string())
    }

    fn autorun(&self) -> Result<Vec<String>, String> {
        autorun::set_values()
    }

    fn canonical(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }
}

/// cmd's `AutoRun`, read from the registry (read-only).
mod autorun {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ,
        RRF_RT_REG_SZ,
    };

    const KEY: &str = r"Software\Microsoft\Command Processor";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Whether `AutoRun` under `hive` holds anything.
    fn is_set(hive: HKEY) -> Result<bool, String> {
        let (key, value) = (wide(KEY), wide("AutoRun"));
        let mut size: u32 = 0;
        // SAFETY: valid NUL-terminated strings; a null buffer asks for the size alone.
        let rc = unsafe {
            RegGetValueW(
                hive,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        match rc {
            ERROR_SUCCESS => Ok(size > 2),
            ERROR_FILE_NOT_FOUND => Ok(false),
            code => Err(format!("error {code}")),
        }
    }

    /// The hives whose `AutoRun` is set.
    pub(super) fn set_values() -> Result<Vec<String>, String> {
        let mut set = Vec::new();
        for (name, hive) in [("HKCU", HKEY_CURRENT_USER), ("HKLM", HKEY_LOCAL_MACHINE)] {
            if is_set(hive).map_err(|e| format!(r"{name}\{KEY}: {e}"))? {
                set.push(format!(r"{name}\{KEY}\AutoRun"));
            }
        }
        Ok(set)
    }
}
