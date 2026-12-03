//! The redesign's shared primitives (`docs/design/DESIGN.md` §5), with the
//! values and states of `docs/design/components.css`.
//!
//! Each primitive wraps the gpui-cn control where gpui-cn has one: buttons
//! and icon buttons on `gpui_cn::Button`, chips on `gpui_cn::Tag`, selects
//! on `gpui_cn::Select`, text fields on `gpui_cn::Input` and `Textarea`.
//! gpui-cn's switch and tabs can't take the reference geometry (its switch
//! track size comes from the 13px rem and its thumb is one color; its tabs
//! are a browser-style strip), so those build on the gpui-base controls
//! gpui-cn itself composes. Rows, marks, steppers, segments, setting rows and
//! the content blocks are plain elements.
//!
//! `Shown` paints a state without the pointer or keyboard, for the
//! components sheet (`--screen components`) and tests.

// Wave 1 adds the kit before any surface uses it; the wave 2 restyles adopt
// the rest, so builders the sheet doesn't call aren't dead.
#![allow(dead_code)]

mod button;
mod chip;
mod error_mark;
mod field;
mod mark;
mod row;
mod setting;
pub(crate) mod sheet;
mod switch;
mod tabs;
mod text;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use self::{
    button::{Button, ButtonKind, IconButton},
    chip::{Chip, ChipTone, kbd},
    error_mark::{ErrorMark, error_label, error_summary},
    field::{Select, Stepper, TextField, TextareaField, search_field},
    mark::{Mark, MarkKind, badge_dot},
    row::{Row, age_label, row_count},
    setting::SettingRow,
    switch::Switch,
    tabs::{EditorTabs, PanelTabs, Segmented, TabItem},
    text::{
        Callout, CalloutTone, KitTooltip, diffstat, empty_line, group_label, menu, menu_separator,
        popover, section_heading,
    },
};

use crate::theme::*;
use gpui_kit::{BoxShadow, Hsla, IntoElement, Styled, Svg, assets::IconName, point, px, rgb, svg};

/// A state painted regardless of the pointer and keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Shown {
    /// Follow the pointer and keyboard.
    #[default]
    Live,
    Hover,
    Active,
    Focus,
}

/// components.css values without a token: the primary button's hover fill
/// and a hovered field's border.
pub(crate) const PRIMARY_HOVER: u32 = 0x8bbcee;
pub(crate) const FIELD_HOVER_BORDER: u32 = 0x3d424a;
/// `.disclosure`, `.chip .icon` and the gap most primitives use.
pub(crate) const GAP: f32 = 6.;
/// Menu rows are shorter than list rows.
pub(crate) const MENU_ROW: f32 = 26.;

pub(crate) fn ink(color: u32) -> Hsla {
    rgb(color).into()
}

pub(crate) fn tint(color: u32) -> Hsla {
    gpui_kit::rgba(color).into()
}

/// `color` at `alpha` over `behind`, flattened. GPUI fades each quad on its
/// own, so a control that CSS fades as a group paints its parts this way.
pub(crate) fn fade(color: u32, behind: u32, alpha: f32) -> u32 {
    let channel = |shift: u32| {
        let (top, back) = ((color >> shift) & 0xff, (behind >> shift) & 0xff);
        (back as f32 + (top as f32 - back as f32) * alpha).round() as u32
    };
    channel(16) << 16 | channel(8) << 8 | channel(0)
}

fn ring(color: Hsla, spread: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset: false,
    }
}

/// `outline: 2px solid accent; outline-offset: <gap>` over `behind`. Later
/// shadows paint on top, so the gap ring covers the inside of the accent.
pub(crate) fn outline_ring(behind: u32, gap: f32) -> Vec<BoxShadow> {
    vec![ring(ink(ACCENT), gap + 2.), ring(ink(behind), gap)]
}

/// A focused field: the accent border plus `0 0 0 1px accent`.
pub(crate) fn field_ring() -> Vec<BoxShadow> {
    vec![ring(ink(ACCENT), 1.)]
}

/// `--shadow-float`: `0 8px 24px rgba(0,0,0,.45), 0 0 0 1px border`.
pub(crate) fn float_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., 0.45),
            offset: point(px(0.), px(8.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
            inset: false,
        },
        ring(ink(BORDER), 1.),
    ]
}

/// A Lucide icon from the app's assets at `size`, in `color`. Unlike
/// `gpui_cn::Icon`, the svg stays interactive, so a hovered parent group can
/// recolor it.
pub(crate) fn icon(name: IconName, size: f32, color: u32) -> Svg {
    svg()
        .path(name.path())
        .flex_none()
        .size(px(size))
        .text_color(ink(color))
}

/// The app's needs-you glyph as a vector, in the Lucide grid: a circle with
/// its left half filled (`icons.js` `circle-half`).
pub(crate) const CIRCLE_HALF: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 3a9 9 0 0 0 0 18z" fill="currentColor" stroke="none"/></svg>"#;

pub(crate) fn circle_half(size: f32, color: u32) -> impl IntoElement {
    gpui_cn::Icon::from_bytes(CIRCLE_HALF)
        .size(px(size))
        .text_color(ink(color))
}
