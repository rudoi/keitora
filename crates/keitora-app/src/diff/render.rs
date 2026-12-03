//! The diff view's drawing: the header, the activity bar and base error, the changed-file
//! tree (`uniform_list`) and the diff body (`list`; rows wrap).

use std::ops::Range;

use crate::diff::rows::{sign, split_by_spans, InlineRow, LineRef, SbsRow};
use crate::diff::tree::{basename, rename_label};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, font, list, px, relative, svg, uniform_list, AnyElement, App, ClickEvent, Context,
    FontWeight, Hsla, IntoElement, KeyDownEvent, Render, SharedString, StrikethroughStyle,
    StyledText, TestSupportExt, TextRun, Window,
};
use keitora_surfaces::diff::{base_label, DiffFileSummary, DiffLine, DiffLineKind, DiffStatus};

use super::{DiffView, Rows, TreeLine, Tt};
use crate::assets::{icon, MONO_FONT, UI_FONT};
use crate::ids;
use crate::theme::{DiffColors, RailTheme};

/// The tree panel's width (`w-72`).
pub const TREE_WIDTH: f32 = 288.0;
/// A tree row's height (React's rows are `py-1` around 12.5 px text; folders add 2 px).
pub const TREE_ROW: f32 = 24.0;
/// Tree indentation: an inset plus a step per level; files sit a chevron further in.
const TREE_INSET: f32 = 6.0;
const TREE_STEP: f32 = 12.0;
const CHEVRON: f32 = 15.0;
/// The diff body's text: 12.5 px at line-height 1.5.
const CODE_SIZE: f32 = 12.5;
/// A line-number gutter (`w-12`).
const GUTTER: f32 = 48.0;

/// A click listener, boxed so a builder closure can take it.
type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn colors(cx: &App) -> &'static DiffColors {
    RailTheme::of(cx).diff()
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let busy = self.summary_loading() || self.file_loading;
        let base_error = self.base.as_ref().and_then(|b| b.error.clone()).map(|e| {
            let text: SharedString =
                format!("Diff base unavailable: {e}. Pick another base above.").into();
            div()
                .id(ids::DIFF_BASE_ERROR)
                .px(px(12.))
                .py(px(6.))
                .border_b_1()
                .border_color(c.line)
                .bg(c.bg2)
                .text_size(px(12.))
                .text_color(c.urgent)
                .child(text.clone())
                .test_support()
                .tt(|| text)
        });
        div()
            .id(ids::DIFF_VIEW)
            .key_context("DiffView")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key != "escape" {
                    return;
                }
                cx.stop_propagation();
                if v.picker.open {
                    v.picker_escape(window, cx);
                } else {
                    v.close(cx);
                }
            }))
            .occlude()
            .size_full()
            .flex()
            .flex_col()
            .bg(c.bg1)
            .font_family(UI_FONT)
            .text_color(c.tx1)
            .child(self.header(c, cx))
            .child(
                div()
                    .id(ids::DIFF_ACTIVITY)
                    .h(px(2.))
                    .w_full()
                    .flex_none()
                    .when(busy, |d| {
                        d.child(div().h_full().w(relative(0.4)).bg(c.accent))
                    })
                    .test_support()
                    .tt(|| if busy { "busy" } else { "idle" }),
            )
            .children(base_error)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.tree_panel(c, cx))
                    .child(self.diff_pane(c, cx)),
            )
            .test_support()
    }
}

/// `N file(s)` and the `+A` / `−D` counts (each only when non-zero), as a tree row ends.
fn counts(
    file_count: Option<u32>,
    added: u32,
    deleted: u32,
    c: &'static DiffColors,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .font_family(MONO_FONT)
        .text_size(px(10.5))
        .children(file_count.map(|n| div().text_color(c.tx3).child(n.to_string())))
        .when(added > 0, |d| {
            d.child(div().text_color(c.add_edge).child(format!("+{added}")))
        })
        .when(deleted > 0, |d| {
            d.child(
                div()
                    .text_color(c.del_edge)
                    .child(format!("\u{2212}{deleted}")),
            )
        })
}

fn badge(status: DiffStatus, c: &'static DiffColors) -> impl IntoElement {
    let bg = match status {
        DiffStatus::Added => c.idle,
        DiffStatus::Modified => c.busy,
        DiffStatus::Deleted => c.urgent,
        DiffStatus::Renamed => c.waiting,
        DiffStatus::Untracked => c.accent2,
    };
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(bg)
        .text_color(c.bg0)
        .font_family(MONO_FONT)
        .text_size(px(10.))
        .font_weight(FontWeight::BOLD)
        .child(status.letter())
}

impl DiffView {
    fn header(&self, c: &'static DiffColors, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.files.len();
        let (added, deleted) = self.totals;
        let noun = if files == 1 { "file" } else { "files" };
        let seg = |id: &'static str,
                   label: &'static str,
                   on: bool,
                   left_border: bool,
                   click: ClickHandler| {
            div()
                .id(id)
                .on_click(click)
                .px(px(10.))
                .py(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .when(left_border, |d| d.border_l_1().border_color(c.line))
                .when(on, |d| d.bg(c.accent_dim).text_color(c.accent_text))
                .when(!on, |d| d.text_color(c.tx2))
                .child(label)
                .test_support()
                .tt(|| {
                    if on {
                        format!("{label} (on)")
                    } else {
                        label.to_string()
                    }
                })
        };
        let hide_ws = self.hide_ws;
        let checkbox = div()
            .size(px(12.))
            .rounded(px(3.))
            .border_1()
            .border_color(if hide_ws { c.accent } else { c.tx3 })
            .when(hide_ws, |d| d.bg(c.accent));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(4.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(c.line)
            .bg(c.bg2)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(self.worktree.clone()),
                    )
                    .child(self.render_picker(c, cx)),
            )
            .child(
                div()
                    .id(ids::DIFF_TOTALS)
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(c.tx2)
                    .child(format!("{files} {noun}"))
                    .child("·")
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_color(c.add_edge)
                            .child(format!("+{added}")),
                    )
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_color(c.del_edge)
                            .child(format!("\u{2212}{deleted}")),
                    )
                    .test_support()
                    .tt(|| format!("{files} {noun} · +{added} \u{2212}{deleted}")),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .overflow_hidden()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c.line)
                            .child(seg(
                                ids::DIFF_INLINE,
                                "Inline",
                                !self.sbs,
                                false,
                                Box::new(cx.listener(|v, _, _, cx| v.set_sbs(false, cx))),
                            ))
                            .child(seg(
                                ids::DIFF_SBS,
                                "Side-by-side",
                                self.sbs,
                                true,
                                Box::new(cx.listener(|v, _, _, cx| v.set_sbs(true, cx))),
                            )),
                    )
                    .child(
                        div()
                            .id(ids::DIFF_HIDE_WS)
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c.line)
                            .text_size(px(12.))
                            .text_color(c.tx2)
                            .cursor_pointer()
                            .on_click(cx.listener(move |v, _, _, cx| v.set_hide_ws(!hide_ws, cx)))
                            .child(checkbox)
                            .child("Hide whitespace")
                            .test_support()
                            .tt(|| {
                                if hide_ws {
                                    "Hide whitespace (on)"
                                } else {
                                    "Hide whitespace"
                                }
                            }),
                    )
                    .child(
                        div()
                            .id(ids::DIFF_CLOSE)
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(c.line)
                            .cursor_pointer()
                            .hover(|s| s.bg(c.bg3))
                            .on_click(cx.listener(|v, _, _, cx| v.close(cx)))
                            .child(svg().path(icon("x")).size(px(15.)).text_color(c.tx2))
                            .test_support(),
                    ),
            )
    }

    fn tree_panel(&self, c: &'static DiffColors, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.files.len();
        let folders_first = matches!(self.tree_lines.first(), Some(TreeLine::Dir { .. }));
        let tool = |id: &'static str, name: &'static str| {
            div()
                .id(id)
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(c.bg3))
                .child(svg().path(icon(name)).size(px(12.)).text_color(c.tx3))
                .test_support()
        };
        let tools = folders_first.then(|| {
            div()
                .flex()
                .items_center()
                .ml(px(2.))
                .child(
                    tool(ids::DIFF_COLLAPSE_ALL, "chevrons-down-up")
                        .on_click(cx.listener(|v, _, _, cx| v.collapse_all(cx))),
                )
                .child(
                    tool(ids::DIFF_EXPAND_ALL, "chevrons-up-down")
                        .on_click(cx.listener(|v, _, _, cx| v.expand_all(cx))),
                )
        });
        let note = |text: SharedString, color: Hsla| {
            div()
                .id(ids::DIFF_TREE_NOTE)
                .px(px(8.))
                .py(px(12.))
                .text_size(px(12.))
                .text_color(color)
                .child(text.clone())
                .test_support()
                .tt(|| text)
        };
        let error = self.summary_error.clone().map(|e| note(e.into(), c.urgent));
        let state = if self.summary_loading() {
            Some(note("Loading changes\u{2026}".into(), c.tx3))
        } else if self.summary_error.is_none() && self.files.is_empty() {
            let text = format!("No changes vs {}.", base_label(self.base.as_ref()));
            Some(note(text.into(), c.tx3))
        } else {
            None
        };
        let scanning = self.scanning().then(|| {
            div()
                .id(ids::DIFF_SCANNING)
                .child("scanning\u{2026}")
                .test_support()
                .tt(|| "scanning\u{2026}")
        });
        let rows = uniform_list(
            ids::DIFF_TREE,
            self.tree_lines.len(),
            cx.processor(move |v, range: Range<usize>, _, cx| v.tree_rows(range, c, cx)),
        )
        .track_scroll(&self.tree_scroll)
        .flex_1()
        .px(px(6.))
        .py(px(6.));
        div()
            .w(px(TREE_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(c.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(11.))
                    .text_color(c.tx3)
                    .child("CHANGED FILES")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .children(scanning)
                            .child(count.to_string())
                            .children(tools),
                    ),
            )
            .children(error)
            .children(state)
            .child(rows)
    }

    fn tree_rows(
        &self,
        range: Range<usize>,
        c: &'static DiffColors,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let selected = self.tree_state.selected.as_deref();
        let end = range.end.min(self.tree_lines.len());
        let start = range.start.min(end);
        self.tree_lines[start..end]
            .iter()
            .map(|line| match line {
                TreeLine::Dir {
                    key,
                    name,
                    file_count,
                    added,
                    deleted,
                    depth,
                    ..
                } => {
                    let collapsed = self.tree_state.collapsed.contains(key);
                    let k = key.clone();
                    div()
                        .id(ids::diff_dir(key))
                        .w_full()
                        .h(px(TREE_ROW))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(TREE_INSET + *depth as f32 * TREE_STEP))
                        .pr(px(8.))
                        .rounded(px(6.))
                        .font_family(MONO_FONT)
                        .text_size(px(11.))
                        .text_color(c.tx2)
                        .cursor_pointer()
                        .hover(|s| s.bg(c.bg2))
                        .on_click(cx.listener(move |v, _, _, cx| v.toggle_dir(&k, cx)))
                        .child(
                            svg()
                                .path(icon(if collapsed {
                                    "chevron-right"
                                } else {
                                    "chevron-down"
                                }))
                                .size(px(11.))
                                .flex_none()
                                .text_color(c.tx3),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(format!("{name}/")),
                        )
                        .child(counts(Some(*file_count), *added, *deleted, c))
                        .test_support()
                        .tt(|| {
                            format!(
                                "{name}/ {file_count}{}",
                                if collapsed { " (collapsed)" } else { "" }
                            )
                        })
                        .into_any_element()
                }
                TreeLine::File { file, depth } => {
                    file_row(&self.files[*file], *depth, selected, c, cx).into_any_element()
                }
            })
            .collect()
    }

    fn diff_pane(&self, c: &'static DiffColors, cx: &mut Context<Self>) -> impl IntoElement {
        let file = self.selected_file();
        let header = div()
            .id(ids::DIFF_FILE_HEADER)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(c.line)
            .bg(c.bg2)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT)
                    .text_size(px(12.5))
                    .children(
                        file.and_then(|f| f.old_path.clone())
                            .map(|old| div().text_color(c.tx3).child(format!("{old} \u{2192} "))),
                    )
                    .child(file.map_or_else(|| "\u{2014}".to_string(), |f| f.path.clone())),
            )
            .children(file.map(|f| {
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.))
                    .font_family(MONO_FONT)
                    .text_size(px(11.5))
                    .child(div().text_color(c.add_edge).child(format!("+{}", f.added)))
                    .child(
                        div()
                            .text_color(c.del_edge)
                            .child(format!("\u{2212}{}", f.deleted)),
                    )
            }))
            .test_support()
            .tt(|| file.map_or_else(|| "\u{2014}".to_string(), |f| f.path.clone()));
        let shown = file.is_some_and(|f| self.file_path.as_deref() == Some(f.path.as_str()));
        let truncated = self
            .file
            .as_ref()
            .filter(|d| shown && d.truncated)
            .map(|_| {
                div()
                    .id(ids::DIFF_TRUNCATED)
                    .px(px(12.))
                    .py(px(4.))
                    .border_b_1()
                    .border_color(c.line)
                    .bg(c.bg2)
                    .text_size(px(11.))
                    .text_color(c.busy)
                    .child("Large file \u{2014} diff truncated for performance.")
                    .test_support()
            });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .bg(c.bg1)
            .child(header)
            .children(truncated)
            .child(self.diff_body(file.is_some(), c, cx))
    }

    fn diff_body(
        &self,
        has_file: bool,
        c: &'static DiffColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = |text: SharedString, color: Hsla| {
            div()
                .id(ids::DIFF_BODY_NOTE)
                .flex_1()
                .px(px(24.))
                .py(px(40.))
                .flex()
                .justify_center()
                .text_size(px(14.))
                .text_color(color)
                .child(text.clone())
                .test_support()
                .tt(|| text)
                .into_any_element()
        };
        if !has_file {
            return state("Select a file to view its diff.".into(), c.tx3);
        }
        if let Some(e) = &self.file_error {
            return state(e.clone().into(), c.urgent);
        }
        let Some(d) = &self.file else {
            return state("Loading diff\u{2026}".into(), c.tx3);
        };
        if d.binary {
            return state("Binary file \u{2014} not shown.".into(), c.tx3);
        }
        if d.hunks.is_empty() {
            return state("No textual changes.".into(), c.tx3);
        }
        div()
            .id(ids::DIFF_BODY)
            .flex_1()
            .min_h_0()
            .font_family(MONO_FONT)
            .text_size(px(CODE_SIZE))
            .line_height(relative(1.5))
            .child(
                list(
                    self.list.clone(),
                    cx.processor(move |v, ix: usize, _, _| v.row(ix, c)),
                )
                .size_full(),
            )
            .test_support()
            .into_any_element()
    }

    /// Row `ix` of the body.
    fn row(&self, ix: usize, c: &'static DiffColors) -> AnyElement {
        let Some(d) = self.file.as_deref() else {
            return div().into_any_element();
        };
        match &self.rows {
            Rows::None => div().into_any_element(),
            Rows::Inline(rows) => match rows.get(ix) {
                Some(InlineRow::Hunk(h)) => hunk_header(&d.hunks[*h].header, c),
                Some(InlineRow::Line(at)) => inline_line(at.get(d), c),
                None => div().into_any_element(),
            },
            Rows::Sbs(rows) => match rows.get(ix) {
                Some(SbsRow::Hunk(h)) => hunk_header(&d.hunks[*h].header, c),
                Some(SbsRow::Pair { left, right }) => pair(d, *left, *right, c),
                None => div().into_any_element(),
            },
        }
    }
}

fn file_row(
    file: &DiffFileSummary,
    depth: usize,
    selected: Option<&str>,
    c: &'static DiffColors,
    cx: &mut Context<DiffView>,
) -> impl IntoElement {
    let on = selected == Some(file.path.as_str());
    let path = file.path.clone();
    // One text, so a long rename truncates as a whole: the old label struck through,
    // then the name.
    let name = basename(&file.path);
    let mono = font(MONO_FONT);
    let name_color = if on { c.accent_text } else { c.tx1 };
    let run = |len: usize, color: Hsla, struck: bool| TextRun {
        len,
        font: mono.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: struck.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(c.tx3),
        }),
    };
    let label = match rename_label(file) {
        Some(old) => {
            let head = format!("{old} \u{2192} ");
            let runs = vec![
                run(head.len(), c.tx3, true),
                run(name.len(), name_color, false),
            ];
            StyledText::new(format!("{head}{name}")).with_runs(runs)
        }
        None => {
            StyledText::new(name.to_string()).with_runs(vec![run(name.len(), name_color, false)])
        }
    };
    div()
        .id(ids::diff_file(&file.path))
        .w_full()
        .h(px(TREE_ROW))
        .flex()
        .items_center()
        .gap(px(8.))
        .pl(px(TREE_INSET + depth as f32 * TREE_STEP + CHEVRON))
        .pr(px(8.))
        .rounded(px(6.))
        .text_size(px(12.5))
        .cursor_pointer()
        .when(on, |d| d.bg(c.accent_dim))
        .when(!on, |d| d.hover(|s| s.bg(c.bg2)))
        .on_click(cx.listener(move |v, _, _, cx| v.select(&path, cx)))
        .child(badge(file.status, c))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(counts(None, file.added, file.deleted, c))
        .test_support()
        .tt(|| {
            format!(
                "{} {}{}",
                file.status.letter(),
                basename(&file.path),
                if on { " (selected)" } else { "" }
            )
        })
}

fn hunk_header(text: &str, c: &'static DiffColors) -> AnyElement {
    let text = if text.is_empty() { "@@" } else { text };
    div()
        .w_full()
        .px(px(12.))
        .py(px(2.))
        .border_y_1()
        .border_color(c.line)
        .bg(c.bg2)
        .text_size(px(11.5))
        .text_color(c.tx3)
        .child(text.to_string())
        .into_any_element()
}

/// A line's background, text colour and gutter colours by kind (`dln-*`, `dgut-*`).
/// How a line (or an empty side-by-side half) is drawn: `dln-*` and `dgut-*`.
struct LineStyle {
    bg: Option<Hsla>,
    fg: Hsla,
    /// The gutter's fill and number colour, for added and deleted lines.
    gutter: Option<(Hsla, Hsla)>,
    /// The 2 px left edge (transparent for context, so text stays aligned).
    edge: Hsla,
}

impl LineStyle {
    fn of(kind: Option<DiffLineKind>, c: &'static DiffColors) -> Self {
        match kind {
            Some(DiffLineKind::Add) => LineStyle {
                bg: Some(c.add_bg),
                fg: c.add_tx,
                gutter: Some((c.gutter_add, c.add_edge)),
                edge: c.add_edge,
            },
            Some(DiffLineKind::Del) => LineStyle {
                bg: Some(c.del_bg),
                fg: c.del_tx,
                gutter: Some((c.gutter_del, c.del_edge)),
                edge: c.del_edge,
            },
            Some(DiffLineKind::Context) | None => LineStyle {
                bg: None,
                fg: c.tx1,
                gutter: None,
                edge: gpui_kit::transparent_black(),
            },
        }
    }
}

/// The sign and the line's text as styled runs: classed spans take their token colour,
/// the rest the line's colour.
fn code(line: &DiffLine, color: Hsla, c: &'static DiffColors) -> StyledText {
    let mono = font(MONO_FONT);
    let run = |len: usize, color: Hsla| TextRun {
        len,
        font: mono.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let sign = sign(line.kind);
    let mut text = String::with_capacity(sign.len() + line.text.len());
    text.push_str(sign);
    text.push_str(&line.text);
    let mut runs = vec![run(sign.len(), color)];
    for chunk in split_by_spans(&line.text, line.spans.as_deref()) {
        let color = chunk.cls.map_or(color, |k| c.tokens[k as usize]);
        if !chunk.range.is_empty() {
            runs.push(run(chunk.range.len(), color));
        }
    }
    StyledText::new(text).with_runs(runs)
}

fn gutter(
    n: Option<u32>,
    colors: Option<(Hsla, Hsla)>,
    c: &'static DiffColors,
) -> impl IntoElement {
    div()
        .w(px(GUTTER))
        .flex_none()
        .px(px(8.))
        .flex()
        .justify_end()
        .text_color(colors.map_or(c.tx3, |(_, edge)| edge))
        .when_some(colors, |d, (bg, _)| d.bg(bg))
        .child(n.map(|n| n.to_string()).unwrap_or_default())
}

fn inline_line(l: &DiffLine, c: &'static DiffColors) -> AnyElement {
    let LineStyle {
        bg,
        fg: color,
        gutter: gut,
        edge,
    } = LineStyle::of(Some(l.kind), c);
    div()
        .w_full()
        .flex()
        .border_l_2()
        .border_color(edge)
        .when_some(bg, |d, bg| d.bg(bg))
        .child(gutter(l.old_no, gut, c))
        .child(gutter(l.new_no, gut, c))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(12.))
                .child(code(l, color, c)),
        )
        .into_any_element()
}

fn half(line: Option<&DiffLine>, old_side: bool, c: &'static DiffColors) -> impl IntoElement {
    let LineStyle {
        bg,
        fg: color,
        gutter: gut,
        edge,
    } = LineStyle::of(line.map(|l| l.kind), c);
    let n = line.and_then(|l| if old_side { l.old_no } else { l.new_no });
    div()
        .w(relative(0.5))
        .min_w_0()
        .flex()
        .border_l_2()
        .border_color(edge)
        .when_some(bg, |d, bg| d.bg(bg))
        .child(gutter(n, gut, c))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(12.))
                .children(line.map(|l| code(l, color, c))),
        )
}

fn pair(
    d: &keitora_surfaces::diff::FileDiff,
    left: Option<LineRef>,
    right: Option<LineRef>,
    c: &'static DiffColors,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .child(half(left.map(|l| l.get(d)), true, c))
        .child(div().w(px(1.)).flex_none().bg(c.line))
        .child(half(right.map(|r| r.get(d)), false, c))
        .into_any_element()
}
