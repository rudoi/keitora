//! On Windows targets: embed the app icon as resource 1 (GPUI's window loads its icon from
//! there) and the version information the installer and Explorer show. Other targets get
//! nothing: macOS reads its icon from the bundle.
#![allow(clippy::disallowed_methods)] // a build script reads the environment cargo gives it

use std::path::PathBuf;

// Shared with the app and the bundle tool; the build embeds only some of its names.
#[allow(dead_code)]
#[path = "src/shell/brand.rs"]
mod brand;
#[path = "src/winres.rs"]
mod winres;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/winres.rs");
    println!("cargo:rerun-if-changed=src/shell/brand.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    // The Keitora icon, in the top-level packaging folder.
    let icon = manifest.join("../../packaging/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    // The identity's names (`src/shell/brand.rs`) at the app crate's version.
    let brand = brand::MAIN;
    let version = std::env::var("CARGO_PKG_VERSION").expect("set by cargo");
    let script = winres::rc_script(&winres::ResourceInfo {
        icon: &icon.to_string_lossy(),
        version: &version,
        product: brand.app_name,
        description: brand.app_name,
        company: brand::PUBLISHER,
        exe: &format!(
            "{}.exe",
            std::env::var("CARGO_PKG_NAME").expect("set by cargo")
        ),
    })
    .unwrap_or_else(|e| panic!("the exe's version resource: {e}"));
    let out =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("set by cargo")).join("keitora-app.rc");
    std::fs::write(&out, script).expect("write the resource script");
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_optional()
        .unwrap_or_else(|e| panic!("compile the resource script: {e}"));
}
