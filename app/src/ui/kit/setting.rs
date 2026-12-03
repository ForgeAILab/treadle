//! `.setting`: the name and a 12px description on the left, the control in
//! one fixed 220px column on the right. An override is a 6px accent dot hung
//! in the gutter left of the name, so names keep one left edge, plus a reset
//! icon after the name that shows on hover.

use std::rc::Rc;

use super::{IconButton, Shown, ink};
use crate::theme::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, assets::IconName, div, prelude::FluentBuilder as _,
    px,
};

type ResetHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How far left of the name the override dot hangs (settings.css).
pub(crate) const DOT_HANG: f32 = 14.;
/// The dot's top, centred on the 16px name line.
const DOT_TOP: f32 = 5.;

#[derive(IntoElement)]
pub(crate) struct SettingRow {
    id: SharedString,
    name: SharedString,
    description: Option<SharedString>,
    control: Option<AnyElement>,
    overridden: bool,
    on_reset: Option<ResetHandler>,
    last: bool,
    shown: Shown,
}

impl SettingRow {
    pub(crate) fn new(id: impl Into<SharedString>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
            control: None,
            overridden: false,
            on_reset: None,
            last: false,
            shown: Shown::Live,
        }
    }

    pub(crate) fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub(crate) fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }

    /// Set in this project: the dot, and a reset icon on hover that calls
    /// `on_reset`.
    pub(crate) fn overridden(
        mut self,
        on_reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.overridden = true;
        self.on_reset = Some(Rc::new(on_reset));
        self
    }

    /// The last row of a section drops its rule.
    pub(crate) fn last(mut self, last: bool) -> Self {
        self.last = last;
        self
    }

    /// `Hover` shows the hover fill and the reset icon.
    pub(crate) fn shown(mut self, shown: Shown) -> Self {
        self.shown = shown;
        self
    }
}

impl RenderOnce for SettingRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let row_id = ElementId::Name(format!("setting-{}", self.id).into());
        let hovered = window.use_keyed_state(
            ElementId::NamedChild(row_id.clone().into(), "kit-hover".into()),
            cx,
            |_, _| false,
        );
        let hover = self.shown == Shown::Hover || *hovered.read(cx);
        let reset_label = format!("Reset {}", self.name);
        div()
            .id(row_id)
            .test_support()
            .role(Role::Group)
            .aria_label(self.name.clone())
            .relative()
            .w_full()
            .min_w_0()
            .min_h(px(SETTINGS_ROW_MIN_HEIGHT))
            .py(px(SETTINGS_ROW_PADDING))
            .flex()
            .items_center()
            .gap(px(SECTION_SPACE))
            .when(!self.last, |row| row.border_b_1().border_color(ink(GUIDE)))
            .on_hover(move |inside, _, cx| {
                hovered.update(cx, |hovered, cx| {
                    if *hovered != *inside {
                        *hovered = *inside;
                        cx.notify();
                    }
                })
            })
            .when(hover, |row| {
                // The fill bleeds past the text column on both sides.
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(-HOVER_BLEED))
                        .right(px(-HOVER_BLEED))
                        .bg(ink(HOVER)),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SETTINGS_ROW_DESCRIPTION_GAP))
                    .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .text_size(px(UI_TEXT))
                            .text_color(ink(TEXT))
                            .when(self.overridden, |name| {
                                name.child(
                                    div()
                                        .id("override-dot")
                                        .test_support()
                                        .role(Role::Image)
                                        .aria_label("Set for this project")
                                        .absolute()
                                        .left(px(-DOT_HANG))
                                        .top(px(DOT_TOP))
                                        .size(px(BADGE_DOT))
                                        .rounded_full()
                                        .bg(ink(ACCENT)),
                                )
                            })
                            .child(self.name)
                            .when_some(
                                self.on_reset.filter(|_| self.overridden && hover),
                                |name, handler| {
                                    // Overhangs the 16px name line, so showing it on
                                    // hover doesn't change the row's height.
                                    name.child(
                                        div()
                                            .my(px((SETTINGS_ROW_LINE_HEIGHT
                                                - SETTINGS_RESET_SIZE)
                                                / 2.))
                                            .child(
                                                IconButton::new(
                                                    "reset",
                                                    IconName::RotateCcw,
                                                    reset_label,
                                                )
                                                .square(SETTINGS_RESET_SIZE)
                                                .on_click(move |event, window, cx| {
                                                    handler(event, window, cx)
                                                }),
                                            ),
                                    )
                                },
                            ),
                    )
                    .when_some(self.description, |text, description| {
                        text.child(
                            div()
                                .text_size(px(SMALL_TEXT))
                                .text_color(ink(MUTED))
                                .whitespace_normal()
                                .child(description),
                        )
                    }),
            )
            .child(
                div()
                    .id("setting-control")
                    .test_support()
                    .relative()
                    .flex_none()
                    .w(px(SETTINGS_SELECT_WIDTH))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(SPACE_2))
                    .children(self.control),
            )
    }
}
