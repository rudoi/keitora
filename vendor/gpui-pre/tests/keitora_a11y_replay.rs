// Added by Keitora (a cached view's accessibility nodes replayed on reuse): see PATCHED.md and
// patches.
//! Keitora patch: a cached view that is reused keeps its accessibility nodes. Upstream drops
//! them on every frame that reuses the view (`reuse_prepaint` replays everything but the
//! nodes), so under a screen reader a cached view's controls vanished and returned, focus fell
//! to the window and live regions re-announced.
//!
//! A11y is never active on the test platform; `Window::keitora_force_a11y_active` turns it on
//! as an assistive technology client would.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Entity, FocusHandle, Role, StyleRefinement, TestAppContext, VisualTestContext, Window,
    deferred, div, prelude::*, px,
};

/// A cached child: a list of three named items, a focusable button and (optionally) a
/// deferred dialog. Counts its renders.
struct Items {
    renders: Rc<Cell<usize>>,
    button: FocusHandle,
    dialog: bool,
    /// The list is focusable, and its second item claims the active descendant while
    /// `claim` is on (honoured only while the list holds focus).
    list: FocusHandle,
    claim: bool,
}

impl Render for Items {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let claim = self.claim;
        div()
            .id("list")
            .role(Role::List)
            .aria_label("Things")
            .track_focus(&self.list)
            .size(px(100.))
            .children((0..3usize).map(|i| {
                div()
                    .id(("item", i))
                    .role(Role::ListItem)
                    .aria_label(format!("item {i}"))
                    .when(claim && i == 1, |d| d.aria_active_descendant())
                    .h(px(10.))
            }))
            .child(
                div()
                    .id("go")
                    .role(Role::Button)
                    .aria_label("go")
                    .track_focus(&self.button)
                    .h(px(10.)),
            )
            .when(self.dialog, |d| {
                d.child(deferred(
                    div()
                        .id("pop")
                        .role(Role::Dialog)
                        .aria_label("pop")
                        .size(px(20.)),
                ))
            })
    }
}

/// The window's root: a counter (re-rendered on demand) beside the cached `Items`.
struct Root {
    n: usize,
    items: Entity<Items>,
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("root")
            .role(Role::Group)
            .aria_label("root")
            .size(px(300.))
            .child(
                div()
                    .id("n")
                    .role(Role::Label)
                    .aria_label(format!("n {}", self.n)),
            )
            .child(
                self.items
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            )
    }
}

struct Rig<'a> {
    cx: &'a mut VisualTestContext,
    root: Entity<Root>,
    renders: Rc<Cell<usize>>,
    button: FocusHandle,
    list: FocusHandle,
}

fn rig(cx: &mut TestAppContext, dialog: bool) -> Rig<'_> {
    let renders = Rc::new(Cell::new(0));
    let r = renders.clone();
    let (root, cx) = cx.add_window_view(move |_, cx| {
        let button = cx.focus_handle();
        let list = cx.focus_handle();
        let items = cx.new(|_| Items {
            renders: r,
            button,
            dialog,
            list,
            claim: true,
        });
        Root { n: 0, items }
    });
    let (button, list) = cx.update(|_, cx| {
        let items = root.read(cx).items.read(cx);
        (items.button.clone(), items.list.clone())
    });
    cx.update(|window, _| {
        window.keitora_force_a11y_active(true);
        window.refresh();
    });
    cx.run_until_parked();
    Rig {
        cx,
        root,
        renders,
        button,
        list,
    }
}

impl Rig<'_> {
    /// Re-render the root only (its cached child is reused) and draw.
    fn bump(&mut self) {
        self.cx.update(|_, cx| {
            self.root.update(cx, |root, cx| {
                root.n += 1;
                cx.notify();
            })
        });
        self.cx.run_until_parked();
    }

    fn json(&mut self) -> serde_json::Value {
        let text = self
            .cx
            .update(|window, _| window.debug_a11y_tree_json())
            .expect("a11y is on");
        serde_json::from_str(&text).unwrap()
    }

    /// The tree as `role[label](children…)` from the root, in child order.
    fn tree(&mut self) -> String {
        let json = self.json();
        let root = json["root"].as_str().unwrap().to_string();
        shape(&json["nodes"], &root)
    }

    /// The label of the node reported as the focused container's active descendant.
    fn active_descendant(&mut self) -> Option<String> {
        let json = self.json();
        let key = json["active_descendant_focus"].as_str()?;
        json["nodes"][key]["aria"]["label"]
            .as_str()
            .map(str::to_string)
    }

    /// Focus `handle` and draw.
    fn focus(&mut self, handle: &FocusHandle) {
        let handle = handle.clone();
        self.cx.update(|window, cx| window.focus(&handle, cx));
        self.cx.run_until_parked();
    }

    /// Turn the item's claim on or off (the child re-renders) and draw.
    fn set_claim(&mut self, claim: bool) {
        self.cx.update(|_, cx| {
            let items = self.root.read(cx).items.clone();
            items.update(cx, |items, cx| {
                items.claim = claim;
                cx.notify();
            })
        });
        self.cx.run_until_parked();
    }

    /// The label of the node the tree reports focused.
    fn focused(&mut self) -> Option<String> {
        let json = self.json();
        let key = json["gpui_focus"].as_str()?;
        json["nodes"][key]["aria"]["label"]
            .as_str()
            .map(str::to_string)
    }
}

fn shape(nodes: &serde_json::Value, key: &str) -> String {
    let node = &nodes[key];
    let role = node["aria"]["role"].as_str().unwrap_or("?");
    let label = node["aria"]["label"].as_str().unwrap_or("");
    let children: Vec<String> = node["children"]
        .as_array()
        .map(|c| {
            c.iter()
                .filter_map(|k| k.as_str())
                .map(|k| shape(nodes, k))
                .collect()
        })
        .unwrap_or_default();
    format!("{role}[{label}]({})", children.join(","))
}

const ITEMS: &str =
    "List[Things](ListItem[item 0](),ListItem[item 1](),ListItem[item 2](),Button[go]())";

#[gpui::test]
fn a_reused_view_keeps_its_nodes(cx: &mut TestAppContext) {
    let mut r = rig(cx, false);
    let first = r.tree();
    assert!(first.contains(ITEMS), "{first}");
    let renders = r.renders.get();
    r.bump();
    assert_eq!(
        r.renders.get(),
        renders,
        "the child was reused, not re-rendered"
    );
    let second = r.tree();
    assert!(second.contains("Label[n 1]"), "{second}");
    assert!(
        second.contains(ITEMS),
        "the reused view's nodes are still there: {second}"
    );
    // And again, reusing a range that was itself replayed.
    r.bump();
    let third = r.tree();
    assert!(
        third.contains("Label[n 2]") && third.contains(ITEMS),
        "{third}"
    );
    assert_eq!(third.replace("n 2", "n 1"), second);
}

#[gpui::test]
fn focus_inside_a_reused_view_stays_on_its_node(cx: &mut TestAppContext) {
    let mut r = rig(cx, false);
    let button = r.button.clone();
    r.focus(&button);
    assert_eq!(r.focused().as_deref(), Some("go"));
    let renders = r.renders.get();
    r.bump();
    assert_eq!(r.renders.get(), renders, "reused");
    assert_eq!(r.focused().as_deref(), Some("go"), "not the window");
}

#[gpui::test]
fn a_reused_views_deferred_draw_keeps_its_node(cx: &mut TestAppContext) {
    let mut r = rig(cx, true);
    assert!(r.tree().contains("Dialog[pop]"), "{}", r.tree());
    let renders = r.renders.get();
    r.bump();
    assert_eq!(r.renders.get(), renders, "reused");
    let tree = r.tree();
    assert!(
        tree.contains("Dialog[pop]") && tree.contains(ITEMS),
        "{tree}"
    );
}

#[test]
fn the_switch_reads_stock_as_gpui_base_does() {
    for off in ["stock", "STOCK", " Stock "] {
        assert!(!gpui::keitora_a11y_replay_from(Some(off)), "{off:?}");
    }
    for on in [None, Some(""), Some("on"), Some("stockish")] {
        assert!(gpui::keitora_a11y_replay_from(on), "{on:?}");
    }
}

#[gpui::test]
fn the_first_active_frame_renders_every_view(cx: &mut TestAppContext) {
    // Turn a11y on without the refresh activation sends, as a frame drawn between the
    // flag and that refresh would see: the cached child must still be in the tree.
    let mut r = rig(cx, false);
    r.cx.update(|window, _| {
        window.keitora_force_a11y_active(false);
        window.refresh();
    });
    r.cx.run_until_parked();
    let renders = r.renders.get();
    r.cx.update(|window, _| window.keitora_force_a11y_active(true));
    r.bump();
    assert!(r.renders.get() > renders, "the child re-rendered");
    assert!(r.tree().contains(ITEMS), "{}", r.tree());
}

#[gpui::test]
fn after_an_inactive_frame_the_tree_is_rebuilt_whole(cx: &mut TestAppContext) {
    let mut r = rig(cx, false);
    let first = r.tree();
    r.cx.update(|window, _| {
        window.keitora_force_a11y_active(false);
        window.refresh();
    });
    r.cx.run_until_parked();
    r.bump();
    r.cx.update(|window, _| {
        window.keitora_force_a11y_active(true);
        window.refresh();
    });
    r.cx.run_until_parked();
    let again = r.tree();
    assert!(again.contains(ITEMS), "{again}");
    assert_eq!(
        again.matches("item 0").count(),
        1,
        "no stale duplicates: {again}"
    );
    assert_eq!(again.replace("n 1", "n 0"), first);
}

#[gpui::test]
fn a_replayed_active_descendant_stays_while_its_container_keeps_focus(cx: &mut TestAppContext) {
    let mut r = rig(cx, false);
    let list = r.list.clone();
    r.focus(&list);
    assert_eq!(r.active_descendant().as_deref(), Some("item 1"));
    let renders = r.renders.get();
    r.bump();
    assert_eq!(r.renders.get(), renders, "reused");
    assert_eq!(r.active_descendant().as_deref(), Some("item 1"));
}

#[gpui::test]
fn an_active_descendant_drawn_fresh_without_its_claim_is_dropped(cx: &mut TestAppContext) {
    let mut r = rig(cx, false);
    let list = r.list.clone();
    r.focus(&list);
    assert_eq!(r.active_descendant().as_deref(), Some("item 1"));
    r.set_claim(false);
    assert_eq!(r.active_descendant(), None, "not carried over a fresh draw");
}

#[gpui::test]
fn focus_moving_off_the_container_drops_its_active_descendant(cx: &mut TestAppContext) {
    let mut r = rig(cx, false);
    let list = r.list.clone();
    r.focus(&list);
    assert_eq!(r.active_descendant().as_deref(), Some("item 1"));
    // The item still claims, but focus is on the button, not its container.
    let button = r.button.clone();
    r.focus(&button);
    assert_eq!(r.active_descendant(), None);
    assert_eq!(r.focused().as_deref(), Some("go"));
}
