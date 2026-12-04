//! The dispatch-step editor (`DispatchStepsEditor.tsx`): ordered single-line prompt inputs,
//! each with a drag grip (`Drag to reorder`) and a remove ✕ (`Remove line`), then
//! `+ Add line` and the placeholders line. An empty list means Keitora's built-in dispatch
//! prompt. The rows are [`StepRows`]: an edit keeps its row's id (and its input), a reseed
//! from outside rebuilds them only when the steps differ from what the editor last held.
//!
//! A row moves by its grip (GPUI's drag: the row under the pointer shows a drop line on the
//! side the row lands) or by `Alt+Up` / `Alt+Down` in its input, the keyboard path React's
//! sortable sensor gives.

pub mod steps;

use std::collections::HashMap;
use std::rc::Rc;

use crate::settings::dispatch::steps::{StepRows, BUILT_IN_PROMPT, PLACEHOLDERS, STEP_PLACEHOLDER};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, svg, App, ClickEvent, Context, CursorStyle, Entity, EntityId, KeyBinding, Render,
    Role, SharedString, Subscription, TestSupportExt, Window,
};
use keitora_surfaces::CliKind;

use super::{field, note, Stops};
use crate::assets::{icon, MONO_FONT};
use crate::dialog::frame::CHIP_RADIUS;
use crate::ids;
use crate::theme::{hsla, RailTheme};

/// A step row's key context: `Alt+Up` / `Alt+Down` move it from here.
pub const STEP_CONTEXT: &str = "DispatchStep";

gpui_kit::actions!(settings, [MoveStepUp, MoveStepDown]);

/// The row keys: `Alt+Up` and `Alt+Down` move the focused row.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-up", MoveStepUp, Some(STEP_CONTEXT)),
        KeyBinding::new("alt-down", MoveStepDown, Some(STEP_CONTEXT)),
    ]);
}

/// A row being dragged by its grip.
#[derive(Clone, Debug)]
pub struct StepDrag {
    /// The editor it belongs to: a row drops only in its own list.
    editor: EntityId,
    id: u64,
    text: SharedString,
}

/// What follows the pointer while a row is dragged: a copy of its text.
struct StepGhost {
    text: SharedString,
}

impl Render for StepGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = RailTheme::of(cx);
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(CHIP_RADIUS))
            .border_1()
            .border_color(hsla(t.line))
            .bg(hsla(t.bg3))
            .opacity(0.8)
            .text_size(px(12.5))
            .text_color(hsla(t.tx1))
            .child(self.text.clone())
    }
}

/// What a step's input says after its name: how to move it from the keyboard.
pub const STEP_DESCRIPTION: &str = "Alt+Up and Alt+Down move the line.";

pub struct DispatchEditor {
    cli: CliKind,
    rows: StepRows,
    /// Each row's input and its subscription, by row id.
    inputs: HashMap<u64, (Entity<InputState>, Subscription)>,
    /// The rows' ✕ and `+ Add line` keyboard stops.
    stops: Stops,
}

impl DispatchEditor {
    pub fn new(
        cli: CliKind,
        steps: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut e = DispatchEditor {
            cli,
            rows: StepRows::seed(steps),
            inputs: HashMap::new(),
            stops: Stops::default(),
        };
        e.build_inputs(window, cx);
        e
    }

    /// How many steps there are.
    pub fn len(&self) -> usize {
        self.rows.rows.len()
    }

    /// The steps as edited (untrimmed; the save trims).
    pub fn steps(&self) -> Vec<String> {
        self.rows.texts()
    }

    /// Steps from outside (a seed): the rows are rebuilt only when they differ from what
    /// the editor holds.
    pub fn reseed(&mut self, steps: &[String], window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.reseed_if_changed(steps) {
            self.build_inputs(window, cx);
            cx.notify();
        }
    }

    /// The row ids, in order.
    #[cfg(test)]
    pub fn row_ids(&self) -> Vec<u64> {
        self.rows.rows.iter().map(|(id, _)| *id).collect()
    }

    fn build_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inputs.clear();
        for (id, text) in self.rows.rows.clone() {
            self.add_input(id, text, window, cx);
        }
    }

    fn add_input(&mut self, id: u64, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(STEP_PLACEHOLDER)
                .default_value(text)
        });
        let sub = cx.subscribe(&input, move |e, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                if let Some(i) = e.rows.index_of(id) {
                    e.rows.edit(i, &text);
                }
            }
        });
        self.inputs.insert(id, (input, sub));
    }

    /// `+ Add line`: an empty row at the end.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.add();
        if let Some((id, text)) = self.rows.rows.last().cloned() {
            self.add_input(id, text, window, cx);
        }
        cx.notify();
    }

    /// A row's ✕.
    fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.rows.index_of(id) {
            self.rows.remove(i);
            self.inputs.remove(&id);
            cx.notify();
        }
    }

    /// `Alt+Up` (`-1`) or `Alt+Down` (`+1`) in row `id`'s input.
    fn move_by(&mut self, id: u64, delta: isize, cx: &mut Context<Self>) {
        let Some(i) = self.rows.index_of(id) else {
            return;
        };
        let Some(to) = i
            .checked_add_signed(delta)
            .filter(|&to| to < self.rows.rows.len())
        else {
            return;
        };
        self.rows.move_row(i, to);
        cx.notify();
    }

    /// Row `from` dropped on row `to`: it takes `to`'s place (`arrayMove`).
    fn drop_on(&mut self, from: u64, to: u64, cx: &mut Context<Self>) {
        if let (Some(a), Some(b)) = (self.rows.index_of(from), self.rows.index_of(to)) {
            if a != b {
                self.rows.move_row(a, b);
                cx.notify();
            }
        }
    }

    fn row(
        &mut self,
        i: usize,
        id: u64,
        order: &Rc<Vec<u64>>,
        t: &RailTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cli = self.cli.as_str();
        let me = cx.entity_id();
        let key = id.to_string();
        let text: SharedString = self.rows.rows[i].1.clone().into();
        let accent = hsla(t.accent);
        let order = order.clone();
        let grip = div()
            .id(ids::settings_step_grip(cli, &key))
            .flex_none()
            .cursor(CursorStyle::OpenHand)
            .text_color(hsla(t.tx3))
            .hover(|s| s.text_color(hsla(t.tx1)))
            .tooltip(|w, cx| Tooltip::new("Drag to reorder").build(w, cx))
            .on_drag(
                StepDrag {
                    editor: me,
                    id,
                    text,
                },
                |d, _, _, cx| {
                    let text = d.text.clone();
                    cx.new(|_| StepGhost { text })
                },
            )
            .child(
                svg()
                    .path(icon("grip-vertical"))
                    .size(px(14.))
                    .text_color(hsla(t.tx3)),
            )
            .test_support();
        let remove_id = ids::settings_step_remove(cli, &key);
        let remove_focus = self.stops.of(remove_id.clone(), cx);
        let remove = div()
            .id(remove_id)
            .role(Role::Button)
            .aria_label("Remove line")
            .rounded(px(4.))
            .flex_none()
            .cursor_pointer()
            .tooltip(|w, cx| Tooltip::new("Remove line").build(w, cx))
            .on_click(cx.listener(move |e, _: &ClickEvent, _, cx| e.remove(id, cx)))
            .child(svg().path(icon("x")).size(px(14.)).text_color(hsla(t.tx3)))
            .test_support()
            .map(|d| crate::a11y::tab_stop(d, &remove_focus, hsla(t.accent_text)));
        let input = self.inputs.get(&id).map(|(input, _)| input.clone());
        let name: SharedString = format!("Dispatch step {}", i + 1).into();
        div()
            .id(ids::settings_step(cli, &key))
            .key_context(STEP_CONTEXT)
            .capture_action(cx.listener(move |e, _: &MoveStepUp, _, cx| {
                e.move_by(id, -1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(move |e, _: &MoveStepDown, _, cx| {
                e.move_by(id, 1, cx);
                cx.stop_propagation();
            }))
            .flex()
            .items_center()
            .gap(px(6.))
            .py(px(2.))
            // The drop line: on the side the dragged row lands (above when it comes from
            // below, below when it comes from above), in place of the padding.
            .drag_over::<StepDrag>(move |s, d, _, _| {
                let from = order.iter().position(|r| *r == d.id);
                match from {
                    Some(from) if d.editor == me && from > i => {
                        s.border_t_2().pt_0().border_color(accent)
                    }
                    Some(from) if d.editor == me && from < i => {
                        s.border_b_2().pb_0().border_color(accent)
                    }
                    _ => s,
                }
            })
            .on_drop(cx.listener(move |e, d: &StepDrag, _, cx| {
                if d.editor == me {
                    e.drop_on(d.id, id, cx);
                }
            }))
            .child(grip)
            .child(div().flex_1().min_w_0().children(input.map(|input| {
                field(&input, t)
                    .text_size(px(12.5))
                    .aria_label(name.clone())
                    .aria_description(STEP_DESCRIPTION)
            })))
            .child(remove)
            .test_support()
    }
}

impl Render for DispatchEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let cli = self.cli.as_str();
        let order: Rc<Vec<u64>> = Rc::new(self.rows.rows.iter().map(|(id, _)| *id).collect());
        let list = if order.is_empty() {
            note(BUILT_IN_PROMPT, &t).into_any_element()
        } else {
            let rows: Vec<_> = order
                .iter()
                .enumerate()
                .map(|(i, id)| self.row(i, *id, &order, &t, cx).into_any_element())
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(rows)
                .into_any_element()
        };
        let add_id = ids::settings_step_add(cli);
        let add_focus = self.stops.of(add_id.clone(), cx);
        let add = div()
            .id(add_id)
            .role(Role::Button)
            .aria_label("Add line")
            .rounded(px(4.))
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .text_size(px(11.5))
            .text_color(hsla(t.tx2))
            .hover(|s| s.text_color(hsla(t.tx1)))
            .on_click(cx.listener(|e, _: &ClickEvent, window, cx| e.add(window, cx)))
            .child(
                svg()
                    .path(icon("plus"))
                    .size(px(13.))
                    .text_color(hsla(t.tx2)),
            )
            .child("Add line")
            .test_support()
            .map(|d| crate::a11y::tab_stop(d, &add_focus, hsla(t.accent_text)))
            .test_text("Add line");
        let help = "Each line is typed into the worktree and submitted on dispatch. Placeholders: ";
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(list)
            .child(div().flex().child(add))
            .child(
                div()
                    .text_size(px(10.5))
                    .line_height(px(17.))
                    .text_color(hsla(t.tx3))
                    .child(help)
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_color(hsla(t.tx2))
                            .child(PLACEHOLDERS),
                    )
                    .test_text(format!("{help}{PLACEHOLDERS}")),
            )
    }
}
