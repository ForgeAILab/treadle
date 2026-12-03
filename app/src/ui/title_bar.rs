use super::*;

impl Project {
    pub(super) fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let connection = self.connection;
        let task = self
            .state
            .as_ref()
            .and_then(|state| state.workspace(&self.selected));
        let projected = task.map(|task| {
            crate::workspaces::workspace_presentation(
                task,
                &crate::workspaces::agents(self.state.as_ref().unwrap(), &task.id),
            )
        });
        let task = projected.as_ref();
        let repo = self
            .state
            .as_ref()
            .map(|state| state.repo_name())
            .unwrap_or("treadle");
        let breadcrumb = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .min_w_0()
            .child(truncated(repo.to_owned()))
            .child(div().text_color(rgb(MUTED)).child("·"))
            .child(
                truncated(task.map(workspace_name).unwrap_or_else(|| "Default".into()))
                    .id("workspace-title")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(
                        task.map(|task| {
                            crate::short_text::clip(&task.title, crate::short_text::Limit::Tooltip)
                        })
                        .unwrap_or_else(|| "Default".into()),
                    )
                    .tooltip({
                        let title = task
                            .map(|task| task.title.clone())
                            .unwrap_or_else(|| "Default".into());
                        move |_, cx| LiveTooltip::build(TooltipText::Name(title.clone()), cx)
                    }),
            )
            // A failed command shows here until the next one starts.
            .children(
                self.command_error
                    .clone()
                    .map(|error| crate::ui::kit::ErrorMark::new("command-error", error)),
            )
            .child(div().text_color(rgb(MUTED)).child("·"))
            .child(icon(IconName::GitBranch).text_color(rgb(MUTED)))
            .child(div().text_color(rgb(MUTED)).child(
                if self.state.as_ref().is_some_and(|state| !state.git) {
                    "no git".into()
                } else {
                    task.and_then(|task| task.branch.clone())
                        .unwrap_or_else(|| {
                            if self.selected == "root" {
                                "HEAD".into()
                            } else {
                                "Branch unavailable".into()
                            }
                        })
                },
            ))
            .children(task.map(|task| {
                let phase = &task.workspace_status;
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .text_color(rgb(crate::workspaces::attention_colour(
                        task,
                        phase.color(),
                    )))
                    .child(
                        crate::workspaces::workspace_mark(task, CHROME)
                            .id("title-status")
                            .test_support()
                            .role(Role::Label)
                            .aria_label(phase.short_name()),
                    )
                    .child(phase.short_name())
            }));
        window_chrome::title_bar_with_server(
            breadcrumb,
            connection,
            &self.daemon_update,
            self.state
                .as_ref()
                .and_then(|state| state.board_write_error.as_deref())
                .or(self.error.as_deref()),
            self.endpoint.url(),
            {
                let owner = cx.weak_entity();
                move |open, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.daemon_update.server_popup_open = open;
                        cx.notify();
                    });
                }
            },
            {
                let owner = cx.weak_entity();
                move |_, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.daemon_update.show_details();
                        cx.notify();
                    });
                }
            },
            &self.icon_tooltips,
        )
    }
}
