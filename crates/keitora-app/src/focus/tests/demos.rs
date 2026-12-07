//! The `--demo` setups run headless on the shell, a test per demo: each runs its phases
//! (with the executor run between them, as the screenshot settles) and lands the surface
//! its screenshot is for.

use crate::demo;
use crate::demo::Demo;
use crate::perf_overlay::PerfOverlay;
use keitora_demo::SCRIPT_STEP;

use super::*;

/// Parse `name` and run its phases on a fresh `normal` shell.
fn run(cx: &mut TestAppContext, name: &str) -> Rig {
    let d = Demo::parse(name).unwrap();
    let r = open(cx, "normal");
    demo::seed(d, &r.mock);
    cx.run_until_parked();
    r.settle(cx);
    let shell = r.shell.clone();
    let acted = r.win(cx, |w, cx| demo::act(d, &shell, w, cx));
    acted.unwrap();
    cx.run_until_parked();
    r.settle(cx);
    demo::advance(d, &r.mock);
    cx.run_until_parked();
    r.settle(cx);
    if demo::samples(d) {
        assert!(demo::sampler_ready(&r.mock), "the lease subscribed");
        demo::sample(&r.mock);
        cx.run_until_parked();
        r.settle(cx);
    }
    let arranged = cx.update(|cx| demo::arrange(d, &shell, cx));
    arranged.unwrap();
    cx.run_until_parked();
    r.settle(cx);
    r
}

impl Rig {
    fn text_under(&self, cx: &mut TestAppContext, id: &'static str) -> String {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w)
                .iter()
                .filter(|t| t.path().contains(&id.into()))
                .map(|t| t.text().to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
    }

    pub(super) fn bounds(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
    ) -> gpui::Bounds<gpui::Pixels> {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(id).bounds()
        })
    }

    fn top(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> f32 {
        f32::from(self.bounds(cx, id).top())
    }

    fn perf(&self, cx: &mut TestAppContext) -> Entity<PerfOverlay> {
        cx.read(|cx| self.shell.read(cx).perf_overlay().cloned())
            .expect("the perf overlay is open")
    }
}

fn has(texts: &[String], want: &str) -> bool {
    texts.iter().any(|t| t.contains(want))
}

/// `banner:update`: the offered release shows.
#[gpui::test]
fn banner_update(cx: &mut TestAppContext) {
    let r = run(cx, "banner:update");
    assert!(r.exists(cx, ids::UPDATE_BANNER));
    assert!(r
        .text_under(cx, ids::UPDATE_TEXT)
        .contains(demo::UPDATE_VERSION));
    assert!(!r.exists(cx, ids::UPDATE_SPINNER));
}

/// `banner:update-busy`: the download is held at half, with the spinner.
#[gpui::test]
fn banner_update_busy(cx: &mut TestAppContext) {
    let r = run(cx, "banner:update-busy");
    assert!(r.exists(cx, ids::UPDATE_SPINNER));
    let texts = r.texts(cx);
    assert!(has(&texts, "50%"), "{texts:?}");
    assert!(cx.read(|cx| crate::updates::store(cx).read(cx).state().installing));
}

/// `banner:update-error`: the failed install shows its error and Retry.
#[gpui::test]
fn banner_update_error(cx: &mut TestAppContext) {
    let r = run(cx, "banner:update-error");
    assert!(r.exists(cx, ids::UPDATE_BANNER));
    let state = cx.read(|cx| crate::updates::store(cx).read(cx).state().clone());
    assert!(!state.installing && state.error.is_some(), "{state:?}");
    assert!(r.text_under(cx, ids::UPDATE_INSTALL).contains("Retry"));
}

/// `banner:agent`: Claude's update row.
#[gpui::test]
fn banner_agent(cx: &mut TestAppContext) {
    let r = run(cx, "banner:agent");
    let texts = r.texts(cx);
    assert!(
        has(&texts, "Claude 2.1.0 is available (you have 2.0.9)"),
        "{texts:?}"
    );
}

/// `banner:agent-guidance`: Codex's row with the command to copy.
#[gpui::test]
fn banner_agent_guidance(cx: &mut TestAppContext) {
    let r = run(cx, "banner:agent-guidance");
    let texts = r.texts(cx);
    assert!(has(&texts, "npm install -g codex@latest"), "{texts:?}");
}

/// `banner:agent-outcome`: the outcome row after Claude's update run.
#[gpui::test]
fn banner_agent_outcome(cx: &mut TestAppContext) {
    let r = run(cx, "banner:agent-outcome");
    assert!(r.exists(cx, ids::AGENT_OUTCOME));
    assert!(r.text_under(cx, ids::AGENT_OUTCOME_TEXT).contains("2.1.0"));
}

/// `banner:recovery`: resuming, one of three.
#[gpui::test]
fn banner_recovery(cx: &mut TestAppContext) {
    let r = run(cx, "banner:recovery");
    assert!(r.exists(cx, ids::RECOVERY_SPINNER));
    assert_eq!(r.text_under(cx, ids::RECOVERY_COUNT), "1 / 3");
    assert!(r
        .text_under(cx, ids::RECOVERY_TEXT)
        .contains("herdr server exited"));
}

/// `banner:recovery-paused`: the solid style and a resume button.
#[gpui::test]
fn banner_recovery_paused(cx: &mut TestAppContext) {
    let r = run(cx, "banner:recovery-paused");
    assert!(r.exists(cx, ids::RECOVERY_RESUME));
    let style = cx.read(|cx| {
        let banners = r.shell.read(cx).banners().clone();
        banners.read(cx).recovery_style(cx)
    });
    let paused =
        cx.read(|cx| crate::banners::recovery_style(true, crate::theme::RailTheme::of(cx)));
    assert_eq!(style, Some(paused));
}

/// `banner:recovery-headroom`: waiting for memory, with a resume button.
#[gpui::test]
fn banner_recovery_headroom(cx: &mut TestAppContext) {
    let r = run(cx, "banner:recovery-headroom");
    assert!(r.exists(cx, ids::RECOVERY_RESUME));
    assert!(r
        .text_under(cx, ids::RECOVERY_TEXT)
        .contains("memory headroom"));
}

/// `banner:stack`: recovery above the app update, and the agent row hidden under it.
#[gpui::test]
fn banner_stack(cx: &mut TestAppContext) {
    let r = run(cx, "banner:stack");
    assert!(r.top(cx, ids::RECOVERY_BANNER) < r.top(cx, ids::UPDATE_BANNER));
    let texts = r.texts(cx);
    assert!(!has(&texts, "Claude 2.1.0 is available"), "{texts:?}");
}

/// A cached view lays out at the height the shell gives it, not at its content: the stack
/// measures its strips, so they push the body down by their height (none painted under the
/// body), and dismissing the banner brings the body back up.
#[gpui::test]
fn the_strips_push_the_body_down_and_dismissing_brings_it_back(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let rest = r.top(cx, ids::pane(MAIN));
    r.mock
        .set_update_available(demo::UPDATE_VERSION, demo::UPDATE_URL);
    cx.run_until_parked();
    r.settle(cx);
    let update = r.bounds(cx, ids::UPDATE_BANNER);
    let height = f32::from(update.size.height);
    assert!(height > 0.);
    let pushed = r.top(cx, ids::pane(MAIN));
    assert!(
        (pushed - rest - height).abs() < 0.5,
        "the body moved by the strip's height: {rest} -> {pushed}, strip {height}"
    );
    r.click(cx, ids::UPDATE_DISMISS);
    assert_eq!(
        r.top(cx, ids::pane(MAIN)),
        rest,
        "an empty stack takes no height"
    );
}

/// Several strips stack in order and the body starts under the last.
#[gpui::test]
fn stacked_strips_all_sit_above_the_body(cx: &mut TestAppContext) {
    let r = run(cx, "banner:stack");
    let recovery = r.bounds(cx, ids::RECOVERY_BANNER);
    let update = r.bounds(cx, ids::UPDATE_BANNER);
    assert_eq!(recovery.bottom(), update.top(), "the strips stack");
    let body = r.top(cx, ids::pane(MAIN));
    assert!(
        body >= f32::from(update.bottom()),
        "{body} under {:?}",
        update.bottom()
    );
}

/// `perf:open`: the overlay with a full sparkline's history.
#[gpui::test]
fn perf_open(cx: &mut TestAppContext) {
    let r = run(cx, "perf:open");
    assert!(r.exists(cx, ids::PERF_OVERLAY));
    let perf = r.perf(cx);
    let samples = cx.read(|cx| {
        let snap = perf.read(cx).snapshot().cloned().expect("sampled");
        snap.rows.iter().map(|row| row.history.cpu.len()).min()
    });
    // Every row's sparkline fills its cell: all `HISTORY_LEN` slots hold a sample.
    assert_eq!(samples, Some(keitora_surfaces::perf::HISTORY_LEN));
}

/// `perf:expanded`: the second project collapsed to its count, Other's processes and a
/// worktree's (with the `inferred` badge) shown.
#[gpui::test]
fn perf_expanded(cx: &mut TestAppContext) {
    let r = run(cx, "perf:expanded");
    let texts = r.texts(cx);
    for p in ["system", "browser", "indexer", "inferred"] {
        assert!(texts.iter().any(|t| t == p), "{p}: {texts:?}");
    }
    let perf = r.perf(cx);
    let second = cx.read(|cx| {
        let p = perf.read(cx);
        let snap = p.snapshot().unwrap();
        crate::perf_overlay::view::build_perf_view(&snap.rows, p.sort()).groups[1]
            .project
            .key
            .clone()
    });
    assert!(r.exists(cx, ids::perf_count(&second)));
}

/// `help:open`: the card, holding the keyboard (opened from the focused rail).
#[gpui::test]
fn help_open(cx: &mut TestAppContext) {
    let r = run(cx, "help:open");
    assert!(r.exists(cx, ids::HELP_CARD));
    let help = cx
        .read(|cx| r.shell.read(cx).help_overlay().cloned())
        .unwrap();
    assert!(r.win(cx, |w, cx| help.read(cx).focus_handle().is_focused(w)));
    // The sampler, the lease and the script driver stay idle under the help.
    r.timer.advance(SCRIPT_STEP);
    assert!(!r.mock.scripts_active());
}

// ── The pane overlays ────────────────────────────────────────────────────────

/// `overlay:drive`: a driven pane with nothing pending (Take over disabled).
#[gpui::test]
fn overlay_drive(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:drive");
    assert!(r.exists(cx, ids::pane_drive_banner("my-game/alpha")));
    let texts = r.texts(cx);
    assert!(
        has(&texts, "Driven by bravo — what you type here"),
        "{texts:?}"
    );
    assert!(!has(&texts, "is deciding"));
}

/// `overlay:drive-deciding`: the fixture's two pending prompts.
#[gpui::test]
fn overlay_drive_deciding(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:drive-deciding");
    let texts = r.texts(cx);
    assert!(has(&texts, "bravo is deciding: Bash"), "{texts:?}");
    assert!(has(&texts, "(+1 more)"));
}

/// `overlay:drive-paused`: paused, with Resume and the took-over note.
#[gpui::test]
fn overlay_drive_paused(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:drive-paused");
    let texts = r.texts(cx);
    assert!(has(&texts, "Driven by bravo (paused)"), "{texts:?}");
    assert!(has(&texts, "Took over from charlie."));
    assert!(r.exists(cx, ids::pane_drive_button("my-game/alpha", "resume")));
}

/// `overlay:drive-escalated`: the escalation reason in the waiting colours.
#[gpui::test]
fn overlay_drive_escalated(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:drive-escalated");
    let texts = r.texts(cx);
    assert!(
        has(&texts, "bravo escalated: needs prod credentials"),
        "{texts:?}"
    );
}

/// `overlay:update-prompt`: the prompt hint over `main`.
#[gpui::test]
fn overlay_update_prompt(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:update-prompt");
    assert!(r.exists(cx, ids::pane_update_hint(MAIN)));
    assert!(has(&r.texts(cx), "Claude is asking to update"));
}

/// `overlay:update-restart`: the restart notice over `bravo`.
#[gpui::test]
fn overlay_update_restart(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:update-restart");
    assert!(r.exists(cx, ids::pane_update_hint("my-game/bravo")));
    assert!(has(&r.texts(cx), "restart to use Claude"));
}

/// `overlay:transfer`: an import held at its importing phase, with Cancel.
#[gpui::test]
fn overlay_transfer(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:transfer");
    let texts = r.texts(cx);
    for t in [
        "Transferring to Codex…",
        "Importing the conversation…",
        "Imported 12 of 40 turns",
        "Cancel",
    ] {
        assert!(has(&texts, t), "{t}: {texts:?}");
    }
}

/// `overlay:transfer-restarting`: the import done, Codex starting.
#[gpui::test]
fn overlay_transfer_restarting(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:transfer-restarting");
    assert!(has(&r.texts(cx), "Starting Codex…"), "{:?}", r.texts(cx));
}

/// `overlay:switching`: a switch waiting for the backend.
#[gpui::test]
fn overlay_switching(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:switching");
    assert!(has(&r.texts(cx), "Switching to Antigravity…"));
}

/// `overlay:stack`: the deciding banner with the prompt hint under it.
#[gpui::test]
fn overlay_stack(cx: &mut TestAppContext) {
    let r = run(cx, "overlay:stack");
    assert!(r.exists(cx, ids::pane_drive_banner("my-game/alpha")));
    assert!(r.exists(cx, ids::pane_update_hint("my-game/alpha")));
    assert!(
        r.top(cx, ids::pane_update_hint("my-game/alpha"))
            > r.top(cx, ids::pane_drive_banner("my-game/alpha"))
    );
}

/// `keys:rail`: the keyboard on the first group's toggle, in keyboard mode (its ring shows).
#[gpui::test]
fn the_rail_keys_demo_puts_the_keyboard_on_the_first_toggle(cx: &mut TestAppContext) {
    let r = run(cx, "keys:rail");
    let toggle = cx.read(|cx| {
        let rail = r.rail.read(cx);
        let first = rail.model().read(cx).store().props()[0].group.key.clone();
        rail.group(&first).unwrap().read(cx).toggle_focus().clone()
    });
    assert!(r.win(cx, |w, _| toggle.is_focused(w)
        && w.last_input_was_keyboard()));
}

/// `keys:transfer`: the transfer overlay's Cancel has the keyboard, in keyboard mode.
#[gpui::test]
fn the_transfer_keys_demo_puts_the_keyboard_on_cancel(cx: &mut TestAppContext) {
    let r = run(cx, "keys:transfer");
    assert!(r.exists(cx, ids::pane_transfer_cancel(MAIN)));
    let overlays = cx
        .read(|cx| r.shell.read(cx).overlay_on(MAIN).cloned())
        .expect("the overlays show");
    assert!(r.win(cx, |w, cx| overlays.read(cx).cancel_focused(w)
        && w.last_input_was_keyboard()));
}

/// `keys:toast`: the raised toast's action has the keyboard, in keyboard mode.
#[gpui::test]
fn the_toast_keys_demo_puts_the_keyboard_on_the_toast(cx: &mut TestAppContext) {
    use crate::toast::{Element, Region};
    let r = run(cx, "keys:toast");
    assert!(r.exists(cx, ids::TOAST_NOTICE_ACTION));
    let action = cx.update(|cx| {
        crate::toast::layer(cx)
            .read(cx)
            .stop(Region::Notices, Element::Action)
            .clone()
    });
    assert!(r.win(cx, |w, _| action.is_focused(w)
        && w.last_input_was_keyboard()));
}

/// `keys:update`: the update banner's Release notes (where F6 lands in the banners) has the
/// keyboard, in keyboard mode.
#[gpui::test]
fn the_update_keys_demo_puts_the_keyboard_on_the_banner(cx: &mut TestAppContext) {
    let r = run(cx, "keys:update");
    assert!(r.exists(cx, ids::UPDATE_BANNER));
    let notes = cx
        .read(|cx| r.shell.read(cx).banners().read(cx).stop(ids::UPDATE_NOTES))
        .expect("the notes' stop");
    assert!(r.win(cx, |w, _| notes.is_focused(w)
        && w.last_input_was_keyboard()));
}
