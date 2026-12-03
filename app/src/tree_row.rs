//! Shared geometry and selection for Projects and Specs.

use crate::theme::*;
use gpui_cn::Button;
pub use gpui_kit::base::Button as TreeButton;
use gpui_kit::{base::StyledExt as _, prelude::FluentBuilder as _, *};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub chevron_x: f32,
    pub icon_x: f32,
}

/// Positions are relative to the row's inset edge, before panel margin.
pub fn geometry(depth: usize) -> Geometry {
    let chevron_x = SPACE_2 + depth as f32 * TREE_INDENT;
    Geometry {
        chevron_x,
        icon_x: chevron_x + ICON + SPACE_1,
    }
}

fn container_style<T: Styled + ParentElement>(
    element: T,
    depth: usize,
    selected: bool,
    padding: f32,
) -> T {
    let row = element
        .relative()
        .mx(px(ROW_INSET))
        .h(px(ROW))
        .min_w_0()
        .pl(px(depth as f32 * TREE_INDENT + padding))
        .pr(px(padding))
        .rounded(px(ROW_RADIUS));
    if selected {
        row.bg(rgb(SELECTED).opacity(TREE_SELECTED_OPACITY)).child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(ROW_RADIUS))
                .border_1()
                .border_color(rgb(ACCENT)),
        )
    } else {
        row
    }
}

pub fn tree_container(depth: usize, selected: bool) -> Div {
    container_style(div(), depth, selected, 0.)
        .when(!selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
}

fn label_style<T: Styled>(element: T) -> T {
    element
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .line_clamp(1)
        .text_ellipsis()
}

/// A count is only as wide as its text. It is the row's last element, so
/// counts still end at the same edge.
fn count_style<T: Styled>(element: T) -> T {
    element
        .flex_none()
        .whitespace_nowrap()
        .text_right()
        .text_size(px(DETAIL_TEXT))
        .text_color(rgb(MUTED))
}

fn trailing_style<T: Styled>(element: T) -> T {
    element
        .max_w(px(TREE_TRAILING_WIDTH))
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(SPACE_1))
}

pub fn tree_row(
    depth: usize,
    selected: bool,
    action: TreeButton,
    disclosure: Option<Button>,
    leading: impl IntoElement,
    label: impl IntoElement,
    trailing: impl IntoElement,
) -> Div {
    let layout = geometry(depth);
    container_style(div(), depth, selected, SPACE_2)
        .when(!selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
        .flex()
        .items_center()
        .gap(px(layout.icon_x - layout.chevron_x - ICON))
        .child(
            div()
                .w(px(ICON))
                .h_full()
                .flex_none()
                .flex()
                .items_center()
                .children(disclosure.map(|button| {
                    button
                        .w(px(ICON))
                        .h_full()
                        .min_h_0()
                        .p_0()
                        .border_0()
                        .rounded_none()
                        .bg(transparent_black())
                })),
        )
        .child(
            action
                .selected(selected)
                .h_full()
                .min_h_0()
                .p_0()
                .border_0()
                .rounded_none()
                .flex_1()
                .min_w_0()
                .justify_start()
                .gap(px(SPACE_1))
                .font_normal()
                .text_size(px(SMALL_TEXT))
                .line_height(relative(1.25))
                .text_color(rgb(TEXT))
                .bg(transparent_black())
                .styles(|styles| styles.disabled(|style| style.opacity(0.45)))
                .when(!selected, |button| {
                    button.focus_visible(|style| style.bg(rgb(HOVER)))
                })
                .child(div().w(px(ICON)).flex_none().child(leading))
                .child(label_style(div()).child(label))
                .child(trailing_style(div()).child(trailing)),
        )
}

/// A row's mark and count, at its right edge. Rows put their age and other
/// marks just before this, so they form one group right before the count.
pub fn trailing(mark: Option<AnyElement>, progress: Option<&crate::daemon::Progress>) -> Div {
    div()
        .flex_none()
        .min_w_0()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(SPACE_1))
        .children(mark.map(|mark| {
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(mark)
        }))
        .children(progress.filter(|p| p.total > 0).map(|p| {
            count_style(div())
                .id("tree-progress")
                .test_support()
                .role(Role::Label)
                .aria_label(format!(
                    "{} of {} steps complete ({:.0} percent)",
                    p.done,
                    p.total,
                    p.percentage()
                ))
                .child(format!("{}/{}", p.done, p.total))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[derive(Default)]
    struct Probe {
        style: StyleRefinement,
        children: Vec<AnyElement>,
    }
    impl Styled for Probe {
        fn style(&mut self) -> &mut StyleRefinement {
            &mut self.style
        }
    }
    impl ParentElement for Probe {
        fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
            self.children.extend(elements);
        }
    }

    #[test]
    fn counts_are_single_line_text_width_and_right_aligned() {
        let mut count = count_style(Probe::default());
        assert_eq!(count.style.size.width, None, "only as wide as its text");
        assert_eq!(count.style.flex_shrink, Some(0.));
        assert_eq!(count.text_style().white_space, Some(WhiteSpace::Nowrap));
        assert_eq!(count.text_style().text_align, Some(TextAlign::Right));
        assert_eq!(count.text_style().font_size, Some(px(DETAIL_TEXT).into()));
    }

    #[test]
    fn labels_fill_the_row_and_trailing_content_only_takes_its_own_width() {
        let mut label = label_style(Probe::default());
        assert_eq!(label.style.flex_grow, Some(1.));
        assert_eq!(label.style.flex_basis, Some(relative(0.).into()));
        assert_eq!(label.style.min_size.width, Some(px(0.).into()));
        assert!(label.text_style().text_overflow.is_some());
        let trailing = trailing_style(Probe::default());
        assert_eq!(trailing.style.size.width, None);
        assert_eq!(
            trailing.style.max_size.width,
            Some(px(TREE_TRAILING_WIDTH).into())
        );
        assert_eq!(trailing.style.flex_grow, Some(0.));
        assert_eq!(trailing.style.flex_shrink, Some(0.));
        let mut count = super::trailing(
            None,
            Some(&crate::daemon::Progress {
                done: 1,
                total: 2,
                ..Default::default()
            }),
        );
        assert_eq!(count.style().size.width, None);
    }

    #[test]
    fn both_trees_share_chevron_and_icon_positions_at_every_depth() {
        for (depth, chevron, icon) in [(0, 8., 26.), (1, 26., 44.), (2, 44., 62.), (3, 62., 80.)] {
            assert_eq!(
                geometry(depth),
                Geometry {
                    chevron_x: chevron,
                    icon_x: icon
                }
            );
            let projects = container_style(Probe::default(), depth, false, SPACE_2);
            let specs = container_style(Probe::default(), depth, false, SPACE_2);
            assert_eq!(projects.style.padding, specs.style.padding);
            assert_eq!(projects.style.padding.left, Some(px(chevron).into()));
        }
        assert_eq!(
            geometry(2).icon_x,
            SPACE_2 + TREE_INDENT * 2. + ICON + SPACE_1
        );
        for depth in 0..3 {
            assert_eq!(geometry(depth + 1).chevron_x, geometry(depth).icon_x);
        }
    }

    #[test]
    fn containers_render_no_guides_and_selection_does_not_change_geometry() {
        for depth in 0..=5 {
            let plain = container_style(Probe::default(), depth, false, SPACE_2);
            let selected = container_style(Probe::default(), depth, true, SPACE_2);
            assert!(
                container_style(Probe::default(), depth, false, 0.)
                    .children
                    .is_empty()
            );
            assert!(plain.children.is_empty());
            assert_eq!(
                selected.children.len(),
                1,
                "only the selection outline, independent of depth"
            );
            assert_eq!(plain.style.padding, selected.style.padding);
            assert_eq!(plain.style.size.height, Some(px(ROW).into()));
        }
    }
}
