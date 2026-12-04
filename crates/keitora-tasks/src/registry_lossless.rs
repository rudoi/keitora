//! Whether this build saves the user registry without losing anything in it.
//!
//! The registry is loaded into [`UserConfig`] and saved back whole, and a key this build
//! doesn't know is dropped on the way. Another Keitora build writing the same file (an
//! older install beside a newer one) may know keys this one doesn't, so a writer that
//! shares the file with one checks first that this build knows every key the file has. A key
//! it knows but saves differently (an alias it writes back under its new name, a default it
//! leaves out) keeps its meaning, and is no loss.

use std::path::Path;

use crate::config::UserConfig;

/// `Ok` when this build knows every key of the registry at `path` (a missing file is empty,
/// and so known), so a load and save keeps what the file says; else the first key it would
/// drop.
pub fn registry_round_trips_at(path: &Path) -> Result<(), String> {
    read_bytes(path).and_then(|bytes| parse_lossless(path, bytes.as_deref()).map(drop))
}

/// The registry at `path` as bytes; `None` when there is no file.
fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("reading {}: {e}", path.display())),
    }
}

/// `bytes` (the registry at `path` as read; `None`, no file, is the empty registry) parsed,
/// when this build knows every key in it; else the first key a save would drop.
fn parse_lossless(path: &Path, bytes: Option<&[u8]>) -> Result<UserConfig, String> {
    let Some(bytes) = bytes else {
        return Ok(UserConfig::default());
    };
    let text =
        std::str::from_utf8(bytes).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut unknown: Vec<String> = Vec::new();
    let de = toml::Deserializer::new(text);
    let cfg: UserConfig = serde_ignored::deserialize(de, |key| unknown.push(key.to_string()))
        .map_err(|e| format!("parsing {}: {e}", path.display()))?;
    match unknown.first() {
        None => Ok(cfg),
        Some(key) => Err(format!(
            "this build doesn't know `{key}` in {}, and saving would drop it: make the change \
             in the Keitora that wrote it, or update this one",
            path.display()
        )),
    }
}

/// The refusal of a shared-registry write whose file kept changing under it.
pub const REGISTRY_CHANGED: &str = "your registry changed while Keitora was saving this change \
     (your other Keitora may have written it): try again";

/// [`UserConfig::try_update_at`] on a registry another process shares (the user's own, which
/// their Keitora writes too), where no lock reaches across processes: a compare-and-swap.
///
/// The file is read once; those same bytes are checked to round-trip (as
/// [`registry_round_trips_at`] checks) and parsed, and `f` changes the parse. Right before
/// the atomic save the file is read again, and the save happens only when its bytes are still
/// the ones read; otherwise the cycle runs once more, and a second change refuses with
/// [`REGISTRY_CHANGED`], writing nothing. A refusal from `f` or the round trip writes nothing
/// either. The in-process registry lock is held throughout. (A writer landing between the
/// second read and the rename still loses: the window is that one rename, not the cycle.)
pub fn try_update_shared_at<T>(
    path: &Path,
    f: impl FnMut(&mut UserConfig) -> Result<T, String>,
) -> Result<T, String> {
    try_update_shared_at_with(path, || {}, f)
}

/// [`try_update_shared_at`] with `before_save` run between the change and the compare: a
/// test seam, where a test stands in for the other process.
#[doc(hidden)]
pub fn try_update_shared_at_with<T>(
    path: &Path,
    mut before_save: impl FnMut(),
    mut f: impl FnMut(&mut UserConfig) -> Result<T, String>,
) -> Result<T, String> {
    let _registry = UserConfig::write_lock();
    for _ in 0..2 {
        let read = read_bytes(path)?;
        let mut cfg = parse_lossless(path, read.as_deref())?;
        let out = f(&mut cfg)?;
        before_save();
        if read_bytes(path)? != read {
            continue;
        }
        cfg.save_to(path).map_err(|e| e.to_string())?;
        return Ok(out);
    }
    Err(REGISTRY_CHANGED.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registry_this_build_wrote_round_trips() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut reg = UserConfig::default();
        reg.register("proj", tmp.path().join("proj"));
        reg.set_active("proj");
        let p = tmp.path().join("keitora.toml");
        reg.save_to(&p).unwrap();
        assert_eq!(registry_round_trips_at(&p), Ok(()));
        assert_eq!(
            registry_round_trips_at(&tmp.path().join("none.toml")),
            Ok(())
        );
    }

    #[test]
    fn a_key_this_build_doesnt_know_is_named_and_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut reg = UserConfig::default();
        reg.register("proj", tmp.path().join("proj"));
        let known = toml::to_string_pretty(&reg).unwrap();
        assert!(known.contains("[projects.proj]\n"), "{known}");
        let p = tmp.path().join("keitora.toml");
        for (text, key) in [
            (format!("future_top = 1\n{known}"), "future_top"),
            (
                known.replace(
                    "[projects.proj]\n",
                    "[projects.proj]\nfuture_field = \"x\"\n",
                ),
                "future_field",
            ),
        ] {
            std::fs::write(&p, text).unwrap();
            let err = registry_round_trips_at(&p).unwrap_err();
            assert!(err.contains(key), "{key}: {err}");
        }
    }

    /// Keys this build knows but saves differently keep their meaning: an alias, and
    /// default values it leaves out.
    #[test]
    fn known_keys_saved_differently_are_no_loss() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("keitora.toml");
        std::fs::write(
            &p,
            "project_order = []\n\n[claude]\nskip_permissions = true\n",
        )
        .unwrap();
        assert_eq!(registry_round_trips_at(&p), Ok(()));
    }

    /// A registry at `p` holding only project `name`, as another Keitora would write it.
    fn registry_with(p: &Path, name: &str) {
        let mut reg = UserConfig::default();
        reg.register(name, p.with_file_name(name));
        reg.save_to(p).unwrap();
    }

    /// A change another Keitora writes between this write's read and its save is never
    /// overwritten: a one-off one is read again and kept, and one that keeps happening
    /// refuses.
    #[test]
    fn a_shared_write_never_overwrites_a_change_made_under_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("keitora.toml");
        registry_with(&p, "proj");

        // Every attempt raced: refused, and the other writer's change survives.
        let mut n = 0;
        let err = try_update_shared_at_with(
            &p,
            || {
                n += 1;
                registry_with(&p, &format!("other-{n}"));
            },
            |cfg| {
                cfg.set_active("proj");
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(err, REGISTRY_CHANGED);
        let after = UserConfig::load_from(&p).unwrap();
        assert!(after.projects.contains_key("other-2"), "{after:?}");
        assert_eq!(after.active, None);

        // Raced once: the retry reads the other writer's change and keeps it.
        let mut raced = false;
        try_update_shared_at_with(
            &p,
            || {
                if !std::mem::replace(&mut raced, true) {
                    registry_with(&p, "other-3");
                }
            },
            |cfg| {
                cfg.register("mine", tmp.path().join("mine"));
                Ok(())
            },
        )
        .unwrap();
        let after = UserConfig::load_from(&p).unwrap();
        assert!(after.projects.contains_key("other-3"), "{after:?}");
        assert!(after.projects.contains_key("mine"), "{after:?}");
    }

    /// The round trip is checked on the bytes the change is made from, a refusal writes
    /// nothing, and a missing file is the empty registry.
    #[test]
    fn a_shared_write_checks_the_bytes_it_parsed_and_a_refusal_writes_nothing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("keitora.toml");
        std::fs::write(&p, "future_top = 1\n").unwrap();
        let err = try_update_shared_at(&p, |_| Ok(())).unwrap_err();
        assert!(err.contains("future_top"), "{err}");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "future_top = 1\n");

        registry_with(&p, "proj");
        let before = std::fs::read(&p).unwrap();
        let err = try_update_shared_at(&p, |cfg| {
            cfg.set_active("proj");
            Err::<(), _>("no".to_string())
        })
        .unwrap_err();
        assert_eq!(err, "no");
        assert_eq!(std::fs::read(&p).unwrap(), before);

        let fresh = tmp.path().join("new.toml");
        try_update_shared_at(&fresh, |cfg| {
            cfg.register("proj", tmp.path().join("proj"));
            Ok(())
        })
        .unwrap();
        let fresh = UserConfig::load_from(&fresh).unwrap();
        assert!(fresh.projects.contains_key("proj"));
    }
}
