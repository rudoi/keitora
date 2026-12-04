//! The perf overlay's view model (`src/lib/perf.ts`): sorting, grouping, CPU attribution and
//! sparkline geometry over the sampler's wire types (`keitora_surfaces::perf`).

use std::cmp::Ordering;
use std::collections::BTreeSet;

use keitora_surfaces::perf::{PerfMachine, PerfRow, PerfRowKind};

/// A sortable column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerfSortKey {
    Cpu,
    Mem,
    Io,
    Name,
}

/// A sort direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerfSortDir {
    Asc,
    Desc,
}

/// The table's sort.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerfSort {
    pub key: PerfSortKey,
    pub dir: PerfSortDir,
}

/// CPU, descending.
pub const DEFAULT_PERF_SORT: PerfSort = PerfSort {
    key: PerfSortKey::Cpu,
    dir: PerfSortDir::Desc,
};

/// The sort after clicking a column: the same key flips direction, a new key starts at its
/// natural direction (descending for numbers, ascending for names).
pub fn next_sort(current: PerfSort, key: PerfSortKey) -> PerfSort {
    if current.key == key {
        let dir = match current.dir {
            PerfSortDir::Asc => PerfSortDir::Desc,
            PerfSortDir::Desc => PerfSortDir::Asc,
        };
        return PerfSort { key, dir };
    }
    let dir = if key == PerfSortKey::Name {
        PerfSortDir::Asc
    } else {
        PerfSortDir::Desc
    };
    PerfSort { key, dir }
}

/// A row's total disk throughput, bytes per second.
pub fn io_of(row: &PerfRow) -> u64 {
    row.disk_read_bps + row.disk_write_bps
}

/// A project or worktree row's display name.
pub fn name_of(row: &PerfRow) -> &str {
    let name = if row.kind == PerfRowKind::Worktree {
        &row.worktree
    } else {
        &row.project
    };
    name.as_deref().unwrap_or(&row.key)
}

/// Name order standing in for `new Intl.Collator()` with default options: case-insensitive
/// first, lowercase before uppercase on a tie, not numeric (`a10` before `a9`).
pub fn name_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| match a.chars().zip(b.chars()).find(|(x, y)| x != y) {
            Some((x, _)) if x.is_lowercase() => Ordering::Less,
            Some((_, y)) if y.is_lowercase() => Ordering::Greater,
            _ => Ordering::Equal,
        })
        .then_with(|| a.cmp(b))
}

/// `bytes` as a share of the machine's memory; 0 when the total is unknown.
pub fn mem_fraction(bytes: u64, machine: &PerfMachine) -> f32 {
    if machine.mem_total == 0 {
        0.0
    } else {
        (bytes as f64 / machine.mem_total as f64) as f32
    }
}

/// A project row and its worktree rows.
#[derive(Clone, Debug, PartialEq)]
pub struct PerfGroup {
    pub project: PerfRow,
    pub worktrees: Vec<PerfRow>,
}

/// A pinned system row with its label (`Keitora`, `herdr`, `Other`).
#[derive(Clone, Debug, PartialEq)]
pub struct PerfPinned {
    pub row: PerfRow,
    pub label: &'static str,
}

/// The table as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct PerfView {
    pub groups: Vec<PerfGroup>,
    /// `keitora`, `herdr`, `other`, in that order; never sorted.
    pub pinned: Vec<PerfPinned>,
    /// The share of CPU attributed to a known owner, or `None` under too little load.
    pub attributed_share: Option<f32>,
}

/// The pinned rows in display order, with their labels.
const PINNED_ROWS: [(PerfRowKind, &str); 3] = [
    (PerfRowKind::Keitora, "Keitora"),
    (PerfRowKind::Herdr, "herdr"),
    (PerfRowKind::Other, "Other"),
];

fn metric(row: &PerfRow, key: PerfSortKey) -> f64 {
    match key {
        PerfSortKey::Cpu => row.cpu_percent as f64,
        PerfSortKey::Mem => row.mem_bytes as f64,
        PerfSortKey::Io | PerfSortKey::Name => io_of(row) as f64,
    }
}

fn compare(a: &PerfRow, b: &PerfRow, sort: PerfSort) -> Ordering {
    let signed = |o: Ordering| match sort.dir {
        PerfSortDir::Asc => o,
        PerfSortDir::Desc => o.reverse(),
    };
    let by_name = name_cmp(name_of(a), name_of(b));
    if sort.key == PerfSortKey::Name {
        return signed(by_name);
    }
    match metric(a, sort.key)
        .partial_cmp(&metric(b, sort.key))
        .unwrap_or(Ordering::Equal)
    {
        // Ties break by name ascending, whatever the direction.
        Ordering::Equal => by_name,
        o => signed(o),
    }
}

/// Group, sort and pin `rows`, and work out the attributed CPU share.
pub fn build_perf_view(rows: &[PerfRow], sort: PerfSort) -> PerfView {
    let sorted = |mut list: Vec<PerfRow>| {
        list.sort_by(|a, b| compare(a, b, sort));
        list
    };
    let projects = sorted(
        rows.iter()
            .filter(|r| r.kind == PerfRowKind::Project)
            .cloned()
            .collect(),
    );
    let groups = projects
        .into_iter()
        .map(|project| {
            let worktrees = sorted(
                rows.iter()
                    .filter(|r| r.kind == PerfRowKind::Worktree && r.project == project.project)
                    .cloned()
                    .collect(),
            );
            PerfGroup { project, worktrees }
        })
        .collect();
    let pinned = PINNED_ROWS
        .iter()
        .filter_map(|&(kind, label)| {
            let row = rows.iter().find(|r| r.kind == kind)?.clone();
            Some(PerfPinned { row, label })
        })
        .collect();
    let (mut attributed, mut total) = (0f32, 0f32);
    for r in rows.iter().filter(|r| r.kind != PerfRowKind::Project) {
        total += r.cpu_percent;
        if r.kind != PerfRowKind::Other {
            attributed += r.cpu_percent;
        }
    }
    PerfView {
        groups,
        pinned,
        attributed_share: (total >= 0.05).then(|| attributed / total),
    }
}

/// A copy of `set` with `key` added, or removed when already present.
pub fn toggle_in_set(set: &BTreeSet<String>, key: &str) -> BTreeSet<String> {
    let mut next = set.clone();
    if !next.remove(key) {
        next.insert(key.to_string());
    }
    next
}

/// A right-aligned sparkline's points over `slots` positions: sample `i` of `n` sits at
/// `x = (slots - n + i) / (slots - 1) × width`, `y = height - v / max × height`, with
/// `max` clamped to at least 1e-9.
pub fn sparkline_points(
    values: &[f32],
    width: f32,
    height: f32,
    max: f32,
    slots: usize,
) -> Vec<(f32, f32)> {
    let n = values.len() as f32;
    let top = max.max(1e-9);
    let span = slots as f32 - 1.0;
    values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = (slots as f32 - n + i as f32) / span * width;
            (x, height - v / top * height)
        })
        .collect()
}

#[cfg(test)]
mod tests {

    use super::*;
    use keitora_surfaces::perf::{PerfHistory, HISTORY_LEN};
    use PerfRowKind::*;

    fn row(kind: PerfRowKind, project: Option<&str>, worktree: Option<&str>) -> PerfRow {
        let key = match kind {
            Project => format!("project:{}", project.unwrap()),
            Worktree => format!("worktree:{}/{}", project.unwrap(), worktree.unwrap()),
            Keitora => "keitora".into(),
            Herdr => "herdr".into(),
            Other => "other".into(),
        };
        PerfRow {
            key,
            kind,
            project: project.map(Into::into),
            worktree: worktree.map(Into::into),
            resolving: false,
            cpu_percent: 0.0,
            mem_bytes: 0,
            disk_read_bps: 0,
            disk_write_bps: 0,
            proc_count: 0,
            inferred_count: 0,
            history: PerfHistory::default(),
            top_procs: Vec::new(),
        }
    }

    fn proj(name: &str) -> PerfRow {
        row(Project, Some(name), None)
    }

    fn wt(p: &str, w: &str) -> PerfRow {
        row(Worktree, Some(p), Some(w))
    }

    fn sys(kind: PerfRowKind, cpu: f32) -> PerfRow {
        PerfRow {
            cpu_percent: cpu,
            ..row(kind, None, None)
        }
    }

    fn cpu(mut r: PerfRow, v: f32) -> PerfRow {
        r.cpu_percent = v;
        r
    }

    fn names(rows: &[PerfRow]) -> Vec<&str> {
        rows.iter()
            .map(|r| r.worktree.as_deref().or(r.project.as_deref()).unwrap())
            .collect()
    }

    fn sort(key: PerfSortKey, dir: PerfSortDir) -> PerfSort {
        PerfSort { key, dir }
    }

    fn machine(mem_total: u64) -> PerfMachine {
        PerfMachine {
            cpu_percent: 0.0,
            mem_used: 0,
            mem_total,
            disk_read_bps: 0,
            disk_write_bps: 0,
        }
    }

    /// Points as the TS string form wrote them, to 2 decimals.
    fn fixed(points: &[(f32, f32)]) -> Vec<String> {
        points
            .iter()
            .map(|(x, y)| format!("{x:.2},{y:.2}"))
            .collect()
    }

    use PerfSortDir::{Asc, Desc};
    use PerfSortKey::{Cpu, Io, Mem, Name};

    // ---- nextSort ----

    #[test]
    fn flips_direction_on_the_same_key() {
        assert_eq!(next_sort(sort(Cpu, Desc), Cpu), sort(Cpu, Asc));
        assert_eq!(next_sort(sort(Cpu, Asc), Cpu), sort(Cpu, Desc));
    }

    #[test]
    fn starts_a_new_key_at_its_natural_direction() {
        assert_eq!(next_sort(DEFAULT_PERF_SORT, Mem), sort(Mem, Desc));
        assert_eq!(next_sort(DEFAULT_PERF_SORT, Io), sort(Io, Desc));
        assert_eq!(next_sort(DEFAULT_PERF_SORT, Name), sort(Name, Asc));
        assert_eq!(next_sort(sort(Name, Desc), Cpu), sort(Cpu, Desc));
    }

    // ---- ioOf ----

    #[test]
    fn sums_read_and_write() {
        let r = PerfRow {
            disk_read_bps: 3,
            disk_write_bps: 4,
            ..wt("p", "a")
        };
        assert_eq!(io_of(&r), 7);
    }

    // ---- nameOf ----

    #[test]
    fn uses_the_worktree_name_for_worktrees_and_the_project_name_otherwise() {
        assert_eq!(name_of(&wt("p", "a")), "a");
        assert_eq!(name_of(&proj("p")), "p");
    }

    // ---- memFraction ----

    #[test]
    fn is_the_share_of_total_memory_or_0_when_the_total_is_unknown() {
        assert_eq!(mem_fraction(25, &machine(100)), 0.25);
        assert_eq!(mem_fraction(25, &machine(0)), 0.0);
    }

    // ---- buildPerfView ordering ----

    fn ordering_rows() -> Vec<PerfRow> {
        vec![
            PerfRow {
                cpu_percent: 1.0,
                mem_bytes: 300,
                disk_read_bps: 5,
                ..wt("p", "a")
            },
            PerfRow {
                cpu_percent: 9.0,
                mem_bytes: 100,
                disk_write_bps: 20,
                ..wt("p", "b")
            },
            PerfRow {
                cpu_percent: 5.0,
                mem_bytes: 200,
                disk_read_bps: 1,
                ..wt("p", "c")
            },
            proj("p"),
        ]
    }

    #[test]
    fn sorts_by_each_key_and_direction() {
        let rows = ordering_rows();
        let order = |s: PerfSort| {
            names(&build_perf_view(&rows, s).groups[0].worktrees)
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(sort(Cpu, Desc)), ["b", "c", "a"]);
        assert_eq!(order(sort(Cpu, Asc)), ["a", "c", "b"]);
        assert_eq!(order(sort(Mem, Desc)), ["a", "c", "b"]);
        assert_eq!(order(sort(Mem, Asc)), ["b", "c", "a"]);
        assert_eq!(order(sort(Io, Desc)), ["b", "a", "c"]);
        assert_eq!(order(sort(Io, Asc)), ["c", "a", "b"]);
        assert_eq!(order(sort(Name, Asc)), ["a", "b", "c"]);
        assert_eq!(order(sort(Name, Desc)), ["c", "b", "a"]);
    }

    #[test]
    fn breaks_ties_by_name_ascending_regardless_of_direction() {
        let tied = [cpu(wt("p", "z"), 2.0), cpu(wt("p", "m"), 2.0), proj("p")];
        for dir in [Asc, Desc] {
            let view = build_perf_view(&tied, sort(Cpu, dir));
            assert_eq!(names(&view.groups[0].worktrees), ["m", "z"]);
        }
    }

    // ---- buildPerfView grouping ----

    #[test]
    fn groups_worktrees_under_their_project_and_orders_projects_by_the_sort() {
        let rows = [
            cpu(wt("p1", "a"), 1.0),
            cpu(wt("p2", "b"), 8.0),
            cpu(wt("p2", "c"), 2.0),
            cpu(proj("p1"), 1.0),
            cpu(proj("p2"), 10.0),
        ];
        let groups = build_perf_view(&rows, DEFAULT_PERF_SORT).groups;
        let projects: Vec<_> = groups
            .iter()
            .map(|g| g.project.project.as_deref().unwrap())
            .collect();
        assert_eq!(projects, ["p2", "p1"]);
        assert_eq!(names(&groups[0].worktrees), ["b", "c"]);
        assert_eq!(names(&groups[1].worktrees), ["a"]);
    }

    #[test]
    fn pins_keitora_herdr_other_in_order_and_never_sorts_them() {
        let rows = [
            sys(Other, 90.0),
            sys(Herdr, 50.0),
            sys(Keitora, 1.0),
            proj("p"),
        ];
        for dir in [Asc, Desc] {
            let pinned = build_perf_view(&rows, sort(Cpu, dir)).pinned;
            let kinds: Vec<_> = pinned.iter().map(|p| p.row.kind).collect();
            assert_eq!(kinds, [Keitora, Herdr, Other]);
            let labels: Vec<_> = pinned.iter().map(|p| p.label).collect();
            assert_eq!(labels, ["Keitora", "herdr", "Other"]);
        }
    }

    // ---- buildPerfView attributedShare ----

    #[test]
    fn excludes_other_and_project_rows_from_the_attributed_sum() {
        let rows = [
            cpu(proj("p"), 6.0),
            cpu(wt("p", "a"), 6.0),
            sys(Keitora, 2.0),
            sys(Herdr, 0.0),
            sys(Other, 2.0),
        ];
        let share = build_perf_view(&rows, DEFAULT_PERF_SORT)
            .attributed_share
            .unwrap();
        assert!((share - 0.8).abs() < 0.005, "{share}");
    }

    #[test]
    fn is_null_when_the_total_is_below_0_05() {
        let rows = [cpu(wt("p", "a"), 0.01), sys(Other, 0.02)];
        assert_eq!(
            build_perf_view(&rows, DEFAULT_PERF_SORT).attributed_share,
            None
        );
        assert_eq!(
            build_perf_view(&[], DEFAULT_PERF_SORT).attributed_share,
            None
        );
    }

    // ---- toggleInSet ----

    #[test]
    fn adds_and_removes_without_mutating_the_input() {
        let a: BTreeSet<String> = ["x".to_string()].into();
        let b = toggle_in_set(&a, "y");
        assert_eq!(b.iter().collect::<Vec<_>>(), ["x", "y"]);
        assert_eq!(a.iter().collect::<Vec<_>>(), ["x"]);
        assert_eq!(toggle_in_set(&b, "x").iter().collect::<Vec<_>>(), ["y"]);
    }

    // ---- sparklinePoints ----

    #[test]
    fn is_empty_for_no_samples() {
        assert!(sparkline_points(&[], 100.0, 20.0, 10.0, HISTORY_LEN).is_empty());
    }

    #[test]
    fn right_aligns_a_single_sample() {
        let pts = sparkline_points(&[5.0], 149.0, 20.0, 10.0, HISTORY_LEN);
        assert_eq!(fixed(&pts), ["149.00,10.00"]);
    }

    #[test]
    fn spans_the_full_width_for_a_full_ring() {
        let pts = fixed(&sparkline_points(
            &[10.0; 150],
            149.0,
            20.0,
            10.0,
            HISTORY_LEN,
        ));
        assert_eq!(pts.len(), 150);
        assert_eq!(pts[0], "0.00,0.00");
        assert_eq!(pts[149], "149.00,0.00");
    }

    #[test]
    fn handles_a_flat_zero_series_without_dividing_by_zero() {
        let pts = sparkline_points(&[0.0, 0.0], 149.0, 20.0, 0.0, HISTORY_LEN);
        assert_eq!(fixed(&pts), ["148.00,20.00", "149.00,20.00"]);
    }

    // ---- name_cmp ----

    /// `Intl.Collator` defaults: case folds first, then lowercase wins a tie.
    #[test]
    fn is_case_insensitive_with_lowercase_first() {
        assert_eq!(name_cmp("a", "B"), Ordering::Less);
        assert_eq!(name_cmp("B", "a"), Ordering::Greater);
        assert_eq!(name_cmp("a", "A"), Ordering::Less);
        assert_eq!(name_cmp("A", "a"), Ordering::Greater);
        assert_eq!(name_cmp("alpha", "alpha"), Ordering::Equal);
    }

    /// Digits compare as characters, not as numbers (`numeric: false`).
    #[test]
    fn is_not_numeric() {
        assert_eq!(name_cmp("a10", "a9"), Ordering::Less);
        assert_eq!(name_cmp("wt2", "wt10"), Ordering::Greater);
    }
}
