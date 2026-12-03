//! Where a run keeps its terminal server's files under its data folder. The layout is
//! frozen: the session server's id is its herdr home, stamped into drive baselines and
//! resume records, so moving any of these paths would orphan an install's sessions.

use std::path::{Path, PathBuf};

/// The server folder under the data folder.
pub const SERVER_DIR: &str = "live-herdr";

/// The frozen paths under a run's data folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataLayout {
    /// `<data>/live-herdr`.
    pub root: PathBuf,
    /// The server's default home and the session flags' folder, `<root>/herdr`.
    pub herdr_home: PathBuf,
    /// The sessions' resume records, `<herdr_home>/resume.db`.
    pub resume_db: PathBuf,
    /// The drive requests this run claimed, `<root>/drive-claims.txt`.
    pub drive_claims: PathBuf,
    /// A transfer's scratch folder, `<data>/transfer`.
    pub transfer: PathBuf,
}

impl DataLayout {
    /// The layout under the data folder `data_dir`.
    pub fn new(data_dir: &Path) -> DataLayout {
        let root = data_dir.join(SERVER_DIR);
        let herdr_home = root.join("herdr");
        DataLayout {
            resume_db: herdr_home.join("resume.db"),
            drive_claims: root.join("drive-claims.txt"),
            transfer: data_dir.join("transfer"),
            herdr_home,
            root,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_layout_keeps_the_frozen_paths() {
        let data = Path::new("D:/scratch/data");
        let l = DataLayout::new(data);
        assert_eq!(l.root, data.join("live-herdr"));
        assert_eq!(l.herdr_home, data.join("live-herdr").join("herdr"));
        assert_eq!(
            l.resume_db,
            data.join("live-herdr").join("herdr").join("resume.db")
        );
        assert_eq!(
            l.drive_claims,
            data.join("live-herdr").join("drive-claims.txt")
        );
        assert_eq!(l.transfer, data.join("transfer"));
    }
}
