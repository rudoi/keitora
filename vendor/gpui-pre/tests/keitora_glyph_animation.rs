// Added by Keitora (timed glyph animation): see PATCHED.md and patches.
//! Keitora patch: the timed glyph animation, end to end over a text system whose glyphs have
//! real raster bounds (the default test one rasterizes nothing, so nothing would be
//! painted). Glyphs painted in `Window::paint_animated_text` become sprites that move before
//! each present, clipped to their box; glyphs painted outside it are unchanged.

use std::{borrow::Cow, sync::Arc, time::Duration};

use anyhow::Result;
use gpui::{
    canvas, div, point, prelude::*, px, size, Bounds, DevicePixels, Font, FontId, FontMetrics,
    FontRun, GlyphId, LineLayout, NoopTextSystem, Pixels, PlatformTextSystem, RenderGlyphParams,
    Size, SpriteAnimationId, TestAppContext, TestDispatcher, TextRenderingMode, TextRun,
    TimedTransformation,
    Transformation, Window,
};

/// The no-op text system, but every glyph rasterizes to a 6 × 10 device-pixel tile.
struct BoxGlyphs(NoopTextSystem);

impl PlatformTextSystem for BoxGlyphs {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.add_fonts(fonts)
    }
    fn all_font_names(&self) -> Vec<String> {
        self.0.all_font_names()
    }
    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        self.0.font_id(descriptor)
    }
    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.0.font_metrics(font_id)
    }
    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.0.typographic_bounds(font_id, glyph_id)
    }
    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.advance(font_id, glyph_id)
    }
    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.glyph_for_char(font_id, ch)
    }
    fn glyph_raster_bounds(&self, _params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        Ok(Bounds {
            origin: point(DevicePixels(0), DevicePixels(-10)),
            size: size(DevicePixels(6), DevicePixels(10)),
        })
    }
    fn rasterize_glyph(
        &self,
        _params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        let n = (raster_bounds.size.width.0 * raster_bounds.size.height.0 * 4) as usize;
        Ok((raster_bounds.size, vec![0; n]))
    }
    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.0.layout_line(text, font_size, runs)
    }
    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.0.recommended_rendering_mode(font_id, font_size)
    }
}

/// A 40 px box holding a 12-glyph line far wider than it, painted either moving with
/// `motion` (reaching `travel` past the box) or still.
struct Ticker {
    motion: Option<(TimedTransformation, Pixels)>,
}

const TEXT: &str = "aaaaaaaaaaaa";

impl Render for Ticker {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let motion = self.motion;
        div().size(px(200.)).child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let style = window.text_style();
                    let run = TextRun {
                        len: TEXT.len(),
                        font: style.font(),
                        color: style.color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line =
                        window
                            .text_system()
                            .shape_line(TEXT.into(), px(14.), &[run], None);
                    let clip = Bounds {
                        origin: bounds.origin,
                        size: size(px(40.), px(20.)),
                    };
                    window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                        let origin = point(clip.origin.x, clip.origin.y);
                        match motion {
                            Some((motion, travel)) => {
                                window.paint_animated_text(clip, travel, motion, |window| {
                                    line.paint(origin, px(20.), gpui::TextAlign::Left, None, window, cx)
                                        .unwrap()
                                })
                            }
                            None => line
                                .paint(origin, px(20.), gpui::TextAlign::Left, None, window, cx)
                                .unwrap(),
                        }
                    });
                },
            )
            .size(px(200.)),
        )
    }
}

fn context() -> TestAppContext {
    TestAppContext::build_with_text_system(
        TestDispatcher::new(7),
        None,
        Arc::new(BoxGlyphs(NoopTextSystem::new())),
    )
}

/// The ticker painted with `motion`, then `read` over its window.
fn with_ticker<R>(
    motion: Option<(TimedTransformation, Pixels)>,
    read: impl FnOnce(&mut Window) -> R,
) -> R {
    let mut cx = context();
    let (_, cx) = cx.add_window_view(move |_, _| Ticker { motion });
    cx.run_until_parked();
    cx.update(|window, _| read(window))
}

fn travel_left(shift: f32) -> TimedTransformation {
    TimedTransformation::new(Duration::from_secs(1))
        .to(Transformation::translate(point(px(-shift), px(0.))))
        .with_pixel_snap()
        .with_max_fps(15.0)
}

#[test]
fn still_text_is_painted_as_before() {
    let sprites = with_ticker(None, |w| w.painted_monochrome_sprites());
    assert!(!sprites.is_empty());
    assert!(sprites.iter().all(|s| s.animation == SpriteAnimationId::NONE));
    let clipped = sprites.len();
    // The line runs far past its 40 px box: the culled tail isn't painted.
    assert!(clipped < TEXT.len(), "{clipped}");
    assert_eq!(with_ticker(None, |w| w.scene_animation_frame_interval()), None);
}

#[test]
fn animated_glyphs_keep_the_tail_and_the_real_clip() {
    let motion = travel_left(400.0);
    let (sprites, scale) = with_ticker(Some((motion, px(400.))), |w| {
        (w.painted_monochrome_sprites(), w.scale_factor())
    });
    assert_eq!(sprites.len(), TEXT.len(), "every glyph, the tail too");
    assert!(sprites.iter().all(|s| s.animation != SpriteAnimationId::NONE));
    let clip = sprites[0].content_mask.bounds;
    assert!(sprites.iter().all(|s| s.content_mask.bounds == clip), "one real clip");
    assert!(clip.size.width.0 <= 40.0 * scale + 1.0, "{clip:?}");
}

#[test]
fn animated_glyphs_move_before_a_present_without_a_render() {
    let motion = travel_left(400.0).with_delay(Duration::from_millis(500));
    with_ticker(Some((motion, px(400.))), |w| {
        // In device pixels.
        let scale = w.scale_factor();
        let x = |w: &Window| w.painted_monochrome_sprites()[0].transformation.translation[0];
        w.advance_scene_animations_to(Duration::from_millis(250));
        assert_eq!(x(w), 0.0, "held at the start");
        w.advance_scene_animations_to(Duration::from_millis(1000));
        assert_eq!(x(w), -200.0 * scale, "half way");
        w.advance_scene_animations_to(Duration::from_millis(1333));
        assert_eq!(x(w), x(w).round(), "on a whole device pixel");
        w.advance_scene_animations_to(Duration::from_millis(1499));
        assert!(x(w) <= -399.0 * scale);
        w.advance_scene_animations_to(Duration::from_millis(1600));
        assert_eq!(x(w), 0.0, "the next cycle holds again");
        assert_eq!(
            w.scene_animation_frame_interval(),
            Some(Duration::from_secs_f64(1.0 / 15.0))
        );
    });
}

fn left(x: f32) -> Transformation {
    Transformation::translate(point(px(x), px(0.)))
}

/// ClearType glyphs move in their own list, leaving the grayscale one empty.
#[test]
fn subpixel_glyphs_move_too() {
    let mut cx = context();
    let motion = travel_left(400.0);
    let (view, cx) = cx.add_window_view(move |_, _| Ticker {
        motion: Some((motion, px(400.))),
    });
    cx.update(|window, _| window.set_subpixel_text_for_tests(true));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    cx.update(|w, _| {
        let sprites = w.painted_subpixel_sprites();
        assert_eq!(sprites.len(), TEXT.len());
        assert!(sprites.iter().all(|s| s.animation != SpriteAnimationId::NONE));
        assert!(w.painted_monochrome_sprites().is_empty());
        w.advance_scene_animations_to(Duration::from_millis(500));
        let x = w.painted_subpixel_sprites()[0].transformation.translation[0];
        assert_eq!(x, -200.0 * w.scale_factor());
    });
}

/// Still subpixel glyphs carry no animation (their old padding is not animation 0).
#[test]
fn still_subpixel_glyphs_have_no_animation() {
    let mut cx = context();
    let (view, cx) = cx.add_window_view(|_, _| Ticker { motion: None });
    cx.update(|window, _| window.set_subpixel_text_for_tests(true));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    cx.update(|w, _| {
        let sprites = w.painted_subpixel_sprites();
        assert!(!sprites.is_empty());
        assert!(sprites.iter().all(|s| s.animation == SpriteAnimationId::NONE));
    });
}

#[test]
fn a_start_time_holds_until_it_and_counts_from_it() {
    let t = TimedTransformation::new(Duration::from_secs(1))
        .to(Transformation::translate(point(px(-100.), px(0.))))
        .starting_at(Duration::from_secs(10));
    assert_eq!(t.pose_at(Duration::from_secs(3)), left(0.));
    assert_eq!(t.pose_at(Duration::from_millis(10_500)), left(-50.));
}

#[test]
fn without_a_start_or_hold_the_pose_is_as_before() {
    let t = TimedTransformation::new(Duration::from_secs(2))
        .to(Transformation::translate(point(px(-100.), px(0.))));
    assert_eq!(t.pose_at(Duration::from_millis(500)), left(-25.));
    assert_eq!(t.pose_at(Duration::from_millis(4500)), left(-25.));
}
