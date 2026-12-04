//! The load itself: busy threads, process churn, resident memory and synced writes. Every
//! worker runs on a thread of this process (so killing it ends them) and stops when the
//! shared stop flag is set; each reports once on its ready channel when its load is on.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::os::{Backend, Os};
use crate::rules::{
    churn_interval, is_ring_file, may_grow, ring_file, CHILD_SPIN_MS, CHURN_ALIVE_CAP, GIB,
    IO_BLOCK_BYTES, IO_FILE_BYTES, IO_RING, IO_WRITERS, MEM_CHUNK_BYTES, PAGE_BYTES,
};

/// The flag every worker watches.
pub type Stop = Arc<AtomicBool>;
/// Where a worker says its load is on (or why it could not start).
pub type Ready = Sender<Result<(), String>>;

/// How often a waiting worker looks at the stop flag.
const POLL: Duration = Duration::from_millis(20);

/// How long an io writer rests after a failed write, so a full disk is not a hot loop.
const IO_ERROR_NAP: Duration = Duration::from_millis(500);

/// Sleep up to `d`, waking early when `stop` is set. Whether it was set.
fn nap(stop: &AtomicBool, d: Duration) -> bool {
    let end = Instant::now() + d;
    loop {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let now = Instant::now();
        if now >= end {
            return false;
        }
        std::thread::sleep((end - now).min(POLL));
    }
}

/// Spin on the CPU for `ms` (a churn child's whole life).
pub fn spin_for(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut x = 1u64;
    while Instant::now() < end {
        for _ in 0..1000 {
            x = std::hint::black_box(x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1));
        }
    }
    std::hint::black_box(x);
}

/// `n` busy threads at normal priority until `stop`.
pub fn cpu(n: u32, stop: &Stop, ready: &Ready) -> Vec<JoinHandle<()>> {
    let threads = (0..n)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut x = 1u64;
                while !stop.load(Ordering::Relaxed) {
                    for _ in 0..10_000 {
                        x = std::hint::black_box(
                            x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1),
                        );
                    }
                }
                std::hint::black_box(x);
            })
        })
        .collect();
    let _ = ready.send(Ok(()));
    threads
}

/// The churn children still held. Every exit path kills and waits each one: [`Children`]
/// does it when dropped (a panic included), and the churn thread on stop.
#[derive(Clone, Default)]
pub struct Children(Arc<Mutex<Vec<Child>>>);

impl Children {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Child>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forget the children that have exited; how many are still alive.
    fn reap(&self) -> usize {
        let mut held = self.lock();
        held.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        held.len()
    }

    fn push(&self, c: Child) {
        self.lock().push(c);
    }

    /// Kill every child still held, by its own handle, and wait for it.
    pub fn kill_all(&self) {
        let mut held = self.lock();
        for mut c in held.drain(..) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Kills every held child when it goes out of scope, however the scope ends.
pub struct ChildrenGuard(pub Children);

impl Drop for ChildrenGuard {
    fn drop(&mut self) {
        self.0.kill_all();
    }
}

/// `rate` spawns a second of this binary as a churn child (`--child-spin-ms 20`), at most
/// [`CHURN_ALIVE_CAP`] alive; a spawn past the cap is skipped. Ready after the first spawn.
pub fn churn(rate: u32, children: &Children, stop: &Stop, ready: &Ready) -> JoinHandle<()> {
    let (children, stop, ready) = (children.clone(), stop.clone(), ready.clone());
    std::thread::spawn(move || {
        let _guard = ChildrenGuard(children.clone());
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(e) => {
                let _ = ready.send(Err(format!("churn: can't find this binary: {e}")));
                return;
            }
        };
        let interval = churn_interval(rate);
        let mut next = Instant::now();
        let mut first = true;
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if children.reap() < CHURN_ALIVE_CAP {
                let mut cmd = Command::new(&exe);
                cmd.args(["--child-spin-ms", &CHILD_SPIN_MS.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                Os::configure_child(&mut cmd);
                match cmd.spawn() {
                    Ok(c) => {
                        children.push(c);
                        if std::mem::take(&mut first) {
                            let _ = ready.send(Ok(()));
                        }
                    }
                    Err(e) if first => {
                        let _ = ready.send(Err(format!("churn: can't start a child: {e}")));
                        return;
                    }
                    Err(_) => {}
                }
            }
            next += interval;
            let now = Instant::now();
            if next > now {
                if nap(&stop, next - now) {
                    break;
                }
            } else {
                // Behind: start the next spawn now rather than bursting to catch up.
                next = now;
            }
        }
    })
}

/// A small xorshift, for the pages `mem` re-touches.
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// Hold `gib` GiB resident: 64 MiB chunks, one byte written per 4 KiB page, the available
/// RAM checked before each chunk (growth stops before it would drop under the floor); then
/// once a second a random sixteenth of the pages is written again. Ready once allocated.
/// `available` reads the available RAM in bytes.
pub fn mem(
    gib: f64,
    available: impl Fn() -> u64 + Send + 'static,
    stop: &Stop,
    ready: &Ready,
) -> JoinHandle<()> {
    let (stop, ready) = (stop.clone(), ready.clone());
    std::thread::spawn(move || {
        let want = ((gib * GIB) as usize).div_ceil(MEM_CHUNK_BYTES);
        let mut chunks: Vec<Vec<u8>> = Vec::with_capacity(want);
        for _ in 0..want {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if !may_grow(available(), MEM_CHUNK_BYTES) {
                eprintln!(
                    "keitora-loadgen: mem stopped growing at {} MiB: the available RAM is near its floor",
                    chunks.len() * (MEM_CHUNK_BYTES >> 20)
                );
                break;
            }
            let mut c = vec![0u8; MEM_CHUNK_BYTES];
            for p in (0..MEM_CHUNK_BYTES).step_by(PAGE_BYTES) {
                c[p] = 1;
            }
            chunks.push(c);
        }
        let _ = ready.send(Ok(()));
        let pages_per_chunk = MEM_CHUNK_BYTES / PAGE_BYTES;
        let pages = chunks.len() * pages_per_chunk;
        let mut rng = XorShift(0x006b_6569_746f_7261);
        while !nap(&stop, Duration::from_secs(1)) {
            for _ in 0..pages / 16 {
                let page = (rng.next() as usize) % pages;
                let byte =
                    &mut chunks[page / pages_per_chunk][(page % pages_per_chunk) * PAGE_BYTES];
                *byte = byte.wrapping_add(1);
            }
            std::hint::black_box(&mut chunks);
        }
    })
}

/// Two writers of 1 MiB blocks, each synced, into a ring of 64 files of 4 MiB in `dir`
/// (`lg-<n>.bin`), deleting the oldest past the ring. Ready once the ring has filled.
pub fn io(dir: &Path, stop: &Stop, ready: &Ready) -> Vec<JoinHandle<()>> {
    let next = Arc::new(AtomicU64::new(0));
    let written = Arc::new(AtomicU64::new(0));
    (0..IO_WRITERS)
        .map(|_| {
            let (dir, stop, ready) = (dir.to_path_buf(), stop.clone(), ready.clone());
            let (next, written) = (next.clone(), written.clone());
            std::thread::spawn(move || {
                let block = vec![0x5au8; IO_BLOCK_BYTES];
                while !stop.load(Ordering::Relaxed) {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    if let Err(e) = write_file(&dir.join(ring_file(n)), &block, &stop) {
                        if written.load(Ordering::Relaxed) < IO_RING {
                            let _ = ready.send(Err(format!("io: {e}")));
                            return;
                        }
                        eprintln!("keitora-loadgen: io: {e}");
                        if nap(&stop, IO_ERROR_NAP) {
                            return;
                        }
                        continue;
                    }
                    if written.fetch_add(1, Ordering::Relaxed) + 1 == IO_RING {
                        let _ = ready.send(Ok(()));
                    }
                    if n >= IO_RING {
                        let _ = std::fs::remove_file(dir.join(ring_file(n - IO_RING)));
                    }
                }
            })
        })
        .collect()
}

/// One ring file: 4 MiB in synced 1 MiB blocks, cut short when `stop` is set.
fn write_file(path: &Path, block: &[u8], stop: &AtomicBool) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    for _ in 0..IO_FILE_BYTES / IO_BLOCK_BYTES {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        f.write_all(block)?;
        f.sync_all()?;
    }
    Ok(())
}

/// Delete every ring file in `dir` (only `lg-<n>.bin` names; nothing else is touched).
pub fn remove_ring_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let ours: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_ring_file))
        .map(|e| e.path())
        .collect();
    for p in ours {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nap_wakes_on_stop() {
        let stop = AtomicBool::new(true);
        let t = Instant::now();
        assert!(nap(&stop, Duration::from_secs(5)));
        assert!(t.elapsed() < Duration::from_secs(1));
        let go = AtomicBool::new(false);
        assert!(!nap(&go, Duration::from_millis(1)));
    }

    #[test]
    fn remove_ring_files_touches_only_ring_names() {
        let tmp = tempfile::TempDir::new().unwrap();
        for name in [
            "lg-0.bin",
            "lg-12.bin",
            "keep.txt",
            "lg-x.bin",
            crate::rules::SCRATCH_MARKER,
        ] {
            std::fs::write(tmp.path().join(name), b"x").unwrap();
        }
        remove_ring_files(tmp.path());
        let mut left: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["keep.txt", "keitora-loadgen.marker", "lg-x.bin"]);
    }

    #[test]
    fn an_empty_children_list_kills_nothing() {
        let c = Children::default();
        assert_eq!(c.reap(), 0);
        drop(ChildrenGuard(c.clone()));
        assert_eq!(c.reap(), 0);
    }

    #[test]
    fn the_page_picker_spreads() {
        let mut r = XorShift(1);
        let picks: std::collections::BTreeSet<u64> = (0..64).map(|_| r.next() % 16).collect();
        assert!(picks.len() > 8, "{picks:?}");
    }
}
