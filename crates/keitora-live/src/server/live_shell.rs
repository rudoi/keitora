//! Where the live shell lanes' server and panes keep their files under the run's data
//! folder.

use keitora_core::run::DataLayout;

/// Where a live shell lane's server and panes keep everything, under the run's data folder:
/// the run's frozen [`DataLayout`], plus the panes' own folders under its server folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveShellLayout {
    /// The server folder `<data>\live-herdr` and the server's home `<root>\herdr`.
    pub data: DataLayout,
    /// First on every pane's `PATH`, `<root>\bin` (empty: no agent).
    pub bin: std::path::PathBuf,
    /// The inert Keitora homes the panes carry, `<root>\inert`.
    pub inert: std::path::PathBuf,
}

impl LiveShellLayout {
    pub fn new(data_dir: &std::path::Path) -> LiveShellLayout {
        let data = DataLayout::new(data_dir);
        LiveShellLayout {
            bin: data.root.join("bin"),
            inert: data.root.join("inert"),
            data,
        }
    }

    /// A lane's pane env besides `PATH`: inert Keitora homes, and a project file that doesn't
    /// exist, so a `keitora` typed in the pane fails instead of walking up to the live
    /// project's `keitora.toml`.
    pub fn shell_env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        vec![
            ("KEITORA_HOME", self.inert.join("home").into_os_string()),
            (
                "KEITORA_CONFIG_HOME",
                self.inert.join("config").into_os_string(),
            ),
            (
                "KEITORA_PROJECT",
                self.inert
                    .join("no-project")
                    .join("keitora.toml")
                    .into_os_string(),
            ),
        ]
    }

    /// The file every task DB is read from instead: it doesn't exist, so no reader opens a
    /// live DB.
    pub fn inert_db(&self) -> std::path::PathBuf {
        self.inert.join("no-db").join("tasks.db")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_keeps_everything_under_the_data_folder() {
        let data = std::path::Path::new(r"D:\scratch\data");
        let l = LiveShellLayout::new(data);
        let root = data.join(keitora_core::run::SERVER_DIR);
        assert_eq!(l.data, DataLayout::new(data));
        for p in [&l.data.herdr_home, &l.bin, &l.inert, &l.inert_db()] {
            assert!(p.starts_with(&root), "{}", p.display());
        }
        let keys: Vec<&str> = l.shell_env().iter().map(|(k, _)| *k).collect();
        assert_eq!(
            keys,
            ["KEITORA_HOME", "KEITORA_CONFIG_HOME", "KEITORA_PROJECT"]
        );
        assert!(l
            .shell_env()
            .iter()
            .all(|(_, v)| std::path::Path::new(v).starts_with(&l.inert)));
    }
}
