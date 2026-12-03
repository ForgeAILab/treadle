//! Headings, content blocks and floating surfaces.

use super::{GAP, circle_half, float_shadow, icon, ink, tint};
use crate::theme::*;
use gpui_kit::{
    AnyView, App, AppContext as _, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, assets::IconName, div, prelude::FluentBuilder as _, px,
};

/// `.section-head`: sans 13/600 over a hairline. The monospace Settings
/// headings are the defect this replaces.
pub(crate) fn section_heading(text: impl Into<SharedString>) -> Div {
    section_heading_text(text)
        .pb(px(GAP))
        .border_b_1()
        .border_color(ink(BORDER))
}

fn section_heading_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(SECTION_HEADING_TEXT))
        .font_weight(SECTION_HEADING_WEIGHT)
        .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
        .text_color(ink(TEXT))
        .child(text.into())
}

/// `.group-label`: an uppercase 11/600 faint label, such as a Settings nav
/// group.
pub(crate) fn group_label(text: &str) -> Div {
    div()
        .h(px(CONTROL))
        .px(px(SPACE_3))
        .flex()
        .items_center()
        .text_size(px(DETAIL_TEXT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink(FAINT))
        .child(text.to_uppercase())
}

/// `.empty-line`: one muted line, never a whole section, for "nothing here".
pub(crate) fn empty_line(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(SMALL_TEXT))
        .text_color(ink(MUTED))
        .child(text.into())
}

/// The visible parts of a diffstat: zero counts are hidden.
pub(crate) fn diffstat_parts(added: usize, removed: usize) -> Vec<(String, u32)> {
    let mut parts = Vec::new();
    if added > 0 {
        parts.push((format!("+{added}"), GREEN));
    }
    if removed > 0 {
        parts.push((format!("\u{2212}{removed}"), RED));
    }
    parts
}

/// `.diffstat`: mono `+added −removed`, each only when nonzero.
pub(crate) fn diffstat(added: usize, removed: usize) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(SPACE_1))
        .font_family("JetBrains Mono")
        .text_size(px(SMALL_TEXT))
        .children(
            diffstat_parts(added, removed)
                .into_iter()
                .map(|(text, color)| div().text_color(ink(color)).child(text)),
        )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CalloutTone {
    /// Needs-you detail.
    #[default]
    Amber,
    /// Errors.
    Red,
}

/// `.callout`: one inline notice. The title is bold, the detail muted.
pub(crate) struct Callout {
    tone: CalloutTone,
    title: SharedString,
    detail: SharedString,
}

impl Callout {
    pub(crate) fn new(
        tone: CalloutTone,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
    ) -> Self {
        Self {
            tone,
            title: title.into(),
            detail: detail.into(),
        }
    }

    pub(crate) fn render(self) -> Div {
        let (fill, glyph) = match self.tone {
            CalloutTone::Amber => (AMBER_SOFT, None),
            CalloutTone::Red => (RED_SOFT, Some(IconName::TriangleAlert)),
        };
        div()
            .flex()
            .items_start()
            .gap(px(SPACE_2))
            .py(px(SPACE_2))
            .px(px(SPACE_3))
            .rounded(px(CONTROL_RADIUS))
            .bg(tint(fill))
            .text_size(px(UI_TEXT))
            .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
            .text_color(ink(TEXT))
            .child(div().mt(px(1.)).flex_none().map(|slot| match glyph {
                Some(name) => slot.child(icon(name, ICON, RED)),
                None => slot.child(circle_half(ICON, AMBER)),
            }))
            .child(
                div().flex_1().min_w_0().whitespace_normal().child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(SPACE_1))
                        .child(div().font_weight(FontWeight::BOLD).child(self.title))
                        .child(div().text_color(ink(MUTED)).child(self.detail)),
                ),
            )
    }
}

/// A menu's or tooltip's surface: `--popover` with `--shadow-float`.
pub(crate) fn popover() -> Div {
    div()
        .bg(ink(POPOVER))
        .rounded(px(CONTROL_RADIUS))
        .shadow(float_shadow())
}

/// `.menu`: rows (`Row` at `MENU_ROW`) on a popover.
pub(crate) fn menu() -> Div {
    popover().min_w(px(200.)).py(px(SPACE_1)).flex().flex_col()
}

/// `.menu .sep`.
pub(crate) fn menu_separator() -> Div {
    div().h(px(1.)).my(px(SPACE_1)).bg(ink(BORDER))
}

/// `.tooltip`: a line of text and an optional muted second line. Build it
/// with [`KitTooltip::build`] for GPUI's `tooltip`.
pub(crate) struct KitTooltip {
    text: SharedString,
    detail: Option<SharedString>,
}

impl KitTooltip {
    pub(crate) fn new(text: impl Into<SharedString>, detail: Option<SharedString>) -> Self {
        Self {
            text: text.into(),
            detail,
        }
    }

    pub(crate) fn build(
        text: impl Into<SharedString>,
        detail: Option<SharedString>,
        cx: &mut App,
    ) -> AnyView {
        let tooltip = Self::new(text, detail);
        cx.new(|_| tooltip).into()
    }

    pub(crate) fn surface(&self) -> Div {
        popover()
            .max_w(px(TOOLTIP_MAX_WIDTH))
            .py(px(GAP))
            .px(px(SPACE_2))
            .text_size(px(SMALL_TEXT))
            .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
            .text_color(ink(TEXT))
            .child(self.text.clone())
            .when_some(self.detail.clone(), |surface, detail| {
                surface.child(div().text_color(ink(MUTED)).child(detail))
            })
    }
}

impl Render for KitTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Observed, and named for its text, so UI tests can find it.
        div()
            .id("kit-tooltip")
            .test_support()
            .role(Role::Tooltip)
            .aria_label(self.text.clone())
            .child(self.surface())
    }
}
