//! The launch record: what build a fresh detached start ran, tied to the server's PID and start
//! time, written to the server's home once the start is verified. An adoption reads it to tell
//! whether the server it found is of the bundled build.
//!
//! It never shows that a process is ours: it is read only once the ownership checks have
//! passed, and it counts only when its PID and start time are that process's. Anything else
//! (no record, another process's, one that can't be read) is "unknown", never an error.
//!
//! It also holds a digest of what the server was started with ([`inputs_digest`]): an adopted
//! server whose digest differs from the one this app would start it with is offered a
//! restart, never forced into one.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use keitora_core::herdr_build::is_digest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::server::isolation::ProcessId;

/// The record's file name in the server's home.
pub const FILE: &str = "server-launch.json";
/// The largest record read, in bytes.
pub const MAX: usize = 4096;
const VERSION: u32 = 1;

/// The server variables the start-inputs digest covers, in the digest's order. Each is fixed
/// for an app build and its home: the server's own config, state and socket paths, the panes'
/// environment carrier and a Mac server's context. Nothing copied from the launching process
/// is here (the panes' XDG carriers, a Mac's `SHELL`, the login `PATH`): those differ from
/// launch to launch, and a digest over them would offer a restart on every start.
pub const INPUT_ENV: [&str; 6] = [
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "HERDR_CONFIG_PATH",
    "HERDR_SOCKET_PATH",
    "KEITORA_PANE_ENV",
    "HERDR_MACOS_SERVER_CONTEXT",
];

/// What the server's start drops from the environment it inherits, as rules rather than the
/// names it found (which depend on the launching process). They mirror `is_stripped_var` and
/// `PERF_VAR_PREFIX` (`herdr.rs`), the lifecycle's `is_scrubbed` and the data/cache/runtime
/// rule of `HerdrEnv::base`; a test holds each to its function, so a changed rule changes the
/// digest.
pub const SCRUB_RULES: [&str; 5] = [
    "HERDR_*",
    "KEITORA_PERF_*",
    "KEITORA_*",
    "GIT_*",
    "XDG_DATA_HOME,XDG_CACHE_HOME,XDG_RUNTIME_DIR under the keitora home",
];

/// The digest of what a server is started with: the lowercase hex SHA-256 of
/// [`inputs_text`]. `config` is the server's `config.toml` text as the start writes it, and
/// `env` the variables set on the server; only those named in [`INPUT_ENV`] count.
pub fn inputs_digest(config: &str, env: &[(&str, &OsStr)]) -> String {
    let hash = Sha256::digest(inputs_text(config, env).as_bytes());
    hash.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The text the start-inputs digest hashes, every line ending in `\n`:
///
/// ```text
/// keitora-server-inputs 1
/// config <N>
/// <the config text, N bytes>
/// env <NAME>=<value>      one per name of INPUT_ENV that is set, in its order
/// scrub <rule>            one per entry of SCRUB_RULES, in its order
/// ```
fn inputs_text(config: &str, env: &[(&str, &OsStr)]) -> String {
    // The length goes first, so no config text can pass for what follows it.
    let mut text = format!(
        "keitora-server-inputs 1\nconfig {}\n{config}\n",
        config.len()
    );
    for name in INPUT_ENV {
        if let Some((_, value)) = env.iter().find(|(k, _)| *k == name) {
            let _ = writeln!(text, "env {name}={}", value.to_string_lossy());
        }
    }
    for rule in SCRUB_RULES {
        let _ = writeln!(text, "scrub {rule}");
    }
    text
}

/// Where the launch record of the server in `home` is.
pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// What a launch started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The server it started.
    pub id: ProcessId,
    /// The bundled build's fingerprint then; `None` for a build with none (dev and pinned).
    pub fingerprint: Option<String>,
    /// The digest of what the server was started with.
    pub inputs: Option<String>,
}

/// What a read of the record found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchRecord {
    /// There is no record.
    None,
    /// It names this launch.
    Names(Launch),
    /// Something is there that says nothing (unreadable, too large, another version), and why.
    Unknown(String),
}

impl LaunchRecord {
    /// The record as read from its file.
    pub fn of(read: io::Result<String>) -> LaunchRecord {
        match read {
            Ok(text) => parse(&text).map_or_else(LaunchRecord::Unknown, LaunchRecord::Names),
            Err(e) if e.kind() == io::ErrorKind::NotFound => LaunchRecord::None,
            Err(e) => LaunchRecord::Unknown(e.to_string()),
        }
    }

    /// The launch of the process `id`, when the record names exactly it.
    pub fn naming(&self, id: ProcessId) -> Option<&Launch> {
        match self {
            LaunchRecord::Names(l) if l.id == id => Some(l),
            _ => None,
        }
    }
}

/// The record's text, fields in this order; unknown fields are ignored on read.
#[derive(Serialize, Deserialize)]
struct Text {
    version: u32,
    pid: u32,
    start_time: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inputs: Option<String>,
}

/// The text of `l`: one line of JSON, no trailing newline.
pub fn text(l: &Launch) -> String {
    let t = Text {
        version: VERSION,
        pid: l.id.pid,
        start_time: l.id.start_time,
        fingerprint: l.fingerprint.clone(),
        inputs: l.inputs.clone(),
    };
    serde_json::to_string(&t).unwrap_or_default()
}

fn parse(text: &str) -> Result<Launch, String> {
    if text.len() > MAX {
        return Err("it is too large".into());
    }
    let t: Text = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if t.version != VERSION {
        return Err(format!("unknown version {}", t.version));
    }
    if t.pid <= 1 || t.start_time == 0 {
        return Err("it names no process".into());
    }
    // A digest that isn't one says nothing, rather than another build.
    for (name, v) in [("fingerprint", &t.fingerprint), ("inputs", &t.inputs)] {
        if v.as_deref().is_some_and(|v| !is_digest(v)) {
            return Err(format!("its {name} is not a digest"));
        }
    }
    Ok(Launch {
        id: ProcessId {
            pid: t.pid,
            start_time: t.start_time,
        },
        fingerprint: t.fingerprint,
        inputs: t.inputs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::lifecycle::test_support::FP;

    const ID: ProcessId = ProcessId {
        pid: 4242,
        start_time: 77,
    };
    const IN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    fn full() -> Launch {
        Launch {
            id: ID,
            fingerprint: Some(FP.into()),
            inputs: Some(IN.into()),
        }
    }

    fn is_unknown(r: &LaunchRecord) -> bool {
        matches!(r, LaunchRecord::Unknown(_))
    }

    #[test]
    fn the_launch_text_is_one_line_with_the_fields_in_order() {
        assert_eq!(
            text(&full()),
            format!(
                r#"{{"version":1,"pid":4242,"start_time":77,"fingerprint":"{FP}","inputs":"{IN}"}}"#
            )
        );
        assert!(!text(&full()).contains('\n'));
        assert_eq!(
            LaunchRecord::of(Ok(text(&full()))),
            LaunchRecord::Names(full())
        );
        assert_eq!(path(Path::new("h")), Path::new("h").join(FILE));
    }

    #[test]
    fn an_absent_fingerprint_or_inputs_is_left_out_of_the_text() {
        let bare = Launch {
            fingerprint: None,
            inputs: None,
            ..full()
        };
        assert_eq!(text(&bare), r#"{"version":1,"pid":4242,"start_time":77}"#);
        assert_eq!(LaunchRecord::of(Ok(text(&bare))), LaunchRecord::Names(bare));
        let no_inputs = Launch {
            inputs: None,
            ..full()
        };
        assert!(!text(&no_inputs).contains("inputs"));
        assert_eq!(
            LaunchRecord::of(Ok(text(&no_inputs))),
            LaunchRecord::Names(no_inputs)
        );
        // An explicit null reads as absent.
        let null = r#"{"version":1,"pid":4242,"start_time":77,"fingerprint":null}"#;
        assert_eq!(
            LaunchRecord::of(Ok(null.into())),
            LaunchRecord::Names(Launch {
                fingerprint: None,
                inputs: None,
                ..full()
            })
        );
    }

    #[test]
    fn a_record_with_another_version_or_unknown_fields_reads_as_expected() {
        let other = format!(r#"{{"version":2,"pid":4242,"start_time":77,"fingerprint":"{FP}"}}"#);
        let r = LaunchRecord::of(Ok(other));
        assert!(is_unknown(&r), "{r:?}");
        let no_version = format!(r#"{{"pid":4242,"start_time":77,"fingerprint":"{FP}"}}"#);
        assert!(is_unknown(&LaunchRecord::of(Ok(no_version))));
        // Fields a later writer adds are ignored.
        let more = format!(
            r#"{{"version":1,"pid":4242,"start_time":77,"fingerprint":"{FP}","inputs":"{IN}","later":[1,2]}}"#
        );
        assert_eq!(LaunchRecord::of(Ok(more)), LaunchRecord::Names(full()));
        // A field that isn't a digest says nothing.
        for (name, bad) in [
            ("fingerprint", FP.to_uppercase()),
            ("fingerprint", FP[1..].to_string()),
            ("inputs", "x".repeat(64)),
        ] {
            let t = format!(r#"{{"version":1,"pid":4242,"start_time":77,"{name}":"{bad}"}}"#);
            assert!(is_unknown(&LaunchRecord::of(Ok(t))), "{name}: {bad}");
        }
    }

    #[test]
    fn a_record_over_4096_bytes_or_naming_no_process_is_unknown() {
        let t = text(&full());
        let padded = |len: usize| format!("{t}{}", " ".repeat(len - t.len()));
        assert_eq!(
            LaunchRecord::of(Ok(padded(MAX))),
            LaunchRecord::Names(full())
        );
        assert!(is_unknown(&LaunchRecord::of(Ok(padded(MAX + 1)))));
        for bad in [
            "",
            "{",
            "[]",
            "4242",
            r#"{"version":1,"pid":0,"start_time":77}"#,
            r#"{"version":1,"pid":1,"start_time":77}"#,
            r#"{"version":1,"pid":-4242,"start_time":77}"#,
            r#"{"version":1,"pid":4242,"start_time":0}"#,
            r#"{"version":1,"pid":4242}"#,
        ] {
            assert!(is_unknown(&LaunchRecord::of(Ok(bad.into()))), "{bad}");
        }
        let unreadable = LaunchRecord::of(Err(io::ErrorKind::PermissionDenied.into()));
        assert!(is_unknown(&unreadable));
        assert_eq!(
            LaunchRecord::of(Err(io::ErrorKind::NotFound.into())),
            LaunchRecord::None
        );
    }

    #[test]
    fn a_record_names_only_the_process_of_its_pid_and_start_time() {
        let r = LaunchRecord::Names(full());
        assert_eq!(r.naming(ID), Some(&full()));
        for other in [
            ProcessId { pid: 5000, ..ID },
            ProcessId {
                start_time: 78,
                ..ID
            },
        ] {
            assert_eq!(r.naming(other), None, "{other:?}");
        }
        assert_eq!(LaunchRecord::None.naming(ID), None);
        assert_eq!(LaunchRecord::Unknown("x".into()).naming(ID), None);
    }
}

#[cfg(test)]
mod digest_tests {
    use std::ffi::OsString;

    use super::*;
    use crate::server::herdr::{is_stripped_var, HerdrEnv, PERF_VAR_PREFIX};
    use crate::server::lifecycle::is_scrubbed;

    const CONFIG: &str = "onboarding = false\n";

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> Vec<(&'a str, &'a OsStr)> {
        pairs.iter().map(|(k, v)| (*k, OsStr::new(*v))).collect()
    }

    /// A server's fixed variables, as a home sets them.
    const FIXED: [(&str, &str); 4] = [
        ("XDG_CONFIG_HOME", "/h/config"),
        ("XDG_STATE_HOME", "/h/state"),
        ("HERDR_CONFIG_PATH", "/h/config/herdr/config.toml"),
        ("HERDR_SOCKET_PATH", "/h/herdr.sock"),
    ];

    #[test]
    fn the_inputs_digest_is_a_sha256_of_the_pinned_text() {
        // Given out of order: the text takes INPUT_ENV's order, and skips what isn't set.
        let e = env(&[
            ("KEITORA_PANE_ENV", "process"),
            ("XDG_CONFIG_HOME", "/h/config"),
        ]);
        assert_eq!(
            inputs_text(CONFIG, &e),
            "keitora-server-inputs 1\nconfig 19\nonboarding = false\n\n\
             env XDG_CONFIG_HOME=/h/config\nenv KEITORA_PANE_ENV=process\n\
             scrub HERDR_*\nscrub KEITORA_PERF_*\nscrub KEITORA_*\nscrub GIT_*\n\
             scrub XDG_DATA_HOME,XDG_CACHE_HOME,XDG_RUNTIME_DIR under the keitora home\n"
        );
        assert_eq!(
            inputs_digest(CONFIG, &e),
            "56b0f68c4305703493c5748d9bdf28a5b98252d67f4d394cd2d76b8ce2951608"
        );
        assert!(is_digest(&inputs_digest(CONFIG, &e)));
        assert!(is_digest(&inputs_digest("", &[])));
    }

    #[test]
    fn the_digest_changes_with_the_config_or_a_fixed_env_value() {
        let base = inputs_digest(CONFIG, &env(&FIXED));
        assert_eq!(base, inputs_digest(CONFIG, &env(&FIXED)), "stable");
        // The config's text, to the byte.
        for config in [
            "onboarding = true\n",
            "onboarding = false",
            "",
            "onboarding = false\n\n",
        ] {
            assert_ne!(base, inputs_digest(config, &env(&FIXED)), "{config:?}");
        }
        // Each fixed value: changed, or no longer set.
        for name in INPUT_ENV {
            let mut changed: Vec<(&str, &str)> = FIXED.to_vec();
            match changed.iter_mut().find(|(k, _)| *k == name) {
                Some(pair) => pair.1 = "/elsewhere",
                None => changed.push((name, "x")),
            }
            assert_ne!(base, inputs_digest(CONFIG, &env(&changed)), "{name}");
            let without: Vec<(&str, &str)> =
                FIXED.iter().copied().filter(|(k, _)| *k != name).collect();
            if without.len() != FIXED.len() {
                assert_ne!(base, inputs_digest(CONFIG, &env(&without)), "{name} unset");
            }
        }
        // A config that ends where an env line would begin can't pass for it.
        let a = inputs_digest("x\nenv XDG_CONFIG_HOME=/h/config", &[]);
        let b = inputs_digest("x", &env(&[("XDG_CONFIG_HOME", "/h/config")]));
        assert_ne!(a, b);
    }

    #[test]
    fn the_digest_ignores_values_copied_from_the_launching_process() {
        let base = inputs_digest(CONFIG, &env(&FIXED));
        // What a server is also given, copied from whoever launches it, and what it may
        // inherit: none of it counts.
        let mut more = FIXED.to_vec();
        more.extend([
            ("KEITORA_PANE_XDG_CONFIG_HOME", "/Users/x/.config"),
            ("KEITORA_PANE_XDG_STATE_HOME", ""),
            ("SHELL", "/bin/zsh"),
            ("PATH", "/usr/bin:/bin"),
            ("GIT_DIR", "/elsewhere/.git"),
            ("KEITORA_PANE", "1"),
            ("HERDR_PANE_ID", "w1:p1"),
            ("XDG_DATA_HOME", "/Users/x/.local/share"),
            ("NoDefaultCurrentDirectoryInExePath", "1"),
        ]);
        assert_eq!(base, inputs_digest(CONFIG, &env(&more)));
        let mut other = more.clone();
        for pair in other.iter_mut().skip(FIXED.len()) {
            pair.1 = "/somewhere/else";
        }
        assert_eq!(base, inputs_digest(CONFIG, &env(&other)));
        // A name spelled in another case is not the server's own.
        let mut lower = FIXED.to_vec();
        lower.push(("keitora_pane_env", "process"));
        assert_eq!(base, inputs_digest(CONFIG, &env(&lower)));
    }

    /// Whether `name` is dropped by the rule `rule` of [`SCRUB_RULES`], read as text.
    fn rule_drops(rule: &str, name: &str) -> bool {
        let up = name.to_ascii_uppercase();
        match rule.strip_suffix('*') {
            Some(prefix) => up.starts_with(prefix),
            None => {
                let (names, _) = rule.split_once(' ').unwrap();
                names.split(',').any(|n| n == up)
            }
        }
    }

    /// Whether `name` is dropped by one of the functions the rules mirror (with its value
    /// under the Keitora home, for the data/cache/runtime rule).
    fn function_drops(name: &str) -> bool {
        let vars = [(OsString::from(name), OsString::from("/kh/x"))];
        let base = HerdrEnv::live_in(Path::new("/kh"), &vars, "/b/herdr".into());
        is_stripped_var(name) || is_scrubbed(name) || base.remove.iter().any(|r| r == name)
    }

    #[test]
    fn the_scrub_rules_mirror_the_scrub_functions() {
        let probes = [
            "HERDR_PANE_ID",
            "herdr_socket_path",
            "HERDR",
            "HERDRX",
            "KEITORA_PERF_TRACE",
            "KEITORA_PANE",
            "keitora_home",
            "KEITORA",
            "GIT_DIR",
            "git_work_tree",
            "GIT",
            "GITHUB_TOKEN",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_RUNTIME_DIR",
            "xdg_data_home",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "PATH",
            "SHELL",
            "USERPROFILE",
        ];
        for name in probes {
            let by_rules = SCRUB_RULES.iter().any(|r| rule_drops(r, name));
            assert_eq!(by_rules, function_drops(name), "{name}");
        }
        // Each rule is its own function's.
        assert!(rule_drops(SCRUB_RULES[0], "HERDR_X") && is_stripped_var("HERDR_X"));
        assert_eq!(SCRUB_RULES[1], format!("{PERF_VAR_PREFIX}*"));
        assert!(is_stripped_var(&format!("{PERF_VAR_PREFIX}X")));
        for (rule, name) in [(SCRUB_RULES[2], "KEITORA_X"), (SCRUB_RULES[3], "GIT_X")] {
            assert!(rule_drops(rule, name) && is_scrubbed(name), "{rule}");
            assert!(!is_stripped_var(name), "{rule}");
        }
        for name in ["XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"] {
            assert!(rule_drops(SCRUB_RULES[4], name), "{name}");
            assert!(!is_stripped_var(name) && !is_scrubbed(name), "{name}");
            // Only under the Keitora home.
            let vars = [(OsString::from(name), OsString::from("/elsewhere"))];
            let base = HerdrEnv::live_in(Path::new("/kh"), &vars, "/b/herdr".into());
            assert!(base.remove.is_empty(), "{name}: {:?}", base.remove);
        }
    }
}
