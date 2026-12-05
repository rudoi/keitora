//! The perf fork's guard rules: run ids, the live identity, the shared-state
//! snapshot, the evidence and the leak check.

use super::*;

/// The fixed start of every isolated run id.
pub const RUN_PREFIX: &str = "kgp-";
/// The fewest random characters after [`RUN_PREFIX`].
pub const RUN_RANDOM_MIN: usize = 8;

/// Whether `run` is a distinctive isolated run id: [`RUN_PREFIX`] (any case)
/// and at least [`RUN_RANDOM_MIN`] ASCII letters or digits, nothing else. A
/// short or common id could match unrelated names in the live config dir.
pub fn is_run_id(run: &str) -> bool {
    run.get(..RUN_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(RUN_PREFIX))
        && run.len() >= RUN_PREFIX.len() + RUN_RANDOM_MIN
        && run[RUN_PREFIX.len()..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric())
}

/// A fresh run id: [`RUN_PREFIX`] and 16 hex digits from the OS-seeded hasher,
/// the time and the PID.
pub fn new_run_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    format!("{RUN_PREFIX}{:016x}", h.finish())
}

/// Whether the entry name `name` holds `run` as a whole component: equal to
/// it, or containing it with no letter or digit right before or after (so
/// `kgp-1234abcd.log` names run `kgp-1234abcd`, `kgp-1234abcde` does not).
/// Case-insensitive.
pub fn names_run(name: &str, run: &str) -> bool {
    let (name, run) = (name.as_bytes(), run.as_bytes());
    if run.is_empty() || name.len() < run.len() {
        return false;
    }
    (0..=name.len() - run.len()).any(|i| {
        let end = i + run.len();
        name[i..end].eq_ignore_ascii_case(run)
            && (i == 0 || !name[i - 1].is_ascii_alphanumeric())
            && (end == name.len() || !name[end].is_ascii_alphanumeric())
    })
}

/// Whether `pid` descends from `root` through `parents` (`pid -> parent`).
/// A cycle or a chain longer than the map ends the walk.
pub fn descends_from(pid: u32, root: u32, parents: &BTreeMap<u32, u32>) -> bool {
    let mut at = pid;
    for _ in 0..=parents.len() {
        match parents.get(&at) {
            Some(&p) if p == root => return true,
            Some(&p) if p != at && p != 0 => at = p,
            _ => return false,
        }
    }
    false
}

/// Which build an isolated binary is, by its file name. It decides where the
/// server writes its log and session file: herdr names its config dir after
/// itself under `XDG_CONFIG_HOME`. Only the isolated side ever takes a fork;
/// the live server must be [`HERDR_IMAGE`] ([`is_herdr_image`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolatedBuild {
    /// Stock (or perf-patched) herdr: `herdr.exe`, config dir `herdr`.
    Stock,
    /// The keitora-herdr fork (a release build): `keitora-herdr.exe`, config
    /// dir [`FORK_APP_DIR`].
    Fork,
}

impl IsolatedBuild {
    /// The build a binary path names; `None` for any other file name.
    pub fn of(bin: &str) -> Option<Self> {
        let name = image_file_name(bin);
        if name.eq_ignore_ascii_case(HERDR_IMAGE) {
            Some(Self::Stock)
        } else if name.eq_ignore_ascii_case(FORK_IMAGE) {
            Some(Self::Fork)
        } else {
            None
        }
    }

    /// The server's config dir name under `XDG_CONFIG_HOME`, where it writes
    /// [`SERVER_LOG`] and [`SESSION_FILE`].
    pub fn app_dir(self) -> &'static str {
        match self {
            Self::Stock => "herdr",
            Self::Fork => FORK_APP_DIR,
        }
    }
}

/// A live server as recorded at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveIdentity {
    pub api: Marker,
    pub client: Marker,
    pub image: String,
    pub start_time: u64,
    pub version: Option<String>,
}

impl LiveIdentity {
    /// The server `marked` found, with the `version` its status reported (`None`: not
    /// asked).
    pub fn new(marked: MarkedServer, version: Option<String>) -> Self {
        let MarkedServer { api, client, facts } = marked;
        Self {
            api,
            client,
            image: facts.image,
            start_time: facts.start_time,
            version,
        }
    }

    /// Its PID, as both markers name it.
    pub fn pid(&self) -> u32 {
        self.api.pid
    }
}

/// Every way one slot's `after` differs from its `before` (unprefixed: [`servers_changes`]
/// leads each line with the slot); empty when it is the same server.
pub(super) fn identity_changes(before: &LiveIdentity, after: &LiveIdentity) -> Vec<String> {
    let mut out = Vec::new();
    if before.pid() != after.pid() {
        out.push(format!("pid {} -> {}", before.pid(), after.pid()));
    }
    if before.start_time != after.start_time {
        out.push(format!(
            "start time {} -> {}",
            before.start_time, after.start_time
        ));
    }
    if normalize_path(&before.image) != normalize_path(&after.image) {
        out.push("image path changed".into());
    }
    if before.api != after.api {
        out.push("api marker changed".into());
    }
    if before.client != after.client {
        out.push("client marker changed".into());
    }
    if before.version != after.version {
        out.push(format!(
            "version {:?} -> {:?}",
            before.version, after.version
        ));
    }
    out
}

/// The two live servers an isolated run must leave alone, as recorded at one moment. Either
/// may be absent: a stock herdr (`herdr.exe`, in the Keitora home's `herdr` folder) that is
/// read through its own `status`, and the app's managed keitora-herdr server, known from its
/// markers and process alone (never called; its `version` is always `None`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveServers {
    pub stock: Option<LiveIdentity>,
    pub managed: Option<LiveIdentity>,
}

impl LiveServers {
    /// Each slot by name (`stock`, then `managed`), with the server it holds.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, Option<&LiveIdentity>)> {
        [
            ("stock", self.stock.as_ref()),
            ("managed", self.managed.as_ref()),
        ]
        .into_iter()
    }
}

/// Every way `after` differs from `before`, each line led by the server's slot (`stock`,
/// `managed`); empty when both slots hold the same server (or stay empty). A server that
/// appears or goes during a run is a change.
pub fn servers_changes(before: &LiveServers, after: &LiveServers) -> Vec<String> {
    let mut out = Vec::new();
    for ((slot, b), (_, a)) in before.iter().zip(after.iter()) {
        match (b, a) {
            (None, None) => {}
            (None, Some(_)) => out.push(format!("{slot}: appeared during the run")),
            (Some(_), None) => out.push(format!("{slot}: gone")),
            (Some(b), Some(a)) => out.extend(
                identity_changes(b, a)
                    .into_iter()
                    .map(|c| format!("{slot}: {c}")),
            ),
        }
    }
    out
}

pub(super) fn status_via(runner: &dyn Runner) -> Result<StatusFacts, IsolationError> {
    let args: Vec<String> = ["status", "server", "--json"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let out: RawOutput = runner
        .run(&args, STATUS_DEADLINE)
        .map_err(IsolationError::Herdr)?;
    Ok(parse_status(
        &interpret_json(&out).map_err(IsolationError::Herdr)?,
    ))
}

// ---- shared-state snapshot --------------------------------------------------

/// Names and modified times under the live homes, keyed
/// `<root label>\<relative path>` (lowercased: Windows names are
/// case-insensitive). The value is `(is_dir, mtime_ns)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub entries: BTreeMap<String, (bool, Option<u128>)>,
    /// Roots that did not exist.
    pub missing_roots: Vec<String>,
}

/// What changed between two snapshots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
}

impl SnapshotDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.modified.is_empty()
    }
}

impl fmt::Display for SnapshotDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |v: &[String]| {
            let mut s = v.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
            if v.len() > 10 {
                s.push_str(&format!(", … {} more", v.len() - 10));
            }
            s
        };
        write!(
            f,
            "added [{}] removed [{}] modified [{}]",
            show(&self.added),
            show(&self.removed),
            show(&self.modified)
        )
    }
}

/// Walk each `(label, root)` breadth-first in sorted order, at most `max_depth`
/// levels below the root, never following links. More than `max_entries`
/// entries is an error: a truncated snapshot could miss a change.
pub fn take_snapshot(
    os: &dyn IsolationOs,
    roots: &[(String, PathBuf)],
    max_depth: usize,
    max_entries: usize,
) -> Result<Snapshot, IsolationError> {
    let mut snap = Snapshot::default();
    for (label, root) in roots {
        let mut queue: VecDeque<(PathBuf, String, usize)> = VecDeque::new();
        queue.push_back((root.clone(), label.to_lowercase(), 1));
        let mut first = true;
        while let Some((dir, key, depth)) = queue.pop_front() {
            let mut entries = match os.list_dir(&dir) {
                Ok(e) => e,
                Err(e) if first && e.kind() == io::ErrorKind::NotFound => {
                    snap.missing_roots.push(label.clone());
                    break;
                }
                Err(e) => {
                    return Err(IsolationError::Snapshot(format!("{key}: {e}")));
                }
            };
            first = false;
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for e in entries {
                let child_key = format!("{key}\\{}", e.name.to_lowercase());
                snap.entries
                    .insert(child_key.clone(), (e.is_dir, e.mtime_ns));
                if snap.entries.len() > max_entries {
                    return Err(IsolationError::Snapshot(format!(
                        "more than {max_entries} entries; refusing a partial snapshot"
                    )));
                }
                if e.is_dir && depth < max_depth {
                    queue.push_back((dir.join(&e.name), child_key, depth + 1));
                }
            }
        }
    }
    Ok(snap)
}

/// Entries added, removed, or whose kind or modified time changed.
pub fn diff_snapshots(before: &Snapshot, after: &Snapshot) -> SnapshotDiff {
    let mut d = SnapshotDiff::default();
    for (k, v) in &before.entries {
        match after.entries.get(k) {
            None => d.removed.push(k.clone()),
            Some(a) if a != v => d.modified.push(k.clone()),
            Some(_) => {}
        }
    }
    for k in after.entries.keys() {
        if !before.entries.contains_key(k) {
            d.added.push(k.clone());
        }
    }
    for r in &before.missing_roots {
        if !after.missing_roots.contains(r) {
            d.added.push(r.to_lowercase());
        }
    }
    for r in &after.missing_roots {
        if !before.missing_roots.contains(r) {
            d.removed.push(r.to_lowercase());
        }
    }
    d
}

// ---- shared state, evidence and leaks ----------------------------------------

/// What an isolated run must leave alone, recorded read-only. The live server
/// keeps writing its logs, session file and snapshots, so those are not
/// compared; these are the things only a misdirected server (or installer)
/// would change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedState {
    /// The live API marker's contents (`None`: missing).
    pub api_marker: Option<String>,
    /// The live client marker's contents.
    pub client_marker: Option<String>,
    /// [`fnv1a64`] of the live `config.toml` (`None`: missing).
    pub config_hash: Option<u64>,
    /// Names and modified times under `%USERPROFILE%\.herdr\packages`.
    pub packages: Snapshot,
    /// The managed server's API marker's contents (`None`: missing, or no managed server
    /// to protect).
    pub managed_api_marker: Option<String>,
    /// The managed server's client marker's contents.
    pub managed_client_marker: Option<String>,
}

/// Every way `after` differs from `before`; empty when nothing changed.
pub fn shared_state_changes(before: &SharedState, after: &SharedState) -> Vec<String> {
    let mut out = Vec::new();
    if before.api_marker != after.api_marker {
        out.push("live api marker contents changed".into());
    }
    if before.client_marker != after.client_marker {
        out.push("live client marker contents changed".into());
    }
    if before.config_hash != after.config_hash {
        out.push("live config.toml changed".into());
    }
    if before.managed_api_marker != after.managed_api_marker {
        out.push("managed api marker contents changed".into());
    }
    if before.managed_client_marker != after.managed_client_marker {
        out.push("managed client marker contents changed".into());
    }
    let d = diff_snapshots(&before.packages, &after.packages);
    if !d.is_empty() {
        out.push(format!(r".herdr\packages changed: {d}"));
    }
    out
}

/// The server log herdr writes into its config dir.
pub const SERVER_LOG: &str = "herdr-server.log";

/// Positive evidence that the isolated server writes into its own home: the
/// socket dir's entries must hold both markers, and the server's config dir's
/// entries its log (the session file is noted when present). For a stock
/// server the two dirs are one; the fork keeps the explicit socket path but
/// writes its log under its own name ([`IsolatedBuild::app_dir`]). Returns the
/// evidence found.
pub fn isolated_evidence(
    socket_dir_entries: &[EntryFacts],
    data_dir_entries: &[EntryFacts],
    sockets: &SocketPaths,
) -> Result<Vec<String>, IsolationError> {
    let has = |entries: &[EntryFacts], name: &str| {
        entries
            .iter()
            .any(|e| !e.is_dir && e.name.eq_ignore_ascii_case(name))
    };
    let file = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut found = Vec::new();
    for name in [file(&sockets.api), file(&sockets.client)] {
        if !has(socket_dir_entries, &name) {
            return Err(IsolationError::Evidence(format!(
                "{name} missing from the isolated socket dir"
            )));
        }
        found.push(name);
    }
    if !has(data_dir_entries, SERVER_LOG) {
        return Err(IsolationError::Evidence(format!(
            "{SERVER_LOG} missing from the isolated server's config dir"
        )));
    }
    found.push(SERVER_LOG.into());
    if has(data_dir_entries, SESSION_FILE) {
        found.push(SESSION_FILE.into());
    }
    Ok(found)
}

/// Files at most this big in the live config dir are read and compared with
/// the isolated marker (a marker is `<pid>:<nanos>`, about 30 bytes).
pub const LEAK_READ_MAX: u64 = 64;
/// How deep the leak check walks the live config dir.
pub const LEAK_MAX_DEPTH: usize = 3;

/// Anything of the isolated server's in the live config dir: an entry whose
/// name holds the run id as a whole component ([`names_run`]), or a small file
/// whose contents parse to the isolated marker. Read-only; a walk that cannot
/// finish is an error. A live config dir that does not exist at all (no such
/// live server installed) has nothing to leak into: no leaks. Any other failure
/// to read it, and any failure below it, is still an error.
pub fn live_leaks(
    os: &dyn IsolationOs,
    live_config_dir: &Path,
    run_id: &str,
    iso_marker: Option<Marker>,
) -> Result<Vec<String>, IsolationError> {
    let mut leaks = Vec::new();
    let mut seen = 0usize;
    let mut stack = vec![(live_config_dir.to_path_buf(), 1usize)];
    while let Some((dir, depth)) = stack.pop() {
        let entries = match os.list_dir(&dir) {
            Ok(e) => e,
            Err(e) if depth == 1 && e.kind() == io::ErrorKind::NotFound => return Ok(leaks),
            Err(e) => return Err(IsolationError::Snapshot(format!("live config: {e}"))),
        };
        for e in entries {
            seen += 1;
            if seen > SNAPSHOT_MAX_ENTRIES {
                return Err(IsolationError::Snapshot(
                    "live config dir too large; refusing a partial leak check".into(),
                ));
            }
            let path = dir.join(&e.name);
            if names_run(&e.name, run_id) {
                leaks.push(format!("{} names the isolated run", e.name));
            }
            if e.is_dir {
                if depth < LEAK_MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let small = e.len.is_some_and(|n| n <= LEAK_READ_MAX);
            if let (Some(m), true) = (iso_marker, small) {
                let same = os
                    .read_file(&path)
                    .ok()
                    .and_then(|t| parse_marker(&t).ok())
                    .is_some_and(|got| got == m);
                if same {
                    leaks.push(format!("{} holds the isolated marker", e.name));
                }
            }
        }
    }
    Ok(leaks)
}
