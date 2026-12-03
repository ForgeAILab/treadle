//! `.tabs` (panel tabs with the accent underline), `.tab-editor` (editor
//! tabs with a fill) and `.segmented`.
//!
//! All three build on `gpui_kit::base::Tab` and `Tabs`, which own the tab
//! roles, selection state, set position and pointer activation.
//! `gpui_cn::Tabs` is a browser-style strip with shoulders, close buttons and
//! overflow scrolling, so it can't take either reference look.

use std::rc::Rc;

use super::{GAP, badge_dot, icon, ink, row_count};
use crate::theme::*;
use gpui_kit::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, StyleRefinement, Styled, Window, assets::IconName, base, base::StyledExt as _,
    div, prelude::FluentBuilder as _, px,
};

type SelectHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// The panel tab's dot (`.tab .badge-dot`).
const TAB_DOT: f32 = 5.;
/// `.segmented.small > span`.
const SMALL_SEGMENT: f32 = 20.;

/// One tab or segment.
#[derive(Clone)]
pub(crate) struct TabItem {
    id: SharedString,
    label: SharedString,
    dot: bool,
    count: Option<SharedString>,
    icon: Option<IconName>,
}

impl TabItem {
    pub(crate) fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            dot: false,
            count: None,
            icon: None,
        }
    }

    /// An amber dot after the label, such as Merge when the queue needs you.
    pub(crate) fn dot(mut self, dot: bool) -> Self {
        self.dot = dot;
        self
    }

    pub(crate) fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = Some(count.into());
        self
    }

    /// A trailing glyph, such as the project scope's chevron.
    pub(crate) fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Panel,
    Editor,
    Segment { small: bool },
}

fn strip(
    id: ElementId,
    look: Look,
    items: Vec<TabItem>,
    selected: SharedString,
    on_select: Option<SelectHandler>,
) -> base::Tabs {
    let count = items.len();
    let tabs = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let active = item.id == selected;
            let ink_color = if active { TEXT } else { MUTED };
            let handler = on_select.clone();
            let key = item.id.clone();
            base::Tab::new(ElementId::NamedChild(id.clone().into(), item.id.clone()))
                .selected(active)
                .set_position(index + 1, count)
                .accessibility_label(item.label.clone())
                .flex()
                .items_center()
                .gap(px(if matches!(look, Look::Segment { .. }) {
                    SPACE_1
                } else {
                    GAP
                }))
                .whitespace_nowrap()
                .text_color(ink(ink_color))
                .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                .hover(|style| style.text_color(ink(TEXT)))
                .map(|tab| match look {
                    Look::Panel => tab.relative().h_full().px(px(SPACE_3)).when(active, |tab| {
                        tab.child(
                            div()
                                .absolute()
                                .left(px(SPACE_2))
                                .right(px(SPACE_2))
                                .bottom(px(-1.))
                                .h(px(2.))
                                .rounded(px(1.))
                                .bg(ink(ACCENT)),
                        )
                    }),
                    Look::Editor => tab
                        .h_full()
                        .px(px(SPACE_3))
                        .border_r_1()
                        .border_color(ink(BORDER))
                        .when(active, |tab| tab.bg(ink(BACKGROUND))),
                    Look::Segment { small } => tab
                        .h(px(if small { SMALL_SEGMENT } else { CONTROL }))
                        .px(px(SPACE_2))
                        .rounded(px(SETTINGS_CHIP_RADIUS))
                        .when(small, |tab| tab.text_size(px(SMALL_TEXT)))
                        .when(active, |tab| tab.bg(ink(CHROME))),
                })
                .child(item.label)
                .when(item.dot, |tab| tab.child(badge_dot(TAB_DOT)))
                .when_some(item.count, |tab, count| tab.child(row_count(count)))
                .when_some(item.icon, |tab, name| {
                    tab.child(icon(name, ICON, ink_color))
                })
                .when_some(handler, |tab, handler| {
                    tab.on_click(move |_, window, cx| handler(&key, window, cx))
                })
        })
        .collect::<Vec<_>>();
    base::Tabs::new(id)
        .flex()
        .flex_none()
        .text_size(px(UI_TEXT))
        .map(|strip| match look {
            Look::Panel | Look::Editor => strip
                .items_stretch()
                .h(px(TAB_HEIGHT))
                .border_b_1()
                .border_color(ink(BORDER))
                .bg(ink(PANEL)),
            Look::Segment { .. } => strip
                .items_center()
                .p(px(2.))
                .gap(px(2.))
                .bg(ink(FIELD))
                .border_1()
                .border_color(ink(BORDER))
                .rounded(px(CONTROL_RADIUS)),
        })
        .children(tabs)
}

macro_rules! tab_strip {
    ($(#[$doc:meta])* $name:ident, $look:expr) => {
        $(#[$doc])*
        #[derive(IntoElement)]
        pub(crate) struct $name {
            id: ElementId,
            items: Vec<TabItem>,
            selected: SharedString,
            small: bool,
            on_select: Option<SelectHandler>,
            style: StyleRefinement,
        }

        impl Styled for $name {
            fn style(&mut self) -> &mut StyleRefinement {
                &mut self.style
            }
        }

        impl $name {
            pub(crate) fn new(
                id: impl Into<ElementId>,
                items: impl IntoIterator<Item = TabItem>,
                selected: impl Into<SharedString>,
            ) -> Self {
                Self {
                    id: id.into(),
                    items: items.into_iter().collect(),
                    selected: selected.into(),
                    small: false,
                    on_select: None,
                    style: StyleRefinement::default(),
                }
            }

            /// Called with the chosen item's id; render it back as `selected`.
            pub(crate) fn on_select(
                mut self,
                handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
            ) -> Self {
                self.on_select = Some(Rc::new(handler));
                self
            }
        }

        impl RenderOnce for $name {
            fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
                let look: fn(bool) -> Look = $look;
                strip(self.id, look(self.small), self.items, self.selected, self.on_select)
                    .refine_style(&self.style)
            }
        }
    };
}

tab_strip!(
    /// Inspector and panel tabs: muted labels, the active one in text with a
    /// 2px accent underline.
    PanelTabs,
    |_| Look::Panel
);
tab_strip!(
    /// Editor tabs: the active tab takes the content background.
    EditorTabs,
    |_| Look::Editor
);
tab_strip!(
    /// The scope switch, List/Tree and the report sub-tabs.
    Segmented,
    |small| Look::Segment { small }
);

impl Segmented {
    /// 20px segments with 12px text.
    pub(crate) fn small(mut self) -> Self {
        self.small = true;
        self
    }
}
