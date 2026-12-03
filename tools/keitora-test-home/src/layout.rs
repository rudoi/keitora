//! The names a Test home is laid out with.

use std::path::PathBuf;

/// The marker file at a Test home's root, written last so a half-built one won't open.
pub const MARKER: &str = "keitora-test-home.toml";

/// The default Test home folder's name, under the temp dir.
pub const DEFAULT_DIR: &str = "keitora-test-home";

/// The fake agent CLIs' binary, built beside the app (`cargo build -p keitora-fake-agents`)
/// and copied into a Test home's `bin` under each CLI's name.
pub const FAKE_AGENTS_EXE: &str = "keitora-fake-agents.exe";

/// The `keitora` CLI's binary (package `keitora-cli`), built beside the app
/// (`cargo build -p keitora-cli`) and copied into a Test home's `bin` under this name, where
/// the hooks Keitora writes for a launch find it.
pub const KEITORA_CLI_EXE: &str = if cfg!(windows) {
    "keitora.exe"
} else {
    "keitora"
};

/// The first words a fake agent CLI prints when a pane launches it.
pub const FAKE_AGENT_BANNER: &str = "keitora fake agent";

/// Where the fake goes under each name, relative to `bin`: the CLIs a pane launches, then
/// the npm install tree an agent update finds (an `npm` folder marks an npm install, and
/// its `npm.exe` updates it).
pub const FAKE_NAMES: [&str; 5] = [
    "codex.exe",
    "claude.exe",
    "agy.exe",
    "npm/codex.exe",
    "npm/npm.exe",
];

/// The default Test home: `<temp dir>/keitora-test-home`.
pub fn default_root() -> PathBuf {
    std::env::temp_dir().join(DEFAULT_DIR)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fakes' pane launch prints the fake agent banner, then a prompt a pane smoke
    /// waits at.
    #[test]
    fn the_per_cli_fakes_banner_holds_the_fake_agent_banner() {
        let fake = include_str!("../../keitora-fake-agents/src/main.rs");
        let line = fake
            .lines()
            .find(|l| l.trim_start().starts_with("\"keitora fake agent:"))
            .expect("the fake's pane-launch banner");
        let banner = line.split('"').nth(1).unwrap();
        assert!(banner.starts_with(FAKE_AGENT_BANNER), "{banner}");
        // The banner, bracketed paste on, then the prompt a pane smoke waits at (the
        // source's own escapes).
        assert_eq!(
            banner,
            r"keitora fake agent: {name} ready\r\n{BRACKETED_PASTE_ON}{name}>"
        );
    }

    #[test]
    fn the_default_root_is_under_the_temp_dir() {
        assert_eq!(default_root(), std::env::temp_dir().join(DEFAULT_DIR));
    }
}
