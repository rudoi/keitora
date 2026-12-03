//! Attention as OS notifications (`useAttention`'s `notifySession`): a worktree that newly
//! needs input posts a notification titled `Keitora — {worktree}`; a click brings the
//! window to the front and selects that worktree's lane, as the in-app toast's click does.
//! Where each one goes is `attention::route`: a focused app on macOS shows it in-app,
//! everywhere else it goes to the OS. Only the app itself posts OS notifications
//! (`FocusOptions::os_notifications`); other runs keep them all in-app.

use crate::rail::attention::{notification_tag, parse_notification_tag};
use gpui_kit::{AnyWindowHandle, App, Entity, SystemNotification};

use crate::rail::RailView;
use crate::store::AttentionNews;

/// Post one worktree's attention to the OS. A later one for the same worktree replaces it.
pub fn post(cx: &App, n: &AttentionNews) {
    let (tag, title) = (notification_tag(&n.key, &n.worktree), n.title());
    #[cfg(any(test, feature = "perf"))]
    crate::counters::notification_posted(crate::counters::Posted {
        tag: tag.clone(),
        title: title.clone(),
        background: n.background,
    });
    cx.show_system_notification(SystemNotification {
        tag: tag.into(),
        title: title.into(),
        body: n.body.clone().into(),
        actions: Vec::new(),
    });
}

/// Send OS notification clicks to `window`'s rail.
///
/// GPUI keeps one app-wide response handler, and gpui-component's `init` registers its own
/// for its notification list. The app shows no gpui-component notifications (its toasts
/// are its own), so this one replaces it; it must run after `gpui_kit::init`.
pub fn handle_clicks(window: AnyWindowHandle, rail: Entity<RailView>, cx: &mut App) {
    let rail = rail.downgrade();
    cx.on_system_notification_response(move |response, cx| {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        if let Some((key, worktree)) = parse_notification_tag(&response.tag) {
            let _ = rail.update(cx, |r, cx| r.jump_to(&key, &worktree, cx));
        }
    });
}
