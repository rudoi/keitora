//! The self-diagnostics the rail shows (`src/lib/health.ts`): ordering, scoping, and the
//! health glyph's tone, tooltip and accessible label; the Settings section's grouping, labels,
//! times and copy-as-JSON payload.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use keitora_surfaces::format::{format_hms, format_utc};
use keitora_surfaces::types::{HealthFinding, Severity};

/// Severity descending, then newest `last_seen` first (stable for ties).
pub fn sort_findings(findings: &[HealthFinding]) -> Vec<HealthFinding> {
    let mut out = findings.to_vec();
    out.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| b.last_seen.cmp(&a.last_seen))
    });
    out
}

/// Active findings (not cleared).
pub fn active_findings(findings: &[HealthFinding]) -> Vec<HealthFinding> {
    findings
        .iter()
        .filter(|f| f.cleared_at.is_none())
        .cloned()
        .collect()
}

/// The active findings in a scope: one worktree's (`worktree` given), or a whole
/// project's (its worktrees' and its own, `worktree` omitted).
#[cfg(test)]
pub fn scope_findings(
    findings: &[HealthFinding],
    project: &str,
    worktree: Option<&str>,
) -> Vec<HealthFinding> {
    findings
        .iter()
        .filter(|f| f.cleared_at.is_none())
        .filter(|f| f.project == project && worktree.is_none_or(|w| f.worktree == w))
        .cloned()
        .collect()
}

/// The active findings grouped by project and worktree once, so each group and lane looks
/// its scope up instead of filtering the whole list (`scope_findings` once per group and
/// per lane). A scope holds the same findings, in the same order, as `scope_findings`.
#[derive(Clone, Debug, Default)]
pub struct HealthIndex {
    projects: HashMap<String, ProjectFindings>,
}

#[derive(Clone, Debug, Default)]
struct ProjectFindings {
    all: Vec<HealthFinding>,
    by_worktree: HashMap<String, Vec<HealthFinding>>,
}

impl HealthIndex {
    pub fn new(findings: &[HealthFinding]) -> Self {
        let mut projects: HashMap<String, ProjectFindings> = HashMap::new();
        for f in findings.iter().filter(|f| f.cleared_at.is_none()) {
            let p = projects.entry(f.project.clone()).or_default();
            p.all.push(f.clone());
            p.by_worktree
                .entry(f.worktree.clone())
                .or_default()
                .push(f.clone());
        }
        HealthIndex { projects }
    }

    /// `scope_findings(findings, project, worktree)`, looked up.
    pub fn scoped(&self, project: &str, worktree: Option<&str>) -> &[HealthFinding] {
        let Some(p) = self.projects.get(project) else {
            return &[];
        };
        match worktree {
            None => &p.all,
            Some(w) => p.by_worktree.get(w).map_or(&[], Vec::as_slice),
        }
    }
}

/// What the rail glyph shows: active `warn`/`error` findings, in glyph order.
pub fn glyph_findings(findings: &[HealthFinding]) -> Vec<HealthFinding> {
    let shown: Vec<HealthFinding> = findings
        .iter()
        .filter(|f| f.cleared_at.is_none() && f.severity >= Severity::Warn)
        .cloned()
        .collect();
    sort_findings(&shown)
}

/// The glyph's tone: the highest severity shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphTone {
    Warn,
    Error,
}

/// What the rail glyph shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphView {
    pub tone: GlyphTone,
    /// The first finding's message, then `(+n more)`.
    pub title: String,
    /// How many findings it stands for.
    pub count: usize,
}

/// The glyph, from one pass over the findings; `None`: nothing to show.
pub fn glyph_view(findings: &[HealthFinding]) -> Option<GlyphView> {
    let shown = glyph_findings(findings);
    let top = shown.first()?;
    let more = shown.len() - 1;
    Some(GlyphView {
        tone: if top.severity == Severity::Error {
            GlyphTone::Error
        } else {
            GlyphTone::Warn
        },
        title: if more > 0 {
            format!("{}\n(+{more} more)", top.message)
        } else {
            top.message.clone()
        },
        count: shown.len(),
    })
}

/// The glyph's colour, or `None` (nothing to show).
#[cfg(test)]
pub fn glyph_tone(findings: &[HealthFinding]) -> Option<GlyphTone> {
    glyph_view(findings).map(|v| v.tone)
}

/// The glyph's tooltip; empty with nothing to show.
#[cfg(test)]
pub fn glyph_title(findings: &[HealthFinding]) -> String {
    glyph_view(findings).map(|v| v.title).unwrap_or_default()
}

/// The glyph's accessible name.
pub fn glyph_label(n: usize) -> String {
    format!("Health: {n} issue{}", if n == 1 { "" } else { "s" })
}

/// One worktree's findings in the Settings section.
#[derive(Clone, Debug, PartialEq)]
pub struct WorktreeGroup {
    /// `""` for project-level findings.
    pub worktree: String,
    pub findings: Vec<HealthFinding>,
}

/// One project's findings in the Settings section.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectGroup {
    /// `""` for app-level findings.
    pub project: String,
    pub worktrees: Vec<WorktreeGroup>,
}

/// Group by project (app-level first, then by name), then worktree (project-level first,
/// then by name); each group in glyph order.
pub fn group_findings(findings: &[HealthFinding]) -> Vec<ProjectGroup> {
    let mut by_project: BTreeMap<&str, BTreeMap<&str, Vec<HealthFinding>>> = BTreeMap::new();
    for f in findings {
        by_project
            .entry(&f.project)
            .or_default()
            .entry(&f.worktree)
            .or_default()
            .push(f.clone());
    }
    by_project
        .into_iter()
        .map(|(project, wts)| ProjectGroup {
            project: project.to_string(),
            worktrees: wts
                .into_iter()
                .map(|(worktree, list)| WorktreeGroup {
                    worktree: worktree.to_string(),
                    findings: sort_findings(&list),
                })
                .collect(),
        })
        .collect()
}

/// A project group's heading: `app` for app-level findings, else the project's name.
pub fn project_label(project: &str) -> &str {
    if project.is_empty() {
        "app"
    } else {
        project
    }
}

/// A worktree group's heading: `project` for project-level findings, else `@worktree`.
pub fn worktree_label(worktree: &str) -> String {
    if worktree.is_empty() {
        "project".to_string()
    } else {
        format!("@{worktree}")
    }
}

/// RFC 3339 UTC, whole seconds.
fn rfc3339(ms: i64) -> String {
    format!("{}Z", format_utc(ms).replacen(' ', "T", 1))
}

/// One row of `keitora status --json`'s `findings`, keys in its order.
#[derive(Serialize)]
struct StatusRow<'a> {
    project: &'a str,
    worktree: &'a str,
    check_id: &'a str,
    severity: Severity,
    message: &'a str,
    first_seen: String,
    last_seen: String,
    occurrences: i64,
    remedy: &'a str,
}

#[derive(Serialize)]
struct StatusJson<'a> {
    findings: Vec<StatusRow<'a>>,
}

/// The `findings` array `keitora status --json` prints, for the active findings, as pretty
/// JSON (`{ "findings": [...] }`), so it pastes into a report as is. The keys and their
/// order mirror the CLI's `finding_json`.
pub fn status_json(findings: &[HealthFinding]) -> String {
    let active = sort_findings(&active_findings(findings));
    let rows = active
        .iter()
        .map(|f| StatusRow {
            project: &f.project,
            worktree: &f.worktree,
            check_id: &f.check_id,
            severity: f.severity,
            message: &f.message,
            first_seen: rfc3339(f.first_seen),
            last_seen: rfc3339(f.last_seen),
            occurrences: f.occurrences,
            remedy: &f.remedy,
        })
        .collect();
    serde_json::to_string_pretty(&StatusJson { findings: rows }).unwrap_or_default()
}

/// Local `HH:MM:SS` of `ms`, the local zone being `utc_offset_min` minutes east of UTC (the
/// app reads the offset; the rule stays pure).
pub fn clock_text(ms: i64, utc_offset_min: i32) -> String {
    format_hms((ms + i64::from(utc_offset_min) * 60_000).div_euclid(1_000))
}

/// `{s}s` under two minutes, `{m}m` under two hours, else `{h}h`.
pub fn age_text(ms: i64) -> String {
    let s = ms.max(0) / 1_000;
    if s < 120 {
        format!("{s}s")
    } else if s < 7_200 {
        format!("{}m", s / 60)
    } else {
        format!("{}h", s / 3_600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_767_261_600_000; // 2026-01-01T10:00:00Z

    fn finding() -> HealthFinding {
        HealthFinding {
            project: "proj".into(),
            worktree: "bravo".into(),
            check_id: "hooks_vs_herdr".into(),
            severity: Severity::Warn,
            message: "@bravo: herdr sees a codex agent (idle) but its hooks have not reported"
                .into(),
            detail: serde_json::json!({}),
            first_seen: T0,
            last_seen: T0 + 60_000,
            occurrences: 1,
            cleared_at: None,
            remedy: String::new(),
            remedy_at: None,
        }
    }

    fn sev(s: Severity) -> HealthFinding {
        HealthFinding {
            severity: s,
            ..finding()
        }
    }

    // health.test.ts: glyph
    #[test]
    fn glyph_shows_nothing_for_info_or_no_findings() {
        assert_eq!(glyph_tone(&[]), None);
        assert_eq!(glyph_tone(&[sev(Severity::Info)]), None);
        assert_eq!(glyph_title(&[sev(Severity::Info)]), "");
    }

    #[test]
    fn glyph_is_amber_for_warn_and_red_with_any_error() {
        assert_eq!(glyph_tone(&[finding()]), Some(GlyphTone::Warn));
        let err = HealthFinding {
            check_id: "hooks_missing".into(),
            ..sev(Severity::Error)
        };
        assert_eq!(glyph_tone(&[finding(), err]), Some(GlyphTone::Error));
    }

    #[test]
    fn glyph_ignores_cleared_findings() {
        let cleared = HealthFinding {
            cleared_at: Some(T0),
            ..finding()
        };
        assert_eq!(glyph_tone(&[cleared]), None);
    }

    #[test]
    fn glyph_titles_the_highest_severity_then_the_newest() {
        let mk = |id: &str, msg: &str, s: Severity, last: i64| HealthFinding {
            check_id: id.into(),
            message: msg.into(),
            severity: s,
            last_seen: last,
            ..finding()
        };
        let older = mk("a", "older warn", Severity::Warn, T0);
        let newer = mk("b", "newer warn", Severity::Warn, T0 + 5);
        let error = mk("c", "the error", Severity::Error, 1);
        let info = mk("d", "info", Severity::Info, T0 + 9);
        let all = [older.clone(), newer, error, info];
        let msgs: Vec<_> = glyph_findings(&all)
            .into_iter()
            .map(|f| f.message)
            .collect();
        assert_eq!(msgs, ["the error", "newer warn", "older warn"]);
        assert_eq!(glyph_title(&all), "the error\n(+2 more)");
        assert_eq!(glyph_title(&[older]), "older warn");
    }

    #[test]
    fn glyph_labels_the_issue_count() {
        assert_eq!(glyph_label(1), "Health: 1 issue");
        assert_eq!(glyph_label(3), "Health: 3 issues");
    }

    // health.test.ts: scopeFindings
    fn scope_fixture() -> Vec<HealthFinding> {
        vec![
            finding(),
            HealthFinding {
                worktree: "alpha".into(),
                ..finding()
            },
            HealthFinding {
                worktree: String::new(),
                check_id: "pipeline_stalled".into(),
                ..finding()
            },
            HealthFinding {
                project: "other-proj".into(),
                ..finding()
            },
            HealthFinding {
                project: String::new(),
                worktree: String::new(),
                check_id: "herdr_link".into(),
                ..finding()
            },
            HealthFinding {
                check_id: "cleared".into(),
                cleared_at: Some(T0),
                ..finding()
            },
        ]
    }

    #[test]
    fn scope_takes_one_worktrees_active_findings() {
        let ids: Vec<_> = scope_findings(&scope_fixture(), "proj", Some("bravo"))
            .into_iter()
            .map(|f| f.check_id)
            .collect();
        assert_eq!(ids, ["hooks_vs_herdr"]);
    }

    #[test]
    fn scope_takes_a_projects_worktree_and_project_level_findings() {
        let ids: Vec<_> = scope_findings(&scope_fixture(), "proj", None)
            .into_iter()
            .map(|f| format!("{}:{}", f.worktree, f.check_id))
            .collect();
        assert_eq!(
            ids,
            [
                "bravo:hooks_vs_herdr",
                "alpha:hooks_vs_herdr",
                ":pipeline_stalled"
            ]
        );
    }

    // health.test.ts: glyphView
    #[test]
    fn glyph_view_is_one_pass_tone_title_and_count() {
        assert_eq!(glyph_view(&[sev(Severity::Info)]), None);
        let bad = HealthFinding {
            check_id: "x".into(),
            message: "bad".into(),
            ..sev(Severity::Error)
        };
        assert_eq!(
            glyph_view(&[finding(), bad]),
            Some(GlyphView {
                tone: GlyphTone::Error,
                title: "bad\n(+1 more)".into(),
                count: 2,
            })
        );
    }

    // HealthGlyph.test.tsx: the logic behind the rendered glyph (class, label, title).
    fn glyph_fixture() -> HealthFinding {
        HealthFinding {
            message: "first message".into(),
            occurrences: 2,
            ..finding()
        }
    }

    #[test]
    fn health_glyph_renders_nothing_for_info_or_no_findings() {
        assert_eq!(glyph_view(&[]), None);
        assert_eq!(glyph_view(&[sev(Severity::Info)]), None);
    }

    #[test]
    fn health_glyph_is_amber_for_warn_with_the_issue_count() {
        let v = glyph_view(&[glyph_fixture()]).unwrap();
        assert_eq!(v.tone, GlyphTone::Warn);
        assert_eq!(glyph_label(v.count), "Health: 1 issue");
        assert_eq!(v.title, "first message");
    }

    #[test]
    fn health_glyph_is_red_for_error_with_plus_n_more() {
        let err = HealthFinding {
            check_id: "hooks_missing".into(),
            severity: Severity::Error,
            message: "the error".into(),
            last_seen: 1,
            ..glyph_fixture()
        };
        let v = glyph_view(&[glyph_fixture(), err]).unwrap();
        assert_eq!(v.tone, GlyphTone::Error);
        assert_eq!(glyph_label(v.count), "Health: 2 issues");
        assert_eq!(v.title, "the error\n(+1 more)");
    }

    #[test]
    fn t0_is_the_ts_fixture_instant() {
        assert_eq!(
            keitora_surfaces::format::parse_utc(Some("2026-01-01T10:00:00Z")),
            Some(T0)
        );
    }

    #[test]
    fn the_index_scopes_exactly_like_scope_findings() {
        let mk = |project: &str, worktree: &str, cleared: bool, id: &str| HealthFinding {
            project: project.into(),
            worktree: worktree.into(),
            check_id: id.into(),
            cleared_at: cleared.then_some(T0),
            ..finding()
        };
        let all = vec![
            mk("proj", "bravo", false, "a"),
            mk("proj", "alpha", false, "b"),
            mk("proj", "bravo", true, "c"),
            mk("other-proj", "bravo", false, "d"),
            mk("proj", "bravo", false, "e"),
        ];
        let index = HealthIndex::new(&all);
        for project in ["proj", "other-proj", "my-game"] {
            for wt in [None, Some("alpha"), Some("bravo"), Some("charlie")] {
                assert_eq!(
                    index.scoped(project, wt),
                    scope_findings(&all, project, wt).as_slice(),
                    "{project} {wt:?}"
                );
            }
        }
    }
    // health.test.ts: groupFindings
    #[test]
    fn groups_by_project_app_first_then_worktree_project_level_first() {
        let f = |project: &str, worktree: &str, check: &str, severity| HealthFinding {
            project: project.into(),
            worktree: worktree.into(),
            check_id: check.into(),
            severity,
            ..finding()
        };
        let groups = group_findings(&[
            f("proj", "bravo", "hooks_vs_herdr", Severity::Warn),
            f("proj", "alpha", "x", Severity::Info),
            f("proj", "alpha", "y", Severity::Error),
            f("proj", "", "pipeline_stalled", Severity::Warn),
            f("", "", "herdr_link", Severity::Warn),
            f("my-game", "main", "hooks_vs_herdr", Severity::Warn),
        ]);
        let projects: Vec<_> = groups.iter().map(|g| g.project.as_str()).collect();
        assert_eq!(projects, ["", "my-game", "proj"]);
        let proj = &groups[2];
        let wts: Vec<_> = proj.worktrees.iter().map(|w| w.worktree.as_str()).collect();
        assert_eq!(wts, ["", "alpha", "bravo"]);
        let checks: Vec<_> = proj.worktrees[1]
            .findings
            .iter()
            .map(|f| f.check_id.as_str())
            .collect();
        assert_eq!(checks, ["y", "x"]);
    }

    #[test]
    fn labels_the_app_project_and_worktree_groups() {
        assert_eq!(project_label(""), "app");
        assert_eq!(project_label("proj"), "proj");
        assert_eq!(worktree_label(""), "project");
        assert_eq!(worktree_label("alpha"), "@alpha");
    }

    // health.test.ts: statusJson
    #[test]
    fn status_json_copies_the_active_findings_in_the_clis_shape() {
        let json = status_json(&[
            HealthFinding {
                remedy: "reinstalled hooks".into(),
                remedy_at: Some(T0),
                ..finding()
            },
            HealthFinding {
                check_id: "gone".into(),
                cleared_at: Some(T0),
                ..finding()
            },
        ]);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "findings": [{
                    "project": "proj",
                    "worktree": "bravo",
                    "check_id": "hooks_vs_herdr",
                    "severity": "warn",
                    "message": "@bravo: herdr sees a codex agent (idle) but its hooks have not reported",
                    "first_seen": "2026-01-01T10:00:00Z",
                    "last_seen": "2026-01-01T10:01:00Z",
                    "occurrences": 1,
                    "remedy": "reinstalled hooks"
                }]
            })
        );
        // Pretty with a two-space indent, keys in the CLI's order.
        assert!(json.starts_with(
            "{\n  \"findings\": [\n    {\n      \"project\": \"proj\",\n      \"worktree\""
        ));
        assert!(json.find("\"occurrences\"").unwrap() < json.find("\"remedy\"").unwrap());
    }

    #[test]
    fn status_json_floors_to_whole_seconds() {
        let json = status_json(&[HealthFinding {
            first_seen: T0 + 999,
            ..finding()
        }]);
        assert!(json.contains("\"first_seen\": \"2026-01-01T10:00:00Z\""));
    }

    // health.test.ts: ageText
    #[test]
    fn age_text_steps_from_seconds_to_minutes_to_hours() {
        assert_eq!(age_text(119_999), "119s");
        assert_eq!(age_text(120_000), "2m");
        assert_eq!(age_text(7_200_000), "2h");
        assert_eq!(age_text(-1), "0s");
    }

    #[test]
    fn clock_text_is_local_hh_mm_ss() {
        assert_eq!(clock_text(T0, 0), "10:00:00");
        assert_eq!(clock_text(T0 + 61_500, 0), "10:01:01");
        assert_eq!(clock_text(T0, 120), "12:00:00");
        assert_eq!(clock_text(T0, -11 * 60), "23:00:00");
    }
}
