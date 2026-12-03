//! `.btn` and `.icon-btn` on `gpui_cn::Button`, which keeps focus, Tab
//! order, Enter and Space, the disabled contract, the role and the
//! tooltip. The kit paints the reference colors over gpui-cn's derived ones.

use std::rc::Rc;

use super::{GAP, PRIMARY_HOVER, Shown, icon, ink, outline_ring};
use crate::theme::*;
use gpui_cn::ButtonVariant;
use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, RenderOnce, SharedString, Styled as _, Window, assets::IconName,
    base::Disableable as _, div, prelude::FluentBuilder as _, px,
};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

const GROUP: &str = "kit-button";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ButtonKind {
    /// The default: a hairline and no fill.
    #[default]
    Secondary,
    /// One per view, for its main action.
    Primary,
    Ghost,
    Danger,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pointer {
    Rest,
    Hover,
    Active,
}

/// A button's colors in one state. `None` is transparent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Paint {
    pub(crate) fill: Option<u32>,
    pub(crate) border: Option<u32>,
    pub(crate) text: u32,
}

impl Paint {
    fn fill(self) -> gpui_kit::Hsla {
        self.fill.map_or(gpui_kit::transparent_black(), ink)
    }

    fn border(self) -> gpui_kit::Hsla {
        self.border.map_or(gpui_kit::transparent_black(), ink)
    }
}

impl ButtonKind {
    /// components.css `.btn` and its variants.
    pub(crate) fn paint(self, pointer: Pointer, disabled: bool) -> Paint {
        use ButtonKind::*;
        let paint = |fill, border, text| Paint { fill, border, text };
        if disabled {
            return match self {
                Primary => paint(Some(HOVER), Some(HOVER), FAINT),
                Link => paint(None, None, FAINT),
                _ => paint(None, Some(GUIDE), FAINT),
            };
        }
        match (self, pointer) {
            (Primary, Pointer::Rest) => paint(Some(ACCENT), Some(ACCENT), BACKGROUND),
            (Primary, _) => paint(Some(PRIMARY_HOVER), Some(PRIMARY_HOVER), BACKGROUND),
            (Link, _) => paint(None, None, ACCENT),
            (kind, pointer) => paint(
                match pointer {
                    Pointer::Rest => None,
                    Pointer::Hover => Some(HOVER),
                    Pointer::Active => Some(CHROME),
                },
                (kind != Ghost).then_some(BORDER),
                match (kind, pointer) {
                    (Danger, _) => RED,
                    (Ghost, Pointer::Rest) => MUTED,
                    _ => TEXT,
                },
            ),
        }
    }
}

/// The pointer state the kit paints: a forced `Shown` state, or a press
/// the button is tracking.
fn pointer(shown: Shown, pressed: bool) -> Pointer {
    match shown {
        Shown::Hover => Pointer::Hover,
        Shown::Active => Pointer::Active,
        _ if pressed => Pointer::Active,
        _ => Pointer::Rest,
    }
}

/// Keyed focus and press state for a kit button, so it can paint its own
/// ring and pressed fill.
fn button_state(
    id: &ElementId,
    window: &mut Window,
    cx: &mut App,
) -> (gpui_kit::FocusHandle, gpui_kit::Entity<bool>) {
    let focus = window
        .use_keyed_state(
            ElementId::NamedChild(id.clone().into(), "kit-focus".into()),
            cx,
            |_, cx| cx.focus_handle(),
        )
        .read(cx)
        .clone();
    let pressed = window.use_keyed_state(
        ElementId::NamedChild(id.clone().into(), "kit-pressed".into()),
        cx,
        |_, _| false,
    );
    (focus, pressed)
}

fn track_press(button: gpui_cn::Button, pressed: gpui_kit::Entity<bool>) -> gpui_cn::Button {
    let set = |value: bool| {
        let pressed = pressed.clone();
        move |_: &gpui_kit::MouseUpEvent, _: &mut Window, cx: &mut App| {
            pressed.update(cx, |pressed, cx| {
                if *pressed != value {
                    *pressed = value;
                    cx.notify();
                }
            })
        }
    };
    let down = pressed.clone();
    button
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            down.update(cx, |pressed, cx| {
                *pressed = true;
                cx.notify();
            })
        })
        .on_mouse_up(MouseButton::Left, set(false))
        .on_mouse_up_out(MouseButton::Left, set(false))
}

#[derive(IntoElement)]
pub(crate) struct Button {
    id: ElementId,
    kind: ButtonKind,
    small: bool,
    label: SharedString,
    icon: Option<IconName>,
    disabled: bool,
    shown: Shown,
    behind: u32,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            kind: ButtonKind::Secondary,
            small: false,
            label: label.into(),
            icon: None,
            disabled: false,
            shown: Shown::Live,
            behind: BACKGROUND,
            tooltip: None,
            on_click: None,
        }
    }

    pub(crate) fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    /// `.btn-sm`: 24px with 12px text.
    pub(crate) fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub(crate) fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn shown(mut self, shown: Shown) -> Self {
        self.shown = shown;
        self
    }

    /// The surface behind the button, which shows between it and its focus
    /// ring. `BACKGROUND` by default.
    pub(crate) fn behind(mut self, behind: u32) -> Self {
        self.behind = behind;
        self
    }

    pub(crate) fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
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

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (focus, pressed) = button_state(&self.id, window, cx);
        let live = !self.disabled && self.shown == Shown::Live;
        let paint = self.kind.paint(
            pointer(self.shown, live && *pressed.read(cx)),
            self.disabled,
        );
        let hover = self.kind.paint(Pointer::Hover, self.disabled);
        let focused = self.shown == Shown::Focus
            || (focus.is_focused(window) && window.last_input_was_keyboard());
        let link = self.kind == ButtonKind::Link;
        let (height, padding, text) = if self.small {
            (CONTROL, SPACE_2, SMALL_TEXT)
        } else {
            (FIELD_HEIGHT, SPACE_3, UI_TEXT)
        };
        let button = gpui_cn::Button::new(self.id.clone())
            .variant(if link {
                ButtonVariant::Link
            } else {
                ButtonVariant::Ghost
            })
            .track_focus(&focus)
            .disabled(self.disabled)
            .accessibility_label(self.label.clone())
            .when_some(self.tooltip, |button, tooltip| button.tooltip(tooltip))
            .group(GROUP)
            .map(|button| {
                if link {
                    button.h_auto().px_0().border_0()
                } else {
                    button.h(px(height)).px(px(padding))
                }
            })
            .rounded(px(CONTROL_RADIUS))
            .text_size(px(text))
            .font_weight(if self.kind == ButtonKind::Primary {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .bg(paint.fill())
            .border_color(paint.border())
            .text_color(ink(paint.text))
            .shadow(if focused {
                outline_ring(self.behind, 1.)
            } else {
                Vec::new()
            })
            .when(live && !link, |button| {
                button.hover(move |style| {
                    style
                        .bg(hover.fill())
                        .border_color(hover.border())
                        .text_color(ink(hover.text))
                })
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .when_some(self.icon, |content, name| {
                        content.child(
                            icon(name, ICON, paint.text)
                                .group_hover(GROUP, move |style| style.text_color(ink(hover.text))),
                        )
                    })
                    .child(self.label),
            )
            .when_some(
                self.on_click.filter(|_| !self.disabled),
                |button, handler| {
                    button.on_click(move |event, window, cx| handler(event, window, cx))
                },
            );
        if live {
            track_press(button, pressed)
        } else {
            button
        }
    }
}

/// `.icon-btn`: a 24px square, muted until hover. `on` is an active dock
/// toggle; `active` the pressed look.
#[derive(IntoElement)]
pub(crate) struct IconButton {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    size: f32,
    on: bool,
    disabled: bool,
    shown: Shown,
    tooltip: Option<SharedString>,
    focus: Option<gpui_kit::FocusHandle>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            size: CONTROL,
            on: false,
            disabled: false,
            shown: Shown::Live,
            tooltip: None,
            focus: None,
            on_click: None,
        }
    }

    /// Uses a caller-owned focus handle, so the owner can react to focus.
    pub(crate) fn track_focus(mut self, focus: &gpui_kit::FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// `CONTROL` by default; a setting's reset icon is `SETTINGS_RESET_SIZE`.
    pub(crate) fn square(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub(crate) fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn shown(mut self, shown: Shown) -> Self {
        self.shown = shown;
        self
    }

    pub(crate) fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// The fill and glyph color in one state.
    pub(crate) fn paint(on: bool, pointer: Pointer, disabled: bool) -> (Option<u32>, u32) {
        if disabled {
            return (None, FAINT);
        }
        let glyph = |rest| if on { ACCENT } else { rest };
        match pointer {
            Pointer::Rest => (None, glyph(MUTED)),
            Pointer::Hover => (Some(HOVER), glyph(TEXT)),
            Pointer::Active => (Some(CHROME), glyph(TEXT)),
        }
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (keyed, pressed) = button_state(&self.id, window, cx);
        let focus = self.focus.unwrap_or(keyed);
        let live = !self.disabled && self.shown == Shown::Live;
        let (fill, glyph) = Self::paint(
            self.on,
            pointer(self.shown, live && *pressed.read(cx)),
            self.disabled,
        );
        let (hover_fill, hover_glyph) = Self::paint(self.on, Pointer::Hover, self.disabled);
        let focused = self.shown == Shown::Focus
            || (focus.is_focused(window) && window.last_input_was_keyboard());
        let button = gpui_cn::Button::new(self.id.clone())
            .ghost()
            .track_focus(&focus)
            .disabled(self.disabled)
            .accessibility_label(self.label.clone())
            .tooltip(self.tooltip.unwrap_or(self.label))
            .group(GROUP)
            .w(px(self.size))
            .h(px(self.size))
            .p_0()
            .border_0()
            .rounded(px(SETTINGS_CHIP_RADIUS))
            .bg(fill.map_or(gpui_kit::transparent_black(), ink))
            .shadow(if focused {
                outline_ring(BACKGROUND, 1.)
            } else {
                Vec::new()
            })
            .when(live, |button| {
                button.hover(move |style| {
                    style.bg(hover_fill.map_or(gpui_kit::transparent_black(), ink))
                })
            })
            .child(
                icon(self.icon, ICON, glyph)
                    .group_hover(GROUP, move |style| style.text_color(ink(hover_glyph))),
            )
            .when_some(
                self.on_click.filter(|_| !self.disabled),
                |button, handler| {
                    button.on_click(move |event, window, cx| handler(event, window, cx))
                },
            );
        if live {
            track_press(button, pressed)
        } else {
            button
        }
    }
}
