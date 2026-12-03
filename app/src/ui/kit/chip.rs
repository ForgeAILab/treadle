//! `.chip` on `gpui_cn::Tag`, and `.kbd`.

use super::{icon, ink, tint};
use crate::theme::*;
use gpui_kit::{
    ElementId, FontWeight, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
    assets::IconName, div, prelude::FluentBuilder as _, px,
};

pub(crate) const HEIGHT: f32 = 18.;
const PADDING: f32 = 6.;
const ICON_SIZE: f32 = 11.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ChipTone {
    /// State names such as `Settled`.
    #[default]
    Neutral,
    Accent,
    Amber,
    Green,
    Red,
}

impl ChipTone {
    /// The fill (a solid color or an 0xRRGGBBAA tint) and the text.
    pub(crate) fn colors(self) -> (gpui_kit::Hsla, u32) {
        match self {
            Self::Neutral => (ink(HOVER), MUTED),
            Self::Accent => (tint(ACCENT_SOFT), ACCENT),
            Self::Amber => (tint(AMBER_SOFT), AMBER),
            Self::Green => (tint(GREEN_SOFT), GREEN),
            Self::Red => (tint(RED_SOFT), RED),
        }
    }
}

/// One or two words: a state name or a scope label.
#[derive(IntoElement)]
pub(crate) struct Chip {
    id: ElementId,
    label: SharedString,
    tone: ChipTone,
    icon: Option<IconName>,
}

impl Chip {
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            tone: ChipTone::Neutral,
            icon: None,
        }
    }

    pub(crate) fn tone(mut self, tone: ChipTone) -> Self {
        self.tone = tone;
        self
    }

    pub(crate) fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut gpui_kit::Window, _: &mut gpui_kit::App) -> impl IntoElement {
        let (fill, text) = self.tone.colors();
        gpui_cn::Tag::new(self.id)
            .h(px(HEIGHT))
            .px(px(PADDING))
            .gap(px(SPACE_1))
            .rounded(px(SETTINGS_CHIP_RADIUS))
            .border_0()
            .bg(fill)
            .text_color(ink(text))
            .text_size(px(DETAIL_TEXT))
            .line_height(px(HEIGHT))
            .font_weight(FontWeight::MEDIUM)
            .when_some(self.icon, |chip, name| {
                chip.child(icon(name, ICON_SIZE, text))
            })
            .child(self.label)
    }
}

/// `.kbd`: a key or shortcut, such as `⌘N`.
pub(crate) fn kbd(keys: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .min_w(px(HEIGHT))
        .h(px(HEIGHT))
        .px(px(SPACE_1))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(ink(BORDER))
        .rounded(px(SETTINGS_CHIP_RADIUS))
        .text_size(px(DETAIL_TEXT))
        .text_color(ink(MUTED))
        .child(keys.into())
}
