//! The shell's app-level overlays, behind one field: absolute children of the body row
//! (painted after the stage and the diff view) and deferred, window-wide children. Named apart from `focus/overlay.rs`, the
//! pane's status overlay.
//!
//! Each overlay exists only while open (React mounts them only while open), so a closed
//! overlay costs nothing.

use gpui_kit::prelude::*;
use gpui_kit::{deferred, AnyElement, Entity, Subscription};

use crate::help::HelpOverlay;
use crate::layers;
use crate::perf_overlay::{self, PerfOverlay};
use crate::settings::{self, SettingsDrawer};

/// The open app overlays; empty means nothing is drawn over the body or the window.
#[derive(Default)]
pub struct AppOverlays {
    /// The perf overlay and the shell's subscription to it, while open.
    pub perf: Option<(Entity<PerfOverlay>, Subscription)>,
    /// The keybinding help and the shell's subscription to it, while open.
    pub help: Option<(Entity<HelpOverlay>, Subscription)>,
    /// The settings drawer and the shell's subscription to it, while open.
    pub settings: Option<(Entity<SettingsDrawer>, Subscription)>,
}

impl AppOverlays {
    /// Absolute children of the body row, painted after the stage: the perf overlay,
    /// drawn cached (it re-renders only on its own changes; uncached when `a11y` says so, see
    /// `crate::a11y::uncached`). The shell draws the diff
    /// view just before these, so it stays below the perf overlay (React z-40 < z-50).
    pub fn body_overlays(&self, a11y: bool) -> impl Iterator<Item = AnyElement> + '_ {
        self.perf.iter().map(move |(perf, _)| {
            crate::a11y::cached_view(perf.clone(), perf_overlay::cached_style(), a11y)
        })
    }

    /// Deferred, window-wide children: the settings drawer, cached at the window's size
    /// (uncached when `a11y` says so, see `crate::a11y::uncached`) and deferred at
    /// `layers::DRAWER`, then the keybinding help (it defers itself at `layers::MODAL`).
    pub fn window_overlays(&self, a11y: bool) -> impl Iterator<Item = AnyElement> + '_ {
        let drawer = self.settings.iter().map(move |(drawer, _)| {
            let view = crate::a11y::cached_view(drawer.clone(), settings::cached_style(), a11y);
            deferred(view)
                .with_priority(layers::DRAWER)
                .into_any_element()
        });
        let help = self
            .help
            .iter()
            .map(|(help, _)| help.clone().into_any_element());
        drawer.chain(help)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With nothing open the shell gains no children, so its layout doesn't change.
    #[test]
    fn nothing_open_draws_nothing() {
        let overlays = AppOverlays::default();
        assert_eq!(overlays.body_overlays(false).count(), 0);
        assert_eq!(overlays.body_overlays(true).count(), 0);
        assert_eq!(overlays.window_overlays(false).count(), 0);
        assert_eq!(overlays.window_overlays(true).count(), 0);
    }
}
