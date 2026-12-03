//! A reusable busy spinner: the `loader-circle` icon, turning unless motion is reduced.
//!
//! The pane keeps its own inline spinner; this one serves the banners. The turn is a
//! scene animation (`with_timed_transformation`): the sprite is painted once and the
//! window rotates it before each present, so a busy banner never re-renders for it.
//! GPUI draws it at rest under reduced motion.

use std::time::Duration;

use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, svg, AnyElement, Div, ElementId, Hsla, SharedString, TestSupportExt,
    TimedTransformation, Transformation,
};

use crate::assets::icon;

/// One full turn.
pub const TURN: Duration = Duration::from_millis(900);

/// The cap on the turn's presents per second.
pub const TURN_FPS: f32 = 30.0;

/// A `loader-circle` icon of `size` px in `color`: a 900 ms repeating rotation in the
/// scene, capped at `TURN_FPS`, drawn at rest under reduced motion (GPUI's SVG skips a
/// timed transformation then). `id` names the spinner's box.
pub fn spinner(id: impl Into<ElementId>, size: f32, color: Hsla) -> AnyElement {
    let glyph = svg()
        .path(icon("loader-circle"))
        .size(px(size))
        .text_color(color)
        .with_timed_transformation(
            TimedTransformation::rotation(TURN, Transformation::default()).with_max_fps(TURN_FPS),
        );
    div()
        .id(id)
        .flex_none()
        .size(px(size))
        .child(glyph)
        .test_support()
        .into_any_element()
}

/// A busy line: the 12 px spinner (`id`), then `text` at `size` px, both in `color`
/// (React's `Loader2` + label).
pub fn busy_line(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    size: f32,
    color: Hsla,
) -> Div {
    let text = text.into();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(size))
        .text_color(color)
        .child(spinner(id, 12., color))
        .child(div().child(text.clone()).test_text(text))
}

#[cfg(test)]
mod tests {
    use gpui::{size, AnyWindowHandle, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{div, px, AppContext, Context, Entity, Render, StyleRefinement, Window};

    use super::*;

    const ID: &str = "spinner-under-test";

    thread_local! {
        static RENDERS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// The window root: lays out the spinner's view, drawn cached as a banner is.
    struct Host {
        inner: Entity<Inner>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                self.inner
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
        }
    }

    /// The view that holds the spinner; counts its renders.
    struct Inner;

    impl Render for Inner {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            RENDERS.with(|r| r.set(r.get() + 1));
            div().size_full().child(spinner(ID, 12., gpui_kit::black()))
        }
    }

    fn open(cx: &mut TestAppContext, reduce: bool) -> AnyWindowHandle {
        cx.update(gpui_kit::init);
        cx.update(|cx| cx.set_reduce_motion(reduce));
        let handle = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(200.), px(100.)),
                    })),
                    ..Default::default()
                },
                cx,
                |_, cx| {
                    let inner = cx.new(|_| Inner);
                    cx.new(|_| Host { inner })
                },
            )
            .unwrap()
            .0
        });
        cx.run_until_parked();
        handle
    }

    fn drawn_size(cx: &mut TestAppContext, handle: AnyWindowHandle) -> (f32, f32) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let b = window.find(ID).bounds();
            (f32::from(b.size.width), f32::from(b.size.height))
        })
        .unwrap()
    }

    /// Reduced motion draws the static glyph at its size.
    #[gpui::test]
    fn renders_static_under_reduced_motion(cx: &mut TestAppContext) {
        let handle = open(cx, true);
        assert_eq!(drawn_size(cx, handle), (12., 12.));
    }

    /// Full motion draws the turning glyph at the same size.
    #[gpui::test]
    fn renders_turning_with_motion(cx: &mut TestAppContext) {
        let handle = open(cx, false);
        assert_eq!(drawn_size(cx, handle), (12., 12.));
    }

    /// The turn runs in the scene: the spinner's view renders once and not again while it
    /// spins.
    #[gpui::test]
    fn turning_never_re_renders_the_host(cx: &mut TestAppContext) {
        let handle = open(cx, false);
        drawn_size(cx, handle);
        let renders = || RENDERS.with(|r| r.get());
        let before = renders();
        for _ in 0..20 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.update_window(handle, |_, window, cx| {
                // As the platform draws: next-frame callbacks, then only dirty views.
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        assert_eq!(renders(), before);
    }
}
