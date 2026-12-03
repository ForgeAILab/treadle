//! No-project content; the window keeps its usual title and status bars.

use super::*;

const OPEN_PROJECT: &str = "Open project…";
const DESCRIPTION: &str = "Choose a folder or git repository.";

fn open_project(_: &ClickEvent, window: &mut Window, cx: &mut App) {
    window.dispatch_action(Box::new(OpenProject), cx);
}

fn title() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .text_size(px(UI_TEXT))
        .text_color(rgb(TEXT))
        .child(icon(IconName::FolderOpen))
        .child(OPEN_PROJECT)
}

fn description() -> Div {
    div()
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .whitespace_normal()
        .child(DESCRIPTION)
}

// One card with two lines of text; the workspace cards' height left it half empty.
const OPEN_CARD_HEIGHT: f32 = 68.;

fn open_card() -> Button {
    empty_workspace::card("open-first-project", EMPTY_PROJECT_WIDTH, OPEN_CARD_HEIGHT)
        .items_start()
        .justify_start()
        .accessibility_label("Open project: choose a folder or git repository")
        .on_click(open_project)
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(SPACE_2))
                .child(title())
                .child(description()),
        )
}

fn sidebar_button() -> Button {
    Button::new("sidebar-open-project")
        .ghost()
        .w_full()
        .h(px(ROW))
        .min_h_0()
        .px(px(SPACE_2))
        .justify_start()
        .gap(px(SPACE_2))
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(TEXT))
        .label(OPEN_PROJECT)
        .icon(icon(IconName::FolderOpen))
        .accessibility_label("Open project: choose a folder or git repository")
        .on_click(open_project)
}

pub(super) fn sidebar() -> Div {
    div()
        .p(px(SPACE_2))
        .flex()
        .flex_col()
        .gap(px(SPACE_2))
        .child(
            div()
                .px(px(SPACE_2))
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(MUTED))
                .child("No projects yet"),
        )
        .child(sidebar_button())
}

pub(super) fn page(scale: f32, focus: &FocusHandle) -> Stateful<Div> {
    div()
        .id("empty-projects")
        .size_full()
        .min_w_0()
        .min_h_0()
        .p(px(SPACE_3 * 2.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .bg(rgb(BACKGROUND))
        .child(
            div()
                .w_full()
                .max_w(px(EMPTY_MAX_WIDTH))
                .min_w_0()
                .my_auto()
                .flex_none()
                .flex()
                .flex_col()
                .items_center()
                .child(
                    img(crate::assets::app_icon(scale))
                        .size(px(EMPTY_APP_ICON))
                        .flex_none(),
                )
                .child(
                    div()
                        .mt(px(SPACE_3))
                        .text_size(px(EMPTY_APP_TITLE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child("Treadle"),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .mt(px(SPACE_1))
                        .text_center()
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child("Run coding agents side by side in your projects."),
                )
                .child(open_card().mt(px(SPACE_3 * 2.)).track_focus(focus))
                .child(
                    div()
                        .w_full()
                        .max_w(px(280.))
                        .mt(px(SPACE_3 * 2.))
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_1))
                        .children([("Open project", "⌘O")].map(|(action, key)| {
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(SPACE_3 * 2.))
                                .text_size(px(SMALL_TEXT))
                                .text_color(rgb(MUTED))
                                .child(action)
                                .child(key)
                        })),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn open_card_uses_the_workspace_card_size_and_explicit_text_hierarchy() {
        let mut card = open_card();
        assert_eq!(
            card.style().size.width,
            Some(px(EMPTY_PROJECT_WIDTH).into())
        );
        assert_eq!(card.style().size.height, Some(px(OPEN_CARD_HEIGHT).into()));
        assert_eq!(card.style().align_items, Some(AlignItems::FlexStart));
        assert_eq!(card.style().justify_content, Some(JustifyContent::Start));
        assert_eq!(card.style().padding.left, Some(px(SPACE_3).into()));
        let mut title = title();
        let mut description = description();
        assert_eq!(title.style().text.color, Some(rgb(TEXT).into()));
        assert_eq!(title.style().text.font_size, Some(px(UI_TEXT).into()));
        assert_eq!(description.style().text.color, Some(rgb(MUTED).into()));
        assert_eq!(
            description.style().text.font_size,
            Some(px(SMALL_TEXT).into())
        );
    }

    #[test]
    fn sidebar_open_control_is_a_full_width_left_aligned_row() {
        let mut button = sidebar_button();
        assert_eq!(button.style().size.height, Some(px(ROW).into()));
        assert_eq!(button.style().size.width, Some(relative(1.).into()));
        assert_eq!(button.style().justify_content, Some(JustifyContent::Start));
    }

    #[test]
    fn open_project_shortcut_reaches_the_picker_command_in_empty_and_project_views() {
        let mut keymap = Keymap::default();
        keymap.add_bindings(crate::menu_bar::bindings());
        for contexts in [
            vec!["TreadleWorkbench"],
            vec!["TreadleWorkbench", "Terminal"],
        ] {
            let contexts = contexts
                .into_iter()
                .map(|value| KeyContext::parse(value).unwrap())
                .collect::<Vec<_>>();
            let (bindings, pending) =
                keymap.bindings_for_input(&[Keystroke::parse("cmd-o").unwrap()], &contexts);
            assert!(!pending);
            assert_eq!(bindings.len(), 1);
            assert!(bindings[0].action().partial_eq(&OpenProject));
        }
    }
}
