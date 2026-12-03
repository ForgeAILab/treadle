use super::*;
use gpui_cn::{Dialog, Input, InputEvent, InputState};

pub(super) struct PlanDialog {
    pub(super) revision: Option<String>,
    task: String,
    step: Option<String>,
    input: Entity<InputState>,
    pub(super) error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::Root;

    #[gpui_kit::test]
    fn needs_open_the_plan_report_or_source_terminal(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let _window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let mut owner = super::super::test_support::task("owner", "app");
                owner.agent = Some("codex".into());
                owner.has_terminal = true;
                owner.status = "working".into();
                let mut guest = owner.clone();
                guest.id = "guest".into();
                guest.workspace = Some("owner".into());
                guest.plan.state = "pending".into();
                guest.workspace_status =
                    crate::workspace_status::WorkspaceStatus::new("plan_pending");
                owner.workspace_status = guest.workspace_status.clone();
                owner.workspace_status.source_task = Some("guest".into());
                view.state = Some(super::super::test_support::state(
                    vec![],
                    vec![owner, guest],
                ));
                view.open_workspace_for_need("owner", window, cx);
                assert_eq!(view.panes.active().unwrap().id, "plan:guest");
                view.state.as_mut().unwrap().tasks[1].workspace_status =
                    crate::workspace_status::WorkspaceStatus::new("awaiting_you");
                view.open_workspace_for_need("owner", window, cx);
                assert_eq!(view.panes.active().unwrap().id, "report:owner");
                let status = &mut view.state.as_mut().unwrap().tasks[1].workspace_status;
                *status = crate::workspace_status::WorkspaceStatus::new("waiting");
                status.needs = Some(crate::workspace_status::Need::Reply {
                    prompt: "Which checks?".into(),
                });
                view.open_workspace_for_need("owner", window, cx);
                assert_eq!(view.panes.active().unwrap().id, "guest");
                view.state.as_mut().unwrap().tasks[1].workspace_status =
                    crate::workspace_status::WorkspaceStatus::new("working");
                view.open_workspace_for_need("guest", window, cx);
                assert_eq!(view.panes.active().unwrap().id, "guest");
                view
            });
            Root::new(project, window, cx)
        });
    }

    #[gpui_kit::test]
    fn open_terminal_leaves_the_report_for_the_agent(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let _window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let mut task = super::super::test_support::task("t1", "app");
                task.agent = Some("claude".into());
                task.has_terminal = true;
                task.status = "hibernated".into();
                task.phase = "review_blocked".into();
                task.workspace_status =
                    crate::workspace_status::WorkspaceStatus::new("review_blocked");
                view.state = Some(super::super::test_support::state(vec![], vec![task]));
                view.open_workspace_report("t1", window, cx);
                assert_eq!(view.panes.active().unwrap().id, "report:t1");
                view.open_agent_terminal("t1", window, cx);
                assert_eq!(view.panes.active().unwrap().id, "t1");
                view
            });
            Root::new(project, window, cx)
        });
    }
}

impl Project {
    pub(super) fn open_workspace_for_need(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.state.as_ref().and_then(|state| {
            let task = state.workspace(id)?;
            let source = task
                .workspace_status
                .source_task
                .as_deref()
                .and_then(|source| state.workspace(source))
                .unwrap_or(task);
            Some((
                source.id.clone(),
                source.workspace_status.clone(),
                WorkspaceTabs::spec_pending(source),
            ))
        });
        match source {
            Some((source, status, false)) if status.plan_pending() => {
                self.open_plan_review(source, window, cx);
            }
            Some((source, status, _))
                if matches!(status.needs, Some(crate::workspace_status::Need::Review))
                    || status.key == "awaiting_you" =>
            {
                self.open_workspace_report(&source, window, cx);
            }
            Some((source, status, _))
                if matches!(
                    status.needs,
                    Some(crate::workspace_status::Need::Reply { .. })
                ) =>
            {
                self.select_workspace(&source, window, cx);
                self.select_tab(&source, window, cx);
                self.focus_terminal(window, cx);
            }
            _ => self.select_workspace(id, window, cx),
        }
    }

    /// Shows the agent's own terminal, even when the workspace needs a review
    /// and its report is open.
    pub(super) fn open_agent_terminal(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_workspace(id, window, cx);
        self.select_tab(id, window, cx);
    }

    pub(super) fn open_plan_note(
        &mut self,
        task: String,
        step: Option<String>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = if step.is_none() {
            self.state
                .as_ref()
                .and_then(|state| state.workspace(&task))
                .and_then(|task| task.workspace_status.source_task.clone())
                .unwrap_or(task)
        } else {
            task
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        cx.subscribe_in(&input, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.submit_plan_note(window, cx);
            }
        })
        .detach();
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.plan_dialog = Some(PlanDialog {
            revision: self.state.as_ref().and_then(|state| {
                state
                    .workspace(&task)
                    .map(|task| task.plan.revision.clone())
            }),
            task,
            step,
            input,
            error: None,
        });
        cx.defer_in(window, |view, window, cx| {
            if let Some(dialog) = &view.plan_dialog {
                dialog.input.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
        cx.notify();
    }

    fn submit_plan_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.plan_dialog else {
            return;
        };
        let text = dialog.input.read(cx).value().trim().to_string();
        if text.is_empty() {
            dialog.error = Some(
                if dialog.step.is_some() {
                    "Enter a value"
                } else {
                    "Write a note first."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        let task = dialog.task.clone();
        let mutation = match &dialog.step {
            Some(step) => daemon::Mutation::RenameStep {
                task: task.clone(),
                step: step.clone(),
                title: text,
            },
            None => daemon::Mutation::PlanSendBack {
                task: task.clone(),
                note: text,
                revision: dialog.revision.clone(),
            },
        };
        self.plan_mutation(task, mutation, window, cx);
    }

    pub(super) fn plan_mutation(
        &mut self,
        task: String,
        mutation: daemon::Mutation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ui.plan_pending.insert(task.clone()) {
            return;
        }
        if let Some(review) = self.plan_reviews.get_mut(&format!("plan:{task}")) {
            review.error = None;
        }
        let updates = daemon::mutate(self.endpoint.clone(), mutation);
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.workspace_ui.plan_pending.remove(&task);
                    match result {
                        Ok(result) => {
                            if let daemon::MutationResult::Task(updated) = result {
                                let approved = updated.plan.state == "approved";
                                if let Some(existing) = view
                                    .state
                                    .as_mut()
                                    .and_then(|state| state.workspace_mut(&updated.id))
                                {
                                    *existing = updated;
                                }
                                if approved {
                                    view.close_tab(&format!("plan:{task}"), window, cx);
                                }
                            }
                            if view
                                .plan_dialog
                                .as_ref()
                                .is_some_and(|dialog| dialog.task == task)
                            {
                                view.plan_dialog = None;
                            }
                        }
                        Err(error) => {
                            if let Some(review) = view.plan_reviews.get_mut(&format!("plan:{task}"))
                            {
                                review.error = Some(error.clone());
                            }
                            if let Some(dialog) = view
                                .plan_dialog
                                .as_mut()
                                .filter(|dialog| dialog.task == task)
                            {
                                dialog.error = Some(error);
                            } else {
                                view.command_error = Some(error);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn plan_note_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = &self.plan_dialog else {
            return div().into_any_element();
        };
        let rename = dialog.step.is_some();
        let pending = self.workspace_ui.plan_pending.contains(&dialog.task);
        Dialog::new("plan-note-dialog")
            .open(true)
            .w(px(360.))
            .title(if rename { "Rename step" } else { "Send back" })
            .track_focus(&dialog.input.read(cx).focus_handle(cx))
            .child(
                div()
                    .on_action(cx.listener(
                        |view, _: &gpui_kit::base::actions::Confirm, window, cx| {
                            view.submit_plan_note(window, cx);
                            cx.stop_propagation();
                        },
                    ))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2))
                    .child(
                        Input::new(&dialog.input)
                            .accessibility_label(if rename {
                                "Step title"
                            } else {
                                "Note for the agent"
                            })
                            .disabled(pending),
                    ),
            )
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new("cancel-plan-note")
                            .ghost()
                            .label("Cancel")
                            .disabled(pending)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.plan_dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("submit-plan-note")
                            .primary()
                            .label(if rename { "Rename" } else { "Send back" })
                            .disabled(pending)
                            .on_click(
                                cx.listener(|view, _, window, cx| {
                                    view.submit_plan_note(window, cx)
                                }),
                            ),
                    )
                    .children(
                        dialog
                            .error
                            .clone()
                            .map(|error| crate::ui::kit::ErrorMark::new("plan-note-error", error)),
                    ),
            )
            .on_open_change({
                let owner = cx.weak_entity();
                move |open, _, cx| {
                    if !open {
                        let _ = owner.update(cx, |view, cx| {
                            if !pending {
                                view.plan_dialog = None;
                                cx.notify();
                            }
                        });
                    }
                }
            })
            .into_any_element()
    }
}
