//! Reading a built Windows exe's resources back: the bundle refuses an exe without the
//! app icon at resource 1 (GPUI's window loads it from there) or without the identity's
//! product name and version, or built as a console exe (which opens a console window at every
//! launch), so a broken `build.rs`, a lost `windows_subsystem` or a build of the other identity
//! can't ship.

/// What the exe says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExeInfo {
    pub has_icon_1: bool,
    pub product_name: Option<String>,
    pub product_version: Option<String>,
    /// The PE optional header's subsystem: 2 is a GUI exe, 3 a console one.
    pub subsystem: Option<u16>,
}

/// The GUI subsystem (`IMAGE_SUBSYSTEM_WINDOWS_GUI`).
pub const GUI: u16 = 2;

/// The subsystem field of a PE image's optional header, from its first bytes.
pub fn pe_subsystem(bytes: &[u8]) -> Option<u16> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if bytes.get(0..2)? != b"MZ" {
        return None;
    }
    let pe = u32_at(0x3C)? as usize;
    if bytes.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    // The optional header follows the 4-byte signature and the 20-byte file header; its
    // subsystem sits at offset 68 in both the PE32 and PE32+ layouts.
    u16_at(pe + 24 + 68)
}

/// Check that `info` is the app's: icon 1, the identity's `product` name and `version`.
pub fn check(info: &ExeInfo, product: &str, version: &str) -> Result<(), String> {
    if !info.has_icon_1 {
        return Err("the exe has no icon at resource 1".into());
    }
    if info.product_name.as_deref() != Some(product) {
        return Err(format!(
            "the exe's product name is {:?}, not {product:?}",
            info.product_name
        ));
    }
    if info.product_version.as_deref() != Some(version) {
        return Err(format!(
            "the exe's product version is {:?}, not {version:?}",
            info.product_version
        ));
    }
    if info.subsystem != Some(GUI) {
        return Err(format!(
            "the exe's subsystem is {:?}, not the GUI one ({GUI}): it would open a console window",
            info.subsystem
        ));
    }
    Ok(())
}

/// Read `exe`'s icon group 1 and its version strings.
#[cfg(windows)]
pub fn read(exe: &std::path::Path) -> std::io::Result<ExeInfo> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        FindResourceW, LoadLibraryExW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
    };

    let wide: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    // RT_GROUP_ICON is 14; resource IDs travel as integer "pointers".
    const RT_GROUP_ICON: usize = 14;
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        )
    };
    if module.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // MAKEINTRESOURCE: an integer ID passed where a name would go.
    let id = |n: usize| n as *const u16;
    let icon = unsafe { FindResourceW(module, id(1), id(RT_GROUP_ICON)) };
    unsafe { FreeLibrary(module) };

    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
    let mut data = vec![0u8; size as usize];
    let have_version = size > 0
        && unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) } != 0;
    let string = |key: &str| -> Option<String> {
        if !have_version {
            return None;
        }
        let query: Vec<u16> = format!("\\StringFileInfo\\040904B0\\{key}")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let ok =
            unsafe { VerQueryValueW(data.as_ptr().cast(), query.as_ptr(), &mut ptr, &mut len) }
                != 0;
        if !ok || len == 0 {
            return None;
        }
        let chars = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize) };
        let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
        Some(String::from_utf16_lossy(&chars[..end]))
    };
    Ok(ExeInfo {
        has_icon_1: !icon.is_null(),
        product_name: string("ProductName"),
        product_version: string("ProductVersion"),
        subsystem: pe_subsystem(&head(exe)?),
    })
}

/// An exe's first 4 KiB: the DOS stub, the PE headers and then some.
#[cfg(windows)]
fn head(exe: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut buf = Vec::with_capacity(4096);
    std::fs::File::open(exe)?.take(4096).read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> ExeInfo {
        ExeInfo {
            has_icon_1: true,
            product_name: Some("Keitora".into()),
            product_version: Some("0.1.0".into()),
            subsystem: Some(GUI),
        }
    }

    #[test]
    fn the_apps_exe_passes() {
        assert_eq!(check(&good(), "Keitora", "0.1.0"), Ok(()));
    }

    #[test]
    fn a_missing_icon_or_wrong_version_fails() {
        let no_icon = ExeInfo {
            has_icon_1: false,
            ..good()
        };
        assert!(check(&no_icon, "Keitora", "0.1.0").is_err());
        assert!(check(&good(), "Other", "0.1.0").is_err());
        assert!(check(&good(), "Keitora", "0.2.0").is_err());
        let blank = ExeInfo {
            product_name: None,
            ..good()
        };
        assert!(check(&blank, "Keitora", "0.1.0").is_err());
    }

    #[test]
    fn a_console_exe_fails() {
        let console = ExeInfo {
            subsystem: Some(3),
            ..good()
        };
        let e = check(&console, "Keitora", "0.1.0").unwrap_err();
        assert!(e.contains("console window"), "{e}");
        let unread = ExeInfo {
            subsystem: None,
            ..good()
        };
        assert!(check(&unread, "Keitora", "0.1.0").is_err());
    }

    /// A minimal PE header: the DOS magic, e_lfanew, the signature, and the subsystem.
    fn pe(subsystem: u16) -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x80 + 24 + 68..0x80 + 24 + 70].copy_from_slice(&subsystem.to_le_bytes());
        b
    }

    #[test]
    fn the_subsystem_is_read_from_the_optional_header() {
        assert_eq!(pe_subsystem(&pe(2)), Some(GUI));
        assert_eq!(pe_subsystem(&pe(3)), Some(3));
    }

    #[test]
    fn a_file_that_is_not_a_pe_image_has_no_subsystem() {
        assert_eq!(pe_subsystem(b"not an exe"), None);
        let mut no_sig = pe(2);
        no_sig[0x80] = b'X';
        assert_eq!(pe_subsystem(&no_sig), None);
        assert_eq!(pe_subsystem(&pe(2)[..0x90]), None);
    }

    /// This test binary has neither the icon nor the version strings: the reader must say so
    /// rather than invent them.
    #[cfg(windows)]
    #[test]
    fn an_exe_without_the_resources_reads_as_bare() {
        let info = read(&std::env::current_exe().unwrap()).unwrap();
        assert!(!info.has_icon_1);
        assert_eq!(info.product_name, None);
        // A test binary is a console exe.
        assert_eq!(info.subsystem, Some(3));
    }

    /// A file that isn't there is an error, never a bare exe.
    #[cfg(windows)]
    #[test]
    fn a_missing_file_is_an_error() {
        assert!(read(std::path::Path::new("C:/no/such/file.exe")).is_err());
    }
}
