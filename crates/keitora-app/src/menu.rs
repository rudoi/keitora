//! Drawing the model's menu rows (`crate::rail::menus`) into a gpui-component
//! `PopupMenu`. Every entry is a custom element item, so it takes the rail's type scale
//! and colours, carries its disabled reason as a tooltip, names the item for assistive
//! technology, and reports its label to the headless tests.

use std::rc::Rc;

use crate::rail::menus::{Emphasis, MenuRow};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{div, px, App, FontWeight, SharedString, TestSupportExt, Window};

use crate::theme::{hsla, RailTheme};

/// What picking an entry does.
pub type OnPick<I> = Rc<dyn Fn(I, &mut Window, &mut App)>;

/// The minimum width of the rail's menus (`min-w-[160px]`).
const MIN_WIDTH: f32 = 160.0;

/// A menu entry's element id: the label is unique within one menu.
pub fn item_id(label: &str) -> SharedString {
    format!("menu-item:{label}").into()
}

/// `menu` with `rows` appended.
pub fn fill<I: Copy + 'static>(
    menu: PopupMenu,
    rows: &[MenuRow<I>],
    on_pick: OnPick<I>,
) -> PopupMenu {
    rows.iter()
        .fold(menu.min_w(px(MIN_WIDTH)), |menu, row| match row {
            MenuRow::Separator => menu.separator(),
            MenuRow::Heading { text, title } => {
                let text = text.to_uppercase();
                let heading_name: SharedString = text.clone().into();
                let title: SharedString = title.clone().into();
                menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        let t = RailTheme::of(cx);
                        let title = title.clone();
                        div()
                            .id("menu-heading")
                            .max_w(px(220.))
                            .truncate()
                            .text_size(px(10.))
                            .text_color(hsla(t.tx3))
                            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
                            .child(text.clone())
                            .test_text(text.clone())
                    })
                    .accessibility_label(heading_name.clone())
                    .accessibility_role(gpui_kit::Role::Heading)
                    .disabled(true),
                )
            }
            MenuRow::Entry {
                item,
                label,
                disabled,
                emphasis,
            } => {
                let item = *item;
                let label: SharedString = label.clone().into();
                let name = label.clone();
                let reason: Option<SharedString> = disabled.clone().map(Into::into);
                let description = reason.clone();
                let emphasis = *emphasis;
                let on_pick = on_pick.clone();
                menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        let t = RailTheme::of(cx);
                        let color = match emphasis {
                            Emphasis::Normal => t.tx2,
                            Emphasis::Strong => t.tx1,
                            Emphasis::Danger => t.urgent,
                        };
                        div()
                            .id(item_id(&label))
                            .w_full()
                            .text_size(px(11.5))
                            .text_color(hsla(color))
                            .when(emphasis == Emphasis::Strong, |d| {
                                d.font_weight(FontWeight::MEDIUM)
                            })
                            .when(reason.is_some(), |d| d.opacity(0.45))
                            .when_some(reason.clone(), |d, r| {
                                d.tooltip(move |w, cx| Tooltip::new(r.clone()).build(w, cx))
                            })
                            .child(label.clone())
                            .test_support()
                            .test_text(label.clone())
                    })
                    // Its accessible name (a custom element item has none of its own), and
                    // why it is disabled (the tooltip's text).
                    .accessibility_label(name)
                    .when_some(description, |item, why| item.accessibility_description(why))
                    .disabled(disabled.is_some())
                    .on_click(move |_, window, cx| on_pick(item, window, cx)),
                )
            }
        })
}
