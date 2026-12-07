//! What the harness's runners (`tools/keitora-harness`) reach in the app: the hooks the
//! `perf` and `screenshot` features turn on, and the views, stores and poses the runners
//! drive. Only `pub use` lines, grouped by the module they come from; a runner that needs
//! one more item adds it here, never a `pub mod` on a view module.

/// The board view and its drop geometry.
pub mod board {
    pub use crate::board::BoardView;
    pub mod drop {
        pub use crate::board::drop::{DropGeometry, Rect};
    }
}

/// The render and notification counters, and the registry's report object and reset.
#[cfg(feature = "perf")]
pub mod counters {
    pub use crate::counters::{group_renders, notifications_posted, probe_json, rail_renders};
    pub use keitora_probe_counters::{reset, snapshot};
}

/// The `--demo surface:variant` poses.
#[cfg(feature = "screenshot")]
pub mod demo {
    pub use crate::demo::{
        act, advance, arrange, sample, sampler_ready, samples, seed, Demo, DemoSurface, DemoVariant,
    };
}

/// The dependencies section's fixtures.
#[cfg(feature = "screenshot")]
pub mod deps_ctl {
    pub mod fixtures {
        pub use crate::deps_ctl::fixtures::{section, too_old};
    }
}

/// The dialogs a screenshot opens.
pub mod dialog {
    pub use crate::dialog::{confirm, quit, Host};
    pub mod copy {
        pub use crate::dialog::copy::RestartCopy;
    }
    pub mod path_picker {
        pub use crate::dialog::path_picker::PathPicker;
    }
}

/// The diff view.
pub mod diff {
    pub use crate::diff::DiffView;
}

/// The rail's drag.
pub mod drag {
    #[cfg(feature = "screenshot")]
    pub use crate::drag::scripted_path;
    pub use crate::drag::{AUTOSCROLL_ZONE, NUDGE};
}

/// The focus view: its shell, panes and probe hooks.
pub mod focus {
    pub use crate::focus::{FocusShell, View};
    pub mod pane {
        pub use crate::focus::pane::{PaneObserver, TerminalPane};
    }
    #[cfg(feature = "perf")]
    pub mod probe {
        pub use crate::focus::probe::{
            at_prompt, eligible_lanes, has_row, open_load_panes, ready_pane, show_lane, shown,
            shows, shows_at_prompt, typing_start, wait_for, SwitchProbe, SwitchSample, TypingProbe,
            Wake, START_TIMEOUT, SWITCH_TIMEOUT,
        };
    }
}

/// The element ids a screenshot clicks.
pub mod ids {
    pub use crate::ids::{ADD_PROJECT_CHOOSE, INSPECTOR_EDIT};
}

/// A screenshot's held marquee.
pub mod marquee {
    #[cfg(feature = "screenshot")]
    pub use crate::marquee::seed_held_title;
    pub use crate::marquee::HeldMarquee;
}

/// The pulses.
pub mod motion {
    pub use crate::motion::HeldPulse;
    #[cfg(feature = "perf")]
    pub use crate::motion::{pulses, Pulses};
}

/// The process counters.
#[cfg(feature = "perf")]
pub mod proc_stats {
    pub use crate::proc_stats::*;
}

/// Cross-platform process metrics.
#[cfg(feature = "perf")]
pub mod process_metrics {
    pub use crate::process_metrics::*;
}

/// The App model.
pub mod model {
    pub use crate::model::{AppModel, ModelEvent};
}

/// The rail view, its drop geometry, menus and attention.
pub mod rail {
    pub use crate::model::remove_confirm;
    pub use crate::rail::RailView;
    pub mod attention {
        pub use crate::rail::attention::notification_tag;
    }
    pub mod drop {
        pub use crate::rail::drop::{slot_target_y, VSpan};
    }
    pub mod menus {
        pub use crate::rail::menus::ProjectMenuItem;
    }
}

/// The settings drawer's scroll targets.
pub mod settings {
    pub use crate::settings::SettingsScroll;
}

/// The startup phases.
#[cfg(feature = "perf")]
pub mod startup_phases {
    pub use crate::startup_phases::{
        first_frame_after_live_open_ms, json, stamp_at, status_publisher_open_ms,
    };
}

/// The named-moment sink the lower crates stamp through (the harness installs its own for a
/// run that times them).
#[cfg(feature = "perf")]
pub mod stamps {
    pub use keitora_probe_counters::stamps::{
        set_keyed_sink, set_sink, stamp, stamp_keyed, KeyedSink, Sink,
    };
}

/// Which updater a run gets (a perf run's test pins that it never checks for one).
pub mod updates {
    pub use crate::updates::{pick, Pick};
}

/// The rail's store.
pub mod store {
    pub use crate::store::{initial_reads, load_all, route_event, RailStore, Read, Update};
}

/// Toasts.
pub mod toast {
    pub use crate::toast::{show, show_with, shown, Handlers, Region, Toast};
}
