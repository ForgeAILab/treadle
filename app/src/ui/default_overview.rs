//! Default's pinned Overview: the project's status from Home's summary, the
//! drafts waiting for approval, with Default's cards below it.

use super::*;
use crate::short_text::{Limit, clip};
use crate::ui::project_window::home::{focused, summary};

impl Project {
    pub(super) fn default_overview(
        &self,
        state: &State,
        caption: String,
        actions: AnyElement,
        hints: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut status = summary::Summary::new(state, None);
        // Default's own agents show their state on their tabs.
        status.needs.retain(|need| need.workspace != "root");
        status
            .needs
            .sort_by(|a, b| (a.since, &a.source).cmp(&(b.since, &b.source)));
        div()
            .id("default-overview")
            .role(Role::Group)
            .aria_label(format!("Overview: {caption}"))
            .size_full()
            .min_w_0()
            .min_h_0()
            .p(px(SPACE_3 * 2.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(EMPTY_MAX_WIDTH))
                    .min_w_0()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(SPACE_3 * 2.))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_1))
                            .child(
                                muted(caption.clone())
                                    .id("overview-caption")
                                    .role(Role::Label)
                                    .aria_label(caption)
                                    .w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis(),
                            )
                            .child(
                                muted(status.counts())
                                    .id("overview-counts")
                                    .test_support()
                                    .role(Role::Label)
                                    .aria_label(status.counts()),
                            ),
                    )
                    .child(self.overview_needs(&status.needs, cx))
                    .children(self.overview_drafts(state, cx))
                    .child(self.overview_workspaces(state, cx))
                    .child(actions)
                    .child(hints),
            )
            .into_any_element()
    }

    fn overview_needs(&self, needs: &[summary::Need], cx: &mut Context<Self>) -> Div {
        let list = section("Needs you");
        if needs.is_empty() {
            return list.child(muted("Nothing needs you."));
        }
        list.children(needs.iter().map(|need| {
            let source = need.source.clone();
            summary::need_row(format!("overview-need-{source}"), None, need).on_click(cx.listener(
                move |view, _, window, cx| {
                    view.open_workspace_for_need(&source, window, cx);
                },
            ))
        }))
    }

    fn overview_workspaces(&self, state: &State, cx: &mut Context<Self>) -> Div {
        let list = section("Workspaces");
        let now = crate::workspace_report::now_ms();
        let open: Vec<_> = state
            .workspaces()
            .filter(|task| {
                task.workspace.is_none()
                    && !task.settled
                    && task.id != "root"
                    && !crate::workspaces::unstarted(task)
            })
            .collect();
        if open.is_empty() {
            return list.child(muted("No other workspaces."));
        }
        list.children(open.into_iter().map(|task| {
            // The same label as the workspace's sidebar row.
            let members = crate::workspaces::agents(state, &task.id);
            let name = clip(
                &super::super::sidebar::workspace_row_label(task, &members),
                Limit::Row,
            );
            let activity = self.tree_activity.workspace(state, &task.id, now);
            let (line, status) = focused::workspace_line(state, task, activity, name.clone(), true);
            let workspace = task.id.clone();
            let agent = super::glance::workspace_agent(state, &task.id);
            let row_id = SharedString::from(format!("overview-workspace-{workspace}"));
            TreeButton::new(row_id.clone())
                .accessibility_label(format!("Open {name}, {}", status.primary_description()))
                .w_full()
                .min_w_0()
                .h(px(ROW))
                .px(px(SPACE_2))
                .border_1()
                .border_color(transparent_black())
                .bg(rgb(PANEL))
                .hover(|s| s.bg(rgb(HOVER)))
                .focus_visible(|s| s.bg(rgb(HOVER)).border_color(rgb(ACCENT)))
                .on_click(
                    cx.listener(move |view, _, window, cx| view.select(&workspace, window, cx)),
                )
                .child(line)
                .map(|row| match agent {
                    Some(agent) => super::glance::trigger(row, row_id, cx.weak_entity(), agent),
                    None => row,
                })
        }))
    }
}

/// Rows shown in To approve before Show all.
const DRAFT_ROWS: usize = 8;

impl Project {
    /// Tasks never dispatched have no workspace yet; each row opens its Spec,
    /// with Approve and dispatch, as a tab in Default. Drafts that can start
    /// lead; drafts waiting for inputs fold into one line.
    fn overview_drafts(&self, state: &State, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ready, waiting): (Vec<_>, Vec<_>) = state
            .workspaces()
            .filter(|task| crate::workspaces::unstarted(task))
            .partition(|task| !task.input_state.unfinished());
        let total = ready.len() + waiting.len();
        if total == 0 {
            return None;
        }
        let list = &self.workspace_ui.drafts;
        let heading = format!("To approve · {total}");
        let shown = if list.all {
            ready.len()
        } else {
            ready.len().min(DRAFT_ROWS)
        };
        let mut section = div()
            .id("overview-drafts")
            .test_support()
            .role(Role::Group)
            .aria_label(heading.clone())
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(section_heading(heading))
            .children(
                ready[..shown]
                    .iter()
                    .map(|task| self.draft_row(state, task, cx)),
            );
        if ready.len() > DRAFT_ROWS && !list.all {
            section = section.child(
                Button::new("overview-drafts-show-all")
                    .ghost()
                    .label(format!("Show all {}", ready.len()))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.workspace_ui.drafts.all = true;
                        cx.notify();
                    })),
            );
        }
        if !waiting.is_empty() {
            let open = list.waiting_open;
            let label = format!("Waiting for inputs · {}", waiting.len());
            section = section.child(
                TreeButton::new("overview-drafts-waiting")
                    .accessibility_label(format!(
                        "{label}, {}",
                        if open { "expanded" } else { "collapsed" }
                    ))
                    .w_full()
                    .min_w_0()
                    .h(px(ROW))
                    .px(px(SPACE_2))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .on_click(cx.listener(|view, _, _, cx| {
                        let list = &mut view.workspace_ui.drafts;
                        list.waiting_open = !list.waiting_open;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .text_color(rgb(MUTED))
                            .child(icon(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            }))
                            .child(label),
                    ),
            );
            if open {
                section =
                    section.children(waiting.iter().map(|task| self.draft_row(state, task, cx)));
            }
        }
        Some(section.into_any_element())
    }

    /// One draft: the agent icon (no branch yet), the name, and at the right
    /// edge its module · steps · input, then Archive on hover.
    fn draft_row(&self, state: &State, task: &TaskInfo, cx: &mut Context<Self>) -> AnyElement {
        let name = clip(&crate::workspaces::workspace_name(task), Limit::Row);
        let detail = draft_detail(state, task);
        let id = task.id.clone();
        let list = &self.workspace_ui.drafts;
        let archiving = list.archiving.contains(&id);
        let error = list
            .errors
            .get(&id)
            .cloned()
            .or_else(|| match &task.input_state {
                crate::plan_expansion::spec_input::SpecInputState::Blocked { reason } => {
                    Some(reason.clone())
                }
                _ => None,
            });
        let group = SharedString::from(format!("overview-draft-row-{id}"));
        let open = id.clone();
        let archive = id.clone();
        div()
            .group(group.clone())
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .bg(rgb(PANEL))
            .hover(|s| s.bg(rgb(HOVER)))
            .child(
                TreeButton::new(SharedString::from(format!("overview-draft-{id}")))
                    .accessibility_label(format!("Open the spec for {name}, {detail}"))
                    .flex_1()
                    .min_w_0()
                    .h(px(ROW))
                    .px(px(SPACE_2))
                    .border_1()
                    .border_color(transparent_black())
                    .focus_visible(|s| s.bg(rgb(HOVER)).border_color(rgb(ACCENT)))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.open_draft_spec(&open, window, cx)
                    }))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(MUTED))
                                    .child(crate::workspaces::agent_icon(task.agent.as_deref())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(rgb(MUTED))
                                    .whitespace_nowrap()
                                    .child(clip(&detail, Limit::Row)),
                            )
                            .children(error.map(|error| {
                                crate::ui::kit::ErrorMark::new(
                                    SharedString::from(format!("overview-draft-error-{id}")),
                                    error,
                                )
                            })),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .opacity(if archiving { 1. } else { 0. })
                    .group_hover(group, |style| style.opacity(1.))
                    .child(
                        Button::new(SharedString::from(format!("overview-draft-archive-{id}")))
                            .ghost()
                            .w(px(CONTROL))
                            .h(px(CONTROL))
                            .icon(icon(IconName::Archive))
                            .accessibility_label(format!("Archive {name}"))
                            .tooltip("Archive this proposal")
                            .disabled(archiving)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.archive_draft(archive.clone(), cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    /// Moves a draft's spec to the archive; the daemon drops the task.
    fn archive_draft(&mut self, id: String, cx: &mut Context<Self>) {
        let list = &mut self.workspace_ui.drafts;
        if !list.archiving.insert(id.clone()) {
            return;
        }
        list.errors.remove(&id);
        let endpoint = self.endpoint.clone();
        let task = id.clone();
        let updates = crate::settings::background(move || {
            daemon::request_json::<serde_json::Value>(
                &endpoint,
                "POST",
                &format!("/api/tasks/{}/spec/archive", daemon::path_segment(&task)),
                Some(serde_json::json!({})),
            )
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    let list = &mut view.workspace_ui.drafts;
                    list.archiving.remove(&id);
                    match result {
                        Ok(_) => {
                            if let Some(state) = view.state.as_mut() {
                                state.tasks.retain(|task| task.id != id);
                            }
                        }
                        Err(error) => {
                            list.errors.insert(id, clip(&error, Limit::Notification));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_draft_spec(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self
            .state
            .as_ref()
            .and_then(|state| state.workspace(id))
            .cloned()
        else {
            return;
        };
        let tab = self
            .tabs
            .entry("root".into())
            .or_default()
            .open_draft_spec(&task);
        self.sync_spec_tabs(cx);
        self.sync_panes(cx);
        self.select_tab(&tab, window, cx);
    }
}

/// Module · steps, and the input a draft waits for.
fn draft_detail(state: &State, task: &TaskInfo) -> String {
    let mut parts = Vec::new();
    if let Some(module) = state
        .modules
        .iter()
        .find(|module| module.id == task.module)
        .map(|module| module.title.clone())
        .filter(|title| !title.is_empty())
    {
        parts.push(module);
    }
    match task.progress.total {
        0 => {}
        1 => parts.push("1 step".into()),
        steps => parts.push(format!("{steps} steps")),
    }
    if let crate::plan_expansion::spec_input::SpecInputState::Waiting { name } = &task.input_state {
        parts.push(format!("after {name}"));
    }
    parts.join(" · ")
}

fn section(title: &'static str) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_2))
        .child(section_heading(title))
}

fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .whitespace_normal()
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_status::WorkspaceStatus;
    use core::prelude::v1::test;
    use gpui_kit::{base::Root, test::TestWindowExt as _};

    fn workspace(id: &str, key: &str) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            title: format!("Work {id}"),
            status: "idle".into(),
            worktree: Some(format!("/fixture/{id}")),
            workspace_status: WorkspaceStatus::new(key),
            ..Default::default()
        }
    }

    fn waiting(id: &str, blocker: &str) -> TaskInfo {
        use crate::workspace_status::{Gate, MergeStatus, Overlays, Work, display};
        let mut task = workspace(id, "merge_queued");
        task.workspace_status = display(
            Gate::Queued,
            &Work::default(),
            &Overlays::default(),
            &MergeStatus::new("queued", Some(1)).waiting(blocker),
        );
        task
    }

    fn asking(id: &str, since: u64) -> TaskInfo {
        TaskInfo {
            need_id: Some(format!("question:{id}")),
            need_since: Some(since),
            ..workspace(id, "waiting")
        }
    }

    #[gpui_kit::test]
    fn overview_lists_needs_oldest_first_and_open_workspaces_above_defaults_cards(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0
                    .update(cx, |view, cx| view.empty_workspace("root", px(700.), cx))
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = saved.clone();
        let window = cx.open_window(size(px(700.), px(1200.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut project = Project::new(endpoint, None, None, window, cx);
                let mut settled = asking("gone", 1);
                settled.settled = true;
                let mut state = crate::ui::test_support::state(
                    vec![],
                    vec![
                        asking("new", 30),
                        workspace("busy", "working"),
                        asking("old", 10),
                        settled,
                        waiting("held", "Default has uncommitted changes: notes.txt"),
                    ],
                );
                state.root.need_id = Some("question:root".into());
                state.root.need_since = Some(5);
                project.state = Some(state);
                project
            });
            captured.replace(Some(project.clone()));
            Root::new(cx.new(|_| Host(project)), window, cx)
        });
        let project = saved.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("overview-counts").label(),
                Some("0 working · 2 needs you · 0 ready to merge")
            );
            let old = window.find("overview-need-old").bounds();
            let new = window.find("overview-need-new").bounds();
            assert!(old.top() < new.top(), "oldest need first");
            assert!(window.try_find("overview-need-root").is_none());
            assert!(window.try_find("overview-need-gone").is_none());
            assert!(
                window
                    .find("overview-need-old")
                    .label()
                    .is_some_and(|label| label.starts_with("Work old, ")),
                "inside a project the need names its workspace, not the project"
            );
            assert_eq!(
                window.find("overview-workspace-held").label(),
                Some("Open Work held, Waiting: Default has uncommitted changes: notes.txt"),
                "the Overview row carries the merge's first blocker"
            );
            for id in ["new", "busy", "old", "held"] {
                let row = window.find(SharedString::from(format!("overview-workspace-{id}")));
                assert!(row.visible());
                assert!(row.bounds().top() > new.bottom());
                assert!(row.bounds().bottom() < window.find("empty-new-workspace").bounds().top());
            }
            assert!(window.try_find("overview-workspace-root").is_none());
            assert!(window.try_find("overview-workspace-gone").is_none());
            assert!(window.find("empty-choose-project-agent").visible());
            window.click("overview-workspace-busy", cx);
        })
        .unwrap();
        cx.run_until_parked();
        project.read_with(cx, |view, _| assert_eq!(view.selected, "busy"));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("overview-need-new", cx);
        })
        .unwrap();
        cx.run_until_parked();
        project.read_with(cx, |view, _| assert_eq!(view.selected, "new"));
    }
    #[gpui_kit::test]
    fn drafts_wait_under_to_approve_and_open_their_spec_in_default(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::plan_expansion::spec_input::SpecInputState;
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0
                    .update(cx, |view, cx| view.empty_workspace("root", px(700.), cx))
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let draft = |id: &str, steps: usize| {
            let mut task = workspace(id, "draft");
            task.status = "draft".into();
            task.worktree = None;
            task.module = "fog".into();
            task.spec_file = Some(format!(".treadle/tasks/{id}.md"));
            task.progress.total = steps;
            task
        };
        let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = saved.clone();
        let window = cx.open_window(size(px(700.), px(1200.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut project = Project::new(endpoint, None, None, window, cx);
                let mut waiting = draft("departure", 3);
                waiting.input_state = SpecInputState::Waiting {
                    name: "Vehicle arrival".into(),
                };
                let mut state = crate::ui::test_support::state(
                    vec![Module {
                        id: "fog".into(),
                        title: "Fog of war".into(),
                        ..Default::default()
                    }],
                    [
                        asking("new", 30),
                        draft("fog-view", 5),
                        workspace("busy", "working"),
                        waiting,
                    ]
                    .into_iter()
                    .chain((1..=9).map(|n| draft(&format!("idea-{n}"), 1)))
                    .collect(),
                );
                state.root.status = "idle".into();
                project.state = Some(state);
                project.sync_workspace_ui(cx);
                project
            });
            captured.replace(Some(project.clone()));
            Root::new(cx.new(|_| Host(project)), window, cx)
        });
        let project = saved.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("overview-drafts").label(),
                Some("To approve · 11")
            );
            assert_eq!(
                window.find("overview-draft-fog-view").label(),
                Some("Open the spec for Work fog-view, Fog of war · 5 steps")
            );
            // Ten can start: eight show, then Show all; the waiting one folds.
            assert!(window.try_find("overview-draft-idea-7").is_some());
            assert!(window.try_find("overview-draft-idea-8").is_none());
            assert_eq!(
                window.find("overview-drafts-show-all").label(),
                Some("Show all 10")
            );
            assert!(window.try_find("overview-draft-departure").is_none());
            assert_eq!(
                window.find("overview-drafts-waiting").label(),
                Some("Waiting for inputs · 1, collapsed")
            );
            let drafts = window.find("overview-drafts").bounds();
            assert!(window.find("overview-need-new").bounds().bottom() < drafts.top());
            assert!(drafts.bottom() < window.find("overview-workspace-busy").bounds().top());
            for id in ["fog-view", "departure"] {
                assert!(
                    window
                        .try_find(SharedString::from(format!("overview-workspace-{id}")))
                        .is_none(),
                    "a draft is not a workspace yet"
                );
            }
            window.click("overview-drafts-show-all", cx);
            window.click("overview-drafts-waiting", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("overview-draft-idea-9").is_some());
            assert!(window.try_find("overview-drafts-show-all").is_none());
            assert_eq!(
                window.find("overview-draft-departure").label(),
                Some(
                    "Open the spec for Work departure, Fog of war · 3 steps · after Vehicle arrival"
                )
            );
            assert!(
                window.find("overview-draft-departure").bounds().top()
                    > window.find("overview-drafts-waiting").bounds().bottom(),
                "waiting drafts list under their fold"
            );
            assert_eq!(
                window.find("overview-draft-archive-idea-1").label(),
                Some("Archive Work idea-1")
            );
            window.click("overview-draft-archive-idea-1", cx);
        })
        .unwrap();
        project.read_with(cx, |view, _| {
            assert!(view.workspace_ui.drafts.archiving.contains("idea-1"));
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("overview-draft-fog-view", cx);
        })
        .unwrap();
        cx.run_until_parked();
        project.read_with(cx, |view, _| {
            assert_eq!(view.selected, "root");
            assert_eq!(view.panes.active().unwrap().id, "draft-spec:fog-view");
            assert!(view.spec_tabs.contains_key("draft-spec:fog-view"));
            assert!(
                view.tabs["fog-view"].get("draft-spec:fog-view").is_none(),
                "the copy belongs to Default"
            );
        });
    }
}
