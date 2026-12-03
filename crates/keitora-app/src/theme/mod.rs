//! The app's colour tokens: the dark and light token sets (plus the rail's selection
//! tokens), each named palette (the dark set with its overrides), and a project's identity
//! palette (its colour and the `color-mix` shades of it).
//!
//! The look in effect is the [`AppTheme`] global; [`apply`] switches it live: the tokens,
//! gpui-component's colours and every window.
//!
//! Tokens are kept as the model's sRGB `Rgba` so `color-mix(in srgb, …)` can be done
//! exactly as the CSS does it; views convert to GPUI's `Hsla` at the last moment.

pub mod color;
pub mod mode;
pub mod project_hue;

use std::sync::OnceLock;

use crate::theme::color::{color_mix_srgb, project_color, Rgba, TRANSPARENT};
use crate::theme::mode::{resolve_key, ThemeMode as Mode};
use crate::theme::project_hue::project_hue;
use gpui_kit::component::{ActiveTheme, Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla};
use keitora_terminal::themes::parse_css_color;
use keitora_terminal::themes::{Palette, ThemeKey};

use crate::state_file::StateFile;

/// `#rrggbb` as an opaque colour. Only called with the literals below.
fn hex(s: &str) -> Rgba {
    Rgba::from_hex(s).unwrap_or(TRANSPARENT)
}

/// `rgba(r, g, b, a)` with a CSS alpha in `0..=1`.
fn rgba(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    let mut c = Rgba::from_u8(r, g, b, 255);
    c.a = a;
    c
}

/// A model colour as GPUI's.
pub fn hsla(c: Rgba) -> Hsla {
    gpui_kit::Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
    .into()
}

/// `color-mix(in srgb, a p%, b)`.
pub fn mix(a: Rgba, p: f32, b: Rgba) -> Rgba {
    color_mix_srgb(a, p, b)
}

/// A CSS colour (`#rrggbb` or `rgba(r, g, b, a)`). Only called with the token sets' literals.
fn css(s: &str) -> Rgba {
    parse_css_color(s).map_or(TRANSPARENT, |c| {
        let mut out = Rgba::from_u8(c.rgb.r, c.rgb.g, c.rgb.b, 255);
        out.a = c.alpha;
        out
    })
}

/// One theme's rail tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RailTheme {
    /// The look these tokens are; the caches below key on it.
    pub key: ThemeKey,
    /// For light/dark-only choices (shadows, project hues, diff colours).
    pub dark: bool,
    pub bg0: Rgba,
    pub bg1: Rgba,
    pub bg2: Rgba,
    pub bg3: Rgba,
    pub line: Rgba,
    pub tx1: Rgba,
    pub tx2: Rgba,
    pub tx3: Rgba,
    pub accent: Rgba,
    pub accent_dim: Rgba,
    pub accent2: Rgba,
    pub accent_text: Rgba,
    pub idle: Rgba,
    pub offline: Rgba,
    pub busy: Rgba,
    pub waiting: Rgba,
    pub urgent: Rgba,
    /// `--on-accent`: text on an accent fill.
    pub on_accent: Rgba,
    /// `--high`, `--normal`, `--low`: the task priority bars.
    pub high: Rgba,
    pub normal: Rgba,
    pub low: Rgba,
    /// `--sel-mark`: the active header's pill and the focused lane's bar.
    pub sel_mark: Rgba,
    /// `--sel-ring`: the focused dot's ring.
    pub sel_ring: Rgba,
    /// `--sel-tint` (percent of accent in the active header).
    pub sel_tint: f32,
    /// `--sel-edge`: the active card's border.
    pub sel_edge: Rgba,
}

impl RailTheme {
    /// `:root` and the dark `.rail` tokens.
    pub fn dark() -> Self {
        let accent = hex("#f0c665");
        RailTheme {
            key: ThemeKey::Dark,
            dark: true,
            bg0: hex("#0a0e0d"),
            bg1: hex("#0f1413"),
            bg2: hex("#151c1a"),
            bg3: hex("#1c2522"),
            line: rgba(230, 250, 245, 0.07),
            tx1: hex("#e9efed"),
            tx2: hex("#9bb0aa"),
            tx3: hex("#637872"),
            accent,
            accent_dim: rgba(240, 198, 101, 0.15),
            accent2: hex("#4fd0b4"),
            accent_text: hex("#f0c665"),
            idle: hex("#46d18a"),
            offline: hex("#76867f"),
            busy: hex("#e9b13a"),
            waiting: hex("#5b9dff"),
            urgent: hex("#ff5d5d"),
            on_accent: hex("#151205"),
            high: hex("#f5a623"),
            normal: hex("#56b6e0"),
            low: hex("#6b7585"),
            sel_mark: accent,
            sel_ring: accent,
            sel_tint: 10.0,
            sel_edge: mix(accent, 35.0, TRANSPARENT),
        }
    }

    /// A named palette: the dark set with the palette's overrides, and the dark rail
    /// selection tokens over its accent.
    pub fn palette(p: Palette) -> Self {
        let c = PaletteCss::of(p);
        let accent = css(c.accent);
        RailTheme {
            key: ThemeKey::Palette(p),
            bg0: css(c.bg[0]),
            bg1: css(c.bg[1]),
            bg2: css(c.bg[2]),
            bg3: css(c.bg[3]),
            line: css(c.line),
            tx1: css(c.tx[0]),
            tx2: css(c.tx[1]),
            tx3: css(c.tx[2]),
            accent,
            accent_dim: css(c.accent_dim),
            accent2: css(c.accent2),
            accent_text: css(c.accent_text),
            idle: css(c.idle),
            offline: css(c.offline),
            busy: css(c.busy),
            waiting: css(c.waiting),
            urgent: css(c.urgent),
            on_accent: css(c.on_accent),
            high: css(c.high),
            normal: css(c.normal),
            low: css(c.low),
            sel_mark: accent,
            sel_ring: accent,
            sel_edge: mix(accent, 35.0, TRANSPARENT),
            ..RailTheme::dark()
        }
    }

    /// `html[data-theme="light"]` and the light `.rail` tokens. The accent fill stays
    /// yellow; only its text colour deepens.
    pub fn light() -> Self {
        let accent = hex("#f0c665");
        let accent_text = hex("#9a6b12");
        RailTheme {
            key: ThemeKey::Light,
            dark: false,
            bg0: hex("#eef2f0"),
            bg1: hex("#f2f6f4"),
            bg2: hex("#f7faf8"),
            bg3: hex("#ffffff"),
            line: rgba(15, 30, 25, 0.12),
            tx1: hex("#14201d"),
            tx2: hex("#4a5f59"),
            tx3: hex("#7b908a"),
            accent,
            accent_dim: rgba(240, 198, 101, 0.28),
            accent2: hex("#1a9e82"),
            accent_text,
            idle: hex("#1f9d63"),
            offline: hex("#6a7a74"),
            busy: hex("#b5791a"),
            waiting: hex("#2f6fe0"),
            urgent: hex("#d83b3b"),
            on_accent: hex("#151205"),
            high: hex("#c67d10"),
            normal: hex("#1f88b8"),
            low: hex("#6b7585"),
            sel_mark: mix(accent, 60.0, accent_text),
            sel_ring: accent_text,
            sel_tint: 14.0,
            sel_edge: mix(accent_text, 34.0, TRANSPARENT),
        }
    }

    /// The tokens for a look, built once per key.
    pub fn for_key(key: ThemeKey) -> &'static RailTheme {
        static CELLS: [OnceLock<RailTheme>; KEYS] = [const { OnceLock::new() }; KEYS];
        CELLS[key_index(key)].get_or_init(|| match key {
            ThemeKey::Dark => RailTheme::dark(),
            ThemeKey::Light => RailTheme::light(),
            ThemeKey::Palette(p) => RailTheme::palette(p),
        })
    }

    /// The tokens for a gpui-component theme mode (Dark or Light).
    pub fn for_mode(mode: ThemeMode) -> &'static RailTheme {
        RailTheme::for_key(if mode.is_dark() {
            ThemeKey::Dark
        } else {
            ThemeKey::Light
        })
    }

    /// The tokens for the app's look: the [`AppTheme`] key, or gpui-component's mode
    /// where the app never set one (tests, rail-only paths).
    pub fn of(cx: &App) -> &'static RailTheme {
        match cx.try_global::<AppTheme>() {
            Some(a) => RailTheme::for_key(a.key),
            None => RailTheme::for_mode(cx.theme().mode),
        }
    }

    /// The active header's background (`--sel-tint` of accent over `bg-1`).
    pub fn active_head_bg(&self) -> Rgba {
        mix(self.accent, self.sel_tint, self.bg1)
    }

    /// The active open group's body wash.
    pub fn active_body_wash(&self) -> Rgba {
        mix(self.accent, 4.0, TRANSPARENT)
    }

    /// The `color-mix` shades the views draw with, worked out once per look rather than
    /// on every render.
    pub fn derived(&self) -> &'static Derived {
        static CELLS: [OnceLock<Derived>; KEYS] = [const { OnceLock::new() }; KEYS];
        CELLS[key_index(self.key)].get_or_init(|| Derived::new(self))
    }

    /// The diff view's colours, worked out once per look (kept apart from `Derived`,
    /// which the rail and board read on every render).
    pub fn diff(&self) -> &'static DiffColors {
        static CELLS: [OnceLock<DiffColors>; KEYS] = [const { OnceLock::new() }; KEYS];
        CELLS[key_index(self.key)].get_or_init(|| DiffColors::new(self))
    }
}

/// How many looks there are.
const KEYS: usize = ThemeKey::ALL.len();

/// A look's slot in the per-key caches: its place in [`ThemeKey::ALL`] (Dark, Light, then
/// the palettes in their declared order).
const fn key_index(key: ThemeKey) -> usize {
    match key {
        ThemeKey::Dark => 0,
        ThemeKey::Light => 1,
        ThemeKey::Palette(p) => 2 + p as usize,
    }
}

/// One palette's overrides, as CSS colour literals.
struct PaletteCss {
    bg: [&'static str; 4],
    line: &'static str,
    tx: [&'static str; 3],
    accent: &'static str,
    accent_dim: &'static str,
    accent2: &'static str,
    on_accent: &'static str,
    accent_text: &'static str,
    idle: &'static str,
    busy: &'static str,
    waiting: &'static str,
    offline: &'static str,
    urgent: &'static str,
    high: &'static str,
    normal: &'static str,
    low: &'static str,
}

impl PaletteCss {
    fn of(p: Palette) -> PaletteCss {
        match p {
            Palette::Ayu => PaletteCss {
                bg: ["#0b0e14", "#141821", "#1c212b", "#262c38"],
                line: "rgba(191, 189, 182, 0.08)",
                tx: ["#bfbdb6", "#8a8f98", "#5c6773"],
                accent: "#e6b450",
                accent_dim: "rgba(230, 180, 80, 0.16)",
                accent2: "#95e6cb",
                on_accent: "#0b0e14",
                accent_text: "#e6b450",
                idle: "#aad94c",
                busy: "#e6b450",
                waiting: "#59c2ff",
                offline: "#5c6773",
                urgent: "#f07178",
                high: "#ffb454",
                normal: "#39bae6",
                low: "#5c6773",
            },
            Palette::Catppuccin => PaletteCss {
                bg: ["#11111b", "#1e1e2e", "#313244", "#45475a"],
                line: "rgba(205, 214, 244, 0.08)",
                tx: ["#cdd6f4", "#a6adc8", "#7f849c"],
                accent: "#cba6f7",
                accent_dim: "rgba(203, 166, 247, 0.16)",
                accent2: "#94e2d5",
                on_accent: "#11111b",
                accent_text: "#cba6f7",
                idle: "#a6e3a1",
                busy: "#f9e2af",
                waiting: "#89b4fa",
                offline: "#7f849c",
                urgent: "#f38ba8",
                high: "#fab387",
                normal: "#89dceb",
                low: "#7f849c",
            },
            Palette::Gruvbox => PaletteCss {
                bg: ["#1d2021", "#282828", "#3c3836", "#504945"],
                line: "rgba(235, 219, 178, 0.08)",
                tx: ["#ebdbb2", "#bdae93", "#928374"],
                accent: "#fabd2f",
                accent_dim: "rgba(250, 189, 47, 0.16)",
                accent2: "#8ec07c",
                on_accent: "#1d2021",
                accent_text: "#fabd2f",
                idle: "#b8bb26",
                busy: "#fabd2f",
                waiting: "#83a598",
                offline: "#928374",
                urgent: "#fb4934",
                high: "#fe8019",
                normal: "#83a598",
                low: "#928374",
            },
            Palette::Hacker => PaletteCss {
                bg: ["#000000", "#0d1a0d", "#162c16", "#1f3f1f"],
                line: "rgba(200, 245, 200, 0.08)",
                tx: ["#c8f5c8", "#7acc7a", "#4a9e4a"],
                accent: "#33ff66",
                accent_dim: "rgba(51, 255, 102, 0.16)",
                accent2: "#33cc55",
                on_accent: "#000000",
                accent_text: "#33ff66",
                idle: "#33ff66",
                busy: "#d4ff33",
                waiting: "#33ffcc",
                offline: "#4a9e4a",
                urgent: "#ff4d4d",
                high: "#ffcc33",
                normal: "#33ffcc",
                low: "#4a9e4a",
            },
            Palette::Nord => PaletteCss {
                bg: ["#242933", "#2e3440", "#3b4252", "#434c5e"],
                line: "rgba(229, 233, 240, 0.08)",
                tx: ["#e5e9f0", "#b8c1d1", "#7b88a1"],
                accent: "#88c0d0",
                accent_dim: "rgba(136, 192, 208, 0.16)",
                accent2: "#8fbcbb",
                on_accent: "#242933",
                accent_text: "#88c0d0",
                idle: "#a3be8c",
                busy: "#ebcb8b",
                waiting: "#81a1c1",
                offline: "#7b88a1",
                urgent: "#bf616a",
                high: "#d08770",
                normal: "#88c0d0",
                low: "#7b88a1",
            },
            Palette::Solarized => PaletteCss {
                bg: ["#00212b", "#002b36", "#073642", "#234e57"],
                line: "rgba(238, 232, 213, 0.08)",
                tx: ["#eee8d5", "#93a1a1", "#657b83"],
                accent: "#b58900",
                accent_dim: "rgba(181, 137, 0, 0.16)",
                accent2: "#2aa198",
                on_accent: "#00212b",
                accent_text: "#b58900",
                idle: "#859900",
                busy: "#b58900",
                waiting: "#268bd2",
                offline: "#657b83",
                urgent: "#dc322f",
                high: "#cb4b16",
                normal: "#2aa198",
                low: "#657b83",
            },
            Palette::Synthwave => PaletteCss {
                bg: ["#171520", "#262335", "#2a2139", "#34294f"],
                line: "rgba(221, 216, 238, 0.08)",
                tx: ["#ddd8ee", "#a9a2c6", "#7b74a3"],
                accent: "#ff7edb",
                accent_dim: "rgba(255, 126, 219, 0.16)",
                accent2: "#36f9f6",
                on_accent: "#171520",
                accent_text: "#ff7edb",
                idle: "#72f1b8",
                busy: "#fede5d",
                waiting: "#36f9f6",
                offline: "#7b74a3",
                urgent: "#fe4450",
                high: "#f97e72",
                normal: "#36f9f6",
                low: "#7b74a3",
            },
            Palette::Tokyonight => PaletteCss {
                bg: ["#111118", "#1a1b26", "#24283b", "#292e42"],
                line: "rgba(192, 202, 245, 0.08)",
                tx: ["#c0caf5", "#9aa5ce", "#565f89"],
                accent: "#7aa2f7",
                accent_dim: "rgba(122, 162, 247, 0.16)",
                accent2: "#73daca",
                on_accent: "#111118",
                accent_text: "#7aa2f7",
                idle: "#9ece6a",
                busy: "#e0af68",
                waiting: "#7aa2f7",
                offline: "#565f89",
                urgent: "#f7768e",
                high: "#ff9e64",
                normal: "#7dcfff",
                low: "#565f89",
            },
        }
    }
}

// ── The look in effect ───────────────────────────────────────────────────────

/// The app's theme: the user's mode, the look it resolved to, and the OS appearance
/// System follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppTheme {
    pub mode: Mode,
    pub key: ThemeKey,
    pub os_dark: bool,
}

impl Global for AppTheme {}

/// The mode a run starts in: the `--theme` flag's, else (a run that keeps a state file)
/// the stored one or System, else Dark, so screenshots and perf runs are deterministic.
pub fn start_mode(flag: Option<Mode>, persists: bool, stored: Option<Mode>) -> Mode {
    match flag {
        Some(m) => m,
        None if persists => stored.unwrap_or(Mode::System),
        None => Mode::Dark,
    }
}

/// gpui-component's mode for a look.
fn component_mode(key: ThemeKey) -> ThemeMode {
    if key.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    }
}

/// Switch to `mode` under `os_dark`, the OS appearance System follows: set [`AppTheme`]
/// once; when the look it resolves to changed, switch gpui-component to the look's
/// light/dark mode (which reloads that mode's colours), then, in one edit, map a palette's
/// tokens onto the gpui-component colours our widgets show and set the dialog backdrop.
/// Every window refreshes. Nothing happens when mode and OS appearance are both as they
/// were. True when the look changed.
pub fn apply(mode: Mode, os_dark: bool, cx: &mut App) -> bool {
    let key = resolve_key(mode, os_dark);
    let prev = cx.try_global::<AppTheme>().copied();
    let next = AppTheme { mode, key, os_dark };
    if prev == Some(next) {
        return false;
    }
    cx.set_global(next);
    if prev.is_some_and(|a| a.key == key) {
        return false;
    }
    Theme::change(component_mode(key), None, cx);
    let t = RailTheme::for_key(key);
    Theme::update(cx, |th| {
        if let ThemeKey::Palette(_) = key {
            component_palette(th, t);
        }
        th.overlay = crate::dialog::backdrop();
    });
    true
}

/// A palette's tokens on gpui-component's colours (Dark and Light keep the mode's own).
fn component_palette(th: &mut Theme, t: &RailTheme) {
    th.background = hsla(t.bg1);
    th.foreground = hsla(t.tx1);
    th.border = hsla(t.line);
    th.input = hsla(t.line);
    th.ring = hsla(t.accent);
    th.caret = hsla(t.accent);
    th.muted = hsla(t.bg2);
    th.muted_foreground = hsla(t.tx3);
    th.primary = hsla(t.accent);
    th.primary_foreground = hsla(t.on_accent);
    th.accent = hsla(t.bg3);
    th.accent_foreground = hsla(t.tx1);
    th.popover = hsla(t.bg2);
    th.popover_foreground = hsla(t.tx1);
    th.list_active = hsla(t.accent_dim);
    th.list_hover = hsla(t.bg3);
    th.selection = hsla(mix(t.accent, 30.0, TRANSPARENT));
    // `--color-scrollbar` and its hover: the palette's tx-2, faded.
    th.scrollbar_thumb = hsla(mix(t.tx2, 22.0, TRANSPARENT));
    th.scrollbar_thumb_hover = hsla(mix(t.tx2, 40.0, TRANSPARENT));
}

/// The user chose `mode` (the Appearance select): apply it under the OS appearance the app
/// last saw, and save it when it is a new mode. Only a choice is saved: a run's `--theme`
/// and the OS's changes go through [`apply`]. True when the look changed.
pub fn choose_mode(mode: Mode, state: &StateFile, cx: &mut App) -> bool {
    let prev = cx.try_global::<AppTheme>().copied();
    let os_dark = prev.is_none_or(|a| a.os_dark);
    let changed = apply(mode, os_dark, cx);
    if prev.map(|a| a.mode) != Some(mode) {
        if let Err(e) = state.save_theme(mode) {
            eprintln!("keitora-app: could not save the theme: {e}");
        }
    }
    changed
}

/// The OS appearance changed: System follows it; any other mode stays. Nothing happens
/// when the app already saw it.
pub fn os_appearance(os_dark: bool, cx: &mut App) -> bool {
    let mode = cx.try_global::<AppTheme>().map_or(Mode::Dark, |a| a.mode);
    apply(mode, os_dark, cx)
}

/// Whether a window appearance is dark.
pub fn is_dark_appearance(a: gpui_kit::WindowAppearance) -> bool {
    matches!(
        a,
        gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
    )
}

/// Shades mixed from a theme's tokens (`color-mix(in srgb, …)` in the CSS).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Derived {
    /// The active header's background.
    pub active_head_bg: Rgba,
    /// The active open group's body wash.
    pub active_body_wash: Rgba,
    /// The lifted copy's fill for the active project.
    pub preview_active_bg: Rgba,
    /// An action button's border while hovered or lit.
    pub act_hover_border: Rgba,
    /// A hovered lane card's border.
    pub lane_hover_border: Rgba,
    /// The selected lane card's border.
    pub lane_sel_border: Rgba,
    /// The needs-input ring around the header's waiting dot.
    pub wait_ring: Rgba,
    /// The brokered block's and the escalated badge's fill.
    pub waiting_wash: Rgba,
    /// The deciding badge's dashed border.
    pub deciding_border: Rgba,
    /// The stage chip's tones: gate, warn and default fills and borders.
    pub gate_bg: Rgba,
    pub gate_border: Rgba,
    pub warn_bg: Rgba,
    pub warn_border: Rgba,
    pub stage_border: Rgba,
    /// The board's colours, already in GPUI's form: a card reads them as they are.
    pub board: BoardColors,
}

/// The diff view's colours (`--diff-*` and `.tok-*` in `index.css`, plus the rail tokens
/// it draws with), converted once per theme mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiffColors {
    pub bg0: Hsla,
    pub bg1: Hsla,
    pub bg2: Hsla,
    pub bg3: Hsla,
    pub line: Hsla,
    pub tx1: Hsla,
    pub tx2: Hsla,
    pub tx3: Hsla,
    pub accent: Hsla,
    pub accent_dim: Hsla,
    pub accent_text: Hsla,
    pub accent2: Hsla,
    pub idle: Hsla,
    pub busy: Hsla,
    pub waiting: Hsla,
    pub urgent: Hsla,
    /// An added line: its fill, text and left edge (`.dln-add`).
    pub add_bg: Hsla,
    pub add_tx: Hsla,
    pub add_edge: Hsla,
    /// A deleted line (`.dln-del`).
    pub del_bg: Hsla,
    pub del_tx: Hsla,
    pub del_edge: Hsla,
    /// The gutters' fills on added and deleted lines (`.dgut-*`).
    pub gutter_add: Hsla,
    pub gutter_del: Hsla,
    /// Token colours by class id (`TOKEN_CLASSES` order).
    pub tokens: [Hsla; 12],
}

impl DiffColors {
    pub fn new(t: &RailTheme) -> Self {
        let pick = |dark: &str, light: &str| hsla(hex(if t.dark { dark } else { light }));
        let pick_rgba = |dark: (u8, u8, u8, f32), light: (u8, u8, u8, f32)| {
            let (r, g, b, a) = if t.dark { dark } else { light };
            hsla(rgba(r, g, b, a))
        };
        DiffColors {
            bg0: hsla(t.bg0),
            bg1: hsla(t.bg1),
            bg2: hsla(t.bg2),
            bg3: hsla(t.bg3),
            line: hsla(t.line),
            tx1: hsla(t.tx1),
            tx2: hsla(t.tx2),
            tx3: hsla(t.tx3),
            accent: hsla(t.accent),
            accent_dim: hsla(t.accent_dim),
            accent_text: hsla(t.accent_text),
            accent2: hsla(t.accent2),
            idle: hsla(t.idle),
            busy: hsla(t.busy),
            waiting: hsla(t.waiting),
            urgent: hsla(t.urgent),
            add_bg: pick_rgba((70, 209, 138, 0.16), (26, 127, 55, 0.13)),
            add_tx: pick("#bdeccc", "#0a4a1d"),
            add_edge: pick("#46d18a", "#1a7f37"),
            del_bg: pick_rgba((255, 93, 93, 0.15), (207, 34, 46, 0.11)),
            del_tx: pick("#ffc9c9", "#6e0411"),
            del_edge: pick("#ff5d5d", "#cf222e"),
            gutter_add: pick_rgba((70, 209, 138, 0.22), (26, 127, 55, 0.20)),
            gutter_del: pick_rgba((255, 93, 93, 0.22), (207, 34, 46, 0.18)),
            tokens: [
                pick("#ff9e64", "#b45309"),
                pick("#9ece6a", "#1a7f37"),
                pick("#5c7268", "#6b7280"),
                pick("#d4a0ff", "#7c3aed"),
                pick("#5fd0b4", "#0f766e"),
                pick("#7aa2f7", "#1d4ed8"),
                pick("#d4a0ff", "#7c3aed"),
                pick("#89a0a8", "#4b5563"),
                pick("#89a0a8", "#4b5563"),
                pick("#73daca", "#0e7490"),
                pick("#cdd6cf", "#111827"),
                pick("#5fd0b4", "#0f766e"),
            ],
        }
    }
}

/// The board's colours as GPUI `Hsla`, mixed and converted once per theme mode, so a
/// card's render is field reads (no hex parsing, `color-mix` or conversion per card).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardColors {
    pub bg0: Hsla,
    pub bg2: Hsla,
    pub bg3: Hsla,
    pub line: Hsla,
    pub tx1: Hsla,
    pub tx2: Hsla,
    pub tx3: Hsla,
    pub accent: Hsla,
    pub accent_dim: Hsla,
    pub accent_text: Hsla,
    pub idle: Hsla,
    pub urgent: Hsla,
    /// `--on-accent`: text on an accent fill.
    pub on_accent: Hsla,
    /// `PRIORITY_BAR`, by `Priority` (low, normal, high, urgent).
    pub priority: [Hsla; 4],
    /// A card's border: emphasized (ready or sent), reserved (dashed), selected.
    pub card_emph: Hsla,
    pub card_reserved: Hsla,
    pub card_selected: Hsla,
    /// The selected card's ring.
    pub card_ring: Hsla,
    /// A reserved card's dashed rail, and an emphasized one's.
    pub rail_reserved: Hsla,
    pub rail_emph: Hsla,
    /// The accent pills' border (`sent ✓`, `queued`, the New button).
    pub accent_pill_border: Hsla,
    /// The blocked pill's fill.
    pub blocked_bg: Hsla,
    /// An empty lane's dashed border.
    pub empty_border: Hsla,
    /// The tag filter's count badge fill.
    pub filter_badge: Hsla,
    /// The decision chips: Dispatch's fill, Queue's text and border.
    pub chip_dispatch_bg: Hsla,
    pub chip_queue_fg: Hsla,
    pub chip_queue_border: Hsla,
    /// A lane body's fill under a dispatch target.
    pub drop_strong: Hsla,
    /// The lifted copy's ring and shadow.
    pub preview_ring: Hsla,
    pub preview_lift: Hsla,
}

impl BoardColors {
    pub fn new(t: &RailTheme) -> Self {
        let accent = |p: f32| hsla(mix(t.accent, p, TRANSPARENT));
        BoardColors {
            bg0: hsla(t.bg0),
            bg2: hsla(t.bg2),
            bg3: hsla(t.bg3),
            line: hsla(t.line),
            tx1: hsla(t.tx1),
            tx2: hsla(t.tx2),
            tx3: hsla(t.tx3),
            accent: hsla(t.accent),
            accent_dim: hsla(t.accent_dim),
            accent_text: hsla(t.accent_text),
            idle: hsla(t.idle),
            urgent: hsla(t.urgent),
            on_accent: hsla(t.on_accent),
            priority: [hsla(t.low), hsla(t.normal), hsla(t.high), hsla(t.urgent)],
            card_emph: accent(60.0),
            card_reserved: accent(30.0),
            card_selected: accent(55.0),
            card_ring: accent(25.0),
            rail_reserved: accent(50.0),
            rail_emph: accent(70.0),
            accent_pill_border: accent(40.0),
            blocked_bg: hsla(mix(t.urgent, 10.0, TRANSPARENT)),
            empty_border: hsla(mix(t.line, 60.0, TRANSPARENT)),
            filter_badge: accent(20.0),
            chip_dispatch_bg: accent(20.0),
            chip_queue_fg: hsla(mix(t.accent_text, 70.0, TRANSPARENT)),
            chip_queue_border: accent(30.0),
            drop_strong: accent(18.0),
            preview_ring: accent(40.0),
            preview_lift: hsla(if t.dark {
                Rgba::new(0.0, 0.0, 0.0, 0.45)
            } else {
                Rgba::new(15.0 / 255.0, 30.0 / 255.0, 25.0 / 255.0, 0.16)
            }),
        }
    }
}

impl Derived {
    pub fn new(t: &RailTheme) -> Self {
        Derived {
            active_head_bg: t.active_head_bg(),
            active_body_wash: t.active_body_wash(),
            preview_active_bg: mix(t.accent, t.sel_tint, t.bg3),
            act_hover_border: mix(t.accent, 35.0, t.line),
            lane_hover_border: mix(t.accent, 28.0, t.line),
            lane_sel_border: mix(t.accent, 55.0, TRANSPARENT),
            wait_ring: mix(t.waiting, 35.0, TRANSPARENT),
            waiting_wash: mix(t.waiting, 16.0, TRANSPARENT),
            deciding_border: mix(t.waiting, 60.0, TRANSPARENT),
            gate_bg: mix(t.urgent, 15.0, TRANSPARENT),
            gate_border: mix(t.urgent, 32.0, TRANSPARENT),
            warn_bg: mix(t.busy, 12.0, TRANSPARENT),
            warn_border: mix(t.busy, 30.0, TRANSPARENT),
            stage_border: mix(t.accent, 26.0, TRANSPARENT),
            board: BoardColors::new(t),
        }
    }
}

/// A project's identity palette (`.rail-group` and its children).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectPalette {
    /// `--proj`: the hue at full strength (monogram, drive badge text).
    pub proj: Rgba,
    /// `--card-bg`: a faint wash of the hue over the rail surface.
    pub card_bg: Rgba,
    /// `--card-bg-pinned`: a pinned header's fill, opaque over the list behind it.
    pub card_bg_pinned: Rgba,
    /// The card's hairline border.
    pub border: Rgba,
    /// The lane spine.
    pub spine: Rgba,
    /// The drive badge's fill and border.
    pub badge_bg: Rgba,
    pub badge_border: Rgba,
    /// The monogram tile's fill on a plain header and on the active one.
    pub tile_on_card: Rgba,
    pub tile_on_active: Rgba,
    /// The monogram tile's inset ring.
    pub tile_ring: Rgba,
}

impl ProjectPalette {
    /// The palette for the project with registry key `key`.
    pub fn for_key(key: &str, t: &RailTheme) -> Self {
        let proj = project_color(project_hue(key), t.dark);
        let card_bg = if t.dark {
            mix(proj, 5.0, t.bg1)
        } else {
            mix(proj, 4.0, t.bg2)
        };
        ProjectPalette {
            proj,
            card_bg,
            card_bg_pinned: if t.dark {
                mix(proj, 6.0, t.bg0)
            } else {
                mix(proj, 5.0, t.bg1)
            },
            border: mix(proj, 12.0, t.line),
            spine: mix(proj, 45.0, TRANSPARENT),
            badge_bg: mix(proj, 14.0, TRANSPARENT),
            badge_border: mix(proj, 32.0, TRANSPARENT),
            tile_on_card: tile_bg(proj, card_bg),
            tile_on_active: tile_bg(proj, t.active_head_bg()),
            tile_ring: mix(proj, 34.0, TRANSPARENT),
        }
    }

    /// The monogram tile's fill over a header background.
    pub fn tile_bg(&self, head_bg: Rgba) -> Rgba {
        tile_bg(self.proj, head_bg)
    }
}

fn tile_bg(proj: Rgba, head_bg: Rgba) -> Rgba {
    mix(proj, 18.0, head_bg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rgba, b: Rgba) -> bool {
        [(a.r, b.r), (a.g, b.g), (a.b, b.b), (a.a, b.a)]
            .iter()
            .all(|(x, y)| (x - y).abs() < 1e-3)
    }

    #[test]
    fn dark_and_light_tokens_match_the_css() {
        let d = RailTheme::dark();
        let l = RailTheme::light();
        assert!(d.dark && !l.dark);
        assert_eq!(d.bg1, Rgba::from_u8(0x0f, 0x14, 0x13, 255));
        assert_eq!(l.bg3, Rgba::from_u8(255, 255, 255, 255));
        assert!((d.line.a - 0.07).abs() < 1e-6);
        assert!((l.line.a - 0.12).abs() < 1e-6);
        // The accent fill is shared; only the light accent text deepens.
        assert_eq!(d.accent, l.accent);
        assert_ne!(d.accent_text, l.accent_text);
    }

    #[test]
    fn light_selection_marks_lean_toward_the_accent_text() {
        let l = RailTheme::light();
        assert!(close(l.sel_mark, mix(l.accent, 60.0, l.accent_text)));
        assert_eq!(l.sel_ring, l.accent_text);
        assert_eq!(RailTheme::dark().sel_mark, RailTheme::dark().accent);
        // `color-mix(… 35%, transparent)` only fades the colour.
        let edge = RailTheme::dark().sel_edge;
        assert!((edge.a - 0.35).abs() < 1e-4);
        assert!(close(
            Rgba::new(edge.r, edge.g, edge.b, 1.0),
            RailTheme::dark().accent
        ));
    }

    #[test]
    fn the_mode_picks_the_token_set() {
        assert!(RailTheme::for_mode(ThemeMode::Dark).dark);
        assert!(!RailTheme::for_mode(ThemeMode::Light).dark);
    }

    #[test]
    fn a_project_palette_follows_its_hue_and_theme() {
        let d = RailTheme::dark();
        let l = RailTheme::light();
        let pd = ProjectPalette::for_key("my-game", &d);
        let pl = ProjectPalette::for_key("my-game", &l);
        let hue = project_hue("my-game");
        assert_eq!(pd.proj, project_color(hue, true));
        assert_eq!(pl.proj, project_color(hue, false));
        // Card washes are opaque (a pinned header never shows lanes through it) and sit
        // close to the rail surface.
        assert!((pd.card_bg.a - 1.0).abs() < 1e-6);
        assert!(close(pd.card_bg, mix(pd.proj, 5.0, d.bg1)));
        assert!(close(pl.card_bg, mix(pl.proj, 4.0, l.bg2)));
        // The spine and badge shades are the hue faded, not darkened.
        assert!((pd.spine.a - 0.45).abs() < 1e-4);
        assert!((pd.badge_bg.a - 0.14).abs() < 1e-4);
        // Different keys can land on different hues.
        assert_ne!(
            ProjectPalette::for_key("shared-tools", &d).proj,
            ProjectPalette::for_key("proj", &d).proj
        );
    }

    #[test]
    fn derived_shades_are_the_mixes_and_cached_per_mode() {
        let d = RailTheme::dark();
        let x = d.derived();
        assert!(close(x.active_head_bg, d.active_head_bg()));
        assert!(close(x.act_hover_border, mix(d.accent, 35.0, d.line)));
        assert!(std::ptr::eq(
            x,
            RailTheme::for_mode(ThemeMode::Dark).derived()
        ));
        assert!(!std::ptr::eq(x, RailTheme::light().derived()));
        let pal = ProjectPalette::for_key("proj", &d);
        assert!(close(pal.tile_on_active, pal.tile_bg(d.active_head_bg())));
        assert!(close(pal.tile_on_card, pal.tile_bg(pal.card_bg)));
    }

    #[test]
    fn board_colours_are_the_tokens_and_their_mixes_in_gpuis_form() {
        let as_rgba = |h: Hsla| {
            let c: gpui_kit::Rgba = h.into();
            Rgba::new(c.r, c.g, c.b, c.a)
        };
        for t in [RailTheme::dark(), RailTheme::light()] {
            let b = t.derived().board;
            assert!(close(as_rgba(b.tx1), t.tx1));
            assert!(close(
                as_rgba(b.card_emph),
                mix(t.accent, 60.0, TRANSPARENT)
            ));
            assert!(close(as_rgba(b.priority[3]), t.urgent));
            assert!(close(as_rgba(b.on_accent), hex("#151205")));
        }
        let (d, l) = (
            RailTheme::dark().derived().board,
            RailTheme::light().derived().board,
        );
        assert!(close(as_rgba(d.priority[2]), hex("#f5a623")));
        assert!(close(as_rgba(l.priority[1]), hex("#1f88b8")));
        assert_eq!(d.priority[0], l.priority[0], "low is the same in both");
    }

    #[test]
    fn dark_and_light_keep_their_on_accent_and_priority_colours() {
        let (d, l) = (RailTheme::dark(), RailTheme::light());
        assert_eq!((d.key, l.key), (ThemeKey::Dark, ThemeKey::Light));
        for t in [d, l] {
            assert_eq!(t.on_accent, hex("#151205"));
            assert_eq!(t.low, hex("#6b7585"));
        }
        assert_eq!((d.normal, d.high), (hex("#56b6e0"), hex("#f5a623")));
        assert_eq!((l.normal, l.high), (hex("#1f88b8"), hex("#c67d10")));
    }

    /// A look's cache slot is its place in `ThemeKey::ALL`.
    #[test]
    fn every_key_has_its_own_slot_in_order() {
        for (i, key) in ThemeKey::ALL.into_iter().enumerate() {
            assert_eq!(key_index(key), i, "{key:?}");
        }
    }

    #[test]
    fn every_cache_is_per_look() {
        for a in ThemeKey::ALL {
            let ta = RailTheme::for_key(a);
            assert_eq!(ta.key, a);
            assert!(std::ptr::eq(ta, RailTheme::for_key(a)));
            assert!(std::ptr::eq(ta.derived(), RailTheme::for_key(a).derived()));
            assert!(std::ptr::eq(ta.diff(), RailTheme::for_key(a).diff()));
            // What is cached is this look's own mix.
            assert_eq!(*ta.derived(), Derived::new(ta), "{a:?}");
            assert_eq!(*ta.diff(), DiffColors::new(ta), "{a:?}");
            for b in ThemeKey::ALL.into_iter().filter(|b| *b != a) {
                let tb = RailTheme::for_key(b);
                assert_ne!(ta, tb, "{a:?} vs {b:?}");
                assert_ne!(ta.derived(), tb.derived(), "{a:?} vs {b:?}");
                assert_ne!(ta.diff(), tb.diff(), "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn a_run_starts_in_the_flag_the_stored_mode_system_or_dark() {
        let nord = Mode::Palette(Palette::Nord);
        assert_eq!(start_mode(Some(Mode::Light), true, Some(nord)), Mode::Light);
        assert_eq!(start_mode(Some(nord), false, None), nord);
        assert_eq!(start_mode(None, true, Some(nord)), nord);
        assert_eq!(start_mode(None, true, None), Mode::System);
        assert_eq!(
            start_mode(None, false, Some(nord)),
            Mode::Dark,
            "nothing read"
        );
    }

    fn init(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_kit::init);
    }

    #[gpui::test]
    fn the_look_falls_back_to_gpui_components_mode_until_set(cx: &mut gpui::TestAppContext) {
        init(cx);
        cx.update(|cx| {
            Theme::change(ThemeMode::Light, None, cx);
            assert_eq!(RailTheme::of(cx).key, ThemeKey::Light);
            assert!(apply(Mode::Palette(Palette::Gruvbox), true, cx));
            assert_eq!(RailTheme::of(cx).key, ThemeKey::Palette(Palette::Gruvbox));
            assert!(
                cx.theme().mode.is_dark(),
                "palettes draw gpui-component dark"
            );
        });
    }

    #[gpui::test]
    fn apply_maps_a_palette_and_is_a_no_op_on_the_same_key(cx: &mut gpui::TestAppContext) {
        init(cx);
        cx.update(|cx| {
            assert!(apply(Mode::Dark, true, cx));
            let dark_bg = cx.theme().background;
            assert_eq!(cx.theme().overlay, crate::dialog::backdrop());
            assert!(!apply(Mode::Dark, true, cx), "the same mode");
            assert!(!apply(Mode::Dark, false, cx), "the same look");
            assert!(apply(Mode::Palette(Palette::Nord), true, cx));
            let t = RailTheme::for_key(ThemeKey::Palette(Palette::Nord));
            assert_eq!(cx.theme().background, hsla(t.bg1));
            assert_eq!(cx.theme().primary_foreground, hsla(t.on_accent));
            assert_eq!(cx.theme().overlay, crate::dialog::backdrop());
            // Back to Dark: gpui-component's own dark colours, not the palette's.
            assert!(apply(Mode::Dark, true, cx));
            assert_eq!(cx.theme().background, dark_bg);
            assert!(apply(Mode::Light, true, cx));
            assert!(!cx.theme().mode.is_dark());
        });
    }

    #[gpui::test]
    fn system_follows_the_injected_os_appearance(cx: &mut gpui::TestAppContext) {
        init(cx);
        cx.update(|cx| {
            apply(Mode::System, false, cx);
            assert_eq!(RailTheme::of(cx).key, ThemeKey::Light);
            assert!(os_appearance(true, cx));
            assert_eq!(RailTheme::of(cx).key, ThemeKey::Dark);
            assert!(!os_appearance(true, cx), "no change");
            let nord = Mode::Palette(Palette::Nord);
            apply(nord, true, cx);
            assert!(!os_appearance(false, cx), "a palette ignores the OS");
            let a = *cx.global::<AppTheme>();
            assert_eq!(
                (a.mode, a.key, a.os_dark),
                (nord, ThemeKey::Palette(Palette::Nord), false)
            );
        });
    }

    #[test]
    fn hsla_round_trips_a_token() {
        let h = hsla(RailTheme::dark().idle);
        let back: gpui_kit::Rgba = h.into();
        let idle = RailTheme::dark().idle;
        assert!((back.r - idle.r).abs() < 1e-3);
        assert!((back.g - idle.g).abs() < 1e-3);
        assert!((back.b - idle.b).abs() < 1e-3);
    }
}
