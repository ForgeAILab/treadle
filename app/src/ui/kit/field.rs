//! `.field` (select, text input, search), `.stepper` and `.textarea`.
//!
//! Selects wrap `gpui_cn::Select` and text fields `gpui_cn::Input` and
//! `Textarea`, which keep editing, menus, focus and accessibility. gpui-cn
//! has no stepper, so the stepper is two `gpui_cn::Button`s around the value.

use std::rc::Rc;

use super::{FIELD_HOVER_BORDER, GAP, Shown, field_ring, icon, ink, kbd};
use crate::theme::*;
use gpui_cn::{InputState, SelectState, TextareaState};
use gpui_kit::{
    AnyElement, App, ElementId, Entity, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    StyleRefinement, Styled, TestSupportExt as _, Window, assets::IconName, base::Disableable as _,
    div, prelude::FluentBuilder as _, px,
};

const GROUP: &str = "kit-field";
/// `.stepper button`.
const STEP_WIDTH: f32 = 22.;
/// `.textarea`.
const TEXTAREA_MIN_HEIGHT: f32 = 72.;
const TEXTAREA_LINE: f32 = 18.;
const MONO: &str = "JetBrains Mono";

/// A field's colors in one state. `fill: None` is transparent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FieldPaint {
    pub(crate) fill: Option<u32>,
    pub(crate) border: u32,
    pub(crate) ring: bool,
    pub(crate) text: u32,
}

/// components.css `.field` states: hover, focus, error, disabled.
pub(crate) fn field_paint(shown: Shown, focused: bool, error: bool, disabled: bool) -> FieldPaint {
    if disabled {
        return FieldPaint {
            fill: None,
            border: BORDER,
            ring: false,
            text: FAINT,
        };
    }
    let focused = focused || shown == Shown::Focus;
    FieldPaint {
        fill: Some(FIELD),
        border: if error {
            RED
        } else if focused {
            ACCENT
        } else if shown == Shown::Hover {
            FIELD_HOVER_BORDER
        } else {
            BORDER
        },
        ring: focused,
        text: TEXT,
    }
}

fn paint_style<S: Styled>(element: S, paint: FieldPaint) -> S {
    let element = element
        .rounded(px(CONTROL_RADIUS))
        .bg(paint.fill.map_or(gpui_kit::transparent_black(), ink))
        .border_color(ink(paint.border))
        .text_color(ink(paint.text));
    if paint.ring {
        element.shadow(field_ring())
    } else {
        element.shadow(Vec::new())
    }
}

/// The live hover border, drawn over the control so the control keeps its
/// own pointer handling.
fn hover_border() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .group_hover(GROUP, |style| style.border_color(ink(FIELD_HOVER_BORDER)))
}

/// A select on `gpui_cn::Select`, with the value and a chevrons-up-down
/// glyph. `SETTINGS_SELECT_WIDTH` wide unless set.
#[derive(IntoElement)]
pub(crate) struct Select {
    id: ElementId,
    state: Entity<SelectState<String>>,
    label: SharedString,
    width: f32,
    disabled: bool,
    shown: Shown,
}

impl Select {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        state: &Entity<SelectState<String>>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            label: label.into(),
            width: SETTINGS_SELECT_WIDTH,
            disabled: false,
            shown: Shown::Live,
        }
    }

    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = width;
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
}

impl RenderOnce for Select {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let paint = field_paint(self.shown, false, false, self.disabled);
        let trigger = paint_style(
            StyleRefinement::default()
                .w_full()
                .h(px(FIELD_HEIGHT))
                .pl(px(SPACE_2))
                .pr(px(SPACE_2 + ICON + GAP))
                .gap(px(GAP))
                .text_size(px(UI_TEXT)),
            paint,
        );
        let live = self.shown == Shown::Live && !self.disabled;
        div()
            .relative()
            .group(GROUP)
            .flex_none()
            .w(px(self.width))
            .child(
                gpui_cn::Select::new(self.id, &self.state)
                    .chevron(false)
                    .disabled(self.disabled)
                    .accessibility_label(self.label)
                    .w_full()
                    .trigger_style(trigger),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(SPACE_2))
                    .flex()
                    .items_center()
                    .child(icon(IconName::ChevronsUpDown, ICON, MUTED)),
            )
            .when(live, |select| select.child(hover_border()))
    }
}

/// A one-line text field on `gpui_cn::Input`: 28px, `FIELD` fill.
#[derive(IntoElement)]
pub(crate) struct TextField {
    id: ElementId,
    state: Entity<InputState>,
    label: SharedString,
    width: Option<f32>,
    mono: bool,
    error: bool,
    disabled: bool,
    shown: Shown,
    prefix: Option<AnyElement>,
    suffix: Option<AnyElement>,
}

impl TextField {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        state: &Entity<InputState>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            label: label.into(),
            width: None,
            mono: false,
            error: false,
            disabled: false,
            shown: Shown::Live,
            prefix: None,
            suffix: None,
        }
    }

    /// The full width of its parent unless set.
    pub(crate) fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Commands, paths and branches: 12px mono.
    pub(crate) fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    pub(crate) fn error(mut self, error: bool) -> Self {
        self.error = error;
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

    pub(crate) fn prefix(mut self, prefix: impl IntoElement) -> Self {
        self.prefix = Some(prefix.into_any_element());
        self
    }

    pub(crate) fn suffix(mut self, suffix: impl IntoElement) -> Self {
        self.suffix = Some(suffix.into_any_element());
        self
    }
}

/// `.search`: a text field with the search glyph and an optional shortcut.
pub(crate) fn search_field(
    id: impl Into<ElementId>,
    state: &Entity<InputState>,
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
) -> TextField {
    let field = TextField::new(id, state, label).prefix(icon(IconName::Search, ICON, MUTED));
    match shortcut {
        Some(keys) => field.suffix(kbd(keys)),
        None => field,
    }
}

impl RenderOnce for TextField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = Focusable::focus_handle(self.state.read(cx), cx).is_focused(window);
        let paint = field_paint(self.shown, focused, self.error, self.disabled);
        let live = self.shown == Shown::Live && !self.disabled && !self.error && !focused;
        let input = gpui_cn::Input::new(&self.state)
            .id(self.id)
            .disabled(self.disabled)
            .accessibility_label(self.label)
            .h(px(FIELD_HEIGHT))
            .px(px(SPACE_2))
            .text_size(px(if self.mono { SMALL_TEXT } else { UI_TEXT }))
            .when(self.mono, |input| input.font_family(MONO))
            .when_some(self.prefix, |input, prefix| input.prefix(prefix))
            .when_some(self.suffix, |input, suffix| input.suffix(suffix));
        div()
            .relative()
            .group(GROUP)
            .min_w_0()
            .map(|field| match self.width {
                Some(width) => field.flex_none().w(px(width)),
                None => field.w_full(),
            })
            .child(paint_style(input, paint))
            .when(live, |field| field.child(hover_border()))
    }
}

/// `.textarea`: mono 12/18 for path lists, at least 72px tall.
#[derive(IntoElement)]
pub(crate) struct TextareaField {
    id: ElementId,
    state: Entity<TextareaState>,
    label: SharedString,
    disabled: bool,
}

impl TextareaField {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        state: &Entity<TextareaState>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            label: label.into(),
            disabled: false,
        }
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for TextareaField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = Focusable::focus_handle(self.state.read(cx), cx).is_focused(window);
        let paint = field_paint(Shown::Live, focused, false, self.disabled);
        paint_style(
            gpui_cn::Textarea::new(&self.state)
                .id(self.id)
                .disabled(self.disabled)
                .accessibility_label(self.label)
                .w(px(SETTINGS_SELECT_WIDTH))
                .min_h(px(TEXTAREA_MIN_HEIGHT))
                .font_family(MONO)
                .text_size(px(SMALL_TEXT))
                .line_height(px(TEXTAREA_LINE)),
            paint,
        )
    }
}

type ChangeHandler = Rc<dyn Fn(i64, &mut Window, &mut App)>;

/// `.stepper`: − value unit +, 88px, with the unit inside.
#[derive(IntoElement)]
pub(crate) struct Stepper {
    id: ElementId,
    label: SharedString,
    value: i64,
    unit: Option<SharedString>,
    min: i64,
    max: i64,
    step: i64,
    disabled: bool,
    on_change: Option<ChangeHandler>,
}

impl Stepper {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        value: i64,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value,
            unit: None,
            min: 0,
            max: i64::MAX,
            step: 1,
            disabled: false,
            on_change: None,
        }
    }

    pub(crate) fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    pub(crate) fn range(mut self, min: i64, max: i64) -> Self {
        (self.min, self.max) = (min, max);
        self
    }

    pub(crate) fn step(mut self, step: i64) -> Self {
        self.step = step;
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(i64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }

    /// The value one step away, held in range; `None` at the end.
    pub(crate) fn next(value: i64, delta: i64, min: i64, max: i64) -> Option<i64> {
        let next = value.saturating_add(delta).clamp(min, max);
        (next != value).then_some(next)
    }
}

impl RenderOnce for Stepper {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (value, min, max, step) = (self.value, self.min, self.max, self.step);
        let text = if self.disabled { FAINT } else { TEXT };
        let button = |name: &'static str, glyph: &'static str, delta: i64| {
            let next = Self::next(value, delta, min, max).filter(|_| !self.disabled);
            let handler = self.on_change.clone();
            gpui_cn::Button::new(ElementId::NamedChild(self.id.clone().into(), name.into()))
                .ghost()
                .accessibility_label(format!(
                    "{} {}",
                    if delta < 0 { "Decrease" } else { "Increase" },
                    self.label
                ))
                .disabled(next.is_none())
                .w(px(STEP_WIDTH))
                .h_full()
                .p_0()
                .border_0()
                .rounded(px(0.))
                .bg(gpui_kit::transparent_black())
                .text_size(px(UI_TEXT))
                .font_weight(gpui_kit::FontWeight::NORMAL)
                .text_color(ink(if next.is_some() { MUTED } else { FAINT }))
                .when(next.is_some(), |button| {
                    button.hover(|style| style.bg(ink(HOVER)).text_color(ink(TEXT)))
                })
                .child(glyph)
                .when_some(next.zip(handler), |button, (next, handler)| {
                    button.on_click(move |_, window, cx| handler(next, window, cx))
                })
        };
        div()
            .id(self.id.clone())
            .test_support()
            .role(Role::SpinButton)
            .aria_label(self.label.clone())
            .aria_description(match &self.unit {
                Some(unit) => format!("{value} {unit}"),
                None => value.to_string(),
            })
            .h(px(FIELD_HEIGHT))
            .w(px(SETTINGS_NUMBER_WIDTH))
            .flex()
            .flex_none()
            .items_stretch()
            .bg(if self.disabled {
                gpui_kit::transparent_black()
            } else {
                ink(FIELD)
            })
            .border_1()
            .border_color(ink(BORDER))
            .rounded(px(CONTROL_RADIUS))
            .overflow_hidden()
            .text_size(px(UI_TEXT))
            .child(button("decrease", "\u{2212}", -step))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .text_color(ink(text))
                    .child(value.to_string())
                    .when_some(self.unit.clone(), |value, unit| {
                        value.child(
                            div()
                                .text_size(px(SMALL_TEXT))
                                .text_color(ink(MUTED))
                                .child(unit),
                        )
                    }),
            )
            .child(button("increase", "+", step))
    }
}
