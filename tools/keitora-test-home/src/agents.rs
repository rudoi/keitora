//! The fake agent CLIs in a Test home's `bin`, and the check that a launch ran one of them.

use std::path::{Path, PathBuf};

use keitora_tasks::path_key::{canonical, inside, plain};
use keitora_tasks::UserConfig;

use crate::layout::{exe_name, FAKE_AGENTS_EXE, FAKE_NAMES};
use crate::seed::io;
use crate::TestHome;

/// What [`TestHome::install_fake_agents`] puts in `bin` under each of [`FAKE_NAMES`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeSource {
    /// The `keitora-fake-agents` exe this build made: beside the running exe, or beside its
    /// `deps` folder (a test binary).
    Built,
    /// That exe (a fake's own integration test names its build directly).
    Exe(PathBuf),
    /// Inert files that are never run: for in-process tests whose sessions run on a fake
    /// host and never spawn an agent.
    Placeholder,
}

/// What a [`FakeSource::Placeholder`] file holds.
pub const PLACEHOLDER_AGENT: &[u8] = b"placeholder agent: never run";

impl TestHome {
    /// Put the fake agents in `bin` under each of [`FAKE_NAMES`] (our own build's exe or an
    /// inert placeholder, never a system binary), then point the registry's `[claude]`,
    /// `[codex]` (the npm tree's, so an agent update finds the fake npm beside it) and
    /// `[antigravity]` paths at them. Repeatable.
    pub fn install_fake_agents(&self, source: FakeSource) -> Result<(), String> {
        let exe = match source {
            FakeSource::Placeholder => None,
            FakeSource::Built => Some(self.checked_source(FAKE_AGENTS.built()?, &FAKE_AGENTS)?),
            FakeSource::Exe(p) => Some(self.checked_source(p, &FAKE_AGENTS)?),
        };
        for name in FAKE_NAMES {
            let to = self.bin().join(name);
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(io)?;
            }
            match &exe {
                Some(exe) => std::fs::copy(exe, &to)
                    .map(drop)
                    .map_err(|e| format!("copying the fake agents to {}: {e}", to.display()))?,
                None => std::fs::write(&to, PLACEHOLDER_AGENT).map_err(io)?,
            }
            make_executable(&to)?;
        }
        let text = |p: PathBuf| Some(p.to_string_lossy().into_owned());
        self.edit_registry(|registry| {
            registry.claude.path = text(self.bin().join(exe_name("claude")));
            registry.codex.path = text(self.bin().join("npm").join(exe_name("codex")));
            registry.antigravity.path = text(self.bin().join(exe_name("agy")));
        })
    }

    /// `exe` when it is a file outside this Test home, for an install to copy into `bin`
    /// (a reset deletes anything inside). A refusal names `what` and how to build it.
    pub(crate) fn checked_source(&self, exe: PathBuf, what: &BuildExe) -> Result<PathBuf, String> {
        if !exe.is_file() {
            return Err(what.not_built(&exe));
        }
        if inside(&self.root, &exe) {
            return Err(format!(
                "{} {} {} inside the Test home {}, which a reset deletes",
                what.name,
                exe.display(),
                what.lies,
                self.root.display()
            ));
        }
        Ok(exe)
    }

    /// Load this Test home's registry, apply `edit`, and save it back.
    pub(crate) fn edit_registry(&self, edit: impl FnOnce(&mut UserConfig)) -> Result<(), String> {
        let mut registry = UserConfig::load_from(&self.registry()).map_err(|e| e.to_string())?;
        edit(&mut registry);
        registry
            .save_to(&self.registry())
            .map_err(|e| e.to_string())
    }

    /// `Err` unless `program` (what a launcher reports it launched) lies in this Test home's
    /// `bin`: a launch that fell back to the machine's own discovery would run a real CLI.
    pub fn assert_launched_under_bin(&self, program: &Path) -> Result<(), String> {
        let bin = self.bin();
        if inside(&bin, &plain(&canonical(program))) {
            Ok(())
        } else {
            Err(format!(
                "{} was launched, which is not in the Test home's {}",
                program.display(),
                bin.display()
            ))
        }
    }
}

/// Let `file` run: mode 0755 on Unix (Windows goes by the name).
#[cfg(unix)]
pub(crate) fn make_executable(file: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).map_err(io)
}

#[cfg(not(unix))]
pub(crate) fn make_executable(_file: &Path) -> Result<(), String> {
    Ok(())
}

/// An exe of this build that an install copies into a Test home's `bin`.
pub(crate) struct BuildExe {
    /// Its file name in the build's directory.
    pub file: &'static str,
    /// What a refusal calls it, and the verb that follows its path there.
    pub name: &'static str,
    pub lies: &'static str,
    /// The cargo package that builds it.
    pub package: &'static str,
}

/// The fake agents exe.
pub(crate) const FAKE_AGENTS: BuildExe = BuildExe {
    file: FAKE_AGENTS_EXE,
    name: "the fake agents",
    lies: "lie",
    package: "keitora-fake-agents",
};

impl BuildExe {
    /// This build's copy, beside the running exe or beside its `deps` folder.
    pub(crate) fn built(&self) -> Result<PathBuf, String> {
        built_beside_this_exe(self.file).map_err(|tried| self.not_built(&tried))
    }

    /// The refusal while it is missing at `exe`, saying how to build it.
    pub(crate) fn not_built(&self, exe: &Path) -> String {
        format!(
            "{} isn't built: run cargo build -p {}",
            exe.display(),
            self.package
        )
    }
}

/// The built fake agents beside the running exe, or beside its `deps` folder (a test
/// binary).
pub fn built_fake_agents() -> Result<PathBuf, String> {
    FAKE_AGENTS.built()
}

/// The build's `name` beside the running exe, or beside its `deps` folder (a test binary).
/// `Err`: the first place looked, for the refusal to name.
fn built_beside_this_exe(name: &str) -> Result<PathBuf, PathBuf> {
    let exe = std::env::current_exe().map_err(|_| PathBuf::from(name))?;
    let Some(dir) = exe.parent() else {
        return Err(PathBuf::from(name));
    };
    let candidates = [Some(dir.join(name)), dir.parent().map(|d| d.join(name))];
    let mut tried = None;
    for c in candidates.into_iter().flatten() {
        if c.is_file() {
            return Ok(c);
        }
        tried.get_or_insert(c);
    }
    Err(tried.unwrap_or_else(|| PathBuf::from(name)))
}

/// The refusal while the fake agents at `exe` are missing, saying how to build them.
pub fn fake_agents_not_built(exe: &Path) -> String {
    FAKE_AGENTS.not_built(exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::World;

    fn standard(tmp: &Path) -> TestHome {
        TestHome::create(&tmp.join("th"), &World::standard()).unwrap()
    }

    fn assert_registry_points_at_bin(th: &TestHome) {
        let registry = UserConfig::load_from(&th.registry()).unwrap();
        let path = |p: PathBuf| Some(p.to_string_lossy().into_owned());
        assert_eq!(
            registry.claude.path,
            path(th.bin().join(exe_name("claude")))
        );
        assert_eq!(
            registry.codex.path,
            path(th.bin().join("npm").join(exe_name("codex")))
        );
        assert_eq!(
            registry.antigravity.path,
            path(th.bin().join(exe_name("agy")))
        );
    }

    #[test]
    fn installing_the_fake_agents_copies_them_and_points_each_cli_at_its_exe() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let fake = tmp.path().join(FAKE_AGENTS_EXE);
        std::fs::write(&fake, b"fake binary").unwrap();
        th.install_fake_agents(FakeSource::Exe(fake.clone()))
            .unwrap();
        for name in FAKE_NAMES {
            let copy = th.bin().join(name);
            assert_eq!(std::fs::read(&copy).unwrap(), b"fake binary", "{name}");
        }
        assert_registry_points_at_bin(&th);
        // The Test home still opens with the paths kept.
        TestHome::open(th.root()).unwrap();
        // Again over the copies: an install is repeatable.
        th.install_fake_agents(FakeSource::Exe(fake)).unwrap();
    }

    #[test]
    fn installing_a_missing_fake_agents_exe_says_how_to_build_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let err = th
            .install_fake_agents(FakeSource::Exe(tmp.path().join(FAKE_AGENTS_EXE)))
            .unwrap_err();
        assert!(err.contains("cargo build -p keitora-fake-agents"), "{err}");
        assert!(!th.bin().join(exe_name("codex")).exists());
    }

    #[test]
    fn install_with_a_placeholder_writes_inert_files_and_the_registry_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        th.install_fake_agents(FakeSource::Placeholder).unwrap();
        for name in FAKE_NAMES {
            assert_eq!(
                std::fs::read(th.bin().join(name)).unwrap(),
                PLACEHOLDER_AGENT,
                "{name}"
            );
        }
        assert_registry_points_at_bin(&th);
        TestHome::open(th.root()).unwrap();
    }

    /// A launch refuses an agent file it couldn't run, so every install is runnable.
    #[cfg(unix)]
    #[test]
    fn installed_agents_and_the_cli_are_executable() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let src = tmp.path().join("built");
        std::fs::write(&src, b"fake binary").unwrap();
        for source_mode in [0o644, 0o755] {
            std::fs::set_permissions(&src, std::fs::Permissions::from_mode(source_mode)).unwrap();
            for source in [FakeSource::Exe(src.clone()), FakeSource::Placeholder] {
                th.install_fake_agents(source).unwrap();
                for name in FAKE_NAMES {
                    assert_eq!(mode(th.bin().join(name)), 0o755, "{name}");
                }
            }
            let cli = crate::CliSource::Exe(src.clone());
            assert_eq!(mode(th.install_keitora_cli(cli).unwrap()), 0o755);
        }
    }

    #[test]
    fn install_refuses_a_fake_inside_the_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let fake = th.tmp().join(FAKE_AGENTS_EXE);
        std::fs::write(&fake, b"fake binary").unwrap();
        let err = th.install_fake_agents(FakeSource::Exe(fake)).unwrap_err();
        assert!(err.contains("which a reset deletes"), "{err}");
        assert!(!th.bin().join(exe_name("claude")).exists());
    }

    #[test]
    fn a_program_outside_the_test_home_bin_fails_the_launch_check() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        th.install_fake_agents(FakeSource::Placeholder).unwrap();
        th.assert_launched_under_bin(&th.bin().join(exe_name("claude")))
            .unwrap();
        th.assert_launched_under_bin(&th.bin().join("npm").join(exe_name("codex")))
            .unwrap();
        for outside in [
            tmp.path().join(exe_name("claude")),
            th.user()
                .join(".claude")
                .join("local")
                .join(exe_name("claude")),
            th.bin().join("..").join(exe_name("claude")),
            PathBuf::from(exe_name("claude")),
        ] {
            let err = th.assert_launched_under_bin(&outside).unwrap_err();
            assert!(err.contains("not in the Test home's"), "{err}");
        }
    }
}
