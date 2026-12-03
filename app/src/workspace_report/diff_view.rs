//! Renders a [`DiffModel`] like VS Code: side by side from 900 px, inline
//! below, with virtualized rows, folded unchanged code and one-side copy.

use super::diff_model::{
    self, Change, DiffModel, FilePatch, Layout, Row, Side, display, floor_char, fold_label,
    from_display, to_display,
};
use crate::theme::*;
use gpui_cn::Icon;
use gpui_kit::{
    assets::IconName,
    base::{ElementExt as _, Scrollbar, input},
    prelude::FluentBuilder as _,
    *,
};
use std::{
    cell::Cell,
    collections::BTreeSet,
    hash::{Hash, Hasher},
    ops::Range,
    path::PathBuf,
    rc::Rc,
};

const ROW_HEIGHT: f32 = BODY_LINE_HEIGHT;
const FOLD_HEIGHT: f32 = 26.;
const FOLD_INSET: f32 = 20.;
const LABEL_HEIGHT: f32 = 22.;
const SPLIT_NUMBER: f32 = 48.;
const SPLIT_NUMBER_PAD: f32 = SPACE_2;
const INLINE_NUMBER: f32 = 40.;
const INLINE_NUMBER_PAD: f32 = 6.;
const MARKER: f32 = 16.;
const LABEL_INSET: f32 = SPLIT_NUMBER + MARKER + SPACE_1;
const WORD_RADIUS: f32 = 2.;
/// A selection that runs on past a line's end covers its line break.
const NEWLINE_WIDTH: f32 = 4.;
const CODE_FONT: &str = "JetBrains Mono";

/// One file's patch as an owner shows it.
pub(crate) struct DiffSource<'a> {
    pub(crate) path: &'a str,
    /// The file's section of the patch, from `changes::file_patch`.
    pub(crate) text: &'a str,
    /// The new side's file on disk, when a live workspace may expand folds.
    pub(crate) disk: Option<PathBuf>,
    /// The left and right label of the side-by-side layout.
    pub(crate) labels: [String; 2],
}

pub(crate) enum Shown {
    View(AnyElement),
    /// No text hunks; carries Git's `Binary files … differ` line if any.
    Empty(Option<String>),
}

/// The owner's handle on one diff view, kept while its file is shown so
/// polls that return the same patch keep its scroll and selection.
#[derive(Default)]
pub(crate) struct DiffSlot {
    key: Option<(String, u64)>,
    binary: Option<String>,
    view: Option<Entity<DiffView>>,
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl DiffSlot {
    pub(crate) fn show<T: 'static>(&mut self, source: DiffSource, cx: &mut Context<T>) -> Shown {
        let key = (source.path.to_owned(), text_hash(source.text));
        if self.key.as_ref() != Some(&key) {
            let same_file = self
                .key
                .as_ref()
                .is_some_and(|(path, _)| path == source.path);
            let patch = diff_model::parse(source.text);
            self.binary = patch.binary.clone();
            if patch.hunks.is_empty() {
                self.view = None;
            } else if let Some(view) = self.view.as_ref().filter(|_| same_file) {
                view.update(cx, |view, cx| {
                    view.set_patch(patch, source.disk.clone(), cx)
                });
            } else {
                // A new file in the same place keeps the measured width, so
                // it shows at once in the right layout.
                let width = self
                    .view
                    .as_ref()
                    .and_then(|view| view.read(cx).width.get());
                let disk = source.disk.clone();
                self.view = Some(cx.new(|cx| DiffView::new(patch, disk, width, cx)));
            }
            self.key = Some(key);
        }
        let Some(view) = &self.view else {
            return Shown::Empty(self.binary.clone());
        };
        view.update(cx, |view, cx| view.set_labels(source.labels, cx));
        Shown::View(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .child(view.clone())
                .into_any_element(),
        )
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub(crate) fn view(&self) -> Option<&Entity<DiffView>> {
        self.view.as_ref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    side: Side,
    anchor: (usize, usize),
    head: (usize, usize),
}

impl Selection {
    fn ordered(self) -> ((usize, usize), (usize, usize)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

pub(crate) struct DiffView {
    patch: FilePatch,
    disk: Option<PathBuf>,
    disk_text: Option<String>,
    disk_generation: u64,
    disk_load: Option<Task<()>>,
    expanded: BTreeSet<usize>,
    model: DiffModel,
    widest: usize,
    layout: Layout,
    rows: Rc<Vec<Row>>,
    list: ListState,
    /// The view's width at the last paint; the layout follows it.
    width: Rc<Cell<Option<Pixels>>>,
    scroll_x: Pixels,
    labels: [SharedString; 2],
    selection: Option<Selection>,
    dragging: bool,
    focus: FocusHandle,
}

/// The new side's text, for a live file with an absolute path only.
fn load_path(path: &std::path::Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    match crate::file_data::load(path) {
        Ok((_, crate::file_data::Content::Text(text))) => Some(text),
        _ => None,
    }
}

fn code_run(len: usize, color: u32) -> TextRun {
    TextRun {
        len,
        font: font(CODE_FONT),
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn row_tint(change: Change) -> Option<u32> {
    match change {
        Change::Context => None,
        Change::Removed => Some(RED_SOFT),
        Change::Added => Some(GREEN_SOFT),
    }
}

fn number(value: Option<u32>, width: f32, pad: f32) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .h_full()
        .pr(px(pad))
        .flex()
        .items_center()
        .justify_end()
        .font_family(CODE_FONT)
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .when_some(value, |cell, value| cell.child(value.to_string()))
}

fn marker(change: Change) -> Div {
    let cell = div()
        .flex_none()
        .w(px(MARKER))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .font_family(CODE_FONT);
    match change {
        Change::Context => cell,
        Change::Removed => cell.text_color(rgb(RED)).child("−"),
        Change::Added => cell.text_color(rgb(GREEN)).child("+"),
    }
}

impl DiffView {
    fn new(
        patch: FilePatch,
        disk: Option<PathBuf>,
        width: Option<Pixels>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            disk_text: None,
            disk_generation: 0,
            disk_load: None,
            patch,
            disk,
            expanded: BTreeSet::new(),
            model: DiffModel::default(),
            widest: 0,
            layout: Layout::Inline,
            rows: Rc::default(),
            list: ListState::new(0, ListAlignment::Top, px(ROW_HEIGHT * 10.)),
            width: Rc::new(Cell::new(width)),
            scroll_x: px(0.),
            labels: Default::default(),
            selection: None,
            dragging: false,
            focus: cx.focus_handle(),
        };
        view.rebuild();
        view.load_disk(cx);
        view
    }

    fn set_patch(&mut self, patch: FilePatch, disk: Option<PathBuf>, cx: &mut Context<Self>) {
        self.patch = patch;
        self.disk = disk;
        self.disk_text = None;
        // Gap numbers move with the hunks.
        self.expanded.clear();
        self.rebuild();
        self.load_disk(cx);
        cx.notify();
    }

    fn load_disk(&mut self, cx: &mut Context<Self>) {
        self.disk_generation = self.disk_generation.wrapping_add(1);
        self.disk_load = None;
        let Some(path) = self.disk.clone().filter(|path| path.is_absolute()) else {
            return;
        };
        let generation = self.disk_generation;
        #[cfg(not(test))]
        let task = {
            let updates = crate::settings::background(move || Ok(load_path(&path)));
            cx.spawn(async move |view, cx| {
                let Ok(Ok(disk_text)) = updates.recv().await else {
                    return;
                };
                let _ = view.update(cx, |view, cx| {
                    if view.disk_generation != generation {
                        return;
                    }
                    view.disk_load = None;
                    if view.disk_text == disk_text {
                        return;
                    }
                    view.disk_text = disk_text;
                    view.rebuild();
                    cx.notify();
                });
            })
        };
        // Tests run on the GPUI executor so background reads stay deterministic.
        #[cfg(test)]
        let task = cx.spawn(async move |view, cx| {
            let disk_text = cx
                .background_executor()
                .spawn(async move { load_path(&path) })
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.disk_generation != generation {
                    return;
                }
                view.disk_load = None;
                if view.disk_text == disk_text {
                    return;
                }
                view.disk_text = disk_text;
                view.rebuild();
                cx.notify();
            });
        });
        self.disk_load = Some(task);
    }

    fn set_labels(&mut self, labels: [String; 2], cx: &mut Context<Self>) {
        let labels = labels.map(SharedString::from);
        if self.labels != labels {
            self.labels = labels;
            cx.notify();
        }
    }

    /// Rebuilds rows from the patch, keeping the top row in place.
    fn rebuild(&mut self) {
        let top = self.list.logical_scroll_top();
        self.model = DiffModel::new(&self.patch, self.disk_text.as_deref(), &self.expanded);
        self.widest = self.model.widest();
        self.rows = Rc::new(self.model.rows(self.layout));
        self.reset_list(ListOffset {
            item_ix: top.item_ix.min(self.rows.len().saturating_sub(1)),
            offset_in_item: top.offset_in_item,
        });
    }

    fn reset_list(&mut self, top: ListOffset) {
        self.list
            .reset_with_uniform_height(self.rows.len(), px(ROW_HEIGHT));
        self.list.scroll_to(top);
        self.selection = None;
        self.dragging = false;
    }

    fn set_layout(&mut self, layout: Layout) {
        let top = self.list.logical_scroll_top();
        let rows = Rc::new(self.model.rows(layout));
        let item_ix = diff_model::same_row(&self.rows, top.item_ix, &rows);
        self.layout = layout;
        self.rows = rows;
        self.reset_list(ListOffset {
            item_ix,
            offset_in_item: top.offset_in_item.min(px(ROW_HEIGHT - 1.)),
        });
    }

    fn expand(&mut self, gap: usize, cx: &mut Context<Self>) {
        if self.disk_text.is_some() && self.expanded.insert(gap) {
            self.rebuild();
            cx.notify();
        }
    }

    fn row_height(&self, ix: usize) -> Pixels {
        match self.rows.get(ix) {
            Some(Row::Fold(_)) => px(FOLD_HEIGHT),
            _ => px(ROW_HEIGHT),
        }
    }

    /// The row at `y` from the top of the list's viewport; rows past either
    /// end clamp to the first or last.
    fn row_at(&self, y: Pixels) -> usize {
        let last = self.rows.len().saturating_sub(1);
        let top = self.list.logical_scroll_top();
        let mut ix = top.item_ix.min(last);
        let mut at = -top.offset_in_item;
        if y >= at {
            while ix < last && at + self.row_height(ix) <= y {
                at += self.row_height(ix);
                ix += 1;
            }
        } else {
            while ix > 0 && y < at {
                ix -= 1;
                at -= self.row_height(ix);
            }
        }
        ix
    }

    /// Where a column's code starts and how wide it is, in window coordinates.
    fn code_column(&self, side: Side) -> (Pixels, Pixels) {
        let bounds = self.list.viewport_bounds();
        match self.layout {
            Layout::Split => {
                let half = (bounds.size.width - px(1.)) / 2.;
                let left = bounds.left()
                    + if side == Side::Right {
                        half + px(1.)
                    } else {
                        px(0.)
                    }
                    + px(SPLIT_NUMBER + MARKER);
                (left, half - px(SPLIT_NUMBER + MARKER))
            }
            Layout::Inline => (
                bounds.left() + px(INLINE_NUMBER * 2. + MARKER),
                bounds.size.width - px(INLINE_NUMBER * 2. + MARKER),
            ),
        }
    }

    fn shape(&self, text: &str, window: &Window) -> ShapedLine {
        let text: SharedString = display(text).into_owned().into();
        let len = text.len();
        window
            .text_system()
            .shape_line(text, px(UI_TEXT), &[code_run(len, TEXT)], None)
    }

    /// The side, row and byte offset under a window position. `side` keeps
    /// a drag on the column it started in.
    fn hit(
        &self,
        position: Point<Pixels>,
        side: Option<Side>,
        window: &Window,
    ) -> Option<(Side, usize, usize)> {
        if self.rows.is_empty() {
            return None;
        }
        let bounds = self.list.viewport_bounds();
        let row = self.row_at(position.y - bounds.top());
        let side = side.unwrap_or(match self.layout {
            Layout::Split if position.x >= bounds.left() + bounds.size.width / 2. => Side::Right,
            _ => Side::Left,
        });
        let offset = self.rows[row]
            .line(side)
            .map(|line| {
                let text = &self.model.lines[line].text;
                let x = position.x - self.code_column(side).0 + self.scroll_x;
                from_display(
                    text,
                    self.shape(text, window).closest_index_for_x(x.max(px(0.))),
                )
            })
            .unwrap_or(0);
        Some((side, row, offset))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let side = event
            .modifiers
            .shift
            .then_some(self.selection.map(|selection| selection.side))
            .flatten();
        let Some((side, row, offset)) = self.hit(event.position, side, window) else {
            return;
        };
        if matches!(self.rows[row], Row::Fold(_)) {
            return;
        }
        let text = self.rows[row]
            .line(side)
            .map(|line| self.model.lines[line].text.as_str())
            .unwrap_or_default();
        self.selection = Some(match (event.modifiers.shift, self.selection) {
            (true, Some(selection)) => Selection {
                head: (row, offset),
                ..selection
            },
            _ if event.click_count >= 3 => Selection {
                side,
                anchor: (row, 0),
                head: (row, text.len()),
            },
            _ if event.click_count == 2 => {
                let word = word_at(text, offset);
                Selection {
                    side,
                    anchor: (row, word.start),
                    head: (row, word.end),
                }
            }
            _ => Selection {
                side,
                anchor: (row, offset),
                head: (row, offset),
            },
        });
        self.dragging = true;
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.filter(|_| self.dragging) else {
            return;
        };
        let bounds = self.list.viewport_bounds();
        if position.y < bounds.top() {
            self.list.scroll_by(position.y - bounds.top());
        } else if position.y > bounds.bottom() {
            self.list.scroll_by(position.y - bounds.bottom());
        }
        if let Some((_, row, offset)) = self.hit(position, Some(selection.side), window) {
            self.selection = Some(Selection {
                head: (row, offset),
                ..selection
            });
        }
        cx.notify();
    }

    fn copy(&mut self, _: &input::Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.selection.map(|selection| {
            self.model
                .selected_text(&self.rows, selection.side, selection.anchor, selection.head)
        });
        match text.filter(|text| !text.is_empty()) {
            Some(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            None => cx.propagate(),
        }
    }

    fn select_all(&mut self, _: &input::SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let side = self
            .selection
            .map_or(Side::Right, |selection| selection.side);
        self.selection = Some(Selection {
            side,
            anchor: (0, 0),
            head: (self.rows.len().saturating_sub(1), usize::MAX),
        });
        cx.notify();
    }

    fn max_scroll_x(&self, window: &Window) -> Pixels {
        let advance = self.shape("0", window).width;
        let width = self.code_column(Side::Left).1;
        (advance * self.widest as f32 + px(SPACE_4) - width).max(px(0.))
    }

    fn scroll_sideways(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height());
        if delta.x.abs() <= delta.y.abs() {
            return;
        }
        let next = (self.scroll_x - delta.x).clamp(px(0.), self.max_scroll_x(window));
        if next != self.scroll_x {
            self.scroll_x = next;
            cx.notify();
        }
    }

    /// The selected byte range of a line on `side` at `row`, and whether the
    /// selection runs on past its end.
    fn selected(&self, row: usize, side: Side, text: &str) -> Option<(Range<usize>, bool)> {
        let selection = self.selection?;
        if self.layout == Layout::Split && selection.side != side {
            return None;
        }
        let (from, to) = selection.ordered();
        if row < from.0 || row > to.0 {
            return None;
        }
        let start = if row == from.0 {
            floor_char(text, from.1)
        } else {
            0
        };
        let end = if row == to.0 {
            floor_char(text, to.1)
        } else {
            text.len()
        };
        let continues = row < to.0;
        (start < end || continues).then_some((start..end.max(start), continues))
    }

    fn code(&self, row: usize, line: usize, side: Side) -> impl IntoElement + use<> {
        let line = &self.model.lines[line];
        let text: SharedString = display(&line.text).into_owned().into();
        let shown = |range: &Range<usize>| {
            to_display(&line.text, range.start)..to_display(&line.text, range.end)
        };
        let words = line.words.iter().map(shown).collect::<Vec<_>>();
        let word_color = match line.change {
            Change::Context => None,
            Change::Removed => Some(RED_WORD),
            Change::Added => Some(GREEN_WORD),
        };
        let selected = self
            .selected(row, side, &line.text)
            .map(|(range, continues)| (shown(&range), continues));
        let scroll_x = self.scroll_x;
        canvas(
            move |_, window, _| {
                let len = text.len();
                window
                    .text_system()
                    .shape_line(text, px(UI_TEXT), &[code_run(len, TEXT)], None)
            },
            move |bounds, shaped, window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let origin = point(bounds.left() - scroll_x, bounds.top());
                    let span = |range: &Range<usize>, extra: f32| {
                        Bounds::from_corners(
                            point(origin.x + shaped.x_for_index(range.start), bounds.top()),
                            point(
                                origin.x + shaped.x_for_index(range.end) + px(extra),
                                bounds.bottom(),
                            ),
                        )
                    };
                    if let Some(color) = word_color {
                        for range in &words {
                            window.paint_quad(
                                fill(span(range, 0.), Hsla::from(rgba(color)))
                                    .corner_radii(Corners::all(px(WORD_RADIUS))),
                            );
                        }
                    }
                    if let Some((range, continues)) = &selected {
                        let extra = if *continues { NEWLINE_WIDTH } else { 0. };
                        window.paint_quad(fill(span(range, extra), Hsla::from(rgb(SELECTED))));
                    }
                    let _ = shaped.paint(origin, px(ROW_HEIGHT), TextAlign::Left, None, window, cx);
                });
            },
        )
        .flex_1()
        .min_w_0()
        .h_full()
    }

    fn cell(&self, row: usize, line: Option<usize>, side: Side) -> AnyElement {
        let Some(index) = line else {
            return div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(rgb(DIFF_FILLER))
                .into_any_element();
        };
        let line = &self.model.lines[index];
        let id = match side {
            Side::Left => format!("diff-left-{row}"),
            Side::Right => format!("diff-right-{row}"),
        };
        div()
            .id(SharedString::from(id))
            .test_support()
            .role(Role::Label)
            .aria_label(line.text.clone())
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .overflow_hidden()
            .when_some(row_tint(line.change), |cell, tint| cell.bg(rgba(tint)))
            .child(number(
                if side == Side::Left {
                    line.old
                } else {
                    line.new
                },
                SPLIT_NUMBER,
                SPLIT_NUMBER_PAD,
            ))
            .child(marker(line.change))
            .child(self.code(row, index, side))
            .into_any_element()
    }

    fn fold_row(&self, row: usize, fold: usize, cx: &mut Context<Self>) -> AnyElement {
        let fold = self.model.folds[fold];
        let label = fold_label(fold.count);
        div()
            .id(SharedString::from(format!("diff-fold-{row}")))
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .h(px(FOLD_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .pl(px(FOLD_INSET))
            .bg(rgb(DIFF_FILLER))
            .border_b_1()
            .when(row > 0, |fold| fold.border_t_1())
            .border_color(rgb(GUIDE))
            .text_size(px(SMALL_TEXT))
            .text_color(rgb(MUTED))
            .child(
                Icon::from(IconName::ChevronsUpDown)
                    .size(px(ICON))
                    .text_color(rgb(MUTED)),
            )
            .child(label)
            .when(fold.expandable, |row| {
                row.cursor_pointer()
                    .hover(|style| style.bg(rgb(HOVER)))
                    .on_click(cx.listener(move |view, _, _, cx| view.expand(fold.gap, cx)))
            })
            .into_any_element()
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let id = SharedString::from(format!("diff-row-{ix}"));
        match row {
            Row::Fold(fold) => self.fold_row(ix, fold, cx),
            Row::Pair(left, right) => div()
                .id(id)
                .test_support()
                .h(px(ROW_HEIGHT))
                .w_full()
                .flex()
                .child(self.cell(ix, left, Side::Left))
                .child(div().flex_none().w(px(1.)).h_full().bg(rgb(BORDER)))
                .child(self.cell(ix, right, Side::Right))
                .into_any_element(),
            Row::Line(index) => {
                let line = &self.model.lines[index];
                div()
                    .id(id)
                    .test_support()
                    .role(Role::Label)
                    .aria_label(line.text.clone())
                    .h(px(ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .when_some(row_tint(line.change), |row, tint| row.bg(rgba(tint)))
                    .child(number(line.old, INLINE_NUMBER, INLINE_NUMBER_PAD))
                    .child(number(line.new, INLINE_NUMBER, INLINE_NUMBER_PAD))
                    .child(marker(line.change))
                    .child(self.code(ix, index, Side::Left))
                    .into_any_element()
            }
        }
    }

    fn label_row(&self) -> impl IntoElement {
        let [base, workspace] = self.labels.clone();
        let label = |id: &'static str, text: SharedString| {
            div()
                .id(id)
                .test_support()
                .role(Role::Label)
                .aria_label(text.clone())
                .flex_1()
                .min_w_0()
                .pl(px(LABEL_INSET))
                .truncate()
                .child(text)
        };
        div()
            .h(px(LABEL_HEIGHT))
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .text_size(px(DETAIL_TEXT))
            .text_color(rgb(MUTED))
            .border_b_1()
            .border_color(rgb(GUIDE))
            .child(label("diff-label-base", base))
            .child(div().flex_none().w(px(1.)).h_full().bg(rgb(BORDER)))
            .child(label("diff-label-workspace", workspace))
    }

    /// While a drag selects, follow the pointer anywhere in the window.
    fn drag_listeners(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let dragging = self.dragging;
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if !dragging {
                    return;
                }
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && event.dragging() {
                        let _ =
                            moved.update(cx, |view, cx| view.drag_to(event.position, window, cx));
                    }
                });
                let released = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        let _ = released.update(cx, |view, cx| {
                            view.dragging = false;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    #[cfg(test)]
    pub(crate) fn layout(&self) -> Layout {
        self.layout
    }

    #[cfg(test)]
    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }
}

/// The word or run of spaces or punctuation around a byte offset.
fn word_at(text: &str, offset: usize) -> Range<usize> {
    let offset = floor_char(text, offset);
    let class = |ch: char| {
        if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || ch == '_' {
            1
        } else {
            2
        }
    };
    let Some(kind) = text[offset..]
        .chars()
        .next()
        .or_else(|| text[..offset].chars().next_back())
        .map(class)
    else {
        return offset..offset;
    };
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, ch)| class(*ch) == kind)
        .last()
        .map_or(offset, |(index, _)| index);
    let end = text[offset..]
        .char_indices()
        .take_while(|(_, ch)| class(*ch) == kind)
        .last()
        .map_or(offset, |(index, ch)| offset + index + ch.len_utf8());
    start..end
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured = self.width.get();
        if let Some(width) = measured {
            let layout = diff_model::layout_for(f32::from(width));
            if layout != self.layout {
                self.set_layout(layout);
            }
            self.scroll_x = self.scroll_x.min(self.max_scroll_x(window));
        }
        let width = self.width.clone();
        let root = div()
            .id("diff-view")
            .test_support()
            .track_focus(&self.focus)
            .key_context("Input")
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .on_prepaint(move |bounds, window, _| {
                let before = width.replace(Some(bounds.size.width));
                if before.map(|width| diff_model::layout_for(f32::from(width)))
                    != Some(diff_model::layout_for(f32::from(bounds.size.width)))
                {
                    window.request_animation_frame();
                }
            });
        // The first frame only measures, so a wide pane never flashes inline.
        if measured.is_none() {
            return root;
        }
        root.when(self.layout == Layout::Split, |root| {
            root.child(self.label_row())
        })
        .child(
            div()
                .id("diff-body")
                .test_support()
                .relative()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .text_size(px(UI_TEXT))
                .line_height(px(ROW_HEIGHT))
                .on_scroll(cx.listener(Self::scroll_sideways))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|view, ix, window, cx| view.render_row(ix, window, cx)),
                    )
                    .size_full(),
                )
                .child(Scrollbar::vertical(&self.list))
                .child(self.drag_listeners(cx)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_report::diff_model::tests::SESSION;
    use core::prelude::v1::test;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

    /// A pane of a chosen width showing one file through a [`DiffSlot`].
    pub(super) struct Host {
        pub(super) slot: DiffSlot,
        pub(super) width: Pixels,
        pub(super) path: &'static str,
        pub(super) text: String,
        pub(super) disk: Option<PathBuf>,
    }

    impl Host {
        pub(super) fn new(text: impl Into<String>, width: f32) -> Self {
            Self {
                slot: DiffSlot::default(),
                width: px(width),
                path: "src/auth/session.ts",
                text: text.into(),
                disk: None,
            }
        }

        pub(super) fn view(&self) -> Entity<DiffView> {
            self.slot.view().unwrap().clone()
        }
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let text = self.text.clone();
            let source = DiffSource {
                path: self.path,
                text: &text,
                disk: self.disk.clone(),
                labels: ["Base · main".into(), "Workspace · auth-refresh".into()],
            };
            let content = match self.slot.show(source, cx) {
                Shown::View(view) => view,
                Shown::Empty(binary) => div()
                    .id("host-empty")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(binary.unwrap_or_default())
                    .into_any_element(),
            };
            div()
                .size_full()
                .flex()
                .child(div().w(self.width).h_full().flex().child(content))
        }
    }

    pub(super) fn open(
        cx: &mut TestAppContext,
        host: Host,
        height: f32,
    ) -> (WindowHandle<gpui_kit::base::Root>, Entity<Host>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1600.), px(height)), |window, cx| {
            let host = cx.new(|_| host);
            entity = Some(host.clone());
            gpui_kit::base::Root::new(host, window, cx)
        });
        (window, entity.unwrap())
    }

    pub(super) fn frame(cx: &mut TestAppContext, window: WindowHandle<gpui_kit::base::Root>) {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn panes_switch_at_900_px_and_keep_the_top_line(cx: &mut TestAppContext) {
        let (window, host) = open(cx, Host::new(SESSION, 1200.), 200.);
        frame(cx, window);
        let view = host.read_with(cx, |host, _| host.view());
        assert_eq!(view.read_with(cx, |view, _| view.layout()), Layout::Split);
        cx.update_window(window.into(), |_, window, _| {
            assert_eq!(window.find("diff-label-base").label(), Some("Base · main"));
            assert_eq!(
                window.find("diff-label-workspace").label(),
                Some("Workspace · auth-refresh")
            );
            assert_eq!(
                window.find("diff-fold-0").label(),
                Some("37 unchanged lines")
            );
            assert_eq!(
                window.find("diff-left-3").label(),
                Some("  if (!token) return null;")
            );
            assert_eq!(window.find("diff-right-3").label(), Some("  if (!token) {"));
            // Rows 4 to 8 add lines beside an empty base cell.
            assert!(window.try_find("diff-left-4").is_none());
            assert_eq!(
                window.find("diff-right-4").label(),
                Some("    return signIn();")
            );
            let left = window.find("diff-left-3").bounds();
            let right = window.find("diff-right-3").bounds();
            assert_eq!(left.top(), right.top());
            assert_eq!(left.right() + px(1.), right.left());
            assert_eq!(left.size.width, right.size.width);
            assert_eq!(
                window.find("diff-fold-0").bounds().size.height,
                px(FOLD_HEIGHT)
            );
            assert_eq!(
                window.find("diff-row-1").bounds().size.height,
                px(ROW_HEIGHT)
            );
            for element in window.elements() {
                let label = element.label().unwrap_or_default();
                for header in ["diff --git", "index ", "--- a/", "+++ b/", "@@ "] {
                    assert!(!label.starts_with(header), "patch header shown: {label}");
                }
            }
        })
        .unwrap();
        view.update(cx, |view, _| {
            view.list.scroll_to(ListOffset {
                item_ix: 9,
                offset_in_item: px(0.),
            })
        });
        frame(cx, window);
        host.update(cx, |host, _| host.width = px(899.));
        frame(cx, window);
        view.read_with(cx, |view, _| {
            assert_eq!(view.layout(), Layout::Inline);
            // Split row 9 (`return new Session`) follows the six added lines inline.
            assert_eq!(view.list.logical_scroll_top().item_ix, 10);
        });
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find("diff-label-base").is_none());
            assert_eq!(
                window.find("diff-row-10").bounds().top(),
                window.find("diff-body").bounds().top()
            );
            assert_eq!(
                window.find("diff-row-10").label(),
                Some("  return new Session(token);")
            );
        })
        .unwrap();
        host.update(cx, |host, _| host.width = px(900.));
        frame(cx, window);
        view.read_with(cx, |view, _| {
            assert_eq!(view.layout(), Layout::Split);
            assert_eq!(view.list.logical_scroll_top().item_ix, 9);
        });
    }

    #[gpui_kit::test]
    fn inline_rows_number_both_sides_and_stack_removed_above_added(cx: &mut TestAppContext) {
        let (window, host) = open(cx, Host::new(SESSION, 560.), 600.);
        frame(cx, window);
        let view = host.read_with(cx, |host, _| host.view());
        view.read_with(cx, |view, _| assert_eq!(view.layout(), Layout::Inline));
        cx.update_window(window.into(), |_, window, _| {
            assert_eq!(
                window.find("diff-row-3").label(),
                Some("  if (!token) return null;")
            );
            assert_eq!(window.find("diff-row-4").label(), Some("  if (!token) {"));
            assert!(
                window.find("diff-row-3").bounds().bottom()
                    <= window.find("diff-row-4").bounds().top()
            );
            assert!(window.try_find("diff-left-3").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn new_deleted_and_binary_files(cx: &mut TestAppContext) {
        let added = "diff --git a/n.md b/n.md\nnew file mode 100644\n--- /dev/null\n+++ b/n.md\n@@ -0,0 +1,2 @@\n+one\n+two\n";
        let (window, host) = open(cx, Host::new(added, 1200.), 400.);
        frame(cx, window);
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find("diff-left-0").is_none());
            assert_eq!(window.find("diff-right-1").label(), Some("two"));
            assert!(window.try_find("diff-fold-0").is_none());
        })
        .unwrap();
        host.update(cx, |host, _| {
            host.text = "diff --git a/o.md b/o.md\ndeleted file mode 100644\n--- a/o.md\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\n".into();
        });
        frame(cx, window);
        cx.update_window(window.into(), |_, window, _| {
            assert_eq!(window.find("diff-left-1").label(), Some("two"));
            assert!(window.try_find("diff-right-0").is_none());
        })
        .unwrap();
        host.update(cx, |host, _| {
            host.text = "diff --git a/l.png b/l.png\nindex 1..2 100644\nBinary files a/l.png and b/l.png differ\n".into();
        });
        frame(cx, window);
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find("diff-view").is_none());
            assert_eq!(
                window.find("host-empty").label(),
                Some("Binary files a/l.png and b/l.png differ")
            );
        })
        .unwrap();
    }

    #[test]
    fn double_click_selects_the_word_or_run_under_the_pointer() {
        let text = "  await keychain.write(key);";
        assert_eq!(&text[word_at(text, 4)], "await");
        assert_eq!(&text[word_at(text, 0)], "  ");
        assert_eq!(&text[word_at(text, 16)], ".");
        assert_eq!(&text[word_at(text, text.len())], ");");
        assert_eq!(word_at("", 0), 0..0);
    }

    fn temp_file(name: &str, text: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("treadle-diff-view-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.ts");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[gpui_kit::test]
    fn folds_expand_from_the_live_file_only_while_it_matches(cx: &mut TestAppContext) {
        use crate::workspace_report::diff_model::tests::session_on_disk;
        let live = temp_file("live", &session_on_disk());
        let mut host = Host::new(SESSION, 1200.);
        host.disk = Some(live.clone());
        let (window, host) = open(cx, host, 1400.);
        // Initial frame renders hunks without waiting on disk I/O.
        frame(cx, window);
        cx.update_window(window.into(), |_, window, _| {
            assert_eq!(
                window.find("diff-left-3").label(),
                Some("  if (!token) return null;")
            );
            assert!(window.try_find("diff-fold-22").is_none());
        })
        .unwrap();
        cx.run_until_parked();
        frame(cx, window);
        let view = host.read_with(cx, |host, _| host.view());
        cx.update_window(window.into(), |_, window, cx| {
            assert_eq!(
                window.find("diff-fold-22").label(),
                Some("6 unchanged lines")
            );
            assert_eq!(
                window.find("diff-fold-11").label(),
                Some("27 unchanged lines")
            );
            window.click("diff-fold-11", cx);
            window.render_frame(cx);
            assert!(window.try_find("diff-fold-11").is_none());
            assert_eq!(window.find("diff-left-11").label(), Some("// middle 1"));
            assert_eq!(window.find("diff-right-37").label(), Some("// middle 27"));
            assert_eq!(
                window.find("diff-fold-48").label(),
                Some("6 unchanged lines")
            );
        })
        .unwrap();
        view.read_with(cx, |view, _| assert_eq!(view.row_count(), 23 - 1 + 27));

        let edited = session_on_disk().replace("    return signIn();", "    return login();");
        let missing = live.with_file_name("gone.ts");
        for disk in [temp_file("edited", &edited), missing] {
            host.update(cx, |host, _| {
                host.slot.clear();
                host.disk = Some(disk);
            });
            frame(cx, window);
            cx.run_until_parked();
            frame(cx, window);
            cx.update_window(window.into(), |_, window, cx| {
                assert!(window.try_find("diff-fold-22").is_none());
                window.click("diff-fold-11", cx);
                window.render_frame(cx);
                assert_eq!(
                    window.find("diff-fold-11").label(),
                    Some("27 unchanged lines")
                );
            })
            .unwrap();
        }
        // A newer set_patch supersedes an in-flight disk load via disk_generation.
        host.update(cx, |host, _| {
            host.slot.clear();
            host.disk = Some(live.clone());
        });
        frame(cx, window);
        let stale_view = host.read_with(cx, |host, _| host.view());
        stale_view.update(cx, |view, cx| {
            view.set_patch(diff_model::parse(SESSION), None, cx);
        });
        cx.run_until_parked();
        frame(cx, window);
        stale_view.read_with(cx, |view, _| assert!(view.disk_text.is_none()));
        let _ = std::fs::remove_dir_all(live.parent().unwrap());
        let _ = std::fs::remove_dir_all(
            std::env::temp_dir().join(format!("treadle-diff-view-{}-edited", std::process::id())),
        );
    }

    #[gpui_kit::test]
    fn a_drag_selects_one_side_and_cmd_c_copies_it(cx: &mut TestAppContext) {
        let (window, host) = open(cx, Host::new(SESSION, 1200.), 700.);
        frame(cx, window);
        let code = |cell: Bounds<Pixels>| cell.left() + px(SPLIT_NUMBER + MARKER);
        for end in ["diff-left-9", "diff-right-9"] {
            cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
            cx.update_window(window.into(), |_, window, cx| {
                let from = window.find("diff-left-3").bounds();
                let to = window.find(end).bounds();
                window.drag(
                    point(code(from) + px(1.), from.center().y),
                    point(to.right() - px(2.), to.center().y),
                    cx,
                );
                window.press("cmd-c", cx);
            })
            .unwrap();
            // Filler rows add nothing, and a drag into the other column
            // keeps the column it started in.
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("  if (!token) return null;\n  return new Session(token);"),
                "drag to {end}"
            );
        }
        cx.update_window(window.into(), |_, window, cx| {
            let start = window.find("diff-right-3").bounds();
            window.drag(
                point(code(start) + px(1.), start.center().y),
                point(start.right() - px(2.), start.center().y),
                cx,
            );
            window.press("cmd-c", cx);
        })
        .unwrap();
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("  if (!token) {")
        );
        let view = host.read_with(cx, |host, _| host.view());
        view.read_with(cx, |view, _| assert!(!view.dragging));
    }

    #[gpui_kit::test]
    fn a_10000_line_diff_renders_only_the_rows_in_view(cx: &mut TestAppContext) {
        let mut text = String::from(
            "diff --git a/big.txt b/big.txt\nnew file mode 100644\n--- /dev/null\n+++ b/big.txt\n@@ -0,0 +1,10000 @@\n",
        );
        for line in 1..=10_000 {
            text.push_str(&format!("+line {line}\n"));
        }
        let (window, host) = open(cx, Host::new(text, 1200.), 600.);
        frame(cx, window);
        let rendered = |window: &Window| {
            window
                .elements()
                .iter()
                .filter(|element| {
                    element
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("diff-row-"))
                })
                .count()
        };
        cx.update_window(window.into(), |_, window, _| {
            assert_eq!(window.find("diff-right-0").label(), Some("line 1"));
            let count = rendered(window);
            assert!(count > 20 && count < 100, "{count} rows rendered");
            assert!(window.try_find("diff-row-9999").is_none());
        })
        .unwrap();
        let view = host.read_with(cx, |host, _| host.view());
        view.read_with(cx, |view, _| assert_eq!(view.row_count(), 10_000));
        view.update(cx, |view, _| view.list.scroll_to_end());
        frame(cx, window);
        cx.update_window(window.into(), |_, window, _| {
            assert_eq!(window.find("diff-right-9999").label(), Some("line 10000"));
            assert!(window.try_find("diff-row-0").is_none());
            assert!(rendered(window) < 100);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn long_lines_scroll_sideways_together_and_stop_at_the_end(cx: &mut TestAppContext) {
        let long = "x".repeat(400);
        let text = format!("@@ -1 +1 @@\n-{long}\n+{long}y\n");
        let (window, host) = open(cx, Host::new(text, 1200.), 300.);
        frame(cx, window);
        let view = host.read_with(cx, |host, _| host.view());
        let sideways = |cx: &mut TestAppContext, x: f32| {
            cx.update_window(window.into(), |_, window, cx| {
                window.scroll("diff-body", ScrollDelta::Pixels(point(px(x), px(0.))), cx);
                window.render_frame(cx);
            })
            .unwrap();
        };
        sideways(cx, -120.);
        view.read_with(cx, |view, _| assert_eq!(view.scroll_x, px(120.)));
        sideways(cx, -100_000.);
        let end = view.read_with(cx, |view, _| view.scroll_x);
        assert!(end > px(120.) && end < px(100_000.), "{end:?}");
        sideways(cx, 100_000.);
        view.read_with(cx, |view, _| assert_eq!(view.scroll_x, px(0.)));
    }
}
