//! The task form, opened from the board's "+ New" and the inspector's Edit, on the mock's
//! `normal` board.

use gpui::TestAppContext;
use keitora_demo::{Action, ActionKind};
use keitora_surfaces::tasks::{Priority, TaskUpdatePatch};

use super::tests::{open, Rig};
use crate::focus::View;
use crate::ids;

impl Rig {
    fn new_form(&self, cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        self.click(cx, ids::BOARD_NEW);
        assert!(self.exists(cx, ids::TASK_FORM_SUBMIT));
    }

    fn form_open(&self, cx: &mut TestAppContext) -> bool {
        self.exists(cx, ids::TASK_FORM_SUBMIT)
    }

    fn shows_text(&self, cx: &mut TestAppContext, text: &str) -> bool {
        self.texts(cx).iter().any(|t| t == text)
    }

    /// Put the focus in the tags field.
    fn focus_tags(&self, cx: &mut TestAppContext) {
        self.click(cx, ids::TASK_FORM_TAGS_INPUT);
    }
}

#[gpui::test]
fn the_new_form_reads_as_react_s(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    for t in [
        "New task",
        "Create a task in the shared board.",
        "Title",
        "Priority",
        "Tags",
        "Description",
        "Cancel",
        "Create",
    ] {
        assert!(r.shows_text(cx, t), "{t}");
    }
}

#[gpui::test]
fn a_title_is_required(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.mock.clear_log();
    r.type_text(cx, "   ");
    r.click(cx, ids::TASK_FORM_SUBMIT);
    assert!(r.shows_text(cx, "Title is required."));
    assert!(r.form_open(cx));
    assert_eq!(r.actions(), []);
}

#[gpui::test]
fn enter_never_submits(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.mock.clear_log();
    // The title has the focus.
    r.type_text(cx, "Write the patch notes");
    r.press(cx, "enter");
    assert!(r.form_open(cx));
    assert_eq!(r.actions(), []);
}

#[gpui::test]
fn a_new_task_is_created_trimmed_with_its_tags(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.mock.clear_log();
    r.type_text(cx, "  Write the patch notes ");
    r.focus_tags(cx);
    r.type_text(cx, "docs, polish");
    r.click(cx, ids::TASK_FORM_SUBMIT);
    assert_eq!(
        r.actions(),
        [Action::TaskNew {
            title: "Write the patch notes".into(),
            description: String::new(),
            priority: Priority::Normal,
            tags: vec!["docs".into(), "polish".into()],
        }]
    );
    assert!(!r.form_open(cx), "saved: it closes");
    assert!(r.exists(cx, ids::card(25)), "the board shows the new card");
}

#[gpui::test]
fn the_tags_field_offers_the_project_s_tags(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.type_text(cx, "Tag it");
    r.focus_tags(cx);
    // A click in the field opens the list with every tag.
    assert!(r.exists(cx, ids::TASK_FORM_TAG_LIST));
    assert!(r.exists(cx, ids::task_form_tag("accessibility")));
    // Typing narrows it and highlights the first; Enter picks it, and the list stays.
    r.type_text(cx, "bu");
    assert!(r.exists(cx, ids::task_form_tag("bug")));
    assert!(r.exists(cx, ids::task_form_tag("build")));
    assert!(!r.exists(cx, ids::task_form_tag("accessibility")));
    r.press(cx, "enter");
    assert!(r.form_open(cx), "Enter picked, not submitted");
    assert!(r.exists(cx, ids::TASK_FORM_TAG_LIST));
    assert!(
        !r.exists(cx, ids::task_form_tag("bug")),
        "a picked tag isn't offered again"
    );
    // Down then Enter picks the first remaining; a click picks another.
    r.press(cx, "down");
    r.press(cx, "enter");
    r.click(cx, ids::task_form_tag("docs"));
    assert!(
        r.exists(cx, ids::TASK_FORM_TAG_LIST),
        "still open after a click"
    );
    // Escape closes the list first, then the dialog.
    r.press(cx, "escape");
    assert!(!r.exists(cx, ids::TASK_FORM_TAG_LIST));
    assert!(r.form_open(cx));
    r.type_text(cx, "x");
    r.mock.clear_log();
    r.press(cx, "escape");
    r.press(cx, "escape");
    assert!(!r.form_open(cx));
    assert_eq!(r.actions(), []);
}

#[gpui::test]
fn picked_tags_are_what_the_task_gets(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.type_text(cx, "Tag it");
    r.focus_tags(cx);
    r.type_text(cx, "bu");
    // "bug" sorts before "build": Enter takes the first match.
    r.press(cx, "enter");
    r.type_text(cx, "pe");
    r.click(cx, ids::task_form_tag("perf"));
    // The list stays for the next tag; close it to reach the button under it.
    r.press(cx, "escape");
    r.mock.clear_log();
    r.click(cx, ids::TASK_FORM_SUBMIT);
    match r.actions().as_slice() {
        [Action::TaskNew { tags, .. }] => assert_eq!(tags, &["bug", "perf"]),
        a => panic!("{a:?}"),
    }
}

#[gpui::test]
fn the_priority_is_picked_from_a_list(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.type_text(cx, "Urgent thing");
    r.click(cx, ids::TASK_FORM_PRIORITY);
    // normal → high → urgent.
    r.press(cx, "down");
    r.press(cx, "down");
    r.press(cx, "enter");
    assert!(r.form_open(cx), "Enter in the list never submits");
    r.mock.clear_log();
    r.click(cx, ids::TASK_FORM_SUBMIT);
    match r.actions().as_slice() {
        [Action::TaskNew { priority, .. }] => assert_eq!(*priority, Priority::Urgent),
        a => panic!("{a:?}"),
    }
}

#[gpui::test]
fn a_refused_save_shows_inline_and_keeps_the_form(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.type_text(cx, "Write the patch notes");
    r.mock.fail_next(ActionKind::TaskNew);
    r.click(cx, ids::TASK_FORM_SUBMIT);
    assert!(r.exists(cx, ids::TASK_FORM_ERROR));
    assert!(r.shows_text(cx, "injected failure: TaskNew"));
    assert!(r.form_open(cx));
    r.click(cx, ids::TASK_FORM_SUBMIT);
    assert!(!r.form_open(cx));
}

#[gpui::test]
fn cancel_and_escape_create_nothing(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.mock.clear_log();
    r.new_form(cx);
    r.type_text(cx, "Never mind");
    r.click(cx, ids::TASK_FORM_CANCEL);
    assert!(!r.form_open(cx));
    r.new_form(cx);
    // A fresh form each time.
    assert!(!r.shows_text(cx, "Never mind"));
    r.press(cx, "escape");
    assert!(!r.form_open(cx));
    assert_eq!(r.actions(), []);
}

#[gpui::test]
fn edit_saves_the_title_priority_and_description(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    cx.update(|cx| cx.set_reduce_motion(true));
    r.click(cx, ids::card(21));
    r.click(cx, ids::INSPECTOR_EDIT);
    assert!(r.form_open(cx));
    for t in [
        "Edit task",
        "Update this task. (Tags are set at creation.)",
        "Save",
    ] {
        assert!(r.shows_text(cx, t), "{t}");
    }
    assert!(
        !r.exists(cx, ids::TASK_FORM_TAGS),
        "tags are set at creation"
    );
    // The title is filled in; add to its end.
    r.press(cx, "end");
    r.type_text(cx, " now");
    r.mock.clear_log();
    r.click(cx, ids::TASK_FORM_SUBMIT);
    assert_eq!(
        r.actions(),
        [Action::TaskUpdate {
            id: 21,
            patch: TaskUpdatePatch {
                title: Some("Ship the level-load hotfix now".into()),
                description: Some(
                    "Land the fix behind the crash on level load.\nCheck the save slots after."
                        .into()
                ),
                priority: Some(Priority::High),
                ..Default::default()
            },
        }]
    );
    assert!(!r.form_open(cx));
    assert!(r.shows_text(cx, "Ship the level-load hotfix now"));
    assert!(r.shows_text(cx, "title, description, priority"));
}

#[gpui::test]
fn the_description_takes_enter_as_a_newline(cx: &mut TestAppContext) {
    let r = open(cx, View::Board);
    r.new_form(cx);
    r.type_text(cx, "Notes");
    r.click(cx, ids::TASK_FORM_DESCRIPTION);
    r.type_text(cx, "one");
    r.press(cx, "enter");
    r.type_text(cx, "two");
    assert!(r.form_open(cx));
    r.mock.clear_log();
    r.click(cx, ids::TASK_FORM_SUBMIT);
    match r.actions().as_slice() {
        [Action::TaskNew { description, .. }] => assert_eq!(description, "one\ntwo"),
        a => panic!("{a:?}"),
    }
}
