// Codex environment resolution shared by the transfer import and the strict pane launch.
//
// Everything that reads the machine (configured path, discovery, PATH, `CODEX_HOME`, the
// home directory) goes through [`CodexEnvProbe`], so [`resolve_codex_env`] is a pure
// function that tests on any OS. The `codex --version` probe is injectable and cached.

use std::path::{Path, PathBuf};

pub use crate::agent_updates::version::{
    base_spawn_path, cached_version_with, invalidate_version, parse_codex_version_output,
    path_for_exe, probe_cli_version, VersionCache,
};

/// Where the resolved `codex` executable came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExeSource {
    Configured,
    Discovered,
    BareName,
}

/// Where the resolved Codex home directory came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexHomeSource {
    /// Reported by Codex itself in the `initialize` result.
    Initialize,
    /// The `CODEX_HOME` environment variable.
    EnvVar,
    /// `~/.codex`.
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexEnv {
    /// Absolute path when configured or discovered, else `"codex"`.
    pub exe: String,
    pub exe_source: ExeSource,
    /// Value to set as `PATH` on the import child; `None` leaves the inherited value.
    pub path: Option<String>,
    /// Resolved before spawn (env var, else `~/.codex`); see [`CodexEnv::with_initialize_home`].
    pub codex_home: PathBuf,
    pub codex_home_source: CodexHomeSource,
    /// e.g. `"0.166.0"`; `None` if the probe failed.
    pub version: Option<String>,
}

/// Everything resolution reads from the machine, injectable for tests.
pub struct CodexEnvProbe<'a> {
    /// `keitora_tasks::resolve_provider_path(Codex, Some(&project), &user)`.
    pub configured: Option<String>,
    /// Production: `keitora_tasks::discover_cli_cached(Codex)`.
    pub discover: &'a dyn Fn() -> Option<String>,
    /// Unix: `keitora_tasks::unix_spawn_path()`; Windows: the process `PATH`.
    pub base_path: Option<String>,
    /// `std::env::var("CODEX_HOME").ok()`.
    pub env_codex_home: Option<String>,
    /// `dirs::home_dir()`.
    pub home_dir: Option<PathBuf>,
    /// `':'` on unix, `';'` on Windows.
    pub path_sep: char,
}

/// Pure resolution of the executable, `PATH` and `CODEX_HOME`. `version` is left `None`;
/// fill it with [`CodexEnv::with_version`].
pub fn resolve_codex_env(p: &CodexEnvProbe) -> Result<CodexEnv, String> {
    let configured = p.configured.clone().filter(|s| !s.trim().is_empty());
    let (exe, exe_source) = match configured {
        Some(c) => (c, ExeSource::Configured),
        None => match (p.discover)().filter(|s| !s.trim().is_empty()) {
            Some(d) => (d, ExeSource::Discovered),
            None => ("codex".to_string(), ExeSource::BareName),
        },
    };

    let path = path_for_exe(&exe, p.base_path.as_deref(), p.path_sep);
    let (codex_home, codex_home_source) =
        codex_home_dir(p.env_codex_home.as_deref(), p.home_dir.as_deref())
            .ok_or_else(|| "could not resolve home directory for CODEX_HOME".to_string())?;

    Ok(CodexEnv {
        exe,
        exe_source,
        path,
        codex_home,
        codex_home_source,
        version: None,
    })
}

impl CodexEnv {
    pub fn with_version(mut self, v: Option<String>) -> CodexEnv {
        self.version = v;
        self
    }

    /// Apply the `codexHome` reported by `initialize`; empty or `None` leaves it unchanged.
    /// The result is for the ledger lookup only: the child was already spawned with the
    /// pre-initialize value.
    pub fn with_initialize_home(mut self, home: Option<&str>) -> CodexEnv {
        if let Some(h) = home.filter(|h| !h.is_empty()) {
            self.codex_home = PathBuf::from(h);
            self.codex_home_source = CodexHomeSource::Initialize;
        }
        self
    }
}

/// Codex's home before `initialize` reports one: `CODEX_HOME` when set and non-empty,
/// else `~/.codex`. `None` when neither is known.
pub(crate) fn codex_home_dir(
    env_codex_home: Option<&str>,
    home: Option<&Path>,
) -> Option<(PathBuf, CodexHomeSource)> {
    match env_codex_home.filter(|h| !h.is_empty()) {
        Some(h) => Some((PathBuf::from(h), CodexHomeSource::EnvVar)),
        None => home.map(|h| (h.join(".codex"), CodexHomeSource::Default)),
    }
}

/// Extra environment for the strict pane launch: `CODEX_HOME` only when the user set it
/// explicitly, so the pane agrees with the import child. Otherwise Codex applies its default.
pub fn strict_pane_extra_env(env_codex_home: Option<String>) -> Vec<(String, String)> {
    match env_codex_home {
        Some(v) if !v.is_empty() => vec![("CODEX_HOME".to_string(), v)],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    fn none() -> Option<String> {
        None
    }

    fn probe<'a>(
        configured: Option<&str>,
        discover: &'a dyn Fn() -> Option<String>,
        base_path: Option<&str>,
        env_home: Option<&str>,
        home: Option<&str>,
    ) -> CodexEnvProbe<'a> {
        CodexEnvProbe {
            configured: configured.map(str::to_string),
            discover,
            base_path: base_path.map(str::to_string),
            env_codex_home: env_home.map(str::to_string),
            home_dir: home.map(PathBuf::from),
            path_sep: ':',
        }
    }

    #[test]
    fn exe_prefers_configured_over_discovered() {
        let d = || Some("/disc/bin/codex".to_string());
        let env = resolve_codex_env(&probe(
            Some("/cfg/bin/codex"),
            &d,
            None,
            None,
            Some("/home/u"),
        ))
        .unwrap();
        assert_eq!(env.exe, "/cfg/bin/codex");
        assert_eq!(env.exe_source, ExeSource::Configured);
    }

    #[test]
    fn exe_discovered_when_unconfigured() {
        let d = || Some("/disc/bin/codex".to_string());
        let env = resolve_codex_env(&probe(None, &d, None, None, Some("/home/u"))).unwrap();
        assert_eq!(env.exe, "/disc/bin/codex");
        assert_eq!(env.exe_source, ExeSource::Discovered);
        assert_eq!(env.path.as_deref(), Some("/disc/bin"));
    }

    #[test]
    fn exe_falls_back_to_bare_codex() {
        let env = resolve_codex_env(&probe(None, &none, Some("/usr/bin"), None, Some("/home/u")))
            .unwrap();
        assert_eq!(env.exe, "codex");
        assert_eq!(env.exe_source, ExeSource::BareName);
        assert_eq!(env.path.as_deref(), Some("/usr/bin"), "no exe dir is added");
    }

    #[test]
    fn path_uses_base_path_verbatim_when_exe_is_bare() {
        let env = resolve_codex_env(&probe(None, &none, Some("/a:/b:/c"), None, Some("/home/u")))
            .unwrap();
        assert_eq!(env.path.as_deref(), Some("/a:/b:/c"));
    }

    #[test]
    fn codex_home_precedence_initialize_then_env_then_default() {
        let env =
            resolve_codex_env(&probe(None, &none, None, Some("/x/ch"), Some("/home/u"))).unwrap();
        assert_eq!(env.codex_home, PathBuf::from("/x/ch"));
        assert_eq!(env.codex_home_source, CodexHomeSource::EnvVar);

        let default = resolve_codex_env(&probe(None, &none, None, None, Some("/home/u"))).unwrap();
        assert_eq!(default.codex_home, PathBuf::from("/home/u").join(".codex"));
        assert_eq!(default.codex_home_source, CodexHomeSource::Default);

        // An empty env var is ignored.
        let empty =
            resolve_codex_env(&probe(None, &none, None, Some(""), Some("/home/u"))).unwrap();
        assert_eq!(empty.codex_home_source, CodexHomeSource::Default);

        // Initialize wins over both, but empty/None leaves the value unchanged.
        let init = env.clone().with_initialize_home(Some("/init/home"));
        assert_eq!(init.codex_home, PathBuf::from("/init/home"));
        assert_eq!(init.codex_home_source, CodexHomeSource::Initialize);
        assert_eq!(env.clone().with_initialize_home(Some("")), env);
        assert_eq!(env.clone().with_initialize_home(None), env);
    }

    #[test]
    fn codex_home_dir_env_then_default() {
        assert_eq!(
            codex_home_dir(Some("D:/scratch/codex"), Some(Path::new("C:/Users/x"))),
            Some((PathBuf::from("D:/scratch/codex"), CodexHomeSource::EnvVar))
        );
        assert_eq!(
            codex_home_dir(Some(""), Some(Path::new("/Users/me"))),
            Some((
                PathBuf::from("/Users/me").join(".codex"),
                CodexHomeSource::Default
            ))
        );
        assert_eq!(codex_home_dir(None, None), None);
    }

    #[test]
    fn codex_home_errors_without_home_and_env() {
        let err = resolve_codex_env(&probe(None, &none, None, None, None)).unwrap_err();
        assert!(err.contains("home directory"), "{err}");
        let err = resolve_codex_env(&probe(None, &none, None, Some(""), None)).unwrap_err();
        assert!(err.contains("CODEX_HOME"), "{err}");
        // An explicit env var needs no home directory.
        assert!(resolve_codex_env(&probe(None, &none, None, Some("/x"), None)).is_ok());
    }

    #[test]
    fn strict_pane_extra_env_empty_and_set() {
        assert!(strict_pane_extra_env(None).is_empty());
        assert!(strict_pane_extra_env(Some(String::new())).is_empty());
        assert_eq!(
            strict_pane_extra_env(Some("/x/codex-home".into())),
            vec![("CODEX_HOME".to_string(), "/x/codex-home".to_string())]
        );
    }

    #[test]
    fn codex_version_caches_some_per_exe() {
        let cache = VersionCache::default();
        let now = Instant::now();
        let calls = Cell::new(0);
        let found = |_: &str, _: Option<&str>| {
            calls.set(calls.get() + 1);
            Some("0.166.0".to_string())
        };
        assert_eq!(
            cached_version_with(&cache, "/a/codex", None, now, &found).as_deref(),
            Some("0.166.0")
        );
        let much_later = now + keitora_tasks::DISCOVER_NONE_TTL * 10;
        assert_eq!(
            cached_version_with(&cache, "/a/codex", Some("/p"), much_later, &found).as_deref(),
            Some("0.166.0")
        );
        assert_eq!(calls.get(), 1, "a hit is kept for the process");
        // A different exe has its own entry.
        cached_version_with(&cache, "/b/codex", None, now, &found);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn invalidating_a_version_probes_that_exe_again() {
        let cache = VersionCache::default();
        let now = Instant::now();
        let calls = Cell::new(0);
        let version = Cell::new("0.160.0");
        let probe = |_: &str, _: Option<&str>| {
            calls.set(calls.get() + 1);
            Some(version.get().to_string())
        };
        assert_eq!(
            cached_version_with(&cache, "/a/codex", None, now, &probe).as_deref(),
            Some("0.160.0")
        );
        cached_version_with(&cache, "/b/codex", None, now, &probe);
        assert_eq!(calls.get(), 2);

        version.set("0.163.0");
        invalidate_version(&cache, "/a/codex");
        assert_eq!(
            cached_version_with(&cache, "/a/codex", None, now, &probe).as_deref(),
            Some("0.163.0"),
            "the invalidated exe is probed again"
        );
        assert_eq!(calls.get(), 3);
        assert_eq!(
            cached_version_with(&cache, "/b/codex", None, now, &probe).as_deref(),
            Some("0.160.0"),
            "other exes keep their entry"
        );
        assert_eq!(calls.get(), 3);
        // Invalidating an unknown exe is a no-op.
        invalidate_version(&cache, "/c/codex");
    }

    #[test]
    fn codex_version_remembers_a_miss_until_the_ttl_passes() {
        let cache = VersionCache::default();
        let base = Instant::now();
        let calls = Cell::new(0);
        let missing = |_: &str, _: Option<&str>| {
            calls.set(calls.get() + 1);
            None
        };
        let found = |_: &str, _: Option<&str>| {
            calls.set(calls.get() + 1);
            Some("0.166.0".to_string())
        };
        assert_eq!(
            cached_version_with(&cache, "/c/codex", None, base, &missing),
            None
        );
        // Within the TTL the miss is answered from the cache, even if the exe now works.
        let soon = base + Duration::from_secs(10);
        assert_eq!(
            cached_version_with(&cache, "/c/codex", None, soon, &found),
            None
        );
        assert_eq!(calls.get(), 1, "a recent miss is not re-probed");
        // Past the TTL it is probed again.
        let later = base + keitora_tasks::DISCOVER_NONE_TTL + Duration::from_secs(1);
        assert_eq!(
            cached_version_with(&cache, "/c/codex", None, later, &found).as_deref(),
            Some("0.166.0")
        );
        assert_eq!(calls.get(), 2);
    }
}
