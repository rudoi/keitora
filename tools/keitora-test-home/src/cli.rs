//! The `keitora` CLI in a Test home's `bin`: the binary the session hooks Keitora writes
//! before a launch run. Without one a launch is refused ("no keitora binary was found").

use std::path::{Path, PathBuf};

use crate::agents::{make_executable, BuildExe};
use crate::layout::KEITORA_CLI_EXE;
use crate::seed::io;
use crate::TestHome;

/// The `keitora` CLI exe.
const KEITORA_CLI: BuildExe = BuildExe {
    file: KEITORA_CLI_EXE,
    name: "the keitora CLI",
    lies: "lies",
    package: "keitora-cli",
};

/// What [`TestHome::install_keitora_cli`] copies into `bin`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliSource {
    /// The `keitora` this build made: beside the running exe, or beside its `deps` folder
    /// (a test binary).
    Built,
    /// That exe.
    Exe(PathBuf),
}

impl TestHome {
    /// Copy the `keitora` CLI into `bin` as [`KEITORA_CLI_EXE`] (first on the Test home's
    /// `PATH`, where a launch's hook fill looks first) and point the registry's `[cli] path`
    /// at the copy, which the rails accept as it lies inside the Test home. The copy's path.
    /// Repeatable.
    pub fn install_keitora_cli(&self, source: CliSource) -> Result<PathBuf, String> {
        let exe = match source {
            CliSource::Built => KEITORA_CLI.built()?,
            CliSource::Exe(p) => p,
        };
        let exe = self.checked_source(exe, &KEITORA_CLI)?;
        let to = self.keitora_cli();
        std::fs::create_dir_all(self.bin()).map_err(io)?;
        std::fs::copy(&exe, &to)
            .map_err(|e| format!("copying the keitora CLI to {}: {e}", to.display()))?;
        make_executable(&to)?;
        self.edit_registry(|registry| {
            registry.cli.path = Some(to.to_string_lossy().into_owned());
        })?;
        Ok(to)
    }

    /// Where [`TestHome::install_keitora_cli`] puts the CLI.
    pub fn keitora_cli(&self) -> PathBuf {
        self.bin().join(KEITORA_CLI_EXE)
    }
}

/// The refusal while the `keitora` CLI at `exe` is missing, saying how to build it.
pub fn keitora_cli_not_built(exe: &Path) -> String {
    KEITORA_CLI.not_built(exe)
}

/// The built `keitora` CLI beside the running exe, or beside its `deps` folder (a test
/// binary).
pub fn built_keitora_cli() -> Result<PathBuf, String> {
    KEITORA_CLI.built()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rails::registry_problems;
    use keitora_surfaces::World;
    use keitora_tasks::UserConfig;

    fn standard(tmp: &Path) -> TestHome {
        TestHome::create(&tmp.join("th"), &World::standard()).unwrap()
    }

    fn cli_path(th: &TestHome) -> Option<String> {
        UserConfig::load_from(&th.registry()).unwrap().cli.path
    }

    #[test]
    fn installing_the_cli_copies_it_into_bin_and_points_cli_path_at_the_copy() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        assert_eq!(cli_path(&th), None, "a new Test home names no CLI");
        let built = tmp.path().join(KEITORA_CLI_EXE);
        std::fs::write(&built, b"cli binary").unwrap();
        let copy = th
            .install_keitora_cli(CliSource::Exe(built.clone()))
            .unwrap();
        assert_eq!(copy, th.bin().join(KEITORA_CLI_EXE));
        assert_eq!(copy, th.keitora_cli());
        assert_eq!(std::fs::read(&copy).unwrap(), b"cli binary");
        assert_eq!(cli_path(&th), Some(copy.to_string_lossy().into_owned()));
        // The rails accept it (it lies inside), and the Test home still opens.
        let registry = UserConfig::load_from(&th.registry()).unwrap();
        assert!(registry_problems(th.root(), &registry).is_empty());
        TestHome::open(th.root()).unwrap();
        // Again over the copy: an install is repeatable, and refreshes it.
        std::fs::write(&built, b"newer cli").unwrap();
        th.install_keitora_cli(CliSource::Exe(built)).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"newer cli");
    }

    #[test]
    fn the_cli_path_the_install_writes_resolves_as_the_hook_override() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let built = tmp.path().join(KEITORA_CLI_EXE);
        std::fs::write(&built, b"cli binary").unwrap();
        let copy = th.install_keitora_cli(CliSource::Exe(built)).unwrap();
        let registry = UserConfig::load_from(&th.registry()).unwrap();
        assert_eq!(
            keitora_tasks::resolve_keitora_path(None, &registry, &th.path_roots()),
            Some(copy.to_string_lossy().into_owned())
        );
    }

    #[test]
    fn installing_a_missing_cli_says_how_to_build_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let err = th
            .install_keitora_cli(CliSource::Exe(tmp.path().join(KEITORA_CLI_EXE)))
            .unwrap_err();
        assert!(err.contains("cargo build -p keitora-cli"), "{err}");
        assert!(!th.keitora_cli().exists());
        assert_eq!(cli_path(&th), None);
    }

    #[test]
    fn install_refuses_a_cli_inside_the_test_home() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let cli = th.tmp().join(KEITORA_CLI_EXE);
        std::fs::create_dir_all(th.tmp()).unwrap();
        std::fs::write(&cli, b"cli binary").unwrap();
        let err = th.install_keitora_cli(CliSource::Exe(cli)).unwrap_err();
        assert!(err.contains("which a reset deletes"), "{err}");
        assert!(!th.keitora_cli().exists());
        assert_eq!(cli_path(&th), None);
    }

    #[test]
    fn a_cli_path_outside_the_test_home_fails_the_rails() {
        let tmp = tempfile::TempDir::new().unwrap();
        let th = standard(tmp.path());
        let mut registry = UserConfig::load_from(&th.registry()).unwrap();
        registry.cli.path = Some(
            tmp.path()
                .join(KEITORA_CLI_EXE)
                .to_string_lossy()
                .into_owned(),
        );
        let problems = registry_problems(th.root(), &registry);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("[cli] path "), "{problems:?}");
        registry.save_to(&th.registry()).unwrap();
        let err = TestHome::open(th.root()).unwrap_err();
        assert!(err.contains("[cli] path"), "{err}");
    }
}
