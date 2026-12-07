//! The task inspector's and the task form's calls as intents. Their results are not board
//! state: they land in the panel's error line and detail, and in the form's busy flag and
//! error. So instead of the board store's begin/settle pair they use a stateless fold:
//! `BoardController::call` is the one place these Surface methods are called from the app,
//! and [`fold`] says what each answer means to the view that asked.

use keitora_surfaces::tasks::{Priority, TaskDetail, TaskUpdatePatch};
use keitora_surfaces::BackendError;

/// A task call the inspector or the task form makes.
#[derive(Clone, Debug, PartialEq)]
pub enum TaskCall {
    /// Read a task's detail.
    Get {
        id: i64,
    },
    /// Finish `actor`'s task.
    Done {
        id: i64,
        actor: String,
    },
    /// Give `actor`'s task back.
    Unclaim {
        id: i64,
        actor: String,
    },
    Delete {
        id: i64,
    },
    /// A new task from the form.
    Create {
        title: String,
        description: String,
        priority: Priority,
        tags: Vec<String>,
    },
    /// The form's edit of a task.
    Update {
        id: i64,
        patch: TaskUpdatePatch,
    },
}

/// A task call's answer: only whether it went through is read, except a detail.
#[derive(Clone, Debug, PartialEq)]
pub enum TaskCallDone {
    Detail(Result<Option<Box<TaskDetail>>, BackendError>),
    Unit(Result<(), BackendError>),
}

impl TaskCallDone {
    fn error(&self) -> Option<&BackendError> {
        match self {
            TaskCallDone::Detail(r) => r.as_ref().err(),
            TaskCallDone::Unit(r) => r.as_ref().err(),
        }
    }
}

/// What a task call's answer asks of the view that made it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskOutcome {
    /// The message to show (the panel's or the form's error line); `None` clears it.
    pub error: Option<String>,
    /// A detail read: the detail to show (`Some(None)`: there is no such task). `None`
    /// keeps the one on screen.
    pub detail: Option<Option<TaskDetail>>,
    /// The board reads again.
    pub reload: bool,
    /// Nothing is selected now.
    pub deselect: bool,
    /// The form closes, saved.
    pub close_form: bool,
}

/// What `done` (the answer to `call`) asks of the view. `still_selected`: the task a
/// delete was for is still the inspector's selection.
pub fn fold(call: &TaskCall, done: TaskCallDone, still_selected: bool) -> TaskOutcome {
    let error = done.error().map(|e| e.message().to_string());
    match (call, done) {
        // A failed read keeps the detail on screen, with the error.
        (TaskCall::Get { .. }, TaskCallDone::Detail(Ok(detail))) => TaskOutcome {
            detail: Some(detail.map(|d| *d)),
            ..TaskOutcome::default()
        },
        // A failed delete of a task no longer selected says nothing: that selection stays.
        (TaskCall::Delete { .. }, _) if error.is_some() && !still_selected => {
            TaskOutcome::default()
        }
        (TaskCall::Delete { .. }, _) if error.is_none() => TaskOutcome {
            reload: true,
            deselect: still_selected,
            ..TaskOutcome::default()
        },
        (TaskCall::Create { .. } | TaskCall::Update { .. }, _) if error.is_none() => TaskOutcome {
            close_form: true,
            ..TaskOutcome::default()
        },
        (TaskCall::Done { .. } | TaskCall::Unclaim { .. }, _) if error.is_none() => TaskOutcome {
            reload: true,
            ..TaskOutcome::default()
        },
        _ => TaskOutcome {
            error,
            ..TaskOutcome::default()
        },
    }
}

#[cfg(test)]
#[path = "task_calls_tests.rs"]
mod tests;
