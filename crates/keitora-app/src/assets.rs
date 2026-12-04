//! What the app embeds: the bundled fonts (Inter for the UI, JetBrains Mono for paths
//! and branches, both SIL OFL 1.1, licences beside them under `assets/fonts/`), the
//! provider glyphs, the rail's pulse sprites (`pulse`, generated from their paths), and
//! the full Lucide catalog for icons.

use std::borrow::Cow;

use gpui_kit::assets::AllAssets;
use gpui_kit::{App, AssetSource, Result, SharedString};

/// The UI font family (registered from the bundled files).
pub const UI_FONT: &str = "Inter";
/// The mono font family (registered from the bundled file).
pub const MONO_FONT: &str = "JetBrains Mono";

/// The bundled font files.
pub const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
];

/// Register the bundled fonts with the text system.
pub fn register_fonts(cx: &App) -> Result<()> {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|b| Cow::Borrowed(*b)).collect())
}

/// The provider glyphs (`ProviderGlyph.tsx`'s paths), served under `keitora/`.
const GLYPHS: [(&str, &[u8]); 3] = [
    (
        "keitora/claude.svg",
        include_bytes!("../assets/glyphs/claude.svg"),
    ),
    (
        "keitora/codex.svg",
        include_bytes!("../assets/glyphs/codex.svg"),
    ),
    (
        "keitora/antigravity.svg",
        include_bytes!("../assets/glyphs/antigravity.svg"),
    ),
];

/// The app's asset source: the provider glyphs, the pulse sprites, then the full Lucide
/// catalog.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, svg)) = GLYPHS.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(*svg)));
        }
        if let Some(svg) = pulse::svg(path) {
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
        AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out: Vec<SharedString> = GLYPHS
            .iter()
            .map(|(p, _)| *p)
            .chain(pulse::FIXED)
            .filter(|p| p.starts_with(path))
            .map(SharedString::from)
            .collect();
        out.extend(AllAssets.list(path)?);
        Ok(out)
    }
}

/// A Lucide icon's asset path.
pub fn icon(name: &str) -> SharedString {
    format!("icons/{name}.svg").into()
}

/// The rail's pulse sprites: opaque black shapes (the element's `text_color` tints them)
/// and their glows, the `box-shadow`s of the static look, pre-blurred.
///
/// A glow's SVG covers the shape plus a pad of its spread and at least 3σ of its blur
/// (σ = blur / 2: a CSS shadow's blur radius is two standard deviations), with the blur
/// filter's region in user space over the whole canvas, so none of it is clipped. The
/// sprite is laid out at that padded size, centred on the shape, so its box (which
/// orders and clips it) covers the glow.
///
/// The dots and the ring have fixed sizes and fixed paths. A status block stretches with
/// its lane, so its shape and glow are generated per size under a dimensioned path
/// (`block-14x52.svg`), and GPUI's atlas caches each size once.
pub mod pulse {
    use gpui_kit::SharedString;

    /// The work dot (7 px).
    pub const DOT: &str = "keitora/pulse/dot.svg";
    /// The working work dot's `6px` glow.
    pub const DOT_GLOW: &str = "keitora/pulse/dot-glow.svg";
    /// The header's needs-input ring dot (8 px).
    pub const RING: &str = "keitora/pulse/ring.svg";
    /// The ring's `0 0 0 2px` edge, around the dot.
    pub const RING_EDGE: &str = "keitora/pulse/ring-edge.svg";
    /// The ring's peak glow (`11px 1px`).
    pub const RING_GLOW: &str = "keitora/pulse/ring-glow.svg";
    /// Every fixed-size sprite's path.
    pub const FIXED: [&str; 5] = [DOT, DOT_GLOW, RING, RING_EDGE, RING_GLOW];

    const BLOCK_PREFIX: &str = "keitora/pulse/block-";
    const BLOCK_GLOW_PREFIX: &str = "keitora/pulse/block-glow-";

    /// The work dot's size.
    pub const DOT_SIZE: f32 = 7.0;
    /// The ring dot's size.
    pub const RING_SIZE: f32 = 8.0;
    /// The ring edge's width.
    pub const RING_EDGE_WIDTH: f32 = 2.0;
    /// A status block's corner radius.
    pub const BLOCK_RADIUS: f32 = 6.0;

    /// A rounded rectangle's `box-shadow` glow: the shape (`w` x `h`, corner radius
    /// `radius`) grown by `spread`, blurred by `blur`.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Glow {
        pub w: f32,
        pub h: f32,
        pub radius: f32,
        pub blur: f32,
        pub spread: f32,
    }

    impl Glow {
        /// The blur's standard deviation.
        pub fn sigma(&self) -> f32 {
            self.blur / 2.0
        }

        /// How far the sprite reaches past the shape on every side: the spread plus
        /// 3σ, in whole pixels.
        pub fn pad(&self) -> f32 {
            (self.spread + 3.0 * self.sigma()).ceil()
        }

        /// The sprite's size (the shape plus the pad on both sides).
        pub fn size(&self) -> (f32, f32) {
            let p = self.pad();
            (self.w + 2.0 * p, self.h + 2.0 * p)
        }

        /// The glow's SVG: the grown shape at the pad, blurred over the whole canvas.
        pub fn svg(&self) -> String {
            let (cw, ch) = self.size();
            let (p, s) = (self.pad(), self.spread);
            let shape = rect(
                p - s,
                p - s,
                self.w + 2.0 * s,
                self.h + 2.0 * s,
                self.radius + s,
            );
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{cw}" height="{ch}" viewBox="0 0 {cw} {ch}"><defs><filter id="g" filterUnits="userSpaceOnUse" x="0" y="0" width="{cw}" height="{ch}"><feGaussianBlur stdDeviation="{sigma}"/></filter></defs><g filter="url(#g)">{shape}</g></svg>"#,
                sigma = self.sigma(),
            )
        }
    }

    fn rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> String {
        format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" ry="{r}"/>"#)
    }

    /// A shape's SVG: the rounded rectangle filling its canvas.
    fn shape(w: f32, h: f32, radius: f32) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{}</svg>"#,
            rect(0.0, 0.0, w, h, radius)
        )
    }

    /// The ring's edge: a `width` band around a `size` dot, on a canvas that just
    /// holds it.
    fn ring_edge(size: f32, width: f32) -> String {
        let c = size + 2.0 * width;
        let (mid, r) = (c / 2.0, size / 2.0 + width / 2.0);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{c}" height="{c}" viewBox="0 0 {c} {c}"><circle cx="{mid}" cy="{mid}" r="{r}" fill="none" stroke="black" stroke-width="{width}"/></svg>"#
        )
    }

    /// The working work dot's glow (`0 0 6px accent2`).
    pub const DOT_GLOW_SPEC: Glow = Glow {
        w: DOT_SIZE,
        h: DOT_SIZE,
        radius: DOT_SIZE / 2.0,
        blur: 6.0,
        spread: 0.0,
    };

    /// The ring's peak glow (`0 0 11px 1px waiting`).
    pub const RING_GLOW_SPEC: Glow = Glow {
        w: RING_SIZE,
        h: RING_SIZE,
        radius: RING_SIZE / 2.0,
        blur: 11.0,
        spread: 1.0,
    };

    /// A `w` x `h` status block's peak glow (`0 0 11px 1px`).
    pub fn block_glow_spec(w: f32, h: f32) -> Glow {
        Glow {
            w,
            h,
            radius: BLOCK_RADIUS,
            blur: 11.0,
            spread: 1.0,
        }
    }

    /// A `w` x `h` status block's shape sprite.
    pub fn block(w: f32, h: f32) -> SharedString {
        format!("{BLOCK_PREFIX}{w}x{h}.svg").into()
    }

    /// A `w` x `h` status block's glow sprite.
    pub fn block_glow(w: f32, h: f32) -> SharedString {
        format!("{BLOCK_GLOW_PREFIX}{w}x{h}.svg").into()
    }

    /// The `{w}x{h}.svg` end of a block's path.
    fn dims(rest: &str) -> Option<(f32, f32)> {
        let (w, h) = rest.strip_suffix(".svg")?.split_once('x')?;
        let ok = |v: f32| v.is_finite() && v > 0.0 && v <= 4096.0;
        let (w, h): (f32, f32) = (w.parse().ok()?, h.parse().ok()?);
        (ok(w) && ok(h)).then_some((w, h))
    }

    /// The SVG served at `path`, if it is a pulse sprite's.
    pub fn svg(path: &str) -> Option<String> {
        Some(match path {
            DOT => shape(DOT_SIZE, DOT_SIZE, DOT_SIZE / 2.0),
            DOT_GLOW => DOT_GLOW_SPEC.svg(),
            RING => shape(RING_SIZE, RING_SIZE, RING_SIZE / 2.0),
            RING_EDGE => ring_edge(RING_SIZE, RING_EDGE_WIDTH),
            RING_GLOW => RING_GLOW_SPEC.svg(),
            _ => {
                if let Some(rest) = path.strip_prefix(BLOCK_GLOW_PREFIX) {
                    let (w, h) = dims(rest)?;
                    block_glow_spec(w, h).svg()
                } else {
                    let (w, h) = dims(path.strip_prefix(BLOCK_PREFIX)?)?;
                    shape(w, h, BLOCK_RADIUS)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_glyphs_and_icons_resolve() {
        for p in [
            "keitora/claude.svg",
            "keitora/codex.svg",
            "keitora/antigravity.svg",
        ] {
            let svg = AppAssets.load(p).unwrap().unwrap();
            assert!(svg.starts_with(b"<svg"), "{p}");
        }
        for name in ["settings", "activity", "circle-question-mark", "plus"] {
            assert!(AppAssets.load(&icon(name)).unwrap().is_some(), "{name}");
        }
        assert!(AppAssets
            .list("keitora/")
            .unwrap()
            .iter()
            .any(|p| p.as_ref() == "keitora/codex.svg"));
    }

    /// Rasterise a pulse sprite as GPUI does (at twice its size) and return its alpha
    /// mask, row by row.
    fn raster(path: &str) -> (usize, usize, Vec<u8>) {
        let svg = AppAssets.load(path).unwrap().expect(path);
        let renderer = gpui_kit::SvgRenderer::new(std::sync::Arc::new(AppAssets));
        let image = renderer.render_single_frame(&svg, 1.0).expect(path);
        let size = image.size(0);
        let bgra = image.as_bytes(0).unwrap();
        let alpha = bgra.chunks_exact(4).map(|p| p[3]).collect();
        (size.width.0 as usize, size.height.0 as usize, alpha)
    }

    /// Every pulse sprite parses at the size its path promises; each glow fades out
    /// before its canvas's edge (nothing clipped) and is strongest over its shape.
    #[test]
    fn the_pulse_sprites_render_at_their_sizes() {
        let cases: Vec<(String, (f32, f32), bool)> = vec![
            (pulse::DOT.into(), (7.0, 7.0), false),
            (pulse::DOT_GLOW.into(), pulse::DOT_GLOW_SPEC.size(), true),
            (pulse::RING.into(), (8.0, 8.0), false),
            (pulse::RING_EDGE.into(), (12.0, 12.0), false),
            (pulse::RING_GLOW.into(), pulse::RING_GLOW_SPEC.size(), true),
            (pulse::block(14.0, 52.0).to_string(), (14.0, 52.0), false),
            (pulse::block(14.0, 61.5).to_string(), (14.0, 61.5), false),
            (
                pulse::block_glow(14.0, 52.0).to_string(),
                pulse::block_glow_spec(14.0, 52.0).size(),
                true,
            ),
        ];
        for (path, (w, h), glow) in cases {
            let (pw, ph, alpha) = raster(&path);
            assert_eq!(
                (pw, ph),
                ((w * 2.0).ceil() as usize, (h * 2.0).ceil() as usize),
                "{path}"
            );
            let centre = alpha[(ph / 2) * pw + pw / 2];
            let edge = (0..pw)
                .flat_map(|x| [alpha[x], alpha[(ph - 1) * pw + x]])
                .chain((0..ph).flat_map(|y| [alpha[y * pw], alpha[y * pw + pw - 1]]))
                .max()
                .unwrap();
            if glow {
                // A small shape's blur peaks well under full alpha, over the shape.
                assert!(centre > 64, "{path}: centre {centre}");
                assert_eq!(alpha.iter().max(), Some(&centre), "{path}");
                assert!(edge < 8, "{path}: clipped, edge alpha {edge}");
            } else if path != pulse::RING_EDGE {
                assert_eq!(centre, 255, "{path}");
            }
        }
        assert!(AppAssets
            .list("keitora/pulse/")
            .unwrap()
            .iter()
            .any(|p| p.as_ref() == pulse::RING_GLOW));
    }

    #[test]
    fn a_block_path_needs_a_real_size() {
        for bad in [
            "keitora/pulse/block-14.svg",
            "keitora/pulse/block-0x52.svg",
            "keitora/pulse/block-14xNaN.svg",
            "keitora/pulse/block-glow-14x-3.svg",
            "keitora/pulse/block-14x52.png",
            "keitora/pulse/blob.svg",
        ] {
            assert_eq!(pulse::svg(bad), None, "{bad}");
        }
    }

    /// A glow pads its shape by its spread plus 3σ (σ = blur / 2), blurs over the whole
    /// canvas in user space, and draws the grown shape at the pad.
    #[test]
    fn a_glow_is_padded_past_its_blur() {
        let g = pulse::block_glow_spec(14.0, 52.0);
        assert_eq!(g.sigma(), 5.5);
        assert_eq!(g.pad(), 18.0);
        assert!(g.pad() >= g.spread + 3.0 * g.sigma());
        assert_eq!(g.size(), (50.0, 88.0));
        let svg = g.svg();
        assert!(svg.contains(r#"viewBox="0 0 50 88""#), "{svg}");
        assert!(svg.contains(r#"filterUnits="userSpaceOnUse""#), "{svg}");
        assert!(
            svg.contains(r#"x="0" y="0" width="50" height="88""#),
            "{svg}"
        );
        assert!(svg.contains(r#"stdDeviation="5.5""#), "{svg}");
        // The shape grown by the spread: 16 x 54 at (17, 17), radius 7.
        assert!(
            svg.contains(r#"<rect x="17" y="17" width="16" height="54" rx="7" ry="7"/>"#),
            "{svg}"
        );
        assert_eq!(pulse::DOT_GLOW_SPEC.pad(), 9.0);
        assert_eq!(pulse::RING_GLOW_SPEC.size(), (44.0, 44.0));
        // The shapes are opaque black (the default fill), tinted by the element.
        let block = pulse::svg(&pulse::block(14.0, 52.0)).unwrap();
        assert!(
            block.contains(r#"<rect x="0" y="0" width="14" height="52" rx="6" ry="6"/>"#),
            "{block}"
        );
        assert!(!block.contains("fill="));
        let edge = pulse::svg(pulse::RING_EDGE).unwrap();
        assert!(edge.contains(r#"r="5""#) && edge.contains(r#"stroke-width="2""#));
    }

    #[test]
    fn the_bundled_fonts_are_truetype() {
        for f in FONTS {
            // TrueType files start with 0x00010000.
            assert_eq!(&f[..4], &[0, 1, 0, 0]);
        }
    }
}
