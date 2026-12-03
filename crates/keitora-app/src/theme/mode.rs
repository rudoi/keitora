//! The app's theme modes and the look each resolves to (`src/lib/theme.ts`): System, Dark,
//! Light, or one of the named palettes, which are all dark.

use keitora_terminal::themes::{Palette, ThemeKey};

/// Every palette, in React's order.
#[cfg(test)]
pub const PALETTES: [Palette; 8] = [
    Palette::Ayu,
    Palette::Catppuccin,
    Palette::Gruvbox,
    Palette::Hacker,
    Palette::Nord,
    Palette::Solarized,
    Palette::Synthwave,
    Palette::Tokyonight,
];

/// The user's theme choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ThemeMode {
    /// Follows the OS light/dark setting.
    #[default]
    System,
    Dark,
    Light,
    Palette(Palette),
}

/// Every mode, in React's order (`THEME_MODES`).
pub const THEME_MODES: [ThemeMode; 11] = [
    ThemeMode::System,
    ThemeMode::Dark,
    ThemeMode::Light,
    ThemeMode::Palette(Palette::Ayu),
    ThemeMode::Palette(Palette::Catppuccin),
    ThemeMode::Palette(Palette::Gruvbox),
    ThemeMode::Palette(Palette::Hacker),
    ThemeMode::Palette(Palette::Nord),
    ThemeMode::Palette(Palette::Solarized),
    ThemeMode::Palette(Palette::Synthwave),
    ThemeMode::Palette(Palette::Tokyonight),
];

impl ThemeMode {
    /// The display name (`themeLabel`).
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::System => "System",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
            ThemeMode::Palette(p) => p.label(),
        }
    }

    /// The stored value: `system`, `dark`, `light` or the palette's name.
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
            ThemeMode::Palette(p) => p.as_str(),
        }
    }

    /// A stored value as a mode, or `None` when it names none (`isThemeMode`).
    pub fn parse(s: &str) -> Option<ThemeMode> {
        THEME_MODES.into_iter().find(|m| m.as_str() == s)
    }
}

/// The concrete look for `mode` under the OS preference (`resolveThemeKey`): a palette
/// itself; otherwise System follows the OS and Light and Dark stay (`resolveTheme`).
pub fn resolve_key(mode: ThemeMode, os_dark: bool) -> ThemeKey {
    match mode {
        ThemeMode::Palette(p) => ThemeKey::Palette(p),
        ThemeMode::System if os_dark => ThemeKey::Dark,
        ThemeMode::System | ThemeMode::Light => ThemeKey::Light,
        ThemeMode::Dark => ThemeKey::Dark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_follows_the_os_for_system() {
        assert_eq!(resolve_key(ThemeMode::System, true), ThemeKey::Dark);
        assert_eq!(resolve_key(ThemeMode::System, false), ThemeKey::Light);
    }

    #[test]
    fn resolve_keeps_explicit_light_and_dark_regardless_of_the_os() {
        assert_eq!(resolve_key(ThemeMode::Light, true), ThemeKey::Light);
        assert_eq!(resolve_key(ThemeMode::Dark, false), ThemeKey::Dark);
    }

    #[test]
    fn resolve_turns_every_named_palette_dark() {
        for p in PALETTES {
            assert!(resolve_key(ThemeMode::Palette(p), false).is_dark());
        }
    }

    #[test]
    fn resolve_key_returns_the_palette_itself_for_a_named_palette() {
        assert_eq!(
            resolve_key(ThemeMode::Palette(Palette::Nord), false),
            ThemeKey::Palette(Palette::Nord)
        );
    }

    #[test]
    fn resolve_key_returns_the_resolved_base_theme_otherwise() {
        assert_eq!(resolve_key(ThemeMode::System, false), ThemeKey::Light);
        assert_eq!(resolve_key(ThemeMode::Dark, false), ThemeKey::Dark);
    }

    #[test]
    fn parse_accepts_every_listed_mode_and_rejects_anything_else() {
        for m in THEME_MODES {
            assert_eq!(ThemeMode::parse(m.as_str()), Some(m));
        }
        assert_eq!(ThemeMode::parse("solarised"), None);
        assert_eq!(ThemeMode::parse(""), None);
    }

    #[test]
    fn modes_are_in_reacts_order_with_reacts_stored_values() {
        let stored: Vec<_> = THEME_MODES.into_iter().map(ThemeMode::as_str).collect();
        assert_eq!(
            stored,
            [
                "system",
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
    fn labels_every_mode() {
        let labels: Vec<_> = THEME_MODES.into_iter().map(ThemeMode::label).collect();
        assert_eq!(
            labels,
            [
                "System",
                "Dark",
                "Light",
                "Ayu",
                "Catppuccin",
                "Gruvbox",
                "Hacker",
                "Nord",
                "Solarized",
                "SynthWave '84",
                "Tokyo Night"
            ]
        );
    }

    #[test]
    fn default_mode_is_system() {
        assert_eq!(ThemeMode::default(), ThemeMode::System);
    }

    #[test]
    fn every_key_is_reachable_and_only_light_is_light() {
        for key in ThemeKey::ALL {
            assert!(THEME_MODES
                .into_iter()
                .any(|m| resolve_key(m, true) == key || resolve_key(m, false) == key));
            assert_eq!(key.is_dark(), key != ThemeKey::Light);
        }
    }
}
