use super::*;
use std::collections::BTreeMap;

#[derive(Clone)]
pub(in crate::ui) struct Need {
    pub workspace: String,
    pub source: String,
    pub title: String,
    pub detail: String,
    pub status: WorkspaceStatus,
    pub since: u64,
}

#[derive(Default)]
pub(in crate::ui) struct Summary {
    pub working: usize,
    pub ready: usize,
    pub needs: Vec<Need>,
    pub digest: Vec<String>,
}

impl Summary {
    pub fn new(state: &State, previous: Option<&BTreeMap<String, String>>) -> Self {
        let mut summary = Self {
            working: crate::workspaces::project_activity(state).working,
            ..Default::default()
        };
        let mut updates: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for task in state.workspaces() {
            let status = &task.workspace_status;
            let owner = task.workspace.is_none();
            if !task.settled && owner && status.key == "ready" {
                summary.ready += 1;
            }
            let needs = !task.settled
                && (task.need_id.is_some() || status.is_source(&task.id) && status.needs_you());
            if needs {
                let workspace = task.workspace.as_deref().unwrap_or(&task.id);
                let name = state
                    .workspace(workspace)
                    .map(crate::workspaces::workspace_name)
                    .unwrap_or_else(|| {
                        crate::short_text::clip(&task.title, crate::short_text::Limit::Row)
                    })
                    .to_owned();
                let presentation = if status.is_source(&task.id) {
                    status.clone()
                } else {
                    crate::workspaces::agent_presentation(task)
                };
                summary.needs.push(Need {
                    workspace: workspace.into(),
                    source: task.id.clone(),
                    title: name,
                    detail: crate::short_text::clip(
                        &presentation.primary_description(),
                        crate::short_text::Limit::Row,
                    ),
                    status: crate::workspaces::attention_presentation(task, &presentation),
                    since: task
                        .need_since
                        .or(task.attention_since)
                        .unwrap_or(task.created_at),
                });
            }
            if let Some((category, identity)) = fact(task)
                && previous.is_none_or(|p| p.get(&task.id) != Some(&identity))
            {
                updates
                    .entry(category)
                    .or_default()
                    .push(crate::workspaces::workspace_name(task).to_owned());
            }
        }
        for category in ["Merged", "Failed", "Held", "Newly needs you"] {
            if let Some(names) = updates.get(category) {
                summary
                    .digest
                    .push(format!("{category}: {}", names.join(", ")));
            }
        }
        summary
    }

    pub fn counts(&self) -> String {
        format!(
            "{} working · {} needs you · {} ready to merge",
            self.working,
            self.needs.len(),
            self.ready
        )
    }
}

/// A need's row, shared by Home and Default's Overview. Home names the project;
/// inside a project the row starts with the workspace.
pub(in crate::ui) fn need_row(
    id: impl Into<SharedString>,
    project: Option<&str>,
    need: &Need,
) -> TreeButton {
    let (label, title) = match project {
        Some(name) => (
            format!("{name}, {}, {}", need.title, need.detail),
            format!("{name} · {}", need.title),
        ),
        None => (
            format!("{}, {}", need.title, need.detail),
            need.title.clone(),
        ),
    };
    TreeButton::new(id.into())
        .accessibility_label(label)
        .w_full()
        .min_w_0()
        .h_auto()
        .p(px(SPACE_2))
        .border_1()
        .border_color(transparent_black())
        .bg(rgb(PANEL))
        .hover(|s| s.bg(rgb(HOVER)))
        .focus_visible(|s| s.bg(rgb(HOVER)).border_color(rgb(ACCENT)))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .child(status_marks::observed_glyph(
                    need.status.glyph(),
                    need.status.color(),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(truncated(crate::short_text::clip(
                            &title,
                            crate::short_text::Limit::Row,
                        )))
                        .child(note(need.detail.clone())),
                )
                .children(crate::workspaces::need_age(
                    Some(need.since),
                    crate::workspace_report::now_ms(),
                )),
        )
}

pub(super) fn facts(state: &State) -> BTreeMap<String, String> {
    state
        .workspaces()
        .filter_map(|t| fact(t).map(|(_, id)| (t.id.clone(), id)))
        .collect()
}

fn fact(task: &TaskInfo) -> Option<(&'static str, String)> {
    let status = &task.workspace_status;
    let merged = crate::workspaces::merged_workspace(task);
    let own = status.is_source(&task.id);
    let failed = task.exit_code.is_some_and(|code| code != 0)
        || own
            && matches!(
                status.key.as_str(),
                "stuck" | "setup_failed" | "blocked" | "check_failed"
            )
        || task
            .review
            .as_ref()
            .is_some_and(|r| r.state == daemon::ReviewState::Failed);
    let held = task.workspace.is_none()
        && matches!(
            status.merge.key.as_str(),
            "held" | "conflicts" | "check_failed"
        );
    let needs = task.need_id.is_some() || own && status.needs_you();
    let category = if merged {
        "Merged"
    } else if failed {
        "Failed"
    } else if held {
        "Held"
    } else if needs {
        "Newly needs you"
    } else {
        return None;
    };
    if task.settled && !merged && !failed {
        return None;
    }
    Some((
        category,
        format!(
            "{category}:{}:{}:{}:{:?}:{:?}:{:?}",
            status.key,
            task.attention_id.as_deref().unwrap_or_default(),
            task.need_id.as_deref().unwrap_or_default(),
            task.review.as_ref().and_then(|r| r.finished_at),
            task.merge.as_ref().map(|m| m.attempt),
            task.exit_code
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn task(id: &str, key: &str) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            title: format!("Task {id}"),
            workspace_status: WorkspaceStatus::new(key),
            ..Default::default()
        }
    }

    #[test]
    fn digest_only_uses_confirmed_outcomes_and_has_at_most_four_lines() {
        let mut merged = task("merged", "merged");
        merged.settled = true;
        let state = super::super::super::super::test_support::state(
            vec![],
            vec![
                merged,
                task("fail", "check_failed"),
                task("held", "held"),
                task("need", "waiting"),
                task("done", "done"),
            ],
        );
        let summary = Summary::new(&state, None);
        assert_eq!(summary.digest.len(), 4);
        assert_eq!(
            summary.ready, 0,
            "done alone does not verify ready to merge"
        );
        assert!(summary.digest.iter().any(|l| l == "Merged: Task merged"));
        assert!(!summary.digest.iter().any(|l| l.contains("Task done")));
        assert!(Summary::new(&state, Some(&facts(&state))).digest.is_empty());
    }

    #[gpui_kit::test]
    fn need_rows_name_the_project_on_home_and_only_the_workspace_inside_it(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{base::Root, test::TestWindowExt as _};
        struct Rows(Need);
        impl Render for Rows {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .child(need_row("home-need-1-t1", Some("project-1"), &self.0))
                    .child(need_row("overview-need-t1", None, &self.0))
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let need = Need {
            workspace: "t1".into(),
            source: "t1".into(),
            title: "Login fix".into(),
            detail: "Waiting for you".into(),
            status: WorkspaceStatus::new("waiting"),
            since: 10,
        };
        let window = cx.open_window(size(px(400.), px(200.)), |window, cx| {
            Root::new(cx.new(|_| Rows(need)), window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("home-need-1-t1").label(),
                Some("project-1, Login fix, Waiting for you")
            );
            assert_eq!(
                window.find("overview-need-t1").label(),
                Some("Login fix, Waiting for you")
            );
        })
        .unwrap();
    }

    #[test]
    fn needs_include_seen_unresolved_items_but_not_unseen_completions_or_inherited_duplicates() {
        let mut owner = task("owner", "plan_pending");
        owner.workspace_status.source_task = Some("guest".into());
        let mut guest = task("guest", "plan_pending");
        guest.workspace = Some("owner".into());
        guest.need_id = Some("plan:1".into());
        guest.need_since = Some(20);
        guest.unseen = false;
        let mut done = task("done", "done");
        done.unseen = true;
        let state = super::super::super::super::test_support::state(
            vec![],
            vec![owner, guest, done, task("ready", "ready")],
        );
        let summary = Summary::new(&state, None);
        assert_eq!(summary.needs.len(), 1);
        assert_eq!(summary.needs[0].workspace, "owner");
        assert_eq!(summary.needs[0].source, "guest");
        assert_eq!(summary.needs[0].since, 20);
        assert_eq!(summary.ready, 1);
        assert!(summary.counts().contains("1 needs you · 1 ready to merge"));
    }
}
