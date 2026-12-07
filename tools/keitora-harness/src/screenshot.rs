//! Offscreen screenshots: once the initial load is applied, resize the hidden window, wait
//! for the platform to report the resize (no fixed sleep), then draw it and
//! read the frame back with `render_to_image` (GPUI's test-support API; on Windows the
//! DirectX renderer copies its target into a staging texture, so the window is never
//! shown), write a PNG and quit. Nothing ticks in this mode, so the frame is frozen.
//!
//! With a drag demo, the second group's header is picked up and dragged, through real
//! pointer events, to just above the last group before the frame is read: the dimmed
//! group, the drop line and the lifted copy all show.
//!
//! The focus view settles first: the shown pane is measured over two frames, then opens
//! on the mock and attaches. A hidden window gets no frame callbacks, so the capture
//! redraws (bypassing the view caches) a frame at a time until the pane is settled. A
//! pane demo then ends the pane's shell or zooms the font, and it settles again.
//!
//! A board demo (`--view board`) picks the first Open card up and holds it over an idle
//! row through real pointer events (the lifted copy and every lane's chip), opens a
//! card's "Dispatch to…" menu, or opens the tag filter with a tag selected.
//!
//! A `--demo` puts a banner or overlay into its state once the focus view settled, in the
//! phases `demo` lays out, settling after each.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use futures::channel::oneshot;
use futures::FutureExt;
use gpui_kit::{
    point, px, size, AnyWindowHandle, App, AppContext, Entity, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point,
};
use image::imageops::FilterType;
use image::RgbaImage;

use crate::cli::{BoardDemo, DialogDemo, DiffDemo, PaneDemo, PulsePose, ToastDemo};
use crate::scripted;
use keitora_app::boot::{Scenario, ScenarioCtx, TickPolicy};
use keitora_app::harness::demo;
use keitora_app::harness::demo::Demo;
use keitora_app::harness::drag::scripted_path;
use keitora_app::harness::focus::pane::TerminalPane;
use keitora_app::harness::focus::FocusShell;
use keitora_app::harness::model::AppModel;
use keitora_app::harness::rail::RailView;
use keitora_app::harness::toast::{self, Handlers, Region, Toast};
use keitora_demo::Demo as DemoWorld;
use keitora_surfaces::SettingsSection;
use keitora_terminal::font_size::FontZoom;

static EXIT: AtomicI32 = AtomicI32::new(0);

/// How long to wait for the window's resize before capturing regardless.
const RESIZE_TIMEOUT: Duration = Duration::from_secs(2);

/// The most frames the focus view gets to settle.
const SETTLE_FRAMES: u32 = 120;

/// How long a perf demo waits for the lease's subscribe before sampling regardless.
const SAMPLER_TIMEOUT: Duration = Duration::from_secs(2);

/// What to capture.
pub struct Shot {
    pub path: PathBuf,
    /// The window's logical size.
    pub logical: (f32, f32),
    pub drag_demo: bool,
    /// The focus view, when it is the window's root.
    pub shell: Option<Entity<FocusShell>>,
    pub pane_demo: Option<PaneDemo>,
    pub board_demo: Option<BoardDemo>,
    pub toast_demo: Option<ToastDemo>,
    pub diff_demo: Option<DiffDemo>,
    pub dialog_demo: Option<DialogDemo>,
    /// The settings drawer, open at this section.
    pub settings_demo: Option<SettingsSection>,
    /// Scroll the drawer to this section.
    pub settings_scroll: Option<keitora_app::harness::settings::SettingsScroll>,
    pub demo: Option<Demo>,
    /// The run's mock backend, whose hooks a `demo` drives.
    pub backend: DemoWorld,
}

/// Redraw (bypassing the caches) a frame at a time until the focus view is settled on
/// two frames in a row, with the executor run between them, so queued pane events
/// (a demo's exit, say) have landed.
async fn settle(handle: AnyWindowHandle, shell: &Entity<FocusShell>, cx: &mut gpui_kit::AsyncApp) {
    let mut streak = 0;
    for _ in 0..SETTLE_FRAMES {
        cx.background_executor()
            .timer(Duration::from_millis(16))
            .await;
        let done = cx.update_window(handle, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            shell.read(cx).settled(cx)
        });
        streak = if done.unwrap_or(true) { streak + 1 } else { 0 };
        if streak >= 2 {
            return;
        }
    }
    eprintln!("keitora-harness: the stage did not settle; capturing anyway");
}

/// Script the shown pane into the demo's state.
fn pane_demo(shell: &Entity<FocusShell>, demo: PaneDemo, cx: &mut App) {
    match demo {
        PaneDemo::Ended => {
            let s = shell.read(cx);
            let lane = s.target().lane.as_ref().map(|l| l.key.clone());
            if let (Some(mock), Some(lane)) = (s.mock().cloned(), lane) {
                mock.exit(&lane);
            } else {
                fail("the ended demo needs a shown lane on the mock".into());
            }
        }
        PaneDemo::Zoom => shell.update(cx, |s, cx| {
            for _ in 0..3 {
                s.zoom(FontZoom::In, cx);
            }
        }),
        PaneDemo::Selection => {
            if let Err(e) = select_demo(shell, cx) {
                fail(e);
            }
        }
        PaneDemo::Link => {
            if let Err(e) = link_demo(shell, cx) {
                fail(e);
            }
        }
        PaneDemo::Search => {
            let s = shell.read(cx);
            let lane = s.target().lane.as_ref().map(|l| l.key.clone());
            let (Some(mock), Some(lane)) = (s.mock().cloned(), lane) else {
                return fail("the search demo needs a shown lane on the mock".into());
            };
            // A marker deep enough in history that the jump has to scroll.
            let filler: Vec<String> = (1..=60).map(|i| format!("build step {i} ok")).collect();
            let mut lines = vec!["warning: deprecated call in MyPlayerController.cpp".to_string()];
            lines.extend(filler);
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            mock.push_output(&lane, &refs);
            SEARCH_PENDING.store(true, Ordering::SeqCst);
        }
    }
}

/// The search demo printed its output and still has to search once it lands.
static SEARCH_PENDING: AtomicBool = AtomicBool::new(false);

/// What the search demo types.
const DEMO_QUERY: &str = "deprecated";

/// How long the search demo gives the debounce, the jump and its settle.
const SEARCH_WAIT: Duration = Duration::from_millis(1200);

/// The URL the link demo prints and hovers.
const DEMO_LINK: &str = "https://example.com/docs/terminal-links";

fn shown_pane(shell: &Entity<FocusShell>, cx: &App) -> Result<Entity<TerminalPane>, String> {
    shell
        .read(cx)
        .visible_pane()
        .cloned()
        .ok_or_else(|| "the demo needs a shown pane".into())
}

fn press(at: Point<Pixels>, clicks: usize) -> MouseDownEvent {
    MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::default(),
        click_count: clicks,
        first_mouse: false,
    }
}

/// Drag a selection over the demo output, through the pane's pointer path, from the
/// first prompt line into the status (clear of its file links), released.
fn select_demo(shell: &Entity<FocusShell>, cx: &mut App) -> Result<(), String> {
    let pane = shown_pane(shell, cx)?;
    pane.update(cx, |p, cx| {
        let cell = |p: &TerminalPane, col: usize, row: usize| {
            p.cell_center(col, row)
                .map(|c| point(c.x - px(3.8), c.y))
                .ok_or("the pane is not laid out")
        };
        let (from, to) = (cell(p, 0, 2)?, cell(p, 19, 4)?);
        p.pointer_down(&press(from, 1), cx);
        let held = MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        };
        p.pointer_move(&held, true, cx);
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: to,
            modifiers: Modifiers::default(),
            click_count: 1,
        };
        p.pointer_up(&up, true, cx);
        Ok(())
    })
}

/// Print a line with a web link and hover it: the underline and the tooltip show.
fn link_demo(shell: &Entity<FocusShell>, cx: &mut App) -> Result<(), String> {
    let s = shell.read(cx);
    let lane = s.target().lane.as_ref().map(|l| l.key.clone());
    let (Some(mock), Some(lane)) = (s.mock().cloned(), lane) else {
        return Err("the link demo needs a shown lane on the mock".into());
    };
    mock.push_output(&lane, &[&format!("docs: {DEMO_LINK}")]);
    LINK_PENDING.store(true, Ordering::SeqCst);
    Ok(())
}

/// The link demo's output has landed: hover the link it printed.
fn hover_demo_link(shell: &Entity<FocusShell>, cx: &mut App) -> Result<(), String> {
    let pane = shown_pane(shell, cx)?;
    pane.update(cx, |p, cx| {
        let rows = usize::from(p.model().size().1);
        let row = (0..rows)
            .find(|&r| p.model().row_text(r).contains(DEMO_LINK))
            .ok_or("the demo link was not printed")?;
        let at = p.cell_center(12, row).ok_or("the pane is not laid out")?;
        let hover = MouseMoveEvent {
            position: at,
            pressed_button: None,
            modifiers: Modifiers::default(),
        };
        p.pointer_move(&hover, true, cx);
        Ok(())
    })
}

/// The link demo printed its line and still has to hover it once it lands.
static LINK_PENDING: AtomicBool = AtomicBool::new(false);

pub fn exit_code() -> i32 {
    EXIT.load(Ordering::SeqCst)
}

fn fail(msg: String) {
    eprintln!("keitora-harness: screenshot failed: {msg}");
    EXIT.store(1, Ordering::SeqCst);
}

/// A screenshot run: what to pose and where the PNG goes ([`Shot`] without the window's
/// parts, which the start hands in).
#[derive(Clone, Debug, Default)]
pub struct ScreenshotRun {
    pub path: PathBuf,
    /// The window's logical size.
    pub logical: (f32, f32),
    pub drag_demo: bool,
    pub pane_demo: Option<PaneDemo>,
    pub board_demo: Option<BoardDemo>,
    pub toast_demo: Option<ToastDemo>,
    pub diff_demo: Option<DiffDemo>,
    pub dialog_demo: Option<DialogDemo>,
    pub settings_demo: Option<SettingsSection>,
    pub settings_scroll: Option<keitora_app::harness::settings::SettingsScroll>,
    pub demo: Option<Demo>,
    /// Hold the pulses as sprites at this pose, instead of the static look.
    pub pulse_pose: Option<PulsePose>,
    /// Hold a lane's title marquee this far (0..=1) through its travel.
    pub marquee_pose: Option<f32>,
    /// The lane (`group/lane`) the held marquee shows as hovered.
    pub marquee_lane: Option<(String, String)>,
}

impl ScreenshotRun {
    /// Whether the pulses or a marquee are held at a pose (the motion runs, held still).
    fn held(&self) -> bool {
        self.pulse_pose.is_some() || self.marquee_pose.is_some()
    }
}

impl Scenario for ScreenshotRun {
    fn init(&self, cx: &mut App) {
        if let Some(pose) = self.pulse_pose {
            cx.set_global(keitora_app::harness::motion::HeldPulse(pose.level()));
        } else if self.marquee_pose.is_some() {
            // A marquee screenshot holds the pulses at rest, so it stays deterministic.
            cx.set_global(keitora_app::harness::motion::HeldPulse(0.0));
        }
        if let (Some(pose), Some((group, lane))) = (self.marquee_pose, &self.marquee_lane) {
            cx.set_global(keitora_app::harness::marquee::HeldMarquee {
                group: group.clone().into(),
                lane: lane.clone().into(),
                pose,
            });
        }
    }

    fn ticks(&self) -> TickPolicy {
        TickPolicy::Off
    }

    fn static_look(&self) -> bool {
        true
    }

    /// The static look, unless the pulses or a marquee are held at a pose (whatever the
    /// system's setting, so it stays deterministic).
    fn reduce_motion(&self) -> Option<bool> {
        Some(!self.held())
    }

    /// A held marquee's lane gets a task title long enough to overflow it.
    fn seed(&self, demo: &DemoWorld) -> Result<(), String> {
        match &self.marquee_lane {
            Some((group, lane)) => {
                keitora_app::harness::marquee::seed_held_title(demo, group, lane)
                    .map_err(|e| format!("--marquee-lane {group}/{lane}: {e}"))
            }
            None => Ok(()),
        }
    }

    fn start(&self, ctx: ScenarioCtx, cx: &mut App) {
        let run = self.clone();
        let shot = Shot {
            path: run.path,
            logical: run.logical,
            drag_demo: run.drag_demo,
            shell: ctx.shell,
            pane_demo: run.pane_demo,
            board_demo: run.board_demo,
            toast_demo: run.toast_demo,
            diff_demo: run.diff_demo,
            dialog_demo: run.dialog_demo,
            settings_demo: run.settings_demo,
            settings_scroll: run.settings_scroll,
            demo: run.demo,
            backend: ctx.demo,
        };
        let (handle, rail) = (ctx.window, ctx.rail);
        AppModel::when_settled(&ctx.model, cx, move |cx| capture(handle, rail, shot, cx));
    }

    fn exit_code(&self) -> i32 {
        exit_code()
    }
}

/// Bring an image drawn at a display scale other than 1 back to logical pixels.
pub fn to_logical(img: RgbaImage, scale: f32, logical: (f32, f32)) -> RgbaImage {
    if (scale - 1.0).abs() < 0.01 {
        return img;
    }
    let (w, h) = (logical.0.round() as u32, logical.1.round() as u32);
    image::imageops::resize(&img, w, h, FilterType::Lanczos3)
}

/// Draw the loaded window offscreen and write it to `shot.path`: the rail (mid-drag with
/// `drag_demo`) or the focus view (in a pane demo's state with `pane_demo`). Called once
/// the rail's initial load and its first activity answer (or a failed follow-up read) are
/// applied (`RailView::when_settled`).
pub fn capture(handle: AnyWindowHandle, rail: Entity<RailView>, shot: Shot, cx: &mut App) {
    let Shot {
        path,
        logical,
        drag_demo,
        shell,
        pane_demo: demo,
        board_demo,
        toast_demo,
        diff_demo,
        dialog_demo,
        settings_demo,
        settings_scroll,
        demo: app_demo,
        backend,
    } = shot;
    // The DirectX renderer starts at 1x1 and only follows `WM_SIZE`, which a window that
    // is never shown does not get on its own; an explicit resize sends it (from an
    // executor task). A hidden window draws no frames to wait on, but the platform's
    // resize callback reaches GPUI as a bounds change: wait for that instead of a sleep.
    let (tx, resized) = oneshot::channel();
    let mut tx = Some(tx);
    let watch = handle.update(cx, |_, window, cx| {
        window.resize(size(px(logical.0), px(logical.1)));
        rail.update(cx, |_, cx| {
            cx.observe_window_bounds(window, move |_, _, _| {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(());
                }
            })
        })
    });
    cx.spawn(async move |cx| {
        let mut timeout = cx.background_executor().timer(RESIZE_TIMEOUT).fuse();
        let mut resized = resized.fuse();
        futures::select! {
            _ = resized => {}
            _ = timeout => eprintln!(
                "keitora-harness: no resize within {RESIZE_TIMEOUT:?}; capturing anyway"
            ),
        }
        drop(watch);
        if let Some(shell) = &shell {
            settle(handle, shell, cx).await;
            if let Some(d) = demo {
                cx.update(|cx| pane_demo(shell, d, cx));
                settle(handle, shell, cx).await;
                if SEARCH_PENDING.swap(false, Ordering::SeqCst) {
                    let searched = cx.update_window(handle, |_, window, cx| {
                        shown_pane(shell, cx)
                            .map(|p| p.update(cx, |p, cx| p.search_for(DEMO_QUERY, window, cx)))
                    });
                    if let Ok(Err(e)) | Err(e) = searched.map_err(|e| e.to_string()) {
                        fail(e);
                    }
                    cx.background_executor().timer(SEARCH_WAIT).await;
                    settle(handle, shell, cx).await;
                }
                if LINK_PENDING.swap(false, Ordering::SeqCst) {
                    cx.update(|cx| {
                        if let Err(e) = hover_demo_link(shell, cx) {
                            fail(e);
                        }
                    });
                    settle(handle, shell, cx).await;
                }
            }
        }
        if let (Some(d), Some(shell)) = (diff_demo, &shell) {
            let ran = cx.update_window(handle, |_, window, cx| diff_demo_run(d, shell, window, cx));
            if let Ok(Err(e)) | Err(e) = ran.map_err(|e| e.to_string()) {
                fail(e);
            }
            settle(handle, shell, cx).await;
        }
        if let Some(d) = dialog_demo {
            let opened = cx.update_window(handle, |_, window, cx| {
                dialog_demo_open(d, &rail, shell.as_ref(), &backend, window, cx)
            });
            if let Ok(Err(e)) | Err(e) = opened.map_err(|e| e.to_string()) {
                fail(e);
            }
            // The host opens deferred, and a picker discovers in a task.
            dialog_settle(handle, cx).await;
            if d == DialogDemo::TaskEdit {
                let edited = cx.update_window(handle, |_, window, cx| {
                    use gpui_kit::test::TestWindowExt as _;
                    window
                        .try_find(keitora_app::harness::ids::INSPECTOR_EDIT)
                        .ok_or("the inspector did not show the task")?;
                    window.click(keitora_app::harness::ids::INSPECTOR_EDIT, cx);
                    Ok::<_, &str>(())
                });
                if let Ok(Err(e)) = edited {
                    fail(e.to_string());
                }
                dialog_settle(handle, cx).await;
            }
            if d == DialogDemo::ConfirmFocused {
                // Tab from the surface: the keyboard on the first footer button, its ring.
                let _ = cx.update_window(handle, |_, window, cx| {
                    use gpui_kit::test::TestWindowExt as _;
                    window.press("tab", cx);
                });
                dialog_settle(handle, cx).await;
            }
            if d == DialogDemo::AgentUpdate {
                // The run reports back: the outcome and its restart.
                backend.finish_agent_run(
                    keitora_surfaces::CliKind::Codex,
                    keitora_surfaces::agent_updates::RunOutcome::Updated {
                        from: Some("0.160.0".into()),
                        to: "0.163.0".into(),
                    },
                );
                dialog_settle(handle, cx).await;
            }
            if d == DialogDemo::Picker {
                let picked = cx.update_window(handle, |_, window, cx| {
                    use gpui_kit::test::TestWindowExt as _;
                    window
                        .try_find(keitora_app::harness::ids::ADD_PROJECT_CHOOSE)
                        .ok_or("the add-project dialog did not open")?;
                    window.click(keitora_app::harness::ids::ADD_PROJECT_CHOOSE, cx);
                    Ok::<_, &str>(())
                });
                if let Ok(Err(e)) = picked {
                    fail(e.to_string());
                }
                dialog_settle(handle, cx).await;
            }
        }
        if let (Some(shell), Some(section)) = (&shell, settings_demo) {
            if section == SettingsSection::Deps {
                // Everything the section can show, in the mock (the doctor's rows) and in
                // the store (the one snapshot every surface reads).
                let s = keitora_app::harness::deps_ctl::fixtures::section();
                backend.set_deps(s.clone());
                cx.update(|cx| {
                    let model = rail.read(cx).model().clone();
                    model.update(cx, |m, cx| {
                        m.apply(vec![keitora_app::harness::store::Update::Deps(s)], cx)
                    })
                });
            }
            // Through the shell's own open, as the rail's footer or a health glyph asks;
            // the settings read lands in a task.
            let _ = cx.update_window(handle, |_, window, cx| {
                shell.update(cx, |s, cx| s.open_settings(section, window, cx))
            });
            dialog_settle(handle, cx).await;
            settle(handle, shell, cx).await;
            if let Some(to) = settings_scroll {
                cx.update(|cx| {
                    let drawer = shell.read(cx).settings_drawer().cloned();
                    if let Some(d) = drawer {
                        d.update(cx, |d, cx| d.scroll_to(to, cx));
                    }
                });
                dialog_settle(handle, cx).await;
            }
        }
        if let (Some(shell), Some(d)) = (&shell, app_demo) {
            run_demo(d, handle, shell, &backend, cx).await;
        }
        // The inspector reads its task in a task: select, then let it land.
        if let (Some(BoardDemo::Inspector), Some(shell)) = (board_demo, &shell) {
            let board = cx.update(|cx| shell.update(cx, |s, cx| s.ensure_board(cx)));
            board.update(cx, |b, cx| b.select(DEMO_TASK, cx));
            dialog_settle(handle, cx).await;
        }
        // The drag demo moves in steps of their own, as the platform delivers input: each
        // step's effects (the App model's events, which update the rail's groups) land
        // before the next step and the shot.
        if drag_demo {
            let lifted = cx.update_window(handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                demo_drag_lift(&rail, window, cx)
            });
            match lifted {
                Ok(Ok(path)) => {
                    for y in path {
                        let _ = cx.update_window(handle, |_, window, cx| {
                            window.draw(cx).clear(cx);
                            scripted::drag_to(window, cx, y);
                        });
                    }
                }
                Ok(Err(e)) => fail(e),
                Err(e) => fail(e.to_string()),
            }
        }
        let board = board_demo.zip(shell.clone());
        let shot = cx.update_window(handle, |_, window, cx| {
            if let Some((d, shell)) = &board {
                window.draw(cx).clear(cx);
                if let Err(e) = board_demo_run(*d, shell, window, cx) {
                    fail(e);
                }
            }
            if let Some(t) = toast_demo {
                if let Err(e) = raise_toast_demo(t, cx) {
                    fail(e);
                }
            }
            // Two draws: the first settles anything laid out from a previous frame.
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let scale = window.scale_factor();
            window.render_to_image().map(|img| (img, scale))
        });
        match shot {
            Ok(Ok((img, scale))) => {
                if (scale - 1.0).abs() >= 0.01 {
                    eprintln!("keitora-harness: display scale {scale}; resampled to 1.0");
                }
                let img = to_logical(img, scale, logical);
                match img.save(&path) {
                    Ok(()) => println!(
                        "keitora-harness: wrote {} ({}x{})",
                        path.display(),
                        img.width(),
                        img.height()
                    ),
                    Err(e) => fail(format!("{}: {e}", path.display())),
                }
            }
            Ok(Err(e)) => fail(e.to_string()),
            Err(e) => fail(e.to_string()),
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// The task the inspector and task-edit demos show: dependencies, a description and
/// activity in the `normal` fixture.
const DEMO_TASK: i64 = 21;

/// Open a demo's dialog over the window, as the app would.
fn dialog_demo_open(
    demo: DialogDemo,
    rail: &Entity<RailView>,
    shell: Option<&Entity<FocusShell>>,
    demo_backend: &DemoWorld,
    window: &mut gpui_kit::Window,
    cx: &mut App,
) -> Result<(), String> {
    use keitora_app::harness::dialog::copy::RestartCopy;
    use keitora_app::harness::dialog::{self, confirm, quit};
    let host = dialog::Host::for_window(window, cx);
    let model = rail.read(cx).model().clone();
    let sessions = rail.read(cx).model().read(cx).store().dock().session_count;
    let active = rail
        .read(cx)
        .model()
        .read(cx)
        .store()
        .active_key()
        .ok_or("the dialog demos need an active project")?;
    match demo {
        DialogDemo::Confirm | DialogDemo::ConfirmFocused => drop(confirm::confirm(
            &host,
            keitora_app::harness::rail::remove_confirm("proj"),
            cx,
        )),
        DialogDemo::Restart => drop(confirm::confirm(
            &host,
            confirm::ConfirmOptions::restart(RestartCopy::daemon(sessions)),
            cx,
        )),
        DialogDemo::Quit => drop(quit::ask(&host, sessions.max(1), cx)),
        DialogDemo::CreateWorktree => model.update(cx, |m, cx| m.new_worktree(&active, cx)),
        DialogDemo::AddProject => model.update(cx, |m, cx| m.add_project(cx)),
        DialogDemo::Picker => {
            dialog::path_picker::PathPicker::set(cx, || {
                Some(keitora_demo::folders::NEW_PROJ.into())
            });
            model.update(cx, |m, cx| m.add_project(cx));
        }
        DialogDemo::DepsUpgrade => {
            // The shell's deps controller opens it on the prompt, as on a backend event.
            shell.ok_or("the upgrade dialog demo needs the focus view")?;
            let s = keitora_app::harness::deps_ctl::fixtures::too_old(sessions.max(1) as usize);
            model.update(cx, |m, cx| {
                m.apply(vec![keitora_app::harness::store::Update::Deps(s)], cx)
            });
        }
        DialogDemo::AgentUpdate => {
            // An update the banner offers, opened as its `update` button does; the run
            // starts at once (no stop-first question in a demo).
            let shell = shell.ok_or("the agent update dialog demo needs the focus view")?;
            demo_backend.set_agent_update(agent_update_demo_entry());
            shell.update(cx, |s, cx| {
                s.set_agent_update_asks(false);
                s.open_agent_update(keitora_surfaces::CliKind::Codex, window, cx)
            });
        }
        DialogDemo::TaskNew | DialogDemo::TaskEdit => {
            let board = shell
                .ok_or("the task form demos need the board (--view board)")?
                .update(cx, |s, cx| s.ensure_board(cx));
            board.update(cx, |b, cx| {
                if demo == DialogDemo::TaskNew {
                    b.new_task(window, cx);
                } else {
                    // Its Edit is clicked once the inspector has read it (`capture`).
                    b.select(DEMO_TASK, cx);
                }
            });
        }
    }
    Ok(())
}

/// The update the agent update demo runs (placeholder versions).
fn agent_update_demo_entry() -> keitora_surfaces::agent_updates::AgentUpdateEntry {
    use keitora_surfaces::agent_updates::{AgentUpdateEntry, AgentUpdateState, InstallKind};
    let command = "npm install -g @openai/codex@latest";
    AgentUpdateEntry {
        state: AgentUpdateState::Available {
            installed: "0.160.0".into(),
            latest: "0.163.0".into(),
            command: Some(command.into()),
        },
        installed: Some("0.160.0".into()),
        latest: Some("0.163.0".into()),
        install_kind: Some(InstallKind::Npm),
        command: Some(command.into()),
        ..AgentUpdateEntry::unchecked(keitora_surfaces::CliKind::Codex)
    }
}

/// A few frames with the executor run between them: a dialog opened deferred shows up,
/// and the backend calls it starts land.
async fn dialog_settle(handle: AnyWindowHandle, cx: &mut gpui_kit::AsyncApp) {
    for _ in 0..4 {
        cx.background_executor()
            .timer(Duration::from_millis(30))
            .await;
        let _ = cx.update_window(handle, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

/// Put the focus view into `d`'s state, settling after each phase.
async fn run_demo(
    d: Demo,
    handle: AnyWindowHandle,
    shell: &Entity<FocusShell>,
    mock: &DemoWorld,
    cx: &mut gpui_kit::AsyncApp,
) {
    demo::seed(d, mock);
    settle(handle, shell, cx).await;
    let acted = cx.update_window(handle, |_, window, cx| demo::act(d, shell, window, cx));
    if let Ok(Err(e)) | Err(e) = acted.map_err(|e| e.to_string()) {
        fail(e);
    }
    settle(handle, shell, cx).await;
    demo::advance(d, mock);
    settle(handle, shell, cx).await;
    if demo::samples(d) {
        let start = std::time::Instant::now();
        while !demo::sampler_ready(mock) && start.elapsed() < SAMPLER_TIMEOUT {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
        }
        if !demo::sampler_ready(mock) {
            eprintln!("keitora-harness: the perf sampler did not start; sampling anyway");
        }
        demo::sample(mock);
        settle(handle, shell, cx).await;
    }
    if let Err(e) = cx.update(|cx| demo::arrange(d, shell, cx)) {
        fail(e);
    }
    settle(handle, shell, cx).await;
}

/// Pick up the second group: the moves (one per frame) that take it above the last one.
fn demo_drag_lift(
    rail: &Entity<RailView>,
    window: &mut gpui_kit::Window,
    cx: &mut App,
) -> Result<Vec<f32>, String> {
    let geom = rail.read(cx).model().read(cx).store().layout().clone();
    let n = geom.heads.len();
    if n < 3 {
        return Err("the drag demo needs at least three groups".into());
    }
    let path = scripted_path(&geom, 1, n - 1, 6).ok_or("no layout to drag over")?;
    if !scripted::lift(window, cx, rail, 1) {
        return Err("the demo drag did not start".into());
    }
    Ok(path.into_iter().skip(2).collect())
}

/// Put the open diff view into a demo's state: a mode, the base picker open, or a base
/// that doesn't resolve.
fn diff_demo_run(
    demo: DiffDemo,
    shell: &Entity<FocusShell>,
    window: &mut gpui_kit::Window,
    cx: &mut App,
) -> Result<(), String> {
    let view = shell
        .read(cx)
        .diff()
        .cloned()
        .ok_or("--diff-demo needs the diff view open (--diff WORKTREE)")?;
    // The mode demos show a highlighted source file with several hunks.
    let code = "src/engine/tick.rs";
    view.update(cx, |v, cx| match demo {
        DiffDemo::Inline => {
            v.select(code, cx);
            v.set_sbs(false, cx)
        }
        DiffDemo::Sbs => {
            v.select(code, cx);
            v.set_sbs(true, cx)
        }
        DiffDemo::Picker => v.toggle_picker(window, cx),
        DiffDemo::Error => v.apply_base(
            Some(keitora_surfaces::diff::DiffBase::Ref {
                name: "origin/gone".into(),
            }),
            cx,
        ),
    });
    Ok(())
}

/// Raise the demo's toasts (placeholder text only).
fn raise_toast_demo(demo: ToastDemo, cx: &mut App) -> Result<(), String> {
    let error = || Toast::error("Could not terminate alpha: the daemon is not running");
    let attention = || Toast::attention("Keitora — bravo", "Fix the flaky login test");
    match demo {
        ToastDemo::Error => _ = toast::show(cx, error()),
        ToastDemo::Success => {
            _ = toast::show(cx, Toast::success("Removed proj from the registry."))
        }
        ToastDemo::Info => _ = toast::show(cx, Toast::info("Queued #20 — @main busy")),
        ToastDemo::Action => {
            _ = toast::show_with(
                cx,
                Toast::error("Resume failed: herdr is restarting").action("Retry"),
                Handlers::on_action(|_, _| {}),
            )
        }
        ToastDemo::Attention => _ = toast::show(cx, attention()),
        ToastDemo::Both => {
            toast::show(cx, error());
            toast::show(cx, attention());
        }
    }
    let wanted = match demo {
        ToastDemo::Attention => Region::Attention,
        _ => Region::Notices,
    };
    toast::shown(cx, wanted)
        .map(|_| ())
        .ok_or_else(|| "the demo toast did not show".to_string())
}

/// Script the board into a demo's state: a drag of #18 held over bravo, #20's
/// "Dispatch to…" menu, or the tag filter open with `bug` selected.
fn board_demo_run(
    demo: BoardDemo,
    shell: &Entity<FocusShell>,
    window: &mut gpui_kit::Window,
    cx: &mut App,
) -> Result<(), String> {
    let board = shell.update(cx, |s, cx| s.ensure_board(cx));
    match demo {
        BoardDemo::Drag => {
            let g = board.read(cx).geometry().clone();
            let open = g.open.ok_or("the drag demo needs the Open lane")?;
            let (_, bravo) = board
                .read(cx)
                .row_spans()
                .into_iter()
                .find(|(k, _)| k == "bravo")
                .ok_or("the drag demo needs bravo's row")?;
            let rows = g.rows_view.ok_or("no rows area laid out")?;
            // The first Open card's title: under the lane's 40 px header, the body's
            // border and the card's head row.
            let at = point(px(open.left + 40.), px(open.top + 78.));
            window.dispatch_event(scripted::input_move(at, false), cx);
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.draw(cx).clear(cx);
            let to = (rows.left + 300., (bravo.top + bravo.bottom) / 2.0 - 30.);
            for i in 1..=6 {
                let f = i as f32 / 6.0;
                let p = point(
                    px(f32::from(at.x) + (to.0 - f32::from(at.x)) * f),
                    px(f32::from(at.y) + (to.1 - f32::from(at.y)) * f),
                );
                window.dispatch_event(scripted::input_move(p, true), cx);
                window.draw(cx).clear(cx);
            }
            if !cx.has_active_drag() || board.read(cx).store().drag().is_none() {
                return Err("the demo drag did not start".into());
            }
        }
        BoardDemo::Menu => board.update(cx, |b, cx| {
            b.select(20, cx);
            b.toggle_menu(20, window, cx);
        }),
        // Selected before the shot (`capture`).
        BoardDemo::Inspector => {}
        // The cards region with the keyboard and the second Open card selected, as the
        // arrows leave it.
        BoardDemo::Cards => {
            let (focus, id) = {
                let b = board.read(cx);
                let id = b
                    .store()
                    .open_lane()
                    .and_then(|l| l.cards.get(1).or(l.cards.first()).map(|c| c.id))
                    .ok_or("the cards demo needs an Open card")?;
                (b.cards_focus().clone(), id)
            };
            window.focus(&focus, cx);
            board.update(cx, |b, cx| b.select(id, cx));
        }
        BoardDemo::Filter => {
            board.update(cx, |b, cx| b.toggle_tag("bug", cx));
            let lane = board.read(cx).open_lane().clone();
            lane.update(cx, |l, cx| l.open_filter(cx));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_scale_image_is_kept_as_is() {
        let img = RgbaImage::new(4, 3);
        assert_eq!(to_logical(img, 1.0, (4.0, 3.0)).dimensions(), (4, 3));
    }

    #[test]
    fn a_scaled_image_is_brought_back_to_logical_pixels() {
        let img = RgbaImage::new(6, 9);
        assert_eq!(to_logical(img, 1.5, (4.0, 6.0)).dimensions(), (4, 6));
    }
}
