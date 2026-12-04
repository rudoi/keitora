//! The POSIX quoting of a dropped path, read back by real shells on a Mac. It lives here,
//! outside `src`, because the terminal crate itself never starts a process.
#![cfg(target_os = "macos")]

use keitora_terminal::file_drop::quote_path;

/// Each shell reads the quoted path back as the path itself.
#[test]
fn sh_and_zsh_read_the_quoted_path_back() {
    let paths = [
        "/tmp/a b",
        "/tmp/$HOME `x`",
        "/tmp/it's",
        r#"/tmp/q"\x\\y"#,
        "/tmp/a;b&c|d*e?f~g!h#i=j(k)l{m}n<o>",
        "-rf",
        "/tmp/café 🎉",
    ];
    for path in paths {
        let script = format!("printf %s {}", quote_path(path, true));
        for shell in [["/bin/sh", "-c"], ["/bin/zsh", "-fc"]] {
            let out = std::process::Command::new(shell[0])
                .args([shell[1], script.as_str()])
                .env_clear()
                .output()
                .unwrap();
            assert!(out.status.success(), "{shell:?} {script}");
            assert_eq!(String::from_utf8(out.stdout).unwrap(), path, "{shell:?}");
        }
    }
}
