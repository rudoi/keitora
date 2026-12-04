//! Colour maths for the rail theme: OKLCH → sRGB (the project hues are
//! `oklch(0.78 0.11 h)` dark and `oklch(0.53 0.13 h)` light), an HSLA form with every
//! channel in `0..=1` (GPUI's `Hsla` convention), and CSS `color-mix(in srgb, …)`, which
//! is the only mixing space `App.css` uses.
//!
//! OKLab → linear sRGB uses Björn Ottosson's published matrices (the ones CSS Color 4
//! cites). The tests check against values computed independently by a browser's CSS
//! engine (headless Microsoft Edge, `getComputedStyle` of
//! `color-mix(in srgb, oklch(…) 100%, black 0%)` and of each `color-mix` case).

/// An sRGB colour, gamma-encoded, every channel in `0..=1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// Hue, saturation, lightness and alpha, every channel in `0..=1` (hue is turns).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsla {
    pub h: f32,
    pub s: f32,
    pub l: f32,
    pub a: f32,
}

/// Fully transparent black: CSS `transparent`.
pub const TRANSPARENT: Rgba = Rgba {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Rgba { r, g, b, a }
    }

    /// `#rgb`, `#rrggbb` or `#rrggbbaa` (the `#` optional); `None` if malformed.
    pub fn from_hex(hex: &str) -> Option<Self> {
        let h = hex.strip_prefix('#').unwrap_or(hex);
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        let nib = |i: usize| u8::from_str_radix(&h[i..i + 1], 16).ok().map(|n| n * 17);
        let (r, g, b, a) = match h.len() {
            3 => (nib(0)?, nib(1)?, nib(2)?, 255),
            6 => (byte(0)?, byte(2)?, byte(4)?, 255),
            8 => (byte(0)?, byte(2)?, byte(4)?, byte(6)?),
            _ => return None,
        };
        Some(Rgba::from_u8(r, g, b, a))
    }

    /// From 8-bit channels (CSS `rgba(r, g, b, a)` with `a` as `0..=255`).
    pub fn from_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        let f = |v: u8| f32::from(v) / 255.0;
        Rgba::new(f(r), f(g), f(b), f(a))
    }

    /// This colour at alpha `a`: a fade's transparent end, which shares the opaque end's
    /// hue so the blend between them never passes through black.
    pub const fn with_alpha(self, a: f32) -> Self {
        Rgba { a, ..self }
    }

    /// This colour with each channel clipped into `0..=1`.
    pub fn clamped(self) -> Self {
        let c = |v: f32| v.clamp(0.0, 1.0);
        Rgba::new(c(self.r), c(self.g), c(self.b), c(self.a))
    }

    /// The same colour as HSLA (`0..=1` channels). Hue is 0 for greys.
    #[cfg(test)]
    pub fn to_hsla(self) -> Hsla {
        let (r, g, b) = (self.r, self.g, self.b);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) / 2.0;
        let d = max - min;
        if d <= f32::EPSILON {
            return Hsla {
                h: 0.0,
                s: 0.0,
                l,
                a: self.a,
            };
        }
        let s = d / (1.0 - (2.0 * l - 1.0).abs());
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        } / 6.0;
        Hsla {
            h,
            s: s.min(1.0),
            l,
            a: self.a,
        }
    }
}

#[cfg(test)]
impl Hsla {
    /// The same colour as sRGB.
    pub fn to_rgba(self) -> Rgba {
        let c = (1.0 - (2.0 * self.l - 1.0).abs()) * self.s;
        let hp = (self.h.rem_euclid(1.0)) * 6.0;
        let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
        let (r, g, b) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = self.l - c / 2.0;
        Rgba::new(r + m, g + m, b + m, self.a)
    }
}

/// sRGB transfer function, extended to negative values by symmetry (CSS Color 4).
fn gamma_encode(x: f64) -> f64 {
    let a = x.abs();
    let v = if a <= 0.003_130_8 {
        12.92 * a
    } else {
        1.055 * a.powf(1.0 / 2.4) - 0.055
    };
    v.copysign(x)
}

/// OKLCH (`l` in `0..=1`, chroma, hue in degrees) as gamma-encoded sRGB, unclipped: an
/// out-of-gamut colour has channels outside `0..=1`.
pub fn oklch_to_srgb_unclamped(l: f64, c: f64, h_deg: f64) -> [f64; 3] {
    let h = h_deg.to_radians();
    let (a, b) = (c * h.cos(), c * h.sin());
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3;
    let g = -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3;
    let bl = -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701_0 * s3;
    [gamma_encode(r), gamma_encode(g), gamma_encode(bl)]
}

/// OKLCH as an opaque sRGB colour, each channel clipped into `0..=1` (what a browser
/// paints for an out-of-gamut colour on an sRGB display).
pub fn oklch(l: f64, c: f64, h_deg: f64) -> Rgba {
    let [r, g, b] = oklch_to_srgb_unclamped(l, c, h_deg);
    Rgba::new(r as f32, g as f32, b as f32, 1.0).clamped()
}

/// CSS `color-mix(in srgb, a p%, b)`: `p` (`0..=100`) of `a`, the rest of `b`, mixed with
/// premultiplied alpha, so mixing with `transparent` only fades the colour.
pub fn color_mix_srgb(a: Rgba, p: f32, b: Rgba) -> Rgba {
    let p1 = (p / 100.0).clamp(0.0, 1.0);
    let p2 = 1.0 - p1;
    let alpha = a.a * p1 + b.a * p2;
    if alpha <= 0.0 {
        return TRANSPARENT;
    }
    let ch = |x: f32, y: f32| (x * a.a * p1 + y * b.a * p2) / alpha;
    Rgba::new(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b), alpha)
}

/// A project's identity colour: `oklch(0.78 0.11 h)` on the dark theme,
/// `oklch(0.53 0.13 h)` on the light one.
pub fn project_color(hue_deg: u16, dark: bool) -> Rgba {
    if dark {
        oklch(0.78, 0.11, f64::from(hue_deg))
    } else {
        oklch(0.53, 0.13, f64::from(hue_deg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: f64 = 1e-3;

    #[test]
    fn with_alpha_keeps_the_hue() {
        let c = Rgba::new(0.2, 0.4, 0.6, 1.0);
        assert_eq!(c.with_alpha(0.0), Rgba::new(0.2, 0.4, 0.6, 0.0));
    }

    fn close3(got: [f64; 3], want: [f64; 3]) {
        for i in 0..3 {
            assert!(
                (got[i] - want[i]).abs() < TOL,
                "channel {i}: got {got:?}, want {want:?}"
            );
        }
    }

    fn close(got: Rgba, want: [f32; 4]) {
        let g = [got.r, got.g, got.b, got.a];
        for i in 0..4 {
            assert!(
                (g[i] - want[i]).abs() < TOL as f32,
                "channel {i}: got {g:?}, want {want:?}"
            );
        }
    }

    /// (L, C, h) and the browser's unclipped `color(srgb r g b)` for it.
    const REFERENCE: [(f64, f64, f64, [f64; 3]); 22] = [
        (0.78, 0.11, 10.0, [0.958138, 0.601349, 0.655929]),
        (0.53, 0.13, 10.0, [0.660541, 0.275807, 0.354565]),
        (0.78, 0.11, 30.0, [0.963007, 0.612568, 0.554306]),
        (0.53, 0.13, 30.0, [0.666336, 0.28777, 0.235235]),
        (0.78, 0.11, 50.0, [0.942209, 0.636361, 0.463635]),
        (0.53, 0.13, 50.0, [0.647841, 0.316759, 0.0828132]),
        (0.78, 0.11, 120.0, [0.68305, 0.760582, 0.436325]),
        (0.53, 0.13, 120.0, [0.387206, 0.461645, -0.0452928]),
        (0.78, 0.11, 210.0, [0.316923, 0.793771, 0.871082]),
        (0.53, 0.13, 210.0, [-0.261235, 0.494653, 0.583854]),
        (0.78, 0.11, 290.0, [0.714224, 0.671736, 0.97695]),
        (0.53, 0.13, 290.0, [0.423657, 0.360172, 0.693542]),
        (0.78, 0.11, 310.0, [0.803771, 0.641403, 0.926344]),
        (0.53, 0.13, 310.0, [0.512586, 0.32711, 0.640226]),
        (0.78, 0.11, 330.0, [0.876231, 0.617705, 0.850851]),
        (0.53, 0.13, 330.0, [0.581911, 0.299835, 0.561206]),
        (0.78, 0.11, 350.0, [0.92856, 0.603514, 0.757858]),
        (0.53, 0.13, 350.0, [0.631769, 0.281218, 0.463802]),
        (0.628, 0.2577, 29.23, [1.00005, 0.000209593, 0.000442659]),
        (1.0, 0.0, 0.0, [0.999871, 1.00005, 1.00007]),
        (0.0, 0.0, 0.0, [0.0, 0.0, 0.0]),
        (0.5, 0.1, 200.0, [-0.153058, 0.45306, 0.476905]),
    ];

    #[test]
    fn oklch_matches_the_browser_reference_values() {
        for (l, c, h, want) in REFERENCE {
            close3(oklch_to_srgb_unclamped(l, c, h), want);
        }
    }

    #[test]
    fn every_project_hue_matches_in_both_themes() {
        for (i, hue) in crate::theme::project_hue::PROJECT_HUES.iter().enumerate() {
            let (dl, dc, dh, dark) = REFERENCE[2 * i];
            let (ll, lc, lh, light) = REFERENCE[2 * i + 1];
            assert_eq!((dl, dc, dh), (0.78, 0.11, f64::from(*hue)));
            assert_eq!((ll, lc, lh), (0.53, 0.13, f64::from(*hue)));
            let clip = |v: [f64; 3]| v.map(|x| x.clamp(0.0, 1.0) as f32);
            let [r, g, b] = clip(dark);
            close(project_color(*hue, true), [r, g, b, 1.0]);
            let [r, g, b] = clip(light);
            close(project_color(*hue, false), [r, g, b, 1.0]);
        }
    }

    #[test]
    fn oklch_clips_an_out_of_gamut_colour() {
        let c = oklch(0.53, 0.13, 210.0);
        assert_eq!(c.r, 0.0);
        assert!(c.g > 0.0 && c.b <= 1.0);
    }

    #[test]
    fn color_mix_matches_the_browser_reference_values() {
        let hex = |h: &str| Rgba::from_hex(h).unwrap();
        close(
            color_mix_srgb(hex("#f2c14e"), 35.0, hex("#2a3330")),
            [0.439216, 0.394902, 0.229412, 1.0],
        );
        close(
            color_mix_srgb(hex("#4ea1f2"), 16.0, TRANSPARENT),
            [0.305882, 0.631373, 0.94902, 0.16],
        );
        // The browser stores rgba() alpha in 8 bits: 0.5 → 128/255, 0.8 → 204/255.
        close(
            color_mix_srgb(
                Rgba::from_u8(10, 20, 30, 128),
                40.0,
                Rgba::from_u8(200, 100, 50, 204),
            ),
            [0.564561, 0.29963, 0.172947, 0.680784],
        );
        close(
            color_mix_srgb(hex("#123456"), 5.0, hex("#abcdef")),
            [0.640588, 0.773922, 0.907255, 1.0],
        );
        assert_eq!(color_mix_srgb(TRANSPARENT, 50.0, TRANSPARENT), TRANSPARENT);
    }

    #[test]
    fn hex_parses_short_long_and_alpha_forms() {
        assert_eq!(Rgba::from_hex("#fff"), Some(Rgba::new(1.0, 1.0, 1.0, 1.0)));
        assert_eq!(
            Rgba::from_hex("000000"),
            Some(Rgba::new(0.0, 0.0, 0.0, 1.0))
        );
        assert_eq!(
            Rgba::from_hex("#ff000080").map(|c| c.a),
            Some(128.0 / 255.0)
        );
        assert_eq!(Rgba::from_hex("#ggg"), None);
        assert_eq!(Rgba::from_hex("#12345"), None);
    }

    #[test]
    fn hsla_of_the_css_named_reference_colours() {
        // CSS Color 4's hsl() definitions: red hsl(0 100% 50%), lime hsl(120 100% 50%),
        // blue hsl(240 100% 50%), white hsl(0 0% 100%), gray #808080 hsl(0 0% 50.2%),
        // and #4ea1f2 = hsl(210.0 86.4% 62.7%).
        let h = |hex: &str| Rgba::from_hex(hex).unwrap().to_hsla();
        let near = |got: Hsla, want: [f32; 4]| {
            let g = [got.h, got.s, got.l, got.a];
            for i in 0..4 {
                assert!((g[i] - want[i]).abs() < 2e-3, "got {g:?}, want {want:?}");
            }
        };
        near(h("#ff0000"), [0.0, 1.0, 0.5, 1.0]);
        near(h("#00ff00"), [1.0 / 3.0, 1.0, 0.5, 1.0]);
        near(h("#0000ff"), [2.0 / 3.0, 1.0, 0.5, 1.0]);
        near(h("#ffffff"), [0.0, 0.0, 1.0, 1.0]);
        near(h("#808080"), [0.0, 0.0, 0.50196, 1.0]);
        near(h("#4ea1f2"), [210.0 / 360.0, 0.8632, 0.6275, 1.0]);
        // A magenta-side hue wraps into 0..1.
        near(h("#ff0080"), [329.88 / 360.0, 1.0, 0.5, 1.0]);
    }

    #[test]
    fn hsla_round_trips_to_rgba() {
        for hex in [
            "#f2c14e", "#2a3330", "#4ea1f2", "#123456", "#abcdef", "#ff0080", "#777777",
        ] {
            let c = Rgba::from_hex(hex).unwrap();
            close(c.to_hsla().to_rgba(), [c.r, c.g, c.b, c.a]);
        }
        for (l, c, h, _) in REFERENCE {
            let col = oklch(l, c, h);
            close(col.to_hsla().to_rgba(), [col.r, col.g, col.b, 1.0]);
        }
    }
}
