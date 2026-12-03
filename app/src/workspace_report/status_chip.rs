use super::*;
use crate::workspaces::{self, BadgeRow};

pub(crate) fn workspace(task: &TaskInfo, members: &[&TaskInfo], label: &str) -> Div {
    let projected = workspaces::workspace_presentation(task, members);
    let task = &projected;
    let status = &task.workspace_status;
    chip(
        workspaces::workspace_mark(task, HOVER),
        label,
        workspaces::attention_colour(task, status.color()),
    )
}

pub(crate) fn agent(task: &TaskInfo) -> Div {
    let status = workspaces::agent_presentation(task);
    chip(
        workspaces::badged_agent_icon(task, BadgeRow::Agent, HOVER),
        &status.name,
        status.color(),
    )
}

fn chip(mark: Div, label: &str, color: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(SPACE_2))
        .px(px(SPACE_1))
        .rounded(px(ROW_RADIUS))
        .bg(rgb(HOVER))
        .text_size(px(DETAIL_TEXT))
        .text_color(row_ink(color))
        .child(mark)
        .child(label.to_owned())
}
