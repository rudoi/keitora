//! Worktree activity as the rail renders it (`src/lib/activity.ts`).

use keitora_surfaces::types::{WorkflowState, WorktreeActivity};

/// JS `Math.round`: halves round toward +∞.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// The PR number in the first `/pull/<digits>` of `url`.
fn pull_number(url: &str) -> Option<&str> {
    let mut rest = url;
    while let Some(i) = rest.find("/pull/") {
        let after = &rest[i + "/pull/".len()..];
        let n = after.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 {
            return Some(&after[..n]);
        }
        rest = &rest[i + 1..];
    }
    None
}

/// Compact chip text for a workflow stage, underscores shown as spaces: `complete` alone,
/// `review gate · PR #42` for a review gate with a pull URL, `implementing · 4/7` with
/// known progress, else the stage name.
pub fn stage_chip_text(w: &WorkflowState) -> String {
    let label = w.stage.replace('_', " ");
    if w.stage == "complete" {
        return label;
    }
    if w.stage == "review_gate" {
        if let Some(n) = w.pr_url.as_deref().and_then(pull_number) {
            return format!("{label} · PR #{n}");
        }
    }
    if let (Some(done), Some(total)) = (w.done, w.total) {
        if total > 0 {
            return format!("{label} · {done}/{total}");
        }
    }
    label
}

/// The stage chip's tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StageTone {
    Default,
    Warn,
    Stale,
    Gate,
    Done,
    /// No workflow: the chip isn't rendered.
    None,
}

/// The stage chip's tone: review gate, then complete, then stale, then unreadable or a
/// branch mismatch (warn), else the default.
pub fn stage_chip_tone(w: Option<&WorkflowState>) -> StageTone {
    let Some(w) = w else {
        return StageTone::None;
    };
    if w.stage == "review_gate" {
        return StageTone::Gate;
    }
    if w.stage == "complete" {
        return StageTone::Done;
    }
    if w.stale {
        return StageTone::Stale;
    }
    if w.unreadable || w.branch_mismatch {
        return StageTone::Warn;
    }
    StageTone::Default
}

/// An ETA in seconds as `~45s`, `~4m`, `~2h 5m`; `None` when hidden or invalid.
pub fn format_eta(secs: Option<f64>) -> Option<String> {
    let secs = secs.filter(|s| s.is_finite() && *s >= 0.0)?;
    if secs < 60.0 {
        return Some(format!("~{}s", js_round(secs)));
    }
    if secs < 3600.0 {
        return Some(format!("~{}m", js_round(secs / 60.0)));
    }
    let h = (secs / 3600.0).floor();
    let m = js_round((secs % 3600.0) / 60.0);
    Some(format!("~{h}h {m}m"))
}

/// `12/340 actions`, or `—/— actions` when the total is unknown.
pub fn format_actions(done: u32, total: u32) -> String {
    if total > 0 {
        format!("{done}/{total} actions")
    } else {
        "—/— actions".to_string()
    }
}

/// Whether a lane shows its build bar: whenever a build is present.
pub fn show_build_bar(act: Option<&WorktreeActivity>) -> bool {
    act.is_some_and(|a| a.build.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::types::{BuildProgress, BuildState};

    fn wf() -> WorkflowState {
        WorkflowState {
            stage: "implementing".into(),
            stage_ordinal: Some(7),
            stage_total: 12,
            stage_detail: None,
            work_number: None,
            branch: None,
            branch_mismatch: false,
            done: None,
            total: None,
            pr_url: None,
            complexity: None,
            file_mtime: 0,
            stale: false,
            unreadable: false,
        }
    }

    fn stage(s: &str) -> WorkflowState {
        WorkflowState {
            stage: s.into(),
            ..wf()
        }
    }

    fn progress(s: &str, done: Option<u32>, total: Option<u32>) -> WorkflowState {
        WorkflowState {
            done,
            total,
            ..stage(s)
        }
    }

    #[test]
    fn chip_shows_done_total_when_both_present() {
        assert_eq!(
            stage_chip_text(&progress("implementing", Some(4), Some(7))),
            "implementing · 4/7"
        );
    }

    #[test]
    fn chip_omits_progress_when_total_is_zero_or_missing() {
        assert_eq!(stage_chip_text(&progress("plan", Some(0), Some(0))), "plan");
        assert_eq!(stage_chip_text(&progress("refine", None, None)), "refine");
    }

    #[test]
    fn chip_shows_the_pr_number_for_a_review_gate() {
        let w = WorkflowState {
            pr_url: Some("https://github.com/o/r/pull/42".into()),
            ..stage("review_gate")
        };
        assert_eq!(stage_chip_text(&w), "review gate · PR #42");
    }

    #[test]
    fn review_gate_without_a_pr_url_falls_back() {
        assert_eq!(stage_chip_text(&stage("review_gate")), "review gate");
        assert_eq!(
            stage_chip_text(&progress("review_gate", Some(7), Some(7))),
            "review gate · 7/7"
        );
    }

    #[test]
    fn chip_keeps_an_unknown_stage_verbatim() {
        let w = WorkflowState {
            stage_ordinal: None,
            ..stage("rescoped")
        };
        assert_eq!(stage_chip_text(&w), "rescoped");
    }

    #[test]
    fn chip_shows_a_stale_stage_verbatim() {
        let w = WorkflowState {
            stale: true,
            ..stage("plan")
        };
        assert_eq!(stage_chip_text(&w), "plan");
    }

    #[test]
    fn chip_drops_the_fraction_for_complete() {
        assert_eq!(
            stage_chip_text(&progress("complete", Some(18), Some(19))),
            "complete"
        );
        assert_eq!(
            stage_chip_text(&progress("complete", Some(19), Some(19))),
            "complete"
        );
    }

    #[test]
    fn tone_maps_complete_to_done_over_staleness() {
        assert_eq!(stage_chip_tone(Some(&stage("complete"))), StageTone::Done);
        let w = WorkflowState {
            stale: true,
            ..stage("complete")
        };
        assert_eq!(stage_chip_tone(Some(&w)), StageTone::Done);
    }

    #[test]
    fn tone_maps_stages_and_flags() {
        assert_eq!(stage_chip_tone(None), StageTone::None);
        assert_eq!(
            stage_chip_tone(Some(&stage("review_gate"))),
            StageTone::Gate
        );
        let stale = WorkflowState {
            stale: true,
            ..stage("implementing")
        };
        assert_eq!(stage_chip_tone(Some(&stale)), StageTone::Stale);
        let unreadable = WorkflowState {
            unreadable: true,
            ..stage("implementing")
        };
        assert_eq!(stage_chip_tone(Some(&unreadable)), StageTone::Warn);
        let mismatch = WorkflowState {
            branch_mismatch: true,
            ..stage("implementing")
        };
        assert_eq!(stage_chip_tone(Some(&mismatch)), StageTone::Warn);
        assert_eq!(
            stage_chip_tone(Some(&stage("implementing"))),
            StageTone::Default
        );
    }

    #[test]
    fn tone_gives_review_gate_precedence_over_staleness() {
        let w = WorkflowState {
            stale: true,
            ..stage("review_gate")
        };
        assert_eq!(stage_chip_tone(Some(&w)), StageTone::Gate);
    }

    #[test]
    fn tone_gives_staleness_precedence_over_warn() {
        let w = WorkflowState {
            stale: true,
            unreadable: true,
            ..stage("implementing")
        };
        assert_eq!(stage_chip_tone(Some(&w)), StageTone::Stale);
    }

    #[test]
    fn eta_formats_and_hides() {
        assert_eq!(format_eta(None), None);
        assert_eq!(format_eta(Some(-5.0)), None);
        assert_eq!(format_eta(Some(0.0)).as_deref(), Some("~0s"));
        assert_eq!(format_eta(Some(59.0)).as_deref(), Some("~59s"));
        assert_eq!(format_eta(Some(60.0)).as_deref(), Some("~1m"));
        assert_eq!(format_eta(Some(3599.0)).as_deref(), Some("~60m"));
        assert_eq!(format_eta(Some(3600.0)).as_deref(), Some("~1h 0m"));
        assert_eq!(format_eta(Some(7260.0)).as_deref(), Some("~2h 1m"));
    }

    #[test]
    fn actions_format_done_total_or_unknown() {
        assert_eq!(format_actions(12, 340), "12/340 actions");
        assert_eq!(format_actions(0, 0), "—/— actions");
    }

    #[test]
    fn build_bar_shows_whenever_a_build_is_present() {
        let build = BuildProgress {
            adapter: "ubt".into(),
            label: "UBT · Compile".into(),
            done: 1,
            total: 2,
            phase: None,
            state: BuildState::Running,
            started_at: 0,
            eta_secs: None,
            percent: 50,
            message: None,
        };
        let act = |b: Option<BuildProgress>| WorktreeActivity {
            build: b,
            ..WorktreeActivity::new("p", "a")
        };
        assert!(!show_build_bar(None));
        assert!(!show_build_bar(Some(&act(None))));
        assert!(show_build_bar(Some(&act(Some(build.clone())))));
        let ok = BuildProgress {
            state: BuildState::Succeeded,
            ..build.clone()
        };
        assert!(show_build_bar(Some(&act(Some(ok)))));
        let failed = BuildProgress {
            state: BuildState::Failed,
            ..build
        };
        assert!(show_build_bar(Some(&act(Some(failed)))));
    }
}
