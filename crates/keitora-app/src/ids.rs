//! Stable element ids, derived from project and worktree keys (menus, tests and cached
//! views all key on them). A context menu keeps its open state in element state under
//! its trigger's id, so these must not change between renders.

use gpui_kit::SharedString;

/// `name(key) => "prefix"` makes `prefix:{key}`; `name(key, worktree) => "prefix"` makes
/// `prefix:{key}/{worktree}`.
macro_rules! id_fns {
    ($($(#[$doc:meta])* $name:ident($($arg:ident),+) => $prefix:literal;)*) => {
        $(
            $(#[$doc])*
            pub fn $name($($arg: &str),+) -> SharedString {
                format!("{}:{}", $prefix, [$($arg),+].join("/")).into()
            }
        )*
    };
}

id_fns! {
    /// A project group's card.
    group(key) => "group";
    /// A project group's header (the observed wrapper).
    group_head(key) => "group-head";
    /// The header's clickable toggle, which also carries the project's context menu.
    group_toggle(key) => "group-toggle";
    /// The chevron the header's tile turns into on hover (open: pointing down).
    group_chevron(key) => "group-chevron";
    /// The header's drag grip (the header itself is the drag handle; the grip marks it).
    group_grip(key) => "group-grip";
    /// The header's name, needs-input ring, driven count, work dot, live count, path and
    /// last activity: each carries its tooltip.
    group_name(key) => "group-name";
    group_wait(key) => "group-wait";
    group_driven(key) => "group-driven";
    group_work(key) => "group-work";
    group_count(key) => "group-count";
    group_path(key) => "group-path";
    group_ago(key) => "group-ago";
    /// The header's "New worktree" button.
    group_add(key) => "group-add";
    /// The header's ⋯ button, which opens the project menu.
    group_more(key) => "group-more";
    /// A group's lane list.
    group_body(key) => "group-body";
    /// One lane row of a group (the observed wrapper).
    lane(key, worktree) => "lane";
    /// A lane row's clickable body, which also carries the worktree's context menu.
    lane_row(key, worktree) => "lane-row";
    /// A lane's folder button.
    lane_folder(key, worktree) => "lane-folder";
    /// A lane's name, status block, work dot, drive chip and stage chip: each carries its
    /// tooltip.
    lane_name(key, worktree) => "lane-name";
    lane_status(key, worktree) => "lane-status";
    lane_work(key, worktree) => "lane-work";
    lane_drive(key, worktree) => "lane-drive";
    lane_stage(key, worktree) => "lane-stage";
    /// A lane's shell button.
    lane_shell(key, worktree) => "lane-shell";
    /// One row of the worktree picker.
    picker_row(name) => "picker-row";
    /// A provider's group in the settings drawer.
    settings_provider(cli) => "settings-provider";
    /// A provider's user-level path field (its wrapper).
    settings_user_path(cli) => "settings-user-path";
    /// A provider's project-level path field (its wrapper).
    settings_proj_path(cli) => "settings-proj-path";
    /// A provider's autonomy toggle.
    settings_autonomy(cli) => "settings-autonomy";
    /// A default CLI button.
    settings_default_cli(cli) => "settings-default-cli";
    /// A registered project's Remove, and its Confirm and Cancel.
    settings_remove(name) => "settings-remove";
    settings_remove_confirm(name) => "settings-remove-confirm";
    settings_remove_cancel(name) => "settings-remove-cancel";
    /// A dispatch step row (by provider and row id), its grip and its remove ✕.
    settings_step(cli, id) => "settings-step";
    settings_step_grip(cli, id) => "settings-step-grip";
    settings_step_remove(cli, id) => "settings-step-remove";
    /// A provider's `+ Add line`.
    settings_step_add(cli) => "settings-step-add";
    /// A Dependencies row's action button (Install, Upgrade, Browse…, Restart to finish).
    settings_deps_action(tool) => "settings-deps-action";
    /// An agent CLI's lines in the Agent CLI updates section.
    settings_agent(cli) => "settings-agent";
    /// A drawer section's heading, by the section's id.
    settings_heading(section) => "settings-heading";
    /// A read-only field in the drawer (`name`, `db`, `worktrees`).
    settings_readonly(field) => "settings-readonly";
    /// A Health finding's severity dot, by its row's id.
    settings_health_dot(row) => "settings-health-dot";
    /// A lane's diff button.
    lane_diff(key, worktree) => "lane-diff";
    /// A lane's health glyph (a button).
    lane_health(key, worktree) => "lane-health";
    /// A lane's Ctrl-held number badge.
    lane_hint(key, worktree) => "lane-hint";
    /// A lane's status block (its static look).
    lane_block(key, worktree) => "lane-block";
    /// A lane's status block, pulsing (its sprites).
    pulse_block(key, worktree) => "pulse-block";
    /// A lane's work dot (its static look).
    lane_dot(key, worktree) => "lane-dot";
    /// A lane's work dot, pulsing (its sprites).
    pulse_lane_dot(key, worktree) => "pulse-lane-dot";
    /// A group header's needs-input ring (its static look).
    group_ring(key) => "group-ring";
    /// A group header's needs-input ring, pulsing (its sprites).
    pulse_ring(key) => "pulse-ring";
    /// A group header's work dot (its static look).
    group_dot(key) => "group-dot";
    /// A group header's work dot, pulsing (its sprites).
    pulse_group_dot(key) => "pulse-group-dot";
    /// A lane's terminal pane (keyed by its `project/worktree` lane key).
    pane(lane) => "pane";
    /// A pane's status overlay.
    pane_overlay(lane) => "pane-overlay";
    /// A pane's "↩ reattached" pill.
    pane_pill(lane) => "pane-pill";
    /// A pane's dim line saying how its launch came back ("resumed previous conversation").
    pane_notice(lane) => "pane-notice";
    /// A pane's "↓ live" pill.
    pane_live(lane) => "pane-live";
    /// A button on a pane's status overlay.
    pane_button(lane, button) => "pane-btn";
    /// The shown pane's overlays (the drive banner, the update hint, the transfer overlay).
    pane_overlays(lane) => "pane-overlays";
    /// The drive banner over a driven pane.
    pane_drive_banner(lane) => "pane-drive";
    /// The drive banner's first row.
    pane_drive_text(lane) => "pane-drive-text";
    /// The drive banner's pending-prompt row.
    pane_drive_pending(lane) => "pane-drive-pending";
    /// The drive banner's took-over note.
    pane_drive_note(lane) => "pane-drive-note";
    /// A drive banner button (`take-over`, `resume`, `release`).
    pane_drive_button(lane, action) => "pane-drive-btn";
    /// The agent update hint over the shown pane.
    pane_update_hint(lane) => "pane-hint";
    /// A hint button (`update`, `restart`, `dismiss`).
    pane_hint_button(lane, which) => "pane-hint-btn";
    /// The transfer overlay covering the shown pane.
    pane_transfer(lane) => "pane-transfer";
    /// The transfer overlay's spinner.
    pane_transfer_spinner(lane) => "pane-transfer-spinner";
    /// The transfer overlay's Cancel.
    pane_transfer_cancel(lane) => "pane-transfer-cancel";
    /// A pane's search bar, and a button on it (older, newer, case, regex, close).
    pane_search(lane) => "pane-search";
    pane_search_button(lane, button) => "pane-search-btn";
    /// A TopBar view switch button.
    view_button(view) => "view";
    /// The grid's frame (`.pane`) around a lane's pane.
    grid_cell(lane) => "grid-cell";
    /// The grid's chip for a lane past the pane cap.
    grid_capped(lane) => "grid-capped";
    /// A worktree row on the board.
    board_row(worktree) => "board-row";
    /// A worktree row's animation driver (wraps the row).
    row_pulse(worktree) => "row-pulse";
    /// A side lane of the board (`open` or `done`).
    board_lane(key) => "board-lane";
    /// A lane's or row's decision chip while a card is dragged.
    decision_chip(lane) => "decision-chip";
    /// One tag's row in the Open lane's tag filter.
    tag_option(tag) => "tag-option";
    /// An agent update row (keyed by the CLI's wire id), its text, and its buttons.
    agent_banner(cli) => "agent-banner";
    agent_text(cli) => "agent-text";
    agent_update(cli) => "agent-update";
    agent_skip(cli) => "agent-skip";
    agent_later(cli) => "agent-later";
    agent_copy(cli) => "agent-copy";
    /// A perf overlay column header (`name`, `cpu`, `mem`, `io`).
    perf_sort(key) => "perf-sort";
    /// A perf row (keyed by its row key), its chevron, its worktree name button, and a
    /// collapsed project's worktree count.
    perf_row(row_key) => "perf-row";
    perf_chevron(row_key) => "perf-chevron";
    perf_focus(row_key) => "perf-focus";
    perf_count(row_key) => "perf-count";
    /// A process row under an expanded row.
    perf_proc(row_key, pid) => "perf-proc";
    /// A keybinding help row (keyed by its binding id).
    help_row(id) => "help-row";
    /// One finding in the settings drawer's Health section.
    health_row(project, worktree, check) => "health-row";
}

/// A task card.
pub fn card(id: i64) -> SharedString {
    format!("card:{id}").into()
}

/// A ready card's `Dispatch ↵` button.
pub fn card_dispatch(id: i64) -> SharedString {
    format!("card-dispatch:{id}").into()
}

/// A card's Claim button.
pub fn card_claim(id: i64) -> SharedString {
    format!("card-claim:{id}").into()
}

/// A reserved card's Release button.
pub fn card_release(id: i64) -> SharedString {
    format!("card-release:{id}").into()
}

/// A card's caret, which opens its "Dispatch to…" menu.
pub fn card_caret(id: i64) -> SharedString {
    format!("card-caret:{id}").into()
}

/// One of a card's badges (`sent`, `queued`, `done`, `blocked`, `more`, `fly`).
pub fn card_badge(id: i64, kind: &str) -> SharedString {
    format!("card-{kind}:{id}").into()
}

/// The board (`--view board`, the TopBar's Board switch).
pub const BOARD: &str = "board";
/// The shell's wrapper around the board: the "Board" region.
pub const BOARD_REGION: &str = "board-region";
/// The board's scrolling column of worktree rows.
pub const BOARD_ROWS: &str = "board-rows";
/// The board's cards region: one keyboard stop, the arrows move the selection.
pub const BOARD_CARDS: &str = "board-cards";
/// The board header's inline error.
pub const BOARD_ERROR: &str = "board-error";
/// The header's "show done" toggle and "+ New" button.
pub const BOARD_SHOW_DONE: &str = "board-show-done";
pub const BOARD_NEW: &str = "board-new";
/// The Done lane's collapse toggle.
pub const BOARD_DONE_TOGGLE: &str = "board-done-toggle";
/// The lifted copy of a dragged card.
pub const CARD_DRAG_PREVIEW: &str = "card-drag-preview";
/// The Open lane's tag filter: its trigger (the popover's id), the search field's
/// wrapper, the "No tags match" line and "Clear filter".
pub const TAG_FILTER: &str = "tag-filter";
pub const TAG_FILTER_BUTTON: &str = "tag-filter-button";
pub const TAG_FILTER_SEARCH: &str = "tag-filter-search";
pub const TAG_FILTER_EMPTY: &str = "tag-filter-empty";
pub const TAG_FILTER_CLEAR: &str = "tag-filter-clear";

/// The focus view's root.
pub const FOCUS_SHELL: &str = "focus-shell";
pub const TOPBAR: &str = "topbar";
/// The TopBar's view switch, the "Views" region.
pub const VIEW_SWITCH: &str = "view-switch";
/// The TopBar's `project / worktree` breadcrumb.
pub const CRUMB: &str = "topbar-crumb";
/// The stage the selected lane's pane is drawn in.
pub const STAGE: &str = "stage";
/// The frame (`.pane`) around the stage's pane.
pub const STAGE_PANE: &str = "stage-pane";
/// The grid view's rows (the stage's scroll container in grid).
pub const GRID: &str = "grid";
/// The grid's strip of lanes past the pane cap.
pub const GRID_CAPPED: &str = "grid-capped";
/// The stage's error state, when the terminals could not start or their server failed.
pub const STAGE_ERROR: &str = "stage-error";
/// The font size readout shown briefly after a zoom.
pub const ZOOM_HUD: &str = "zoom-hud";

// The diff view.
pub const DIFF_VIEW: &str = "diff-view";
pub const DIFF_OVERLAY: &str = "diff-overlay";
pub const DIFF_TOTALS: &str = "diff-totals";
pub const DIFF_INLINE: &str = "diff-inline";
pub const DIFF_SBS: &str = "diff-sbs";
pub const DIFF_HIDE_WS: &str = "diff-hide-ws";
pub const DIFF_CLOSE: &str = "diff-close";
pub const DIFF_ACTIVITY: &str = "diff-activity";
pub const DIFF_BASE_ERROR: &str = "diff-base-error";
pub const DIFF_TREE: &str = "diff-tree";
pub const DIFF_TREE_NOTE: &str = "diff-tree-note";
pub const DIFF_SCANNING: &str = "diff-scanning";
pub const DIFF_COLLAPSE_ALL: &str = "diff-collapse-all";
pub const DIFF_EXPAND_ALL: &str = "diff-expand-all";
pub const DIFF_FILE_HEADER: &str = "diff-file-header";
pub const DIFF_TRUNCATED: &str = "diff-truncated";
pub const DIFF_BODY: &str = "diff-body";
pub const DIFF_BODY_NOTE: &str = "diff-body-note";
pub const DIFF_BASE_TRIGGER: &str = "diff-base-trigger";
pub const DIFF_BASE_MENU: &str = "diff-base-menu";
pub const DIFF_BASE_DEFAULT: &str = "diff-base-default";
pub const DIFF_BASE_AUTO: &str = "diff-base-auto";
pub const DIFF_BASE_UPSTREAM: &str = "diff-base-upstream";
pub const DIFF_BASE_REF: &str = "diff-base-ref";
pub const DIFF_BASE_FORK: &str = "diff-base-fork";
pub const DIFF_BASE_BACK: &str = "diff-base-back";
pub const DIFF_BASE_APPLY: &str = "diff-base-apply";

/// A folder row of the diff tree, by its collapse key.
pub fn diff_dir(key: &str) -> SharedString {
    format!("diff-dir:{key}").into()
}

/// A file row of the diff tree, by its path.
pub fn diff_file(path: &str) -> SharedString {
    format!("diff-file:{path}").into()
}

pub const RAIL: &str = "rail";
pub const RAIL_LIST: &str = "rail-list";
pub const RAIL_DOCK: &str = "rail-dock";
pub const ADD_PROJECT: &str = "rail-add";
pub const DAEMON_CARD: &str = "daemon-card";
pub const DAEMON_PENDING: &str = "daemon-pending";
pub const DAEMON_OFFLINE: &str = "daemon-offline";
pub const DAEMON_RESTART: &str = "daemon-restart";
pub const DEPS_ACTION: &str = "deps-action";
pub const FOOTER_SETTINGS: &str = "footer-settings";
pub const FOOTER_PERF: &str = "footer-perf";
pub const FOOTER_SHORTCUTS: &str = "footer-shortcuts";
/// The line marking where a dragged group would land.
pub const DROP_LINE: &str = "rail-drop-line";
/// The rail's live region for the reorder announcements.
pub const RAIL_ANNOUNCER: &str = "rail-announcer";
/// The drop line again, drawn by the lifted copy so it shows above it.
pub const DROP_LINE_OVER: &str = "rail-drop-line-over";
/// The lifted copy of a dragged group's header.
pub const DRAG_PREVIEW: &str = "rail-drag-preview";
/// The toast layer, and each corner's card and buttons.
pub const TOASTS: &str = "toasts";
pub const TOAST_NOTICE: &str = "toast-notice";
pub const TOAST_NOTICE_ACTION: &str = "toast-notice-action";
pub const TOAST_NOTICE_CLOSE: &str = "toast-notice-close";
pub const TOAST_ATTENTION: &str = "toast-attention";
pub const TOAST_ATTENTION_BODY: &str = "toast-attention-body";
pub const TOAST_ATTENTION_CLOSE: &str = "toast-attention-close";

/// The banner stack, the "Notices" region (while a strip shows).
pub const BANNERS: &str = "banners";
/// The recovery banner, its spinner, reason, resumed count and resume button.
pub const RECOVERY_BANNER: &str = "recovery-banner";
pub const RECOVERY_SPINNER: &str = "recovery-spinner";
pub const RECOVERY_TEXT: &str = "recovery-text";
pub const RECOVERY_COUNT: &str = "recovery-count";
pub const RECOVERY_RESUME: &str = "recovery-resume";
/// The restart strip (the adopted server's start inputs changed), its text, its Restart
/// button and its dismiss.
pub const RESTART_ADVISED_BANNER: &str = "restart-advised-banner";
pub const RESTART_ADVISED_TEXT: &str = "restart-advised-text";
pub const RESTART_ADVISED: &str = "restart-advised";
pub const RESTART_ADVISED_DISMISS: &str = "restart-advised-dismiss";
/// The app update banner, its text, its buttons and its busy spinner.
pub const UPDATE_BANNER: &str = "update-banner";
pub const UPDATE_TEXT: &str = "update-text";
pub const UPDATE_NOTES: &str = "update-notes";
pub const UPDATE_INSTALL: &str = "update-install";
pub const UPDATE_DISMISS: &str = "update-dismiss";
pub const UPDATE_SPINNER: &str = "update-spinner";
/// The agent update outcome row, its text and its buttons.
pub const AGENT_OUTCOME: &str = "agent-outcome";
pub const AGENT_OUTCOME_TEXT: &str = "agent-outcome-text";
pub const AGENT_OUTCOME_RESTART: &str = "agent-outcome-restart";
pub const AGENT_OUTCOME_DISMISS: &str = "agent-outcome-dismiss";

/// The open popup menu (gpui-component's own id).
#[cfg(test)]
pub const POPUP_MENU: &str = "popup-menu";

// Dialogs.
pub const DIALOG_TITLE: &str = "dialog-title";
pub const DIALOG_DESCRIPTION: &str = "dialog-description";
pub const DIALOG_CLOSE: &str = "dialog-close";
pub const CONFIRM_OK: &str = "confirm-ok";
pub const CONFIRM_ALT: &str = "confirm-alt";
pub const CONFIRM_CANCEL: &str = "confirm-cancel";
pub const QUIT_KEEP: &str = "quit-keep";
pub const QUIT_STOP: &str = "quit-stop";
pub const QUIT_CANCEL: &str = "quit-cancel";
pub const CREATE_WORKTREE_NAME: &str = "create-worktree-name";
pub const CREATE_WORKTREE_ERROR: &str = "create-worktree-error";
pub const CREATE_WORKTREE_CANCEL: &str = "create-worktree-cancel";
pub const CREATE_WORKTREE_OK: &str = "create-worktree-ok";
pub const INSPECTOR: &str = "inspector-panel";
pub const INSPECTOR_TOGGLE: &str = "inspector-toggle";
pub const INSPECTOR_EMPTY: &str = "inspector-empty";
pub const INSPECTOR_PRIORITY: &str = "inspector-priority";
pub const INSPECTOR_ACTIVITY: &str = "inspector-activity";
pub const INSPECTOR_ERROR: &str = "inspector-error";
pub const INSPECTOR_CLAIM: &str = "inspector-claim";
pub const INSPECTOR_DONE: &str = "inspector-done";
pub const INSPECTOR_UNCLAIM: &str = "inspector-unclaim";
pub const INSPECTOR_EDIT: &str = "inspector-edit";
pub const INSPECTOR_DELETE: &str = "inspector-delete";
pub const INSPECTOR_CONFIRM_DELETE: &str = "inspector-confirm-delete";
pub const INSPECTOR_CANCEL_DELETE: &str = "inspector-cancel-delete";

/// One row of the inspector's dependencies: task `id`'s `nth` listing (a task reached by
/// two paths is listed twice).
pub fn inspector_dep(id: i64, nth: usize) -> SharedString {
    format!("inspector-dep:{id}:{nth}").into()
}
pub const TASK_FORM_TITLE: &str = "task-form-title";
pub const TASK_FORM_PRIORITY: &str = "task-form-priority";
pub const TASK_FORM_TAGS: &str = "task-form-tags";
pub const TASK_FORM_TAGS_INPUT: &str = "task-form-tags-input";
pub const TASK_FORM_TAG_LIST: &str = "task-form-tag-list";
pub const TASK_FORM_DESCRIPTION: &str = "task-form-description";
pub const TASK_FORM_ERROR: &str = "task-form-error";
pub const TASK_FORM_CANCEL: &str = "task-form-cancel";
pub const TASK_FORM_SUBMIT: &str = "task-form-submit";

/// One of the task form's tag suggestions.
pub fn task_form_tag(tag: &str) -> SharedString {
    format!("task-form-tag:{tag}").into()
}
pub const PICKER: &str = "picker";
pub const PICKER_RETRY: &str = "picker-retry";
pub const PICKER_DISMISS: &str = "picker-dismiss";
pub const PICKER_TRACK: &str = "picker-track";
pub const PICKER_ERROR: &str = "picker-error";
pub const ADD_PROJECT_CHOOSE: &str = "add-project-choose";
pub const ADD_PROJECT_IMPORT: &str = "add-project-import";
pub const ADD_PROJECT_CANCEL: &str = "add-project-cancel";
pub const ADD_PROJECT_RETRY: &str = "add-project-retry";
pub const ADD_PROJECT_ERROR: &str = "add-project-error";
// The perf overlay.
pub const PERF_OVERLAY: &str = "perf-overlay";
pub const PERF_CLOSE: &str = "perf-close";
/// The overlay's scrolling rows.
pub const PERF_ROWS: &str = "perf-rows";

// The keybinding help.
pub const HELP_BACKDROP: &str = "help-backdrop";
pub const HELP_CARD: &str = "help-card";
pub const HELP_CLOSE: &str = "help-close";

// The settings drawer.
pub const SETTINGS_BACKDROP: &str = "settings-backdrop";
pub const SETTINGS_PANEL: &str = "settings-panel";
pub const SETTINGS_CLOSE: &str = "settings-close";
/// The drawer's scrolling body.
pub const SETTINGS_BODY: &str = "settings-body";
/// `Loading…` or the settings read's error.
pub const SETTINGS_LOAD: &str = "settings-load";
pub const SETTINGS_APPEARANCE: &str = "settings-appearance";
/// The Theme select's wrapper (a click opens the list).
pub const SETTINGS_THEME: &str = "settings-theme";
pub const SETTINGS_FONT_DOWN: &str = "settings-font-down";
pub const SETTINGS_FONT_UP: &str = "settings-font-up";
pub const SETTINGS_FONT_RESET: &str = "settings-font-reset";
pub const SETTINGS_FONT_SIZE: &str = "settings-font-size";
/// The "Send F6 to terminal" switch.
pub const SETTINGS_SEND_F6: &str = "settings-send-f6";
pub const SETTINGS_HEALTH: &str = "settings-health";
/// The `recently cleared (n)` toggle.
pub const SETTINGS_HEALTH_CLEARED: &str = "settings-health-cleared";
pub const SETTINGS_HEALTH_COPY: &str = "settings-health-copy";
pub const SETTINGS_PROJECT: &str = "settings-project";
pub const SETTINGS_REDISCOVER: &str = "settings-rediscover";
/// The Project section's fields (their wrappers; a click focuses the input).
pub const SETTINGS_WORKTREES_DIR: &str = "settings-worktrees-dir";
pub const SETTINGS_ARCHIVE_DAYS: &str = "settings-archive-days";
pub const SETTINGS_LOG_DAYS: &str = "settings-log-days";
/// The diff base kind select's wrapper, and the ref / fork point field.
pub const SETTINGS_DIFF_KIND: &str = "settings-diff-kind";
pub const SETTINGS_DIFF_TEXT: &str = "settings-diff-text";
pub const SETTINGS_SAVE_PROJECT: &str = "settings-save-project";
pub const SETTINGS_COMMIT: &str = "settings-commit";
pub const SETTINGS_USER: &str = "settings-user";
pub const SETTINGS_SAVE_USER: &str = "settings-save-user";
/// The Default CLI buttons' group.
pub const SETTINGS_DEFAULT_CLI: &str = "settings-default-cli-group";
/// The Active project select's wrapper.
pub const SETTINGS_ACTIVE_PROJECT: &str = "settings-active-project";
pub const SETTINGS_ADD_PROJECT: &str = "settings-add-project";
/// The shared restart prompt and its buttons.
pub const SETTINGS_RESTART_PROMPT: &str = "settings-restart-prompt";
pub const SETTINGS_RESTART: &str = "settings-restart";
pub const SETTINGS_RESTART_LATER: &str = "settings-restart-later";
/// The Dependencies section and its controls.
pub const SETTINGS_DEPS: &str = "settings-deps";
/// The `Browse…` beside the herdr row's own action.
pub const SETTINGS_DEPS_BROWSE: &str = "settings-deps-browse";
pub const SETTINGS_DEPS_SPINNER: &str = "settings-deps-spinner";
/// The running install's line (a polite live region).
pub const SETTINGS_DEPS_RUNNING: &str = "settings-deps-running";
pub const SETTINGS_DEPS_TRY_DIRECT: &str = "settings-deps-try-direct";
pub const SETTINGS_DEPS_COPY: &str = "settings-deps-copy";
pub const SETTINGS_DEPS_GUIDE: &str = "settings-deps-guide";
pub const SETTINGS_DEPS_CLEAR: &str = "settings-deps-clear";
pub const SETTINGS_DEPS_RECHECK: &str = "settings-deps-recheck";
/// The Daemon section and its controls.
pub const SETTINGS_DAEMON: &str = "settings-daemon";
pub const SETTINGS_DAEMON_REVEAL: &str = "settings-daemon-reveal";
pub const SETTINGS_DAEMON_RESTART: &str = "settings-daemon-restart";
pub const SETTINGS_DAEMON_STOP: &str = "settings-daemon-stop";
pub const SETTINGS_DAEMON_STOP_CONFIRM: &str = "settings-daemon-stop-confirm";
pub const SETTINGS_DAEMON_STOP_CANCEL: &str = "settings-daemon-stop-cancel";
/// The Updates section and its controls.
pub const SETTINGS_UPDATES: &str = "settings-updates";
pub const SETTINGS_UPDATES_AUTO: &str = "settings-updates-auto";
pub const SETTINGS_UPDATES_CHECK: &str = "settings-updates-check";
pub const SETTINGS_UPDATES_INSTALL: &str = "settings-updates-install";
pub const SETTINGS_UPDATES_NOTES: &str = "settings-updates-notes";
/// The check's status line (a polite live region).
pub const SETTINGS_UPDATES_STATUS: &str = "settings-updates-status";
/// The Agent CLI updates section and its controls.
pub const SETTINGS_AGENTS: &str = "settings-agents";
/// The check interval input's wrapper.
pub const SETTINGS_AGENTS_HOURS: &str = "settings-agents-hours";
pub const SETTINGS_AGENTS_CHECK: &str = "settings-agents-check";

// The herdr upgrade dialog (its questions reuse the confirm's button ids).
pub const DEPS_UPGRADE_EXTERNAL: &str = "deps-upgrade-external";
pub const DEPS_UPGRADE_SPINNER: &str = "deps-upgrade-spinner";
/// The running install's line (a polite live region).
pub const DEPS_UPGRADE_RUNNING: &str = "deps-upgrade-running";
pub const DEPS_UPGRADE_COPY: &str = "deps-upgrade-copy";
pub const DEPS_UPGRADE_RECHECK: &str = "deps-upgrade-recheck";
pub const DEPS_UPGRADE_LATER: &str = "deps-upgrade-later";
pub const DEPS_UPGRADE_PRIMARY: &str = "deps-upgrade-primary";

// The agent CLI update dialog.
pub const AGENT_UPDATE_BODY: &str = "agent-update-body";
pub const AGENT_UPDATE_SPINNER: &str = "agent-update-spinner";
/// `Starting the update…` / `Stopping … sessions…` (a polite live region).
pub const AGENT_UPDATE_PROGRESS: &str = "agent-update-progress";
pub const AGENT_UPDATE_CANCEL: &str = "agent-update-cancel";
pub const AGENT_UPDATE_ANYWAY: &str = "agent-update-anyway";
pub const AGENT_UPDATE_STOP: &str = "agent-update-stop";
pub const AGENT_UPDATE_ERROR: &str = "agent-update-error";
pub const AGENT_UPDATE_COMMAND: &str = "agent-update-command";
pub const AGENT_UPDATE_STATUS: &str = "agent-update-status";
pub const AGENT_UPDATE_RESTART: &str = "agent-update-restart";
pub const AGENT_UPDATE_CLOSE: &str = "agent-update-close";
pub const AGENT_UPDATE_INTERRUPT: &str = "agent-update-interrupt";
pub const AGENT_UPDATE_KEEP: &str = "agent-update-keep";
pub const AGENT_UPDATE_CLOSE_ANYWAY: &str = "agent-update-close-anyway";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_name_their_owner() {
        assert_eq!(group("my-game").as_ref(), "group:my-game");
        assert_eq!(group_head("my-game").as_ref(), "group-head:my-game");
        assert_eq!(group_more("my-game").as_ref(), "group-more:my-game");
        assert_eq!(lane("my-game", "alpha").as_ref(), "lane:my-game/alpha");
        assert_eq!(
            lane_row("my-game", "alpha").as_ref(),
            "lane-row:my-game/alpha"
        );
        assert_eq!(lane_hint("proj", "main").as_ref(), "lane-hint:proj/main");
        assert_eq!(pulse_ring("proj").as_ref(), "pulse-ring:proj");
        assert_eq!(
            pulse_block("proj", "main").as_ref(),
            "pulse-block:proj/main"
        );
        assert_eq!(pane("proj/main").as_ref(), "pane:proj/main");
        assert_eq!(board_row("alpha").as_ref(), "board-row:alpha");
        assert_eq!(card(12).as_ref(), "card:12");
        assert_eq!(card_badge(12, "sent").as_ref(), "card-sent:12");
        assert_ne!(card_claim(3), card_release(3));
        assert_eq!(
            pane_button("proj/main", "launch").as_ref(),
            "pane-btn:proj/main/launch"
        );
    }

    #[test]
    fn ids_differ_per_project_and_worktree() {
        assert_ne!(lane("my-game", "alpha"), lane("proj", "alpha"));
        assert_ne!(lane_diff("proj", "alpha"), lane_diff("proj", "bravo"));
        assert_ne!(diff_dir("src"), diff_file("src"));
        assert_ne!(agent_banner("claude"), agent_banner("codex"));
        assert_eq!(agent_update("codex").as_ref(), "agent-update:codex");
    }
}
