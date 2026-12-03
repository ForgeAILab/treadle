use super::*;

impl Attach {
    pub(super) fn home_workspaces(&self, id: u64, cx: &mut Context<Self>) -> Div {
        div()
            .w_full()
            .min_w_0()
            .mt(px(SPACE_3))
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(section_heading("Workspaces"))
            .child(self.home_workspace_rows(id, cx))
    }

    pub(super) fn home_workspace_rows(&self, id: u64, cx: &mut Context<Self>) -> Div {
        let mut list = div().w_full().min_w_0().flex().flex_col().gap(px(SPACE_2));
        let Some(entry) = self.projects.iter().find(|e| e.id == id) else {
            return list;
        };
        let project = entry.view.read(cx);
        let Some(state) = &project.state else {
            if project.awaiting_server() {
                return list.child(crate::ui::skeleton::list_rows(
                    SharedString::from(format!("home-workspaces-loading-{id}")),
                    cx,
                ));
            }
            return list;
        };
        for task in state
            .workspaces()
            .filter(|t| t.workspace.is_none() && !t.settled && !crate::workspaces::unstarted(t))
        {
            let workspace = task.id.clone();
            let report_workspace = workspace.clone();
            let activity =
                project
                    .tree_activity
                    .workspace(state, &task.id, crate::workspace_report::now_ms());
            let name = crate::workspaces::workspace_name(task);
            let (line, status) = workspace_line(state, task, activity, name.clone(), false);
            list = list.child(
                div()
                    .id(SharedString::from(format!(
                        "home-workspace-row-{id}-{workspace}"
                    )))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .bg(rgb(PANEL))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(
                        TreeButton::new(SharedString::from(format!(
                            "home-workspace-{id}-{workspace}"
                        )))
                        .accessibility_label(format!(
                            "Open {name}, {}",
                            status.primary_description()
                        ))
                        .flex_1()
                        .min_w_0()
                        .h(px(ROW))
                        .px(px(SPACE_2))
                        .border_1()
                        .border_color(transparent_black())
                        .bg(transparent_black())
                        .focus_visible(|s| s.bg(rgb(HOVER)).border_color(rgb(ACCENT)))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.open_home_workspace(
                                id,
                                workspace.clone(),
                                workspace.clone(),
                                false,
                                window,
                                cx,
                            )
                        }))
                        .child(line),
                    )
                    .when(task.id != "root" || !entry.is_home(), |row| {
                        row.child(
                            Button::new(SharedString::from(format!(
                                "home-report-{id}-{report_workspace}"
                            )))
                            .ghost()
                            .label("Report")
                            .accessibility_label(format!("Open report for {name}"))
                            .on_click(cx.listener(
                                move |view, _, window, cx| {
                                    view.open_home_workspace(
                                        id,
                                        report_workspace.clone(),
                                        report_workspace.clone(),
                                        true,
                                        window,
                                        cx,
                                    )
                                },
                            )),
                        )
                    }),
            );
        }
        list
    }
}

/// A workspace's icon, activity dot, name and status, shared by Home's rows and
/// Default's Overview. The Overview shows the short status name.
pub(in crate::ui) fn workspace_line(
    state: &State,
    task: &TaskInfo,
    _activity: Activity,
    name: String,
    short: bool,
) -> (Div, WorkspaceStatus) {
    let members = crate::workspaces::agents(state, &task.id);
    let projected = crate::workspaces::workspace_presentation(task, &members);
    let status = crate::workspaces::attention_presentation(&projected, &task.workspace_status);
    let label = if short {
        SharedString::from(status.short_name())
    } else {
        SharedString::from(status.name.clone())
    };
    let line = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .child(
            crate::workspaces::workspace_mark(&projected, PANEL)
                .id("home-workspace-mark")
                .test_support(),
        )
        .child(truncated(name).flex_1())
        .child(note(label).flex_none())
        .children(crate::workspaces::workspace_trailing_mark(&projected));
    (line, status)
}
