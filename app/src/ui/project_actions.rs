//! Project hover actions occupy the existing trailing column, without a count.

use super::*;

const ACTION_SIZE: f32 = 20.;
pub(super) fn workspace_action(_git: bool) -> (bool, &'static str) {
    (true, "New workspace")
}

pub(super) fn description(repo: &str, open: bool, activity: &str) -> String {
    format!("Project {repo}, {}, {activity}", expanded(open))
}

#[derive(Clone, Copy, Default)]
struct Visibility {
    focused: bool,
    form: bool,
    menu: bool,
}
impl Visibility {
    fn width(self, hovered: bool) -> f32 {
        self.opacity(hovered) * (ACTION_SIZE * 2. + SPACE_1)
    }

    fn opacity(self, hovered: bool) -> f32 {
        if hovered || self.focused || self.form || self.menu {
            1.
        } else {
            0.
        }
    }
}

fn actions<T: Styled + ParentElement>(
    container: T,
    visibility: Visibility,
    buttons: [AnyElement; 2],
) -> T {
    container
        .w(px(visibility.width(false)))
        .h(px(ACTION_SIZE))
        .flex_none()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(SPACE_1))
        .overflow_hidden()
        .opacity(visibility.opacity(false))
        .children(buttons)
}

impl Project {
    pub(super) fn project_actions(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let visibility = Visibility {
            focused: self.project_focus.contains_focused(window, cx),
            form: self.form_anchor == Some("project-workspace-form"),
            menu: self.project_menu.read(cx).is_open()
                || self.project_actions_menu.read(cx).is_open(),
        };
        let (enabled, label) = workspace_action(self.state.as_ref().is_none_or(|state| state.git));
        let add = icon_button(
            "project-new-workspace",
            IconName::Plus,
            label,
            &self.icon_tooltips,
            cx.listener(|view, _, window, cx| {
                cx.stop_propagation();
                view.open_workspace_form(window, cx);
            }),
        )
        .w(px(ACTION_SIZE))
        .h(px(ACTION_SIZE))
        .disabled(!enabled)
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        });
        let owner = cx.weak_entity();
        let more = DropdownMenu::new("project-actions-menu", &self.project_actions_menu)
            .w(px(ACTION_SIZE))
            .h(px(ACTION_SIZE))
            .menu_width(px(200.))
            .trigger(
                icon_trigger(
                    "project-more-actions",
                    IconName::Ellipsis,
                    "More actions",
                    &self.icon_tooltips,
                )
                .w(px(ACTION_SIZE))
                .h(px(ACTION_SIZE)),
            )
            .items(move |window, cx| {
                dismiss_tooltips(window, cx);
                commands::project_menu_items(owner.clone(), false, cx)
            });
        actions(
            div().id("project-actions"),
            visibility,
            [add.into_any_element(), more.into_any_element()],
        )
        .group_hover("project-row", move |style| {
            style
                .w(px(visibility.width(true)))
                .opacity(visibility.opacity(true))
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn folder_workspace_button_is_available() {
        assert_eq!(workspace_action(false), (true, "New workspace"));
        assert_eq!(workspace_action(true), (true, "New workspace"));
    }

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
    fn hover_focus_and_popups_reveal_actions_and_only_reserve_width_while_visible() {
        let plain = actions(
            Probe::default(),
            Visibility::default(),
            [div().into_any_element(), div().into_any_element()],
        );
        assert_eq!(Visibility::default().opacity(false), 0.);
        assert_eq!(Visibility::default().opacity(true), 1.);
        assert_eq!(plain.style.size.width, Some(px(0.).into()));
        assert_eq!(
            Visibility::default().width(true),
            ACTION_SIZE * 2. + SPACE_1
        );
        for visible in [
            Visibility {
                focused: true,
                ..Default::default()
            },
            Visibility {
                form: true,
                ..Default::default()
            },
            Visibility {
                menu: true,
                ..Default::default()
            },
        ] {
            assert_eq!(visible.opacity(false), 1.);
            let row = actions(
                Probe::default(),
                visible,
                [div().into_any_element(), div().into_any_element()],
            );
            assert_eq!(
                row.children.len(),
                2,
                "only the two actions; no progress count"
            );
            assert_eq!(
                row.style.size.width,
                Some(px(ACTION_SIZE * 2. + SPACE_1).into())
            );
            assert_eq!(row.style.size.height, Some(px(ACTION_SIZE).into()));
        }
        assert_eq!(plain.children.len(), 2);
    }

    #[test]
    fn project_accessible_name_keeps_activity_without_step_totals() {
        assert_eq!(
            description("agents-lab", true, "agents-lab · 1 working"),
            "Project agents-lab, expanded, agents-lab · 1 working"
        );
        assert_eq!(
            description("agents-lab", false, "agents-lab · idle"),
            "Project agents-lab, collapsed, agents-lab · idle"
        );
    }
}
