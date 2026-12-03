use super::*;

impl Entry {
    pub(in crate::ui::project_window) fn is_home(&self) -> bool {
        self.path
            .as_deref()
            .is_some_and(crate::folder_project::is_scratch)
    }
}

impl Attach {
    pub(in crate::ui::project_window) fn home_tree(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let entry = self.projects.iter().find(|entry| entry.is_home());
        let namespace = entry.map_or_else(|| "pending".to_owned(), |entry| entry.id.to_string());
        let project = entry.map(|entry| entry.view.clone());
        let open = project
            .as_ref()
            .is_none_or(|project| project.read(cx).project_open);
        let disclosure = project.clone().map(|project| {
            disclosure_button("home-disclosure", open, format!("Home, {}", expanded(open)))
                .on_click(move |_, window, cx| {
                    dismiss_tooltips(window, cx);
                    cx.stop_propagation();
                    project.update(cx, |project, cx| {
                        project.project_open = !project.project_open;
                        cx.notify();
                    });
                })
        });
        let actions = project.as_ref().map(|project| {
            project.update(cx, |project, cx| {
                icon_button(
                    "home-new-workspace",
                    IconName::Plus,
                    "New workspace",
                    &project.icon_tooltips,
                    cx.listener(|project, _, window, cx| {
                        cx.stop_propagation();
                        project.open_workspace_form(window, cx);
                    }),
                )
                .disabled(project.state.is_none())
            })
        });
        let row = tree_row(
            0,
            self.selected.is_none(),
            TreeButton::new("home")
                .accessibility_label("Home")
                .on_click(cx.listener(|view, _, window, cx| view.show_home(None, window, cx))),
            disclosure,
            icon(IconName::House),
            div().child("Home"),
            // The ⚠ sits at the right end, before the row's actions.
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .children(
                    entry
                        .and_then(|entry| entry.error.clone())
                        .map(|error| crate::ui::kit::ErrorMark::new("home-error", error)),
                )
                .children(actions),
        )
        .id(SharedString::from(format!(
            "home-project-header-{namespace}"
        )));
        let mut content = div().py(px(SPACE_1));
        if let Some(project) = project {
            content = content.child(project.update(cx, |project, cx| {
                project.project_workspace_form(row.into_any_element(), cx)
            }));
            if open {
                content = content
                    .child(project.update(cx, |project, cx| project.workspace_tree(window, cx)));
            }
        } else {
            content = content.child(row);
        }
        div().child(content.id(SharedString::from(format!("home-project-{namespace}"))))
    }

    pub(super) fn home_workspace_page(&self, cx: &mut Context<Self>) -> Div {
        let home = self.projects.iter().find(|entry| entry.is_home());
        let mut content =
            div().w_full().min_w_0().flex().flex_col().child(
                section_heading("Workspaces")
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(home.and_then(|entry| entry.error.clone()).map(|error| {
                        crate::ui::kit::ErrorMark::new("home-workspaces-error", error)
                    })),
            );
        if let Some(entry) = home {
            let id = entry.id;
            content = content.child(
                Button::new("home-page-new-workspace")
                    .outline()
                    .label("New workspace")
                    .disabled(entry.view.read(cx).state.is_none())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.empty_projects_open = true;
                        if let Some(entry) = view.projects.iter().find(|entry| entry.id == id) {
                            entry
                                .view
                                .update(cx, |project, cx| project.open_workspace_form(window, cx));
                        }
                        cx.notify();
                    })),
            );
            content = content.child(self.home_workspace_rows(id, cx));
        } else {
            content = content.child(note("Waiting for Home's folder…"));
        }
        content
    }
}
