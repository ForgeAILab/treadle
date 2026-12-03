//! `.switch`: the 28×16 capsule for every on/off setting.
//!
//! Built on `gpui_kit::base::Switch`, the control `gpui_cn::Switch` wraps:
//! base keeps focus, Tab order, Enter and Space, the disabled contract and
//! the switch role with its checked state. gpui-cn's own look can't take the
//! reference size (its track is 32×20 on the 16px rem, 26×16.25 at the
//! app's 13px) or the thumb that turns dark when on.

use std::rc::Rc;

use super::{Shown, fade, ink, outline_ring};
use crate::theme::*;
use gpui_kit::{
    App, ElementId, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window,
    base, prelude::FluentBuilder as _, px,
};

type ChangeHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

pub(crate) const WIDTH: f32 = 28.;
pub(crate) const HEIGHT: f32 = 16.;
pub(crate) const THUMB: f32 = 12.;
pub(crate) const INSET: f32 = 2.;
/// `.switch.is-disabled { opacity: 0.4 }`.
pub(crate) const DISABLED_OPACITY: f32 = 0.4;

#[derive(IntoElement)]
pub(crate) struct Switch {
    id: ElementId,
    label: SharedString,
    checked: bool,
    disabled: bool,
    shown: Shown,
    behind: u32,
    on_change: Option<ChangeHandler>,
}

/// The track and thumb colors, flattened over `behind` when disabled.
pub(crate) fn colors(checked: bool, disabled: bool, behind: u32) -> (u32, u32) {
    let (track, thumb) = if checked {
        (ACCENT, BACKGROUND)
    } else {
        (CHROME, MUTED)
    };
    if disabled {
        (
            fade(track, behind, DISABLED_OPACITY),
            fade(thumb, behind, DISABLED_OPACITY),
        )
    } else {
        (track, thumb)
    }
}

/// How far the thumb sits from the track's left inset.
pub(crate) fn thumb_offset(checked: bool) -> f32 {
    if checked {
        WIDTH - INSET * 2. - THUMB
    } else {
        0.
    }
}

impl Switch {
    /// `label` is the accessible name; a switch has no text of its own.
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            checked: false,
            disabled: false,
            shown: Shown::Live,
            behind: BACKGROUND,
            on_change: None,
        }
    }

    pub(crate) fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// `Focus` shows the keyboard ring.
    pub(crate) fn shown(mut self, shown: Shown) -> Self {
        self.shown = shown;
        self
    }

    /// The surface behind the switch: what its focus ring's gap and a
    /// disabled switch's fade show. `BACKGROUND` by default.
    pub(crate) fn behind(mut self, behind: u32) -> Self {
        self.behind = behind;
        self
    }

    /// Called with the next value; render it back through `checked`.
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(
                ElementId::NamedChild(self.id.clone().into(), "kit-focus".into()),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let focused = self.shown == Shown::Focus
            || (focus.is_focused(window) && window.last_input_was_keyboard());
        let (track, thumb) = colors(self.checked, self.disabled, self.behind);
        let track_id = ElementId::NamedChild(self.id.clone().into(), "track".into());
        let (checked, disabled) = (self.checked, self.disabled);
        base::Switch::new(self.id)
            .track_focus(&focus)
            .checked(checked)
            .disabled(disabled)
            .accessibility_label(self.label)
            .flex()
            .flex_none()
            .items_center()
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .child(
                base::SwitchTrack::new(track_id)
                    .checked(checked)
                    .disabled(disabled)
                    .flex()
                    .items_center()
                    .w(px(WIDTH))
                    .h(px(HEIGHT))
                    .p(px(INSET))
                    .rounded_full()
                    .bg(ink(track))
                    .when(focused, |track| track.shadow(outline_ring(self.behind, 2.)))
                    .child(
                        base::SwitchThumb::new(checked)
                            .disabled(disabled)
                            .flex_none()
                            .size(px(THUMB))
                            .ml(px(thumb_offset(checked)))
                            .rounded_full()
                            .bg(ink(thumb)),
                    ),
            )
            .when_some(self.on_change.filter(|_| !disabled), |switch, handler| {
                switch.on_change(move |next, _, window, cx| handler(&next, window, cx))
            })
    }
}
