//! The app's own folder under the OS temp folder.

use std::path::PathBuf;

/// `<tmp>\keitora`: where pasted images and Scratch panes keep their files.
pub fn app_temp_root() -> PathBuf {
    std::env::temp_dir().join("keitora")
}
