//! The app's identity, in one std-only file that the app, its `build.rs` (the exe's version
//! resource) and the bundle tool (the installer) all include, so they can't drift. The
//! user-facing name below the app is `keitora_surfaces::brand::APP_NAME`, pinned to this
//! table by a test in `shell`.
//!
//! [`MAIN`] is the installed Keitora's own app id, name, install folder and published names, so
//! the app replaces a Tauri install in place and the Tauri updater takes it as Keitora's next
//! version. The version is the app crate's (`crates/keitora-app/Cargo.toml`), read by each
//! includer from that crate: the app and its `build.rs` from cargo, the bundle tool from
//! `cargo metadata`.

/// The identity's names.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Brand {
    /// The AppUserModelID on Windows, the bundle identifier on macOS and the installer's
    /// shortcut AUMID.
    pub app_id: &'static str,
    /// The product name: the window's taskbar group, notifications, the install folder, the
    /// uninstall entry and the Start-menu shortcut.
    pub app_name: &'static str,
    /// The published files' prefix (`<prefix>_<v>_x64-setup.exe`, `<prefix>.app.tar.gz`).
    pub artifact_prefix: &'static str,
}

/// The installed Keitora's identity: the Tauri app's identifier, product name and published
/// names.
#[allow(dead_code)]
pub const MAIN: Brand = Brand {
    app_id: "com.keitora.dispatch",
    app_name: "Keitora",
    artifact_prefix: "Keitora",
};

/// The publisher and the exe's company name (embedded by the build and the installer; the
/// running app doesn't read it). The Tauri installer's manufacturer is `keitora`, from its
/// identifier; registry keys ignore case, so both write `Software\Keitora\<product>`.
#[allow(dead_code)]
pub const PUBLISHER: &str = "Keitora";
