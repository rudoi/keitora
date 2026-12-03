//! The Windows resource script `build.rs` compiles into the exe: the app icon as resource 1
//! (GPUI's window loads its icon from ID 1) and the version information Explorer and the
//! installer show. Shared with `build.rs` through `#[path]`, so it is tested here.

/// What the resource script says.
pub struct ResourceInfo<'a> {
    /// The `.ico` to embed (an absolute path).
    pub icon: &'a str,
    /// The Cargo version, `MAJOR.MINOR.PATCH[-pre]`.
    pub version: &'a str,
    pub product: &'a str,
    pub description: &'a str,
    pub company: &'a str,
    /// The exe's file name.
    pub exe: &'a str,
}

/// The resource script, or why the version can't be one.
pub fn rc_script(r: &ResourceInfo) -> Result<String, String> {
    let core = r.version.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<u16> = core
        .split('.')
        .map(|p| p.parse::<u16>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("not a MAJOR.MINOR.PATCH version: {:?}", r.version))?;
    let [major, minor, patch] = parts[..] else {
        return Err(format!("not a MAJOR.MINOR.PATCH version: {:?}", r.version));
    };
    let numeric = format!("{major},{minor},{patch},0");
    // Resource-script strings double their quotes and escape backslashes.
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\"\""));
    let mut lines = vec![
        format!("1 ICON {}", quote(r.icon)),
        String::new(),
        "1 VERSIONINFO".into(),
        format!("FILEVERSION {numeric}"),
        format!("PRODUCTVERSION {numeric}"),
        // VOS_NT_WINDOWS32, VFT_APP.
        "FILEOS 0x40004".into(),
        "FILETYPE 0x1".into(),
        "BEGIN".into(),
        "  BLOCK \"StringFileInfo\"".into(),
        "  BEGIN".into(),
        // US English, Unicode.
        "    BLOCK \"040904B0\"".into(),
        "    BEGIN".into(),
    ];
    for (key, value) in [
        ("CompanyName", r.company),
        ("FileDescription", r.description),
        ("FileVersion", r.version),
        ("OriginalFilename", r.exe),
        ("ProductName", r.product),
        ("ProductVersion", r.version),
    ] {
        lines.push(format!("      VALUE \"{key}\", {}", quote(value)));
    }
    lines.extend([
        "    END".into(),
        "  END".into(),
        "  BLOCK \"VarFileInfo\"".into(),
        "  BEGIN".into(),
        "    VALUE \"Translation\", 0x0409, 1200".into(),
        "  END".into(),
        "END".into(),
        String::new(),
    ]);
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script() -> String {
        rc_script(&ResourceInfo {
            icon: r"C:\src\proj\icons\icon.ico",
            version: "0.1.0",
            product: "Keitora",
            description: "Keitora",
            company: "Keitora",
            exe: "keitora-app.exe",
        })
        .unwrap()
    }

    #[test]
    fn the_icon_is_resource_one_with_its_path_escaped() {
        assert!(script().contains(r#"1 ICON "C:\\src\\proj\\icons\\icon.ico""#));
    }

    #[test]
    fn the_version_is_numeric_in_the_header_and_text_in_the_strings() {
        let s = script();
        assert!(s.contains("FILEVERSION 0,1,0,0"));
        assert!(s.contains("PRODUCTVERSION 0,1,0,0"));
        assert!(s.contains(r#"VALUE "FileVersion", "0.1.0""#));
        assert!(s.contains(r#"VALUE "ProductVersion", "0.1.0""#));
    }

    #[test]
    fn the_strings_name_the_product() {
        let s = script();
        for line in [
            r#"VALUE "ProductName", "Keitora""#,
            r#"VALUE "FileDescription", "Keitora""#,
            r#"VALUE "CompanyName", "Keitora""#,
            r#"VALUE "OriginalFilename", "keitora-app.exe""#,
            r#"VALUE "Translation", 0x0409, 1200"#,
        ] {
            assert!(s.contains(line), "missing {line}");
        }
    }

    #[test]
    fn a_pre_release_suffix_is_dropped_from_the_numeric_version_only() {
        let s = rc_script(&ResourceInfo {
            version: "1.2.3-beta.4",
            ..info()
        })
        .unwrap();
        assert!(s.contains("FILEVERSION 1,2,3,0"));
        assert!(s.contains(r#"VALUE "ProductVersion", "1.2.3-beta.4""#));
    }

    #[test]
    fn a_version_that_isnt_three_numbers_is_refused() {
        for bad in ["1.2", "x.y.z", "1.2.70000", ""] {
            assert!(
                rc_script(&ResourceInfo {
                    version: bad,
                    ..info()
                })
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn quotes_in_text_are_doubled() {
        let s = rc_script(&ResourceInfo {
            product: r#"Keitora "Next""#,
            ..info()
        })
        .unwrap();
        assert!(s.contains(r#"VALUE "ProductName", "Keitora ""Next""""#));
    }

    fn info() -> ResourceInfo<'static> {
        ResourceInfo {
            icon: "icon.ico",
            version: "0.1.0",
            product: "P",
            description: "D",
            company: "C",
            exe: "e.exe",
        }
    }
}
