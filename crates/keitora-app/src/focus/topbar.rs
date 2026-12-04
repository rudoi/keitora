//! The TopBar (`TopBar.tsx`, `.topbar`): the brand, a read-only `project / worktree`
//! breadcrumb, and the Board/Focus/Grid view switch.

use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, img, linear_color_stop, linear_gradient, point, px, BoxShadow, FocusHandle, FontWeight,
    Image, ImageFormat, IntoElement, ObjectFit, Role, SharedString, TestSupportExt, Window,
};

use crate::rail::attention::ShellView;

use crate::ids;
use crate::theme::{hsla, RailTheme};

/// The TopBar's height (`.topbar`).
pub const TOPBAR_HEIGHT: f32 = 36.0;

/// The views the switch offers, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Board = 0,
    Focus = 1,
    Grid = 2,
}

/// Every view, in the switch's order (each at its [`View::index`]).
pub const VIEWS: [View; 3] = [View::Board, View::Focus, View::Grid];

impl View {
    /// Its place in [`VIEWS`].
    pub fn index(self) -> usize {
        self as usize
    }
}

/// The view as the attention rules see it.
impl From<View> for ShellView {
    fn from(v: View) -> Self {
        match v {
            View::Board => ShellView::Board,
            View::Focus => ShellView::Focus,
            View::Grid => ShellView::Grid,
        }
    }
}

impl View {
    pub fn label(self) -> &'static str {
        match self {
            View::Board => "Board",
            View::Focus => "Focus",
            View::Grid => "Grid",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            View::Board => "board",
            View::Focus => "focus",
            View::Grid => "grid",
        }
    }
}

/// What a click on a live view button does.
pub type OnView = Rc<dyn Fn(View, &mut Window, &mut gpui_kit::App)>;

/// The breadcrumb's text: hidden without a project; the worktree only once it is set.
pub fn crumb(project: Option<&str>, worktree: Option<&str>) -> Option<String> {
    let p = project?;
    Some(match worktree {
        Some(w) => format!("{p} / {w}"),
        None => p.to_string(),
    })
}

/// The brand mark's box: 28 px with 1 px of padding, the mark fitted inside.
const MARK_BOX: f32 = 28.;

/// The brand mark at twice the size it is drawn (52×47 for its 26 px content box), made
/// once from the full-size source mark (473×431), so the first frame decodes ~10 KB of pixels
/// rather than ~800 KB.
const MARK_PNG: &[u8] = include_bytes!("../../assets/keitora-mark.png");

/// The brand mark, built once. (`Image` owns its bytes, so the small PNG is copied once.)
fn mark() -> Arc<Image> {
    static MARK: OnceLock<Arc<Image>> = OnceLock::new();
    MARK.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, MARK_PNG.to_vec())))
        .clone()
}

/// The TopBar for `project` (registry key) and `worktree` (the selected lane, once the
/// project is ready), with `active` lit in the switch; `on_view` hears the live buttons.
/// `stops` are the switch's keyboard stops, one per view in [`VIEWS`] order.
pub fn topbar(
    t: &RailTheme,
    project: Option<&str>,
    worktree: Option<&str>,
    active: View,
    stops: &[FocusHandle; 3],
    on_view: OnView,
) -> impl IntoElement {
    let brand = div()
        .flex()
        .items_center()
        .gap(px(9.))
        .flex_none()
        .child(
            div()
                .size(px(MARK_BOX))
                .p(px(1.))
                .rounded(px(7.))
                .bg(hsla(t.bg2))
                .shadow(vec![BoxShadow {
                    color: hsla(t.accent_dim),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(10.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .child(img(mark()).size_full().object_fit(ObjectFit::Contain)),
        )
        .child(div().font_weight(FontWeight(650.)).child("Keitora"));

    let crumb_el = project.map(|p| {
        let text: SharedString = crumb(Some(p), worktree).unwrap_or_default().into();
        let worktree = worktree.map(|w| {
            [
                div()
                    .flex_none()
                    .text_color(hsla(t.tx3))
                    .child("/")
                    .into_any_element(),
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(hsla(t.tx2))
                    .child(SharedString::from(w.to_string()))
                    .into_any_element(),
            ]
        });
        div()
            .id(ids::CRUMB)
            .role(Role::Label)
            .aria_label(text.clone())
            .flex()
            .flex_shrink(1.)
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .whitespace_nowrap()
            .overflow_hidden()
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(hsla(t.tx3))
                    .child(SharedString::from(p.to_string())),
            )
            .children(worktree.into_iter().flatten())
            .test_support()
            .test_text(text)
    });

    let views = div()
        .id(ids::VIEW_SWITCH)
        .role(Role::Region)
        .aria_label("Views")
        .ml_auto()
        .flex_none()
        .flex()
        .bg(hsla(t.bg2))
        .border_1()
        .border_color(hsla(t.line))
        .rounded(px(8.))
        .p(px(2.))
        .children(VIEWS.iter().zip(stops).map(|(&v, stop)| {
            let on = v == active;
            let pick = on_view.clone();
            // GPUI has no plain-text fallback: each switch is a button, the current one
            // selected (React's are plain buttons with an `active` class). Each is a
            // keyboard stop: Enter and Space switch to its view.
            let button = div()
                .id(ids::view_button(v.key()))
                .role(Role::Button)
                .aria_label(v.label())
                .aria_selected(on)
                .text_size(px(12.))
                .px(px(12.))
                .py(px(3.))
                .rounded(px(6.))
                .text_color(hsla(if on { t.tx1 } else { t.tx2 }))
                .when(on, |d| d.bg(hsla(t.bg3)))
                .cursor_pointer()
                .on_click(move |_, window, cx| pick(v, window, cx))
                .child(v.label())
                .test_support();
            crate::a11y::tab_stop(button, stop, hsla(t.accent_text))
        }))
        .test_support();

    div()
        .id(ids::TOPBAR)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .h(px(TOPBAR_HEIGHT))
        .px(px(14.))
        .bg(linear_gradient(
            180.,
            linear_color_stop(hsla(t.bg1), 0.),
            linear_color_stop(hsla(t.bg0), 1.),
        ))
        .border_b_1()
        .border_color(hsla(t.line))
        .child(brand)
        .children(crumb_el)
        .child(views)
        .test_support()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crumb_shows_the_project_then_the_worktree() {
        assert_eq!(crumb(None, Some("main")), None);
        assert_eq!(crumb(Some("my-game"), None).as_deref(), Some("my-game"));
        assert_eq!(
            crumb(Some("my-game"), Some("main")).as_deref(),
            Some("my-game / main")
        );
    }

    #[test]
    fn the_switch_lists_board_focus_grid() {
        let labels: Vec<_> = VIEWS.iter().map(|v| v.label()).collect();
        assert_eq!(labels, ["Board", "Focus", "Grid"]);
        let keys: Vec<_> = VIEWS.iter().map(|v| v.key()).collect();
        assert_eq!(keys, ["board", "focus", "grid"]);
        for (i, v) in VIEWS.into_iter().enumerate() {
            assert_eq!(v.index(), i, "{v:?} sits at its index");
        }
    }

    #[test]
    fn the_mark_is_a_png() {
        assert_ne!(mark().id(), Image::empty().id());
        assert_eq!(mark().bytes(), MARK_PNG);
    }

    /// A PNG's width and height, from its header.
    fn png_size(png: &[u8]) -> (u32, u32) {
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n") && &png[12..16] == b"IHDR");
        let be = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (be(16), be(20))
    }

    /// The full-size source mark's size, which the drawn one keeps the aspect of.
    const SOURCE_MARK_SIZE: (u32, u32) = (473, 431);

    #[test]
    fn the_mark_is_twice_its_drawn_size_in_the_source_marks_aspect() {
        let (w, h) = png_size(MARK_PNG);
        // The content box inside the padding, at 2×; the mark's long side fills it.
        let content = 2. * (MARK_BOX - 2.);
        assert_eq!(w as f32, content);
        let (sw, sh) = SOURCE_MARK_SIZE;
        let expected = content * sh as f32 / sw as f32;
        assert!((h as f32 - expected).abs() <= 1., "{w}x{h} for {sw}x{sh}");
    }
}
