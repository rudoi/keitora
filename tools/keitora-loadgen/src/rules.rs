//! The pure rules: the profile grammar and its caps, the canonical spelling, the safety
//! refusals over the available RAM, the `--scratch` checks and the ready line. Nothing here
//! starts a thread, reads the machine or touches a file.

use std::borrow::Cow;

/// The longest run, in seconds (`--seconds`).
pub const MAX_SECONDS: u64 = 900;
/// `cpu:<N>` is refused above this many busy threads per logical CPU.
pub const CPU_PER_CORE_CAP: u32 = 4;
/// `churn:<R>`'s range, spawns a second.
pub const CHURN_MIN: u32 = 50;
pub const CHURN_MAX: u32 = 200;
/// The most churn children alive at once; a spawn past it is skipped.
pub const CHURN_ALIVE_CAP: usize = 64;
/// How long a churn child spins before it exits.
pub const CHILD_SPIN_MS: u64 = 20;
/// The longest a churn child may be asked to spin (the hidden `--child-spin-ms`).
pub const CHILD_SPIN_MAX_MS: u64 = 1000;
/// `mem:<G>` is refused above this many GiB: a sanity bound on the argument; the real limit
/// is what the machine has available ([`MEM_LEAVES_GIB`]).
pub const MEM_MAX_GIB: f64 = 1024.0;
/// Every profile is refused with less RAM available than this.
pub const MIN_AVAILABLE_GIB: f64 = 10.0;
/// `mem:<G>` is refused when it would leave less available than this.
pub const MEM_LEAVES_GIB: f64 = 6.0;
/// While `mem` allocates, it stops growing before the available RAM drops below this.
pub const MEM_FLOOR_GIB: f64 = 4.0;
/// `mem`'s allocation unit.
pub const MEM_CHUNK_BYTES: usize = 64 << 20;
/// `mem` writes one byte per page of this size.
pub const PAGE_BYTES: usize = 4 << 10;
/// `--scratch` must have at least this much free.
pub const SCRATCH_MIN_FREE_BYTES: u64 = 2 << 30;
/// The marker a scratch folder of ours holds.
pub const SCRATCH_MARKER: &str = "keitora-loadgen.marker";
/// `io`'s writer threads, block size, file size and ring length.
pub const IO_WRITERS: usize = 2;
pub const IO_BLOCK_BYTES: usize = 1 << 20;
pub const IO_FILE_BYTES: usize = 4 << 20;
pub const IO_RING: u64 = 64;
/// `mixed`'s parts besides its CPU threads.
pub const MIXED_CHURN: u32 = 50;
pub const MIXED_MEM_GIB: f64 = 1.0;

/// Bytes in a GiB.
pub const GIB: f64 = (1u64 << 30) as f64;

/// Why a command line doesn't run: a usage error (exit 2) or a safety refusal (exit 3).
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    Usage(String),
    Unsafe(String),
}

/// `cpu:`'s thread count as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuCount {
    N(u32),
    /// The logical CPU count.
    Cores,
    /// Twice the logical CPU count.
    TwoXCores,
}

/// A profile as written, before `cores` is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProfileSpec {
    Cpu(CpuCount),
    Churn(u32),
    Mem(f64),
    Io,
    Mixed,
}

/// A profile resolved against the machine: what actually runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// Busy threads.
    pub cpu: u32,
    /// Churn spawns a second (0 for none).
    pub churn: u32,
    /// GiB held resident (0 for none).
    pub mem_gib: f64,
    /// Whether the I/O writers run.
    pub io: bool,
    /// The canonical spelling: `cpu:<n>`, `churn:<r>`, `mem:<g>`, `io` or `mixed`.
    pub canonical: Cow<'static, str>,
}

/// Parse a profile's grammar: `cpu:<N|cores|2xcores>`, `churn:<R>`, `mem:<G>`, `io`,
/// `mixed`. A malformed value is a usage error; a well-formed one out of its range is a
/// safety refusal (the caps are checked here and in [`resolve`]).
pub fn parse_profile(s: &str) -> Result<ProfileSpec, Refusal> {
    let usage = || {
        Refusal::Usage(format!(
            "--profile {s:?}: want cpu:<N|cores|2xcores>, churn:<R>, mem:<G>, io or mixed"
        ))
    };
    match s.split_once(':') {
        None if s == "io" => Ok(ProfileSpec::Io),
        None if s == "mixed" => Ok(ProfileSpec::Mixed),
        None => Err(usage()),
        Some(("cpu", n)) => match n {
            "cores" => Ok(ProfileSpec::Cpu(CpuCount::Cores)),
            "2xcores" => Ok(ProfileSpec::Cpu(CpuCount::TwoXCores)),
            n => {
                let n: u32 = n.parse().map_err(|_| usage())?;
                if n == 0 {
                    return Err(Refusal::Unsafe("cpu:0 runs no thread".into()));
                }
                Ok(ProfileSpec::Cpu(CpuCount::N(n)))
            }
        },
        Some(("churn", r)) => {
            let r: u32 = r.parse().map_err(|_| usage())?;
            if !(CHURN_MIN..=CHURN_MAX).contains(&r) {
                return Err(Refusal::Unsafe(format!(
                    "churn:{r} is outside {CHURN_MIN}..={CHURN_MAX} spawns a second"
                )));
            }
            Ok(ProfileSpec::Churn(r))
        }
        Some(("mem", g)) => {
            let g: f64 = g.parse().map_err(|_| usage())?;
            if !g.is_finite() || g <= 0.0 || g > MEM_MAX_GIB {
                return Err(Refusal::Unsafe(format!(
                    "mem:{g} is outside 0 (exclusive) to {MEM_MAX_GIB} GiB"
                )));
            }
            Ok(ProfileSpec::Mem(g))
        }
        Some(_) => Err(usage()),
    }
}

/// A GiB count as the canonical profile spells it: `2`, `1.5`.
fn gib_text(g: f64) -> String {
    let t = format!("{g}");
    t.strip_suffix(".0").map(str::to_string).unwrap_or(t)
}

/// Resolve `spec` on a machine with `cores` logical CPUs: `cores`/`2xcores` become
/// numbers, `mixed` its parts, and the CPU cap (`4 x cores`) is checked.
pub fn resolve(spec: ProfileSpec, cores: u32) -> Result<Profile, Refusal> {
    let cores = cores.max(1);
    let none = Profile {
        cpu: 0,
        churn: 0,
        mem_gib: 0.0,
        io: false,
        canonical: Cow::Borrowed(""),
    };
    let p = match spec {
        ProfileSpec::Cpu(count) => {
            let n = match count {
                CpuCount::N(n) => n,
                CpuCount::Cores => cores,
                CpuCount::TwoXCores => cores.saturating_mul(2),
            };
            let cap = cores.saturating_mul(CPU_PER_CORE_CAP);
            if n > cap {
                return Err(Refusal::Unsafe(format!(
                    "cpu:{n} is above {CPU_PER_CORE_CAP} x {cores} logical CPUs ({cap})"
                )));
            }
            Profile {
                cpu: n,
                canonical: format!("cpu:{n}").into(),
                ..none
            }
        }
        ProfileSpec::Churn(r) => Profile {
            churn: r,
            canonical: format!("churn:{r}").into(),
            ..none
        },
        ProfileSpec::Mem(g) => Profile {
            mem_gib: g,
            canonical: format!("mem:{}", gib_text(g)).into(),
            ..none
        },
        ProfileSpec::Io => Profile {
            io: true,
            canonical: "io".into(),
            ..none
        },
        ProfileSpec::Mixed => Profile {
            cpu: (cores / 2).max(1),
            churn: MIXED_CHURN,
            mem_gib: MIXED_MEM_GIB,
            io: true,
            canonical: "mixed".into(),
        },
    };
    Ok(p)
}

/// `--seconds` in `1..=900`.
pub fn check_seconds(s: u64) -> Result<u64, Refusal> {
    if (1..=MAX_SECONDS).contains(&s) {
        Ok(s)
    } else {
        Err(Refusal::Unsafe(format!(
            "--seconds {s} is outside 1..={MAX_SECONDS}"
        )))
    }
}

/// The safety refusal for running `p` with `available_gib` of RAM available, if any:
/// under 10 GiB available for any profile; memory leaving under 6 GiB of it.
pub fn safety_refusal(p: &Profile, available_gib: f64) -> Option<String> {
    if available_gib < MIN_AVAILABLE_GIB {
        return Some(format!(
            "available RAM {available_gib:.1} GiB is below {MIN_AVAILABLE_GIB} GiB"
        ));
    }
    let g = p.mem_gib;
    if g > 0.0 && available_gib - g < MEM_LEAVES_GIB {
        return Some(format!(
            "mem {} GiB would leave under {MEM_LEAVES_GIB} GiB of the available {available_gib:.1} GiB",
            gib_text(g)
        ));
    }
    None
}

/// Whether `mem` may take one more chunk of `chunk_bytes` with `available_bytes` available:
/// only while that leaves at least [`MEM_FLOOR_GIB`].
pub fn may_grow(available_bytes: u64, chunk_bytes: usize) -> bool {
    let floor = (MEM_FLOOR_GIB * GIB) as u64;
    available_bytes.saturating_sub(chunk_bytes as u64) >= floor
}

/// What the `--scratch` check needs to know about the folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScratchFacts {
    pub is_dir: bool,
    /// The names in it.
    pub entries: Vec<String>,
    /// Whether it is the working directory or one of its parents.
    pub holds_cwd: bool,
    pub free_bytes: u64,
}

/// Why a scratch folder with `facts` may not be used, if it may not: it must be an existing
/// folder that is empty or holds our marker, not the working directory or a parent of it,
/// with at least 2 GiB free.
pub fn scratch_refusal(dir: &str, facts: &ScratchFacts) -> Option<String> {
    if !facts.is_dir {
        return Some(format!("--scratch {dir} is not an existing folder"));
    }
    if facts.holds_cwd {
        return Some(format!(
            "--scratch {dir} is the working directory or a parent of it"
        ));
    }
    let ours = facts.entries.is_empty() || facts.entries.iter().any(|e| e == SCRATCH_MARKER);
    if !ours {
        return Some(format!(
            "--scratch {dir} holds files and no {SCRATCH_MARKER}: pick an empty folder made for this"
        ));
    }
    if facts.free_bytes < SCRATCH_MIN_FREE_BYTES {
        return Some(format!(
            "--scratch {dir} has {:.1} GiB free, under 2 GiB",
            facts.free_bytes as f64 / GIB
        ));
    }
    None
}

/// Whether `name` is one of the files the I/O writers make (`lg-<n>.bin`): the only names
/// it ever creates or deletes in the scratch folder.
pub fn is_ring_file(name: &str) -> bool {
    name.strip_prefix("lg-")
        .and_then(|r| r.strip_suffix(".bin"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The ring file number `n`'s name.
pub fn ring_file(n: u64) -> String {
    format!("lg-{n}.bin")
}

/// The one line printed on stdout once every worker runs.
pub fn ready_line(canonical: &str, pid: u32, seconds: u64) -> String {
    format!("keitora-loadgen ready profile={canonical} pid={pid} seconds={seconds}")
}

/// The interval between churn spawns at `rate` a second.
pub fn churn_interval(rate: u32) -> std::time::Duration {
    std::time::Duration::from_secs(1) / rate.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(s: &str) -> ProfileSpec {
        parse_profile(s).unwrap_or_else(|e| panic!("{s}: {e:?}"))
    }

    fn unsafe_(r: Result<impl std::fmt::Debug, Refusal>) -> String {
        match r {
            Err(Refusal::Unsafe(m)) => m,
            other => panic!("not a safety refusal: {other:?}"),
        }
    }

    #[test]
    fn profile_grammar_accepts_every_documented_form() {
        assert_eq!(spec("cpu:1"), ProfileSpec::Cpu(CpuCount::N(1)));
        assert_eq!(spec("cpu:32"), ProfileSpec::Cpu(CpuCount::N(32)));
        assert_eq!(spec("cpu:cores"), ProfileSpec::Cpu(CpuCount::Cores));
        assert_eq!(spec("cpu:2xcores"), ProfileSpec::Cpu(CpuCount::TwoXCores));
        assert_eq!(spec("churn:50"), ProfileSpec::Churn(50));
        assert_eq!(spec("churn:200"), ProfileSpec::Churn(200));
        assert_eq!(spec("mem:1"), ProfileSpec::Mem(1.0));
        assert_eq!(spec("mem:1.5"), ProfileSpec::Mem(1.5));
        assert_eq!(spec("mem:32"), ProfileSpec::Mem(32.0));
        assert_eq!(spec("io"), ProfileSpec::Io);
        assert_eq!(spec("mixed"), ProfileSpec::Mixed);
        for bad in [
            "",
            "cpu",
            "cpu:",
            "cpu:x",
            "cpu:-1",
            "cpu:3xcores",
            "churn:fast",
            "mem:",
            "mem:lots",
            "io:1",
            "mixed:2",
            "disk",
            "CPU:1",
        ] {
            assert!(
                matches!(parse_profile(bad), Err(Refusal::Usage(_))),
                "{bad:?} is a usage error"
            );
        }
    }

    #[test]
    fn cores_and_2xcores_resolve_and_spell_canonically() {
        let r = |s: &str, cores| resolve(spec(s), cores).unwrap();
        assert_eq!(
            (r("cpu:cores", 8).cpu, r("cpu:cores", 8).canonical.as_ref()),
            (8, "cpu:8")
        );
        let two = r("cpu:2xcores", 8);
        assert_eq!((two.cpu, two.canonical.as_ref()), (16, "cpu:16"));
        assert_eq!(r("cpu:3", 8).canonical, "cpu:3");
        assert_eq!(r("churn:100", 8).canonical, "churn:100");
        assert_eq!(r("mem:2", 8).canonical, "mem:2");
        assert_eq!(r("mem:2.0", 8).canonical, "mem:2");
        assert_eq!(r("mem:1.5", 8).canonical, "mem:1.5");
        assert_eq!(r("io", 8).canonical, "io");
        let mixed = r("mixed", 8);
        assert_eq!(
            (
                mixed.cpu,
                mixed.churn,
                mixed.mem_gib,
                mixed.io,
                mixed.canonical.as_ref()
            ),
            (4, 50, 1.0, true, "mixed")
        );
        // Half of one core is still one thread.
        assert_eq!(r("mixed", 1).cpu, 1);
        assert_eq!(r("mixed", 3).cpu, 1);
        // The other profiles run nothing else.
        let cpu = r("cpu:2", 8);
        assert_eq!((cpu.churn, cpu.mem_gib, cpu.io), (0, 0.0, false));
        let io = r("io", 8);
        assert_eq!((io.cpu, io.churn, io.mem_gib), (0, 0, 0.0));
    }

    #[test]
    fn out_of_range_values_are_refused() {
        // CPU above 4 x cores, at it is fine.
        assert_eq!(resolve(spec("cpu:32"), 8).unwrap().cpu, 32);
        let m = unsafe_(resolve(spec("cpu:33"), 8));
        assert!(m.contains("cpu:33") && m.contains("32"), "{m}");
        assert!(resolve(spec("cpu:2xcores"), 8).is_ok());
        unsafe_(parse_profile("cpu:0"));
        // Churn outside 50..=200.
        for r in ["churn:49", "churn:201", "churn:0", "churn:1000"] {
            let m = unsafe_(parse_profile(r));
            assert!(m.contains("50..=200"), "{m}");
        }
        // Memory above 1024 GiB, zero, negative or not finite.
        assert!(parse_profile("mem:1024").is_ok());
        for g in [
            "mem:1024.5",
            "mem:2000",
            "mem:0",
            "mem:-1",
            "mem:inf",
            "mem:NaN",
        ] {
            unsafe_(parse_profile(g));
        }
        // Seconds 0 and 901.
        assert_eq!(check_seconds(1), Ok(1));
        assert_eq!(check_seconds(900), Ok(900));
        unsafe_(check_seconds(0));
        let m = unsafe_(check_seconds(901));
        assert!(m.contains("1..=900"), "{m}");
    }

    #[test]
    fn safety_refusals_are_pure_over_available_gib_and_profile() {
        let p = |s: &str| resolve(spec(s), 8).unwrap();
        // Under 10 GiB available: every profile.
        for s in ["cpu:1", "churn:50", "io", "mixed", "mem:1"] {
            let m = safety_refusal(&p(s), 9.9).unwrap_or_else(|| panic!("{s}"));
            assert!(m.contains("below 10 GiB"), "{m}");
            assert_eq!(safety_refusal(&p(s), 10.0), None, "{s}");
        }
        // Memory past half the available is fine while it leaves 6 GiB: 15 - 9 = 6.
        assert_eq!(safety_refusal(&p("mem:9"), 15.0), None);
        let m = safety_refusal(&p("mem:9.5"), 15.0).unwrap();
        assert!(m.contains("leave under 6 GiB"), "{m}");
        // A large machine can be pressed hard: 128 - 120 = 8.
        assert_eq!(safety_refusal(&p("mem:120"), 128.0), None);
        assert!(safety_refusal(&p("mem:123"), 128.0).is_some());
        // Memory leaving under 6 GiB: 10 - 4.5 = 5.5.
        let m = safety_refusal(&p("mem:4.5"), 10.0).unwrap();
        assert!(m.contains("leave under 6 GiB"), "{m}");
        assert_eq!(safety_refusal(&p("mem:4"), 10.0), None);
        // mixed holds 1 GiB.
        assert_eq!(safety_refusal(&p("mixed"), 10.0), None);
        assert_eq!(safety_refusal(&p("mem:32"), 64.0), None);
        // Growing stops before the floor.
        let gib = GIB as u64;
        assert!(may_grow(5 * gib, MEM_CHUNK_BYTES));
        assert!(!may_grow(4 * gib, MEM_CHUNK_BYTES));
        assert!(may_grow(4 * gib + MEM_CHUNK_BYTES as u64, MEM_CHUNK_BYTES));
        assert!(!may_grow(0, MEM_CHUNK_BYTES));
    }

    #[test]
    fn scratch_rules_are_pure_over_facts() {
        let ok = ScratchFacts {
            is_dir: true,
            entries: vec![],
            holds_cwd: false,
            free_bytes: 3 << 30,
        };
        assert_eq!(scratch_refusal("D:/scratch/lg", &ok), None);
        let marked = ScratchFacts {
            entries: vec![SCRATCH_MARKER.into(), "lg-3.bin".into()],
            ..ok.clone()
        };
        assert_eq!(scratch_refusal("D:/scratch/lg", &marked), None);
        let foreign = ScratchFacts {
            entries: vec!["notes.txt".into()],
            ..ok.clone()
        };
        assert!(scratch_refusal("d", &foreign)
            .unwrap()
            .contains("holds files"));
        let missing = ScratchFacts::default();
        assert!(scratch_refusal("d", &missing)
            .unwrap()
            .contains("not an existing"));
        let cwd = ScratchFacts {
            holds_cwd: true,
            ..ok.clone()
        };
        assert!(scratch_refusal("d", &cwd)
            .unwrap()
            .contains("working directory"));
        let full = ScratchFacts {
            free_bytes: (2 << 30) - 1,
            ..ok
        };
        assert!(scratch_refusal("d", &full).unwrap().contains("under 2 GiB"));
    }

    #[test]
    fn ring_files_are_the_only_names_it_touches() {
        assert_eq!(ring_file(7), "lg-7.bin");
        assert!(is_ring_file("lg-0.bin") && is_ring_file("lg-123.bin"));
        for other in [
            "lg-.bin",
            "lg-1.bin.bak",
            "lg-x.bin",
            "lg-1",
            SCRATCH_MARKER,
            "notes.txt",
            "LG-1.bin",
        ] {
            assert!(!is_ring_file(other), "{other}");
        }
    }

    #[test]
    fn ready_line_format() {
        assert_eq!(
            ready_line("cpu:16", 4242, 210),
            "keitora-loadgen ready profile=cpu:16 pid=4242 seconds=210"
        );
        assert!(!ready_line("io", 1, 1).contains('\n'));
    }

    #[test]
    fn churn_spawns_are_spaced_by_the_rate() {
        assert_eq!(churn_interval(50).as_millis(), 20);
        assert_eq!(churn_interval(200).as_millis(), 5);
        assert_eq!(churn_interval(0).as_millis(), 1000);
    }
}
