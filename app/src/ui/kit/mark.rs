//! `.mark`: one 14px status slot with the app's existing glyphs.

use super::{circle_half, icon, ink};
use crate::theme::*;
use gpui_kit::{
    ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, assets::IconName, div,
    prelude::FluentBuilder as _, px,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkKind {
    /// Blocked on you: a question, a plan or a review result.
    Needs,
    /// Merge held.
    Held,
    /// Checks or setup failed.
    Failed,
    Working,
    /// Ready to merge, or done.
    Ready,
    /// Draft, queued or a pending step.
    Idle,
}

/// The quieter form of a mark the user has seen (t317).
pub(crate) const SEEN_OPACITY: f32 = 0.5;

impl MarkKind {
    pub(crate) const ALL: [Self; 6] = [
        Self::Needs,
        Self::Held,
        Self::Failed,
        Self::Working,
        Self::Ready,
        Self::Idle,
    ];

    pub(crate) fn color(self) -> u32 {
        match self {
            Self::Needs | Self::Held => AMBER,
            Self::Failed => RED,
            Self::Working => ACCENT,
            Self::Ready => GREEN,
            Self::Idle => FAINT,
        }
    }

    /// The Lucide glyph, or `None` for the app's own half circle.
    pub(crate) fn icon(self) -> Option<IconName> {
        match self {
            Self::Needs => None,
            Self::Held => Some(IconName::CircleAlert),
            Self::Failed => Some(IconName::TriangleAlert),
            Self::Working => Some(IconName::LoaderCircle),
            Self::Ready => Some(IconName::CircleCheck),
            Self::Idle => Some(IconName::CircleDashed),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Needs => "Needs you",
            Self::Held => "Merge held",
            Self::Failed => "Failed",
            Self::Working => "Working",
            Self::Ready => "Ready",
            Self::Idle => "Idle",
        }
    }

    /// Full strength until seen.
    pub(crate) fn opacity(seen: bool) -> f32 {
        if seen { SEEN_OPACITY } else { 1. }
    }
}

#[derive(IntoElement)]
pub(crate) struct Mark {
    id: ElementId,
    kind: MarkKind,
    seen: bool,
}

impl Mark {
    pub(crate) fn new(id: impl Into<ElementId>, kind: MarkKind) -> Self {
        Self {
            id: id.into(),
            kind,
            seen: false,
        }
    }

    pub(crate) fn seen(mut self, seen: bool) -> Self {
        self.seen = seen;
        self
    }
}

impl RenderOnce for Mark {
    fn render(self, _: &mut gpui_kit::Window, _: &mut gpui_kit::App) -> impl IntoElement {
        let kind = self.kind;
        div()
            .id(self.id)
            .test_support()
            .role(Role::Image)
            .aria_label(kind.label())
            .aria_description(format!(
                "{:06x} at {}",
                kind.color(),
                MarkKind::opacity(self.seen)
            ))
            .size(px(ICON))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .opacity(MarkKind::opacity(self.seen))
            .map(|slot| match kind.icon() {
                Some(name) => slot.child(icon(name, ICON, kind.color())),
                None => slot.child(circle_half(ICON, kind.color())),
            })
    }
}

/// `.badge-dot`: the amber 6px dot on a project or tab with something for
/// you.
pub(crate) fn badge_dot(size: f32) -> gpui_kit::Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(ink(AMBER))
}
