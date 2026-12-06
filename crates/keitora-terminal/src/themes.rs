//! The terminal's ANSI palettes, ported as data from the earlier TypeScript
//! `terminalThemes`: one per theme key (the base dark and light themes plus each
//! named palette). Each background equals its app palette's base background, so
//! the terminal sits seamlessly in its pane. Selected with `--terminal-theme`.
//!
//! Colours stay CSS strings, as in TS, and resolve through [`parse_css_color`].

use keitora_term::model::Rgb;

/// A named palette of the app's theme, in React's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Palette {
    Ayu,
    Catppuccin,
    Gruvbox,
    Hacker,
    Nord,
    Solarized,
    Synthwave,
    Tokyonight,
}

impl Palette {
    /// The stored value and `data-palette` name: `ayu`, …, `tokyonight`.
    pub fn as_str(self) -> &'static str {
        match self {
            Palette::Ayu => "ayu",
            Palette::Catppuccin => "catppuccin",
            Palette::Gruvbox => "gruvbox",
            Palette::Hacker => "hacker",
            Palette::Nord => "nord",
            Palette::Solarized => "solarized",
            Palette::Synthwave => "synthwave",
            Palette::Tokyonight => "tokyonight",
        }
    }

    /// The display name.
    pub fn label(self) -> &'static str {
        match self {
            Palette::Ayu => "Ayu",
            Palette::Catppuccin => "Catppuccin",
            Palette::Gruvbox => "Gruvbox",
            Palette::Hacker => "Hacker",
            Palette::Nord => "Nord",
            Palette::Solarized => "Solarized",
            Palette::Synthwave => "SynthWave '84",
            Palette::Tokyonight => "Tokyo Night",
        }
    }
}

/// The concrete look in effect: a base theme, or a named palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeKey {
    Dark,
    Light,
    Palette(Palette),
}

impl ThemeKey {
    /// Every look: Dark, Light, then the palettes in React's order.
    pub const ALL: [ThemeKey; 10] = [
        ThemeKey::Dark,
        ThemeKey::Light,
        ThemeKey::Palette(Palette::Ayu),
        ThemeKey::Palette(Palette::Catppuccin),
        ThemeKey::Palette(Palette::Gruvbox),
        ThemeKey::Palette(Palette::Hacker),
        ThemeKey::Palette(Palette::Nord),
        ThemeKey::Palette(Palette::Solarized),
        ThemeKey::Palette(Palette::Synthwave),
        ThemeKey::Palette(Palette::Tokyonight),
    ];

    /// Whether the look is dark (every palette is).
    pub fn is_dark(self) -> bool {
        self != ThemeKey::Light
    }

    /// The terminal palette's key ([`THEMES`]).
    pub fn terminal_key(self) -> &'static str {
        match self {
            ThemeKey::Dark => "dark",
            ThemeKey::Light => "light",
            ThemeKey::Palette(p) => p.as_str(),
        }
    }
}

/// One palette, as xterm's `ITheme` spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalTheme {
    pub key: &'static str,
    pub background: &'static str,
    pub foreground: &'static str,
    pub cursor: &'static str,
    pub cursor_accent: &'static str,
    pub selection_background: &'static str,
    /// black, red, green, yellow, blue, magenta, cyan, white, then the bright eight.
    pub ansi: [&'static str; 16],
}

/// The theme used when none (or an unknown one) is asked for.
pub const DEFAULT_THEME: &str = "dark";

/// Every palette, in the TS declaration order.
pub const THEMES: [TerminalTheme; 10] = [
    TerminalTheme {
        key: "dark",
        background: "#0a0e0d",
        foreground: "#e9efed",
        cursor: "#f0c665",
        cursor_accent: "#0a0e0d",
        selection_background: "rgba(240,198,101,.28)",
        ansi: [
            "#151c1a", "#ff5d5d", "#46d18a", "#e9b13a", "#5b9dff", "#b18cff", "#4fd0b4", "#9bb0aa",
            "#637872", "#ff7b7b", "#6ee0a3", "#f5c462", "#7fb4ff", "#c7a6ff", "#5fe6cf", "#e9efed",
        ],
    },
    TerminalTheme {
        key: "light",
        background: "#ffffff",
        foreground: "#14201d",
        cursor: "#9a6b12",
        cursor_accent: "#ffffff",
        selection_background: "rgba(240,198,101,.35)",
        ansi: [
            "#14201d", "#c0392b", "#1f9d63", "#b5791a", "#2f6fe0", "#8a4fd0", "#1a9e82", "#657b75",
            "#7b908a", "#d83b3b", "#178a56", "#c67d10", "#1f5fd0", "#7a3fc0", "#0f8a72", "#3a4a45",
        ],
    },
    TerminalTheme {
        key: "ayu",
        background: "#0b0e14",
        foreground: "#bfbdb6",
        cursor: "#e6b450",
        cursor_accent: "#0b0e14",
        selection_background: "rgba(230,180,80,.28)",
        ansi: [
            "#1c212b", "#ea6c73", "#7fd962", "#f9af4f", "#53bdfa", "#cda1fa", "#90e1c6", "#c7c7c7",
            "#686868", "#f07178", "#aad94c", "#ffb454", "#59c2ff", "#d2a6ff", "#95e6cb", "#ffffff",
        ],
    },
    TerminalTheme {
        key: "catppuccin",
        background: "#11111b",
        foreground: "#cdd6f4",
        cursor: "#f5e0dc",
        cursor_accent: "#11111b",
        selection_background: "rgba(203,166,247,.28)",
        ansi: [
            "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
            "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
        ],
    },
    TerminalTheme {
        key: "gruvbox",
        background: "#1d2021",
        foreground: "#ebdbb2",
        cursor: "#fabd2f",
        cursor_accent: "#1d2021",
        selection_background: "rgba(250,189,47,.25)",
        ansi: [
            "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
            "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
        ],
    },
    TerminalTheme {
        key: "hacker",
        background: "#000000",
        foreground: "#33ff66",
        cursor: "#33ff66",
        cursor_accent: "#000000",
        selection_background: "rgba(51,255,102,.25)",
        ansi: [
            "#0d1a0d", "#ff4d4d", "#33ff66", "#d4ff33", "#33ccff", "#cc66ff", "#33ffcc", "#7acc7a",
            "#4a9e4a", "#ff7070", "#66ff8c", "#e6ff66", "#66d9ff", "#d98cff", "#66ffd9", "#c8f5c8",
        ],
    },
    TerminalTheme {
        key: "nord",
        background: "#242933",
        foreground: "#d8dee9",
        cursor: "#d8dee9",
        cursor_accent: "#242933",
        selection_background: "rgba(136,192,208,.25)",
        ansi: [
            "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
            "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4",
        ],
    },
    TerminalTheme {
        key: "solarized",
        background: "#00212b",
        foreground: "#839496",
        cursor: "#93a1a1",
        cursor_accent: "#00212b",
        selection_background: "rgba(147,161,161,.25)",
        ansi: [
            "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
            "#586e75", "#cb4b16", "#859900", "#b58900", "#268bd2", "#6c71c4", "#2aa198", "#fdf6e3",
        ],
    },
    TerminalTheme {
        key: "synthwave",
        background: "#171520",
        foreground: "#ffffff",
        cursor: "#ff7edb",
        cursor_accent: "#171520",
        selection_background: "rgba(255,126,219,.25)",
        ansi: [
            "#34294f", "#fe4450", "#72f1b8", "#fede5d", "#03edf9", "#ff7edb", "#36f9f6", "#ddd8ee",
            "#7b74a3", "#fe4450", "#72f1b8", "#f3e70f", "#03edf9", "#ff7edb", "#36f9f6", "#ffffff",
        ],
    },
    TerminalTheme {
        key: "tokyonight",
        background: "#111118",
        foreground: "#c0caf5",
        cursor: "#c0caf5",
        cursor_accent: "#111118",
        selection_background: "rgba(122,162,247,.28)",
        ansi: [
            "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
            "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5",
        ],
    },
];

/// The palette named `key` (case-insensitive).
pub fn theme(key: &str) -> Option<&'static TerminalTheme> {
    THEMES.iter().find(|t| t.key.eq_ignore_ascii_case(key))
}

/// The palette named `key`, or the default for an unknown one.
pub fn theme_or_default(key: &str) -> &'static TerminalTheme {
    theme(key).unwrap_or(&THEMES[0])
}

/// A colour with alpha (0.0 to 1.0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub rgb: Rgb,
    pub alpha: f32,
}

/// Parse `#rgb`, `#rrggbb`, `rgb(r,g,b)` or `rgba(r,g,b,a)` (an alpha such as
/// `.28`). `None` for anything else.
pub fn parse_css_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let digits: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<_>>()?;
        let rgb = match digits[..] {
            [r, g, b] => Rgb::new(r * 17, g * 17, b * 17),
            [r1, r2, g1, g2, b1, b2] => Rgb::new(r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2),
            _ => return None,
        };
        return Some(Rgba { rgb, alpha: 1.0 });
    }
    let (inner, with_alpha) = if let Some(rest) = s.strip_prefix("rgba(") {
        (rest.strip_suffix(')')?, true)
    } else {
        (s.strip_prefix("rgb(")?.strip_suffix(')')?, false)
    };
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if parts.len() != if with_alpha { 4 } else { 3 } {
        return None;
    }
    let channel = |p: &str| p.parse::<u8>().ok();
    let alpha = if with_alpha {
        let a: f32 = parts[3].parse().ok()?;
        if !(0.0..=1.0).contains(&a) {
            return None;
        }
        a
    } else {
        1.0
    };
    Some(Rgba {
        rgb: Rgb::new(channel(parts[0])?, channel(parts[1])?, channel(parts[2])?),
        alpha,
    })
}

/// A palette with every colour resolved, ready for the painter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedTheme {
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub cursor_accent: Rgb,
    pub selection: Rgba,
    pub ansi: [Rgb; 16],
}

impl ResolvedTheme {
    /// The colours a terminal snapshot resolves through.
    pub fn palette(&self) -> keitora_term::model::Palette {
        keitora_term::model::Palette {
            ansi: self.ansi,
            foreground: self.foreground,
            background: self.background,
            cursor: self.cursor,
        }
    }
}

impl TerminalTheme {
    /// Resolve every colour; `None` if one does not parse (never, for
    /// [`THEMES`], which the tests check).
    pub fn resolve(&self) -> Option<ResolvedTheme> {
        let rgb = |s: &str| parse_css_color(s).map(|c| c.rgb);
        let mut ansi = [Rgb::new(0, 0, 0); 16];
        for (slot, s) in ansi.iter_mut().zip(self.ansi) {
            *slot = rgb(s)?;
        }
        Some(ResolvedTheme {
            background: rgb(self.background)?,
            foreground: rgb(self.foreground)?,
            cursor: rgb(self.cursor)?,
            cursor_accent: rgb(self.cursor_accent)?,
            selection: parse_css_color(self.selection_background)?,
            ansi,
        })
    }

    /// Whether the palette is a light one (its background is brighter than its
    /// foreground).
    pub fn is_light(&self) -> bool {
        let lum = |s: &str| {
            parse_css_color(s).map_or(0.0, |c| {
                0.2126 * f32::from(c.rgb.r)
                    + 0.7152 * f32::from(c.rgb.g)
                    + 0.0722 * f32::from(c.rgb.b)
            })
        };
        lum(self.background) > lum(self.foreground)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every look the app's theme can resolve to has a terminal palette.
    #[test]
    fn every_theme_key_has_a_terminal_palette() {
        for key in ThemeKey::ALL {
            let t = theme(key.terminal_key()).expect("a palette for every theme key");
            assert_eq!(t.key, key.terminal_key());
        }
    }

    #[test]
    fn there_are_ten_palettes_with_unique_keys() {
        let keys: Vec<&str> = THEMES.iter().map(|t| t.key).collect();
        assert_eq!(
            keys,
            vec![
                "dark",
                "light",
                "ayu",
                "catppuccin",
                "gruvbox",
                "hacker",
                "nord",
                "solarized",
                "synthwave",
                "tokyonight"
            ]
        );
    }

    #[test]
    fn every_colour_of_every_palette_resolves() {
        for t in &THEMES {
            let r = t
                .resolve()
                .unwrap_or_else(|| panic!("{} has a bad colour", t.key));
            assert!(
                r.selection.alpha > 0.0 && r.selection.alpha < 1.0,
                "{}",
                t.key
            );
        }
    }

    #[test]
    fn every_cursor_accent_is_its_background() {
        for t in &THEMES {
            assert_eq!(t.cursor_accent, t.background, "{}", t.key);
        }
    }

    #[test]
    fn the_dark_palette_matches_the_react_app() {
        let d = theme("dark").unwrap().resolve().unwrap();
        assert_eq!(d.background, Rgb::new(0x0a, 0x0e, 0x0d));
        assert_eq!(d.foreground, Rgb::new(0xe9, 0xef, 0xed));
        assert_eq!(d.cursor, Rgb::new(0xf0, 0xc6, 0x65));
        assert_eq!(d.ansi[1], Rgb::new(0xff, 0x5d, 0x5d));
        assert_eq!(d.ansi[15], Rgb::new(0xe9, 0xef, 0xed));
        assert_eq!(d.selection.rgb, Rgb::new(240, 198, 101));
        assert!((d.selection.alpha - 0.28).abs() < 1e-6);
    }

    #[test]
    fn a_resolved_theme_is_a_snapshot_palette() {
        let d = theme("nord").unwrap().resolve().unwrap();
        let p = d.palette();
        assert_eq!(
            (p.foreground, p.background, p.cursor),
            (d.foreground, d.background, d.cursor)
        );
        assert_eq!(p.ansi, d.ansi);
    }

    #[test]
    fn only_the_light_palette_is_light() {
        let light: Vec<&str> = THEMES
            .iter()
            .filter(|t| t.is_light())
            .map(|t| t.key)
            .collect();
        assert_eq!(light, vec!["light"]);
        // Its ANSI white is a mid grey so default output stays visible.
        assert_eq!(theme("light").unwrap().ansi[7], "#657b75");
    }

    #[test]
    fn lookup_is_case_insensitive_and_falls_back_to_dark() {
        assert_eq!(theme("Nord").map(|t| t.key), Some("nord"));
        assert_eq!(theme("TOKYONIGHT").map(|t| t.key), Some("tokyonight"));
        assert!(theme("nope").is_none());
        assert_eq!(theme_or_default("nope").key, DEFAULT_THEME);
        assert_eq!(theme_or_default("ayu").key, "ayu");
    }

    #[test]
    fn css_colours_parse_in_every_spelling_the_palettes_use() {
        let c = |s| parse_css_color(s).map(|c| (c.rgb, c.alpha));
        assert_eq!(c("#0a0e0d"), Some((Rgb::new(10, 14, 13), 1.0)));
        assert_eq!(c("#FFF"), Some((Rgb::new(255, 255, 255), 1.0)));
        assert_eq!(c("rgb(1, 2, 3)"), Some((Rgb::new(1, 2, 3), 1.0)));
        let (rgb, a) = c("rgba(51,255,102,.25)").unwrap();
        assert_eq!(rgb, Rgb::new(51, 255, 102));
        assert!((a - 0.25).abs() < 1e-6);
    }

    #[test]
    fn malformed_colours_are_refused() {
        for bad in [
            "",
            "#",
            "#12",
            "#12345",
            "#gggggg",
            "#1234567",
            "rgb(1,2)",
            "rgb(1,2,300)",
            "rgba(1,2,3)",
            "rgba(1,2,3,2)",
            "rgba(1,2,3,x)",
            "red",
        ] {
            assert!(parse_css_color(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_palettes_have_distinct_backgrounds() {
        let mut bgs: Vec<&str> = THEMES.iter().map(|t| t.background).collect();
        bgs.sort_unstable();
        bgs.dedup();
        assert_eq!(bgs.len(), THEMES.len());
    }

    #[test]
    fn terminal_keys_are_distinct_and_named_like_the_stored_values() {
        let keys: Vec<_> = ThemeKey::ALL
            .into_iter()
            .map(ThemeKey::terminal_key)
            .collect();
        assert_eq!(
            keys,
            [
                "dark",
                "light",
                "ayu",
                "catppuccin",
                "gruvbox",
                "hacker",
                "nord",
                "solarized",
                "synthwave",
                "tokyonight"
            ]
        );
    }
}
