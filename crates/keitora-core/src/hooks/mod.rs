//! The agent session hooks and the `keitora` CLI install, shared by the app and the CLI.
//!
//! Every function here takes the files it writes and the `keitora` binaries it may
//! embed as arguments. Nothing resolves the user's home, registry or PATH: each host
//! decides what it may write.

pub mod antigravity;
pub mod claude;
pub mod cli_install;
pub mod codex;
pub mod facts;
pub mod fill;
pub mod json;
pub mod trust;

#[cfg(test)]
mod tests {
    /// The calls that resolve the user's live home, registry, PATH or app: none may
    /// appear in this module, or a host could not decide what it writes.
    const LIVE_RESOLVERS: [&str; 9] = [
        "UserConfig::load",
        "find_active",
        "keitora_home(",
        "dirs::",
        "current_exe",
        "env::var",
        "keitora_on_path(",
        "keitora_on_path_fresh(",
        "::bundled_cli(",
    ];

    #[test]
    fn nothing_here_resolves_live_state() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/hooks");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            // This file names the calls, so it is the one not scanned.
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("mod.rs") {
                continue;
            }
            seen += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for call in LIVE_RESOLVERS {
                    assert!(
                        !code.contains(call),
                        "{}:{} calls `{call}`",
                        path.display(),
                        n + 1
                    );
                }
            }
        }
        assert!(seen >= 6, "scanned only {seen} files");
    }
}
