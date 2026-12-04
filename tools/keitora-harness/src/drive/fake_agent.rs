//! The fake agent `perf typing --pane-agent fake-redraw` types into: the Test home's fake
//! `claude` in its redraw mode (`KEITORA_FAKE_AGENT_MODE=redraw`), which redraws a four-row
//! frame in place on every key, as a full-screen agent UI does, with its prompt row last.
//!
//! The run builds a throwaway Test home (the fake agents installed from this build, never a
//! system binary), launches the agent from the shown pane's shell after each ready gate,
//! waits for its banner and a bare `claude>` prompt, and ends it with a typed `exit` before
//! the next gate. The home is deleted when the run ends. The agent writes only beside itself
//! in the Test home: the private server's panes carry no Test home's Keitora homes or
//! socket, so it reports no hooks anywhere.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{AsyncApp, Entity};
use keitora_app::harness::focus::pane::TerminalPane;
use keitora_app::harness::focus::probe::{has_row, wait_for, Wake};
use keitora_probe::PERF_DIR;
use keitora_test_home::layout::exe_name;
use keitora_test_home::{FakeSource, TestHome};

use super::sleep;

/// The fake agent the run launches.
const AGENT: &str = "claude";
/// The variable that turns the fake agent's redraw mode on.
const MODE_ENV: &str = "KEITORA_FAKE_AGENT_MODE";
/// The banner row the fake agent prints first.
const BANNER: &str = "keitora fake agent: claude ready";
/// How long the agent may take to show its banner and prompt, or to exit.
const AGENT_TIMEOUT: Duration = Duration::from_secs(10);
/// How often, and how long apart, removing the home is tried while the agent's exe may
/// still be held by its closing process.
const REMOVE_TRIES: u32 = 20;
const REMOVE_PAUSE: Duration = Duration::from_millis(250);

/// The throwaway Test home the fake agent runs from.
pub struct FakeHome {
    root: PathBuf,
    exe: PathBuf,
}

impl FakeHome {
    /// A bare Test home under the private servers' perf root (which every report scrubs),
    /// with this build's fake agents installed. A failed install removes it again.
    pub fn create() -> Result<FakeHome, String> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let root = std::env::temp_dir()
            .join(PERF_DIR)
            .join(format!("fake-agent-{}-{stamp}", std::process::id()));
        let th = TestHome::bare(&root)?;
        if let Err(e) = th.install_fake_agents(FakeSource::Built) {
            let _ = std::fs::remove_dir_all(th.root());
            return Err(e);
        }
        Ok(FakeHome {
            exe: th.bin().join(exe_name(AGENT)),
            root: th.root().to_path_buf(),
        })
    }

    /// Delete the home, retrying while the agent's closing process still holds its exe.
    pub async fn remove(self, cx: &AsyncApp) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..REMOVE_TRIES {
            match std::fs::remove_dir_all(&self.root) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => last = e.to_string(),
            }
            sleep(cx, REMOVE_PAUSE).await;
        }
        Err(format!(
            "the fake agent's Test home {} could not be removed: {last}",
            self.root.display()
        ))
    }
}

/// The line typed into the shell to start the agent in its redraw mode: `cmd`'s form on
/// Windows, a POSIX shell's elsewhere. Ends with Enter.
pub fn launch_line(exe: &Path, windows: bool) -> String {
    if windows {
        format!("set {MODE_ENV}=redraw&& \"{}\"\r", exe.display())
    } else {
        format!("{MODE_ENV}=redraw \"{}\"\r", exe.display())
    }
}

/// Whether the cursor sits right after a bare `claude>` row: the agent's prompt, nothing
/// typed yet.
fn at_agent_prompt(pane: &Entity<TerminalPane>, cx: &mut AsyncApp) -> bool {
    let prompt = format!("{AGENT}>");
    pane.read_with(cx, |p, _| {
        let m = p.model();
        let (row, col) = m.cursor();
        m.row_text(row) == prompt && col == prompt.len()
    })
}

/// Launch the agent from the shell at its prompt and wait for its banner and bare prompt.
pub async fn launch(
    home: &FakeHome,
    pane: &Entity<TerminalPane>,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let line = launch_line(&home.exe, cfg!(windows));
    pane.update(cx, |p, cx| p.send_text(&line, cx));
    let ready = wait_for(cx, wake, AGENT_TIMEOUT, |cx| {
        has_row(pane, cx, BANNER) && at_agent_prompt(pane, cx)
    })
    .await;
    if ready {
        Ok(())
    } else {
        Err(format!(
            "the fake agent never showed its banner and a bare {AGENT}> prompt"
        ))
    }
}

/// End the agent: Enter answers what was typed, then a typed `exit` ends it; wait until
/// the shell's own prompt is back.
pub async fn quit(
    pane: &Entity<TerminalPane>,
    wake: &Wake,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    pane.update(cx, |p, cx| p.send_text("\rexit\r", cx));
    let back = wait_for(cx, wake, AGENT_TIMEOUT, |cx| {
        super::at_prompt(pane, cx) && !at_agent_prompt(pane, cx)
    })
    .await;
    if back {
        Ok(())
    } else {
        Err("the fake agent did not exit on a typed exit".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launch_line_sets_the_redraw_mode_for_each_shell() {
        let exe = Path::new("D:/scratch/th/bin/claude.exe");
        assert_eq!(
            launch_line(exe, true),
            "set KEITORA_FAKE_AGENT_MODE=redraw&& \"D:/scratch/th/bin/claude.exe\"\r"
        );
        assert_eq!(
            launch_line(exe, false),
            "KEITORA_FAKE_AGENT_MODE=redraw \"D:/scratch/th/bin/claude.exe\"\r"
        );
    }
}
