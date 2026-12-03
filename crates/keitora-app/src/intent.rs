//! What a settled intent asks its view to tell the user. The rail, board and banner
//! stores fold a call's result into state and a list of [`Notice`]s; the view is the only
//! caller of [`Notice::show`], so every toast's text and tone is testable without a window.

use gpui_kit::App;
use keitora_surfaces::BackendError;

use crate::toast::{self, Toast};

/// A toast a settled intent raises.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// An info or success toast the fold built.
    Toast(Toast),
    /// A failed call: the backend's message, after `prefix` when there is one.
    Failure {
        prefix: Option<String>,
        error: BackendError,
    },
}

impl Notice {
    /// A failed call's notice.
    pub fn failure(prefix: Option<&str>, error: &BackendError) -> Self {
        Notice::Failure {
            prefix: prefix.map(str::to_string),
            error: error.clone(),
        }
    }

    /// The toast it raises.
    pub fn toast(&self) -> Toast {
        match self {
            Notice::Toast(t) => t.clone(),
            Notice::Failure { prefix, error } => Toast::error(match prefix {
                Some(p) => format!("{p}: {}", error.message()),
                None => error.message().to_string(),
            }),
        }
    }

    /// Raise it.
    pub fn show(self, cx: &mut App) {
        toast::show(cx, self.toast());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toast::ToastKind;

    #[test]
    fn a_failure_reads_the_backends_message_after_its_prefix() {
        let e = BackendError::Failed("boom".into());
        let t = Notice::failure(Some("Could not resume alpha"), &e).toast();
        assert_eq!(t.kind, ToastKind::Error);
        assert_eq!(t.body, "Could not resume alpha: boom");
        assert_eq!(Notice::failure(None, &e).toast().body, "boom");
    }

    #[test]
    fn a_toast_notice_is_raised_as_built() {
        let t = Toast::success("done");
        assert_eq!(Notice::Toast(t.clone()).toast(), t);
    }
}
