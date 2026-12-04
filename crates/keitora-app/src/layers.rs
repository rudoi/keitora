//! The app's paint layers. GPUI has no z-index: elements paint in tree order, and
//! `deferred(..).with_priority(n)` lifts one above every deferred element with a lower
//! priority. gpui-component already paints at fixed priorities, written here as reference
//! constants (values it picks, not ones we choose); [`MODAL`] and [`TOAST`] are ours.
//!
//! The in-flow banners need no layer. The pane overlays (the drive banner, the update hint,
//! the transfer overlay) need none either: they are absolute children of the stage pane,
//! painted after the cached pane (React's z-12 and z-15 inside `.pane`), and they are not
//! deferred, so every dialog, popup, [`MODAL`] and [`TOAST`] paints above them. The perf overlay is an absolute child of the body
//! row, painted after the stage (React's z-50 rank): above the stage and the board, below
//! menus, modals and toasts.
//!
//! **The settings drawer** paints at [`DRAWER`]: above the stage, the banners and the perf
//! overlay, below gpui-component's dialogs, so the dialogs it opens sit on top of it.
//!
//! **Dialogs:** the app's dialogs, the quit confirmation included, are gpui-component
//! dialogs (`10 + n`): above the banners and the perf overlay, below popups, [`MODAL`] and
//! [`TOAST`], as the earlier TypeScript app's dialogs sat under its toasts (see
//! `docs/dialogs.md`).

/// The settings drawer: below every dialog, so the ones it opens paint over it.
pub const DRAWER: usize = 5;
/// gpui-component's dialogs: `10 + n` for the n-th open dialog.
#[cfg_attr(not(test), allow(dead_code))] // reference only
pub const GPUI_COMPONENT_DIALOG_BASE: usize = 10;
/// gpui-component's notification stack: `11 + open dialogs`.
#[cfg_attr(not(test), allow(dead_code))] // reference only
pub const GPUI_COMPONENT_NOTIFICATION_BASE: usize = 11;
/// gpui-component's popups and menus (`gpui_base::POPUP_PRIORITY`); submenus add 1 per level.
#[cfg_attr(not(test), allow(dead_code))] // reference only
pub const GPUI_COMPONENT_POPUP: usize = 100;
/// Our modal overlays (the keybinding help): above popups.
pub const MODAL: usize = 500;
/// Our toasts: above every modal.
pub const TOAST: usize = 1_000;

#[cfg(test)]
mod tests {
    use super::*;

    /// The drawer sits under gpui-component's dialogs; the modals above everything it
    /// paints, below the toasts.
    #[test]
    fn layers_are_strictly_ordered() {
        let order = [
            DRAWER,
            GPUI_COMPONENT_DIALOG_BASE,
            GPUI_COMPONENT_NOTIFICATION_BASE,
            GPUI_COMPONENT_POPUP,
            MODAL,
            TOAST,
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    }

    /// The reference constant is gpui-component's real popup priority.
    #[test]
    fn the_popup_constant_matches_gpui_component() {
        assert_eq!(GPUI_COMPONENT_POPUP, gpui_kit::base::POPUP_PRIORITY);
    }

    /// The toast layer paints at the scale's toast priority.
    #[test]
    fn toasts_paint_at_the_toast_layer() {
        assert_eq!(crate::toast::LAYER_PRIORITY, TOAST);
    }
}
