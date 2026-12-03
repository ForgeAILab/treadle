use super::*;
use crate::workspace_report::ReportView;

fn merge_items<'a>(state: &'a State, _report: &ReportView, _cx: &App) -> Vec<&'a TaskInfo> {
    let mut items: Vec<_> = state
        .tasks
        .iter()
        .filter(|task| {
            task.workspace.is_none()
                && task.review_of.is_none()
                && !task.settled
                && task.status != "draft"
                && crate::workspaces::agents(state, &task.id)
                    .iter()
                    .any(|member| {
                        member.review_of.is_none()
                            && (member.steps.iter().any(|step| step.kind != "merge")
                                || member.steps.is_empty() && member.progress.total > 0)
                    })
        })
        .collect();
    items.sort_by_key(|task| {
        let status = &task.workspace_status;
        if matches!(
            status.merge.key.as_str(),
            "held" | "main_failing" | "conflicts" | "check_failed"
        ) {
            (0, 0)
        } else if let Some(position) = status.merge.position {
            (1, position)
        } else if matches!(status.merge.key.as_str(), "queued" | "merging") {
            (1, usize::MAX)
        } else if status.gate == crate::workspace_status::Gate::Ready {
            (2, 0)
        } else if status.merge.key == "armed" {
            (3, 0)
        } else {
            (4, 0)
        }
    });
    items
}

fn merge_state(_state: &State, task: &TaskInfo) -> (String, u32) {
    let status = &task.workspace_status;
    (
        status.waiting_line().unwrap_or_else(|| status.name.clone()),
        status.color(),
    )
}

impl Project {
    pub(super) fn merge_count(&self, cx: &App) -> usize {
        self.state.as_ref().map_or(0, |state| {
            let report = self.merge_report.read(cx);
            merge_items(state, report, cx)
                .into_iter()
                .filter(|task| task.workspace_status.merge_pending())
                .count()
        })
    }
    pub(super) fn new_merge_report(
        endpoint: Endpoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ReportView> {
        let report = cx.new(|cx| ReportView::new(endpoint, cx));
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_tabs::ShowCheck, window, cx| {
                view.open_check_workspace(&event.workspace, event.log.as_deref(), window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::image_viewer::OpenImages, window, cx| {
                view.open_images(event, window, cx)
            },
        )
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_report::ShowChanges, window, cx| {
                view.select(&event.workspace, window, cx);
                view.set_dock(Dock::Changes, true, window, cx);
                view.reveal_changes_file(event.path.clone());
                cx.notify();
            },
        )
        .detach();
        cx.observe(&report, |_, _, cx| cx.notify()).detach();
        report
    }

    pub(super) fn open_merge_workspace(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(id, window, cx);
        self.inspector_tab = InspectorTab::Merge;
        self.set_dock(Dock::Specs, true, window, cx);
        cx.notify();
    }

    pub(super) fn sync_merge_panel(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.merge_selected = self
            .state
            .as_ref()
            .and_then(|state| {
                merge_items(state, self.merge_report.read(cx), cx)
                    .into_iter()
                    .find(|task| task.id == self.selected)
            })
            .map(|task| task.id.clone());
    }

    pub(super) fn merges(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = &self.state else {
            return div()
                .p(px(SPACE_3))
                .text_color(rgb(MUTED))
                .child("Loading merges…")
                .into_any_element();
        };
        let items = merge_items(state, self.merge_report.read(cx), cx);
        if items.is_empty() {
            return div()
                .id("merge-empty")
                .test_support()
                .p(px(SPACE_3))
                .text_color(rgb(MUTED))
                .child("Nothing to merge")
                .into_any_element();
        }
        div()
            .id("merge-panel")
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("merge-queue")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .children(items.into_iter().map(|task| {
                        let id = task.id.clone();
                        let watch_id = id.clone();
                        let log = task.merge.as_ref().and_then(|record| record.log.clone());
                        let active = self.selected == id;
                        let (status, color) = merge_state(state, task);
                        let status =
                            crate::short_text::clip(&status, crate::short_text::Limit::Row);
                        let row =
                            Button::new(SharedString::from(format!("merge-row-{id}")))
                                .ghost()
                                .rounded_none()
                                .flex_1()
                                .h(px(ROW * 2.))
                                .min_w_0()
                                .justify_start()
                                .text_size(px(UI_TEXT))
                                .text_color(rgb(TEXT))
                                .px(px(SPACE_2))
                                .gap(px(SPACE_2))
                                .bg(transparent_black())
                                .accessibility_label(format!(
                                    "{}, {}, {status}",
                                    crate::workspaces::workspace_name(task),
                                    task.title
                                ))
                                .tooltip(workspace_tooltip(task, Activity::Quiet))
                                .children(
                                    task.workspace_status
                                        .glyph()
                                        .is_empty()
                                        .then(|| specs_panel::task_status(task, PANEL)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .items_start()
                                        .child(
                                            truncated(
                                                crate::workspaces::workspace_name(task).to_owned(),
                                            )
                                            .font_weight(FontWeight::MEDIUM)
                                            .line_height(px(BODY_LINE_HEIGHT)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .min_w_0()
                                                .w_full()
                                                .gap(px(SPACE_1))
                                                .text_size(px(SMALL_TEXT))
                                                .line_height(px(18.))
                                                .text_color(rgb(MUTED))
                                                .child(
                                                    Button::new(SharedString::from(format!(
                                                        "merge-status-{id}"
                                                    )))
                                                    .ghost()
                                                    .h(px(18.))
                                                    .px_0()
                                                    .bg(transparent_black())
                                                    .accessibility_label(status.to_owned())
                                                    .tooltip(task.workspace_status.short_name())
                                                    .flex_1()
                                                    .justify_start()
                                                    .min_w_0()
                                                    .max_w_full()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .text_color(rgb(color))
                                                    .label(status.to_owned())
                                                    .on_click(cx.listener(
                                                        move |view, _, window, cx| {
                                                            cx.stop_propagation();
                                                            view.open_check_workspace(
                                                                &watch_id,
                                                                log.as_deref(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                                ),
                                        ),
                                )
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.select(&id, window, cx)
                                }))
                                .into_any_element();
                        self.merge_report.update(cx, |report, cx| {
                            report.merge_row(
                                task,
                                task.workspace_status.merge_available(),
                                active,
                                row,
                                cx,
                            )
                        })
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};

    struct Host(Entity<Project>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(view.inspector_tabs(cx))
                    .child(div().flex_1().min_h_0().child(view.merges(cx)))
            })
        }
    }

    fn work(id: &str, phase: &str) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            title: format!("{id} work"),
            phase: phase.into(),
            workspace_status: crate::workspace_status::WorkspaceStatus::new(if phase == "done" {
                "ready"
            } else {
                phase
            }),
            worktree: Some("/fixture".into()),
            branch: Some(format!("treadle/{id}")),
            progress: daemon::Progress {
                done: usize::from(phase == "done"),
                total: 1,
            },
            steps: vec![daemon::Step {
                id: "1".into(),
                title: "Work".into(),
                status: "pending".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn when_ready_authorization_keeps_work_review_and_fixing_visible_on_every_surface() {
        for phase in ["working", "reviewing", "fixing"] {
            let mut task = work("auto", phase);
            task.merge = Some(daemon::MergeRecord {
                queued: true,
                ..Default::default()
            });
            task.workspace_status
                .detail
                .push_str(" Merges automatically when ready");
            let state = super::super::test_support::state(vec![], vec![task]);
            let task = state.workspace("auto").unwrap();
            assert_eq!(merge_state(&state, task).0, task.workspace_status.name);
            assert_eq!(task.workspace_status.merge.position, None);
            assert!(workspace_description(task).contains(&task.workspace_status.name));
            assert_eq!(workspace_tooltip(task, Activity::Working), "auto (auto)");
            assert!(
                crate::workspaces::agent_hint(task)
                    .ends_with(&crate::workspaces::agent_presentation(task).name)
            );
        }
    }

    #[test]
    fn every_merge_row_uses_the_daemon_name_and_colour_even_when_legacy_fields_disagree() {
        for definition in crate::workspace_status::DEFINITIONS {
            let mut task = work("phase", "done");
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new(definition.key);
            let state = super::super::test_support::state(vec![], vec![task]);
            let task = state.workspace("phase").unwrap();
            assert_eq!(
                merge_state(&state, task),
                (definition.name.to_owned(), task.workspace_status.color())
            );
            assert_eq!(workspace_tooltip(task, Activity::Quiet), "phase (phase)");
            assert!(workspace_description(task).contains(task.workspace_status.short_name()));
            assert!(
                crate::workspaces::agent_hint(task)
                    .ends_with(&crate::workspaces::agent_presentation(task).name)
            );
        }
    }

    fn waiting(id: &str, blocker: &str) -> TaskInfo {
        use crate::workspace_status::{Gate, MergeStatus, Overlays, Work, display};
        let mut task = work(id, "done");
        task.workspace_status = display(
            Gate::Queued,
            &Work::default(),
            &Overlays::default(),
            &MergeStatus::new("queued", Some(1)).waiting(blocker),
        );
        task
    }

    #[gpui_kit::test]
    fn a_blocked_queued_merge_row_reads_waiting_with_its_first_blocker(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let blocker = "Default has uncommitted changes: docs/decisions.md, pnpm-lock.yaml";
        let window = cx.open_window(size(px(380.), px(400.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(super::super::test_support::state(
                    vec![],
                    vec![waiting("blocked", blocker)],
                ));
                view.inspector_tab = InspectorTab::Merge;
                view
            });
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Host(view)
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let line = format!("Waiting: {blocker}");
            assert_eq!(
                window.find("merge-status-blocked").label(),
                Some(line.as_str())
            );
            assert_eq!(
                window.find("merge-row-blocked").label(),
                Some(format!("blocked, blocked work, {line}").as_str())
            );
            assert!(
                window.find("merge-status-blocked").bounds().right()
                    <= window.find("merge-row-blocked").bounds().right()
            );
        })
        .unwrap();
        let state = super::super::test_support::state(vec![], vec![waiting("blocked", blocker)]);
        let task = state.workspace("blocked").unwrap();
        assert_eq!(task.workspace_status.short_name(), "Waiting");
        assert_eq!(
            merge_state(&state, task),
            (format!("Waiting: {blocker}"), task.workspace_status.color())
        );
        let mut clear = waiting("clear", blocker);
        clear.workspace_status = crate::workspace_status::display(
            crate::workspace_status::Gate::Queued,
            &Default::default(),
            &Default::default(),
            &crate::workspace_status::MergeStatus::new("queued", Some(1)),
        );
        assert_eq!(merge_state(&state, &clear).0, "Queued #1");
    }

    #[gpui_kit::test]
    fn merge_list_orders_queue_before_ready_and_working_and_has_no_summary(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(380.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let mut held = work("held", "done");
                held.workspace_status =
                    crate::workspace_status::WorkspaceStatus::new("check_failed");
                held.merge = Some(daemon::MergeRecord {
                    held: true,
                    state: "check_failed".into(),
                    ..Default::default()
                });
                let mut draft = work("draft", "working");
                draft.status = "draft".into();
                let mut guest = work("guest", "working");
                guest.workspace = Some("working".into());
                let mut settled = work("settled", "done");
                settled.settled = true;
                let blocked = work("blocked", "review_blocked");
                let mut working = work("working", "working");
                working.workspace_status.merge =
                    crate::workspace_status::MergeStatus::new("armed", None);
                working.merge = Some(daemon::MergeRecord {
                    queued: true,
                    changed_files: vec!["app/src/ui/specs/specs_panel.rs".into()],
                    ..Default::default()
                });
                working
                    .workspace_status
                    .detail
                    .push_str(" Merges automatically when ready");
                view.state = Some(super::super::test_support::state(
                    vec![],
                    vec![
                        working,
                        held,
                        work("changes", "changes"),
                        blocked,
                        work("ready", "done"),
                        work("q2", "working"),
                        work("q1", "working"),
                        work("checking", "checking"),
                        draft,
                        guest,
                        settled,
                        TaskInfo {
                            id: "empty".into(),
                            ..Default::default()
                        },
                    ],
                ));
                for (index, id) in ["q1", "q2"].into_iter().enumerate() {
                    let task = view
                        .state
                        .as_mut()
                        .unwrap()
                        .tasks
                        .iter_mut()
                        .find(|task| task.id == id)
                        .unwrap();
                    task.workspace_status =
                        crate::workspace_status::WorkspaceStatus::new("merge_queued");
                    task.workspace_status.merge.position = Some(index + 1);
                    task.workspace_status.name = format!("Queued #{}", index + 1);
                }
                view.inspector_tab = InspectorTab::Merge;
                view
            });
            project = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Host(view)
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        let project = project.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let view = project.read(cx);
            let state = view.state.as_ref().unwrap();
            assert_eq!(
                merge_items(state, view.merge_report.read(cx), cx)
                    .iter()
                    .map(|task| task.id.as_str())
                    .collect::<Vec<_>>(),
                [
                    "held", "q1", "q2", "ready", "working", "changes", "blocked", "checking"
                ]
            );
            assert!(
                !state
                    .workspace("checking")
                    .unwrap()
                    .workspace_status
                    .merge_pending()
            );
            assert!(
                !state
                    .workspace("working")
                    .unwrap()
                    .workspace_status
                    .merge_pending()
            );
            assert!(window.try_find("merge-checking-cancel").is_none());
            assert_eq!(window.find("merge-working-position").label(), Some("Auto"));
            assert_eq!(
                merge_state(state, state.workspace("held").unwrap()),
                ("Checks failed".into(), AMBER)
            );
            assert_eq!(
                merge_state(state, state.workspace("ready").unwrap()),
                ("Ready to merge".into(), GREEN)
            );
            assert_eq!(
                window.find("merge-row-ready").label(),
                Some("ready, ready work, Ready to merge")
            );
            assert!(
                window.find("merge-row-q1").bounds().origin.y
                    < window.find("merge-row-q2").bounds().origin.y
            );
            assert!(window.try_find("merge-summary").is_none());
            assert!(window.try_find("merge-summary-scroll").is_none());
            assert_eq!(window.find("merge-q1-position").label(), Some("#1"));
            assert_eq!(window.find("merge-q2-position").label(), Some("#2"));
            assert_eq!(window.find("merge-status-working").label(), Some("Working"));
            assert!(window.try_find("merge-files-working").is_none());
            assert_eq!(
                state
                    .workspace("working")
                    .unwrap()
                    .merge
                    .as_ref()
                    .unwrap()
                    .changed_files,
                ["app/src/ui/specs/specs_panel.rs"]
            );
            assert_eq!(window.find("merge-working-position").label(), Some("Auto"));
            assert_eq!(
                workspace_tooltip(state.workspace("working").unwrap(), Activity::Working),
                "working (working)"
            );
            assert_eq!(window.find("merge-q1-cancel").label(), Some("Cancel merge"));
            assert_eq!(
                window.find("merge-working-cancel").label(),
                Some("Cancel merge")
            );
            assert!(window.find("merge-working-auto-icon").visible());
            assert!(!window.find("merge-working-cancel-icon").visible());
            assert_eq!(
                window.find("merge-changes-submit").label(),
                Some("Merge when ready")
            );
            assert_eq!(window.find("merge-changes-position").label(), Some("Auto"));
            assert!(window.find("merge-changes-auto-icon").visible());
            for id in [
                "merge-working-cancel",
                "merge-changes-submit",
                "merge-q1-cancel",
            ] {
                assert_eq!(window.find(id).bounds().size.height, px(CONTROL));
            }
            let armed = window.find("merge-working-cancel").bounds();
            let scale = window.scale_factor();
            assert!(window.painted_quads().iter().any(|quad| {
                quad.background.as_solid() == Some(rgb(SELECTED).into())
                    && quad.bounds.left().0 == f32::from(armed.left()) * scale
                    && quad.bounds.top().0 == f32::from(armed.top()) * scale
                    && quad.bounds.size.width.0 == f32::from(armed.size.width) * scale
                    && quad.bounds.size.height.0 == f32::from(armed.size.height) * scale
            }));
            window.hover("merge-working-position", cx);
            window.render_frame(cx);
            assert!(window.find("merge-working-position").visible());
            assert!(!window.find("merge-working-auto-icon").visible());
            assert!(window.find("merge-working-cancel-icon").visible());
            assert_eq!(window.find("merge-working-cancel").bounds(), armed);
            for target in ["merge-row-q1", "merge-status-q1", "merge-q1-cancel"] {
                window.hover(target, cx);
                window.render_frame(cx);
                let bounds = window.find("merge-surface-q1").bounds();
                let scale = window.scale_factor();
                let fill = gpui_kit::Hsla::from(rgb(HOVER));
                assert!(
                    window.painted_quads().iter().any(|quad| {
                        quad.background.as_solid() == Some(fill)
                            && quad.bounds.left().0 == f32::from(bounds.left()) * scale
                            && quad.bounds.top().0 == f32::from(bounds.top()) * scale
                            && quad.bounds.size.width.0 == f32::from(bounds.size.width) * scale
                            && quad.bounds.size.height.0 == f32::from(bounds.size.height) * scale
                    }),
                    "{target} must highlight the whole merge surface"
                );
            }
            assert!(!window.find("merge-q1-position").visible());
            window.click("merge-row-q1", cx);
            window.render_frame(cx);
            assert_eq!(project.read(cx).selected, "q1");
            for target in ["merge-row-q1", "merge-status-q1", "merge-q1-cancel"] {
                window.hover(target, cx);
                window.render_frame(cx);
                let bounds = window.find("merge-surface-q1").bounds();
                let scale = window.scale_factor();
                let fills: Vec<_> = window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| {
                        quad.background.as_solid().is_some_and(|fill| fill.a > 0.)
                            && quad.bounds.left().0 == f32::from(bounds.left()) * scale
                            && quad.bounds.top().0 == f32::from(bounds.top()) * scale
                            && quad.bounds.size.width.0 == f32::from(bounds.size.width) * scale
                            && quad.bounds.size.height.0 == f32::from(bounds.size.height) * scale
                    })
                    .collect();
                assert_eq!(fills.len(), 1, "one selected outer surface over {target}");
                assert_eq!(
                    fills[0].background.as_solid(),
                    Some(gpui_kit::Hsla::from(rgb(SELECTED))),
                    "selected rows retain SELECTED over {target}"
                );
            }
            assert_eq!(
                window.find("merge-status-changes").label(),
                Some("Changes requested")
            );
            assert_eq!(
                window.find("merge-status-blocked").label(),
                Some("Review blocked")
            );
            assert!(
                window.find("merge-status-blocked").bounds().right()
                    <= window.find("merge-row-blocked").bounds().right()
            );
            let selected = project.read(cx).selected.clone();
            window.click("merge-ready-submit", cx);
            assert_eq!(project.read(cx).selected, selected);
            window.click("merge-working-cancel", cx);
            assert_eq!(project.read(cx).selected, selected);
            window.click("merge-ready-options", cx);
            assert_eq!(project.read(cx).selected, selected);
            window.key_down("escape", false, cx);
            window.click("merge-row-blocked", cx);
            window.render_frame(cx);
            assert_eq!(project.read(cx).selected, "blocked");
            let surface = window.find("merge-surface-blocked").bounds();
            assert_eq!(surface.size.width, px(380.));
            assert_eq!(
                surface.right(),
                window.find("merge-blocked-submit").bounds().right() + px(SPACE_2)
            );
            window.click("merge-row-working", cx);
            assert_eq!(project.read(cx).selected, "working");
            assert_eq!(project.read(cx).inspector_tab, InspectorTab::Merge);
            project.update(cx, |view, cx| {
                let task = view
                    .state
                    .as_mut()
                    .unwrap()
                    .workspace_mut("working")
                    .unwrap();
                task.shells.push(daemon::ShellInfo {
                    id: "working.1".into(),
                    task: "working".into(),
                    title: "Check".into(),
                    check: Some(daemon::CheckShell { passed: None }),
                    running: true,
                    run_generation: 1,
                    ..Default::default()
                });
                task.workspace_status = crate::workspace_status::WorkspaceStatus::new("merging");
                task.workspace_status.name = "Checking · cargo test --offline (1 of 2) · 3m".into();
                view.sync_workspace_ui(cx);
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("merge-status-working").label(),
                Some("Checking · cargo test --offline (1 of 2) · 3m")
            );
            window.click("merge-status-working", cx);
            assert_eq!(
                project.read(cx).tabs["working"].selected.as_deref(),
                Some("working.1")
            );
            project.update(cx, |view, cx| {
                view.state.as_mut().unwrap().tasks.clear();
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.find("merge-empty").visible());
        })
        .unwrap();
    }
}
