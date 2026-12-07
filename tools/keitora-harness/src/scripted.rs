//! Scripted pointer input for a rail drag in a real window: the screenshot's drag demo
//! and the perf runs press, move and release through `window.dispatch_event`, which is
//! public without `test-support`.

use gpui_kit::{
    point, px, App, Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    PlatformInput, Point, Window,
};

use keitora_app::harness::drag::NUDGE;
use keitora_app::harness::rail::RailView;

/// A pointer move to `at`, with the left button held or not.
pub fn input_move(at: Point<Pixels>, pressed: bool) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position: at,
        pressed_button: pressed.then_some(MouseButton::Left),
        modifiers: Modifiers::default(),
    })
}

/// Press on the header of the group at `index`, and move past the drag threshold.
pub fn lift(window: &mut Window, cx: &mut App, rail: &Entity<RailView>, index: usize) -> bool {
    let Some(head) = rail
        .read(cx)
        .model()
        .read(cx)
        .store()
        .layout()
        .heads
        .get(index)
        .copied()
    else {
        return false;
    };
    let at = point(px(150.), px((head.top + head.bottom) / 2.0));
    window.dispatch_event(input_move(at, false), cx);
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
    window.dispatch_event(input_move(point(at.x, at.y + px(NUDGE)), true), cx);
    cx.has_active_drag()
}

/// Move a live drag's pointer to `y`.
pub fn drag_to(window: &mut Window, cx: &mut App, y: f32) {
    window.dispatch_event(input_move(point(px(150.), px(y)), true), cx);
}
