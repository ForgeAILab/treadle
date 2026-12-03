//! `.row`: tree, list, nav and menu items. Lead, label, trail; the hover
//! covers the whole row, selection is a fill, keyboard focus an inset ring.

use std::rc::Rc;

use super::{GAP, Shown, ink};
use crate::theme::*;
use gpui_kit::{
    AnyElement, App, BoxShadow, ClickEvent, ElementId, InteractiveElement as _, IntoElement,
    ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, point, prelude::FluentBuilder as _, px,
};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(crate) struct Row {
    id: ElementId,
    height: f32,
    lead: Vec<AnyElement>,
    label: SharedString,
    trail: Vec<AnyElement>,
    selected: bool,
    dim: bool,
    shown: Shown,
    on_click: Option<ClickHandler>,
}

impl Row {
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            height: ROW,
            lead: Vec::new(),
            label: label.into(),
            trail: Vec::new(),
            selected: false,
            dim: false,
            shown: Shown::Live,
            on_click: None,
        }
    }

    /// `ROW` by default; menus use `MENU_ROW` and Settings nav children
    /// `NAV_CHILD`.
    pub(crate) fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// A disclosure, mark or icon before the label. Call again to add more.
    pub(crate) fn lead(mut self, lead: impl IntoElement) -> Self {
        self.lead.push(lead.into_any_element());
        self
    }

    /// An age, count, dot or key after the label.
    pub(crate) fn trail(mut self, trail: impl IntoElement) -> Self {
        self.trail.push(trail.into_any_element());
        self
    }

    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub(crate) fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }

    /// `Hover` or `Focus` (the keyboard row of a list that owns focus).
    pub(crate) fn shown(mut self, shown: Shown) -> Self {
        self.shown = shown;
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Row {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let fill = if self.selected {
            Some(SELECTED)
        } else if self.shown == Shown::Hover {
            Some(HOVER)
        } else {
            None
        };
        div()
            .id(self.id)
            .test_support()
            .role(Role::ListItem)
            .aria_label(self.label.clone())
            .h(px(self.height))
            .flex_none()
            .mx(px(SPACE_1))
            .px(px(SPACE_2))
            .flex()
            .items_center()
            .gap(px(GAP))
            .rounded(px(ROW_RADIUS))
            .text_size(px(UI_TEXT))
            .text_color(ink(if self.dim { MUTED } else { TEXT }))
            .whitespace_nowrap()
            .when_some(fill, |row, fill| row.bg(ink(fill)))
            .when(!self.selected, |row| {
                row.hover(|style| style.bg(ink(HOVER)))
            })
            .when(self.shown == Shown::Focus, |row| {
                row.shadow(vec![BoxShadow {
                    color: ink(ACCENT),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: true,
                }])
            })
            .when(!self.lead.is_empty(), |row| {
                row.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(GAP))
                        .text_color(ink(MUTED))
                        .children(self.lead),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(self.label),
            )
            .when(!self.trail.is_empty(), |row| {
                row.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(GAP))
                        .text_size(px(SMALL_TEXT))
                        .text_color(ink(MUTED))
                        .children(self.trail),
                )
            })
            .when_some(self.on_click, |row, handler| {
                row.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}

/// The age a needs-you row shows: only on needs-you rows, only from one
/// minute, never `0m`.
pub(crate) fn age_label(minutes: u64, needs_you: bool) -> Option<String> {
    (needs_you && minutes >= 1).then(|| match minutes {
        ..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    })
}

/// `.age`: amber detail text in a row's trail.
pub(crate) fn row_age(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(DETAIL_TEXT))
        .text_color(ink(AMBER))
        .child(label.into())
}

/// `.count`: muted small text such as `2/5`.
pub(crate) fn row_count(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(SMALL_TEXT))
        .text_color(ink(MUTED))
        .child(label.into())
}

impl Row {
    /// Adds the age when [`age_label`] gives one.
    pub(crate) fn age(self, minutes: u64, needs_you: bool) -> Self {
        match age_label(minutes, needs_you) {
            Some(label) => self.trail(row_age(label)),
            None => self,
        }
    }
}
