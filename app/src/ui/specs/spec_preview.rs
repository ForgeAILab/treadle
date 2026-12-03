//! Shared Markdown body for structural and task Spec tabs.

use super::*;
use crate::plan_expansion::spec_input::SpecInputState;
use crate::workspaces;
use crate::{
    settings::background,
    short_text::{Limit, clip},
};
use daemon::SpecDocument as Document;
use gpui_kit::base::TextView;
use std::path::{Path, PathBuf};

pub(super) struct Dispatched(pub TaskInfo);
impl EventEmitter<Dispatched> for SpecTab {}

pub(super) struct SpecTab {
    endpoint: Endpoint,
    node: Module,
    task: Option<String>,
    metadata: Option<String>,
    inputs: Vec<String>,
    input_state: SpecInputState,
    dispatchable: bool,
    pending: bool,
    accepted: bool,
    dispatch_error: Option<String>,
    repo: String,
    document: Option<Document>,
    error: Option<String>,
    generation: u64,
    scroll: ScrollHandle,
    pub(super) focus: FocusHandle,
}

impl SpecTab {
    fn new(
        endpoint: Endpoint,
        node: Module,
        task: Option<&TaskInfo>,
        repo: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            endpoint,
            node,
            dispatchable: task.is_some(),
            metadata: task.and_then(|task| Self::task_metadata(task, &task.input_task_ids)),
            inputs: task
                .map(|task| task.input_task_ids.clone())
                .unwrap_or_default(),
            input_state: task
                .map(|task| task.input_state.clone())
                .unwrap_or_default(),
            task: task.map(|task| task.id.clone()),
            pending: false,
            accepted: false,
            dispatch_error: None,
            repo,
            document: None,
            error: None,
            generation: 0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        view.fetch(cx);
        view
    }

    fn task_metadata(task: &TaskInfo, inputs: &[String]) -> Option<String> {
        let mut parts = Vec::new();
        if !task.module.trim().is_empty() {
            parts.push(clip(&task.module, Limit::Row));
        }
        if let Some(profile) = task.profile.as_deref().filter(|s| !s.trim().is_empty()) {
            parts.push(clip(profile, Limit::Row));
        }
        if !task.steps.is_empty() {
            let count = task.steps.len();
            parts.push(format!(
                "{count} {}",
                if count == 1 { "step" } else { "steps" }
            ));
        }
        if !inputs.is_empty() {
            parts.push(clip(&format!("after {}", inputs.join(", ")), Limit::Row));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    fn input_names(task: &TaskInfo, state: &State) -> Vec<String> {
        let mut names: Vec<_> = task
            .input_task_ids
            .iter()
            .map(|id| {
                state
                    .tasks
                    .iter()
                    .find(|input| &input.id == id)
                    .map(|input| workspaces::workspace_name(input).to_owned())
                    .unwrap_or_else(|| id.clone())
            })
            .collect();
        if names.is_empty()
            && let SpecInputState::Waiting { name } = &task.input_state
        {
            names.push(name.clone());
        }
        names
    }

    fn action_label(&self) -> &'static str {
        let draft = self
            .document
            .as_ref()
            .is_some_and(|doc| doc.status.as_deref() == Some("draft"));
        if self.pending {
            if draft && self.input_state.unfinished() {
                "Approving…"
            } else {
                "Dispatching…"
            }
        } else if draft {
            if self.input_state.unfinished() {
                "Approve"
            } else {
                "Approve and dispatch"
            }
        } else {
            "Dispatch"
        }
    }

    pub(super) fn structural_id(&self) -> Option<&str> {
        self.task.is_none().then_some(self.node.id.as_str())
    }

    pub(super) fn title(&self) -> String {
        clip(
            self.document
                .as_ref()
                .map_or(&self.node.title, |doc| &doc.title),
            Limit::Row,
        )
    }

    pub(super) fn path(&self) -> PathBuf {
        Path::new(&self.repo).join(
            self.document
                .as_ref()
                .map_or(self.node.path.as_deref().unwrap_or_default(), |doc| {
                    doc.path.as_str()
                }),
        )
    }

    fn dispatch(&mut self, cx: &mut Context<Self>) {
        if !self.dispatchable || self.pending || self.document.is_none() {
            return;
        }
        let Some(task) = self.task.clone() else {
            return;
        };
        self.pending = true;
        self.dispatch_error = None;
        let endpoint = self.endpoint.clone();
        let manual = self
            .document
            .as_ref()
            .is_some_and(|doc| doc.status.as_deref() != Some("draft"))
            && self.input_state.unfinished();
        let updates = background(move || {
            if manual {
                daemon::request_json(
                    &endpoint,
                    "POST",
                    &format!("/api/tasks/{}/dispatch", daemon::path_segment(&task)),
                    Some(serde_json::json!({})),
                )
            } else {
                daemon::approve_task_spec(&endpoint, &task)
            }
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.dispatch_result(result, cx);
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn dispatch_result(&mut self, result: Result<TaskInfo, String>, cx: &mut Context<Self>) {
        self.pending = false;
        match result {
            Ok(task) => {
                self.dispatchable = WorkspaceTabs::spec_pending(&task);
                self.accepted = !self.dispatchable;
                self.input_state = task.input_state.clone();
                self.dispatch_error = None;
                if let Some(doc) = &mut self.document {
                    doc.status = Some("active".into());
                }
                cx.emit(Dispatched(task));
            }
            Err(error) => self.dispatch_error = Some(clip(&error, Limit::Notification)),
        }
        cx.notify();
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let id = self.node.id.clone();
        let endpoint = self.endpoint.clone();
        let task = self.task.clone();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.document = None;
        self.error = None;
        let updates = background(move || {
            if let Some(task) = task {
                return daemon::task_spec(&endpoint, &task);
            }
            daemon::request_json::<Document>(
                &endpoint,
                "GET",
                &format!("/api/specs/{}", daemon::path_segment(&id)),
                None,
            )
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.generation != generation {
                        return;
                    }
                    match result {
                        Ok(document) => view.document = Some(document),
                        Err(error) => view.error = Some(clip(&error, Limit::Notification)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

impl Project {
    pub(super) fn sync_spec_tabs(&mut self, cx: &mut Context<Self>) {
        self.spec_tabs
            .retain(|id, _| self.tabs.values().any(|tabs| tabs.get(id).is_some()));
        let Some(state) = self.state.clone() else {
            return;
        };
        // A task's own Spec tab, and Default's copy from its To approve list.
        let specs = state.workspaces().flat_map(|task| {
            [
                WorkspaceTabs::task_spec_id(&task.id),
                WorkspaceTabs::draft_spec_id(&task.id),
            ]
            .map(|id| (task, id))
        });
        for (task, id) in specs {
            if !self.tabs.values().any(|tabs| tabs.get(&id).is_some()) {
                continue;
            }
            if !self.spec_tabs.contains_key(&id) {
                let node = Module {
                    id: task.id.clone(),
                    title: task.title.clone(),
                    path: task.spec_file.clone(),
                    ..Default::default()
                };
                let spec = cx.new(|cx| {
                    SpecTab::new(
                        self.endpoint.clone(),
                        node,
                        Some(task),
                        state.repo.clone(),
                        cx,
                    )
                });
                cx.observe(&spec, |_, _, cx| cx.notify()).detach();
                cx.subscribe(&spec, |view, _, event: &Dispatched, cx| {
                    if WorkspaceTabs::spec_pending(&event.0) {
                        if let Some(task) = view
                            .state
                            .as_mut()
                            .and_then(|state| state.workspace_mut(&event.0.id))
                        {
                            *task = event.0.clone();
                        }
                        view.sync_spec_tabs(cx);
                        cx.notify();
                    } else {
                        view.spec_dispatched(event.0.clone(), cx)
                    }
                })
                .detach();
                self.spec_tabs.insert(id.clone(), spec);
            }
            self.spec_tabs[&id].update(cx, |view, cx| {
                let dispatchable = WorkspaceTabs::spec_pending(task) && !view.accepted;
                let inputs = SpecTab::input_names(task, &state);
                let metadata = SpecTab::task_metadata(task, &inputs);
                let changed = view.dispatchable != dispatchable
                    || view.metadata != metadata
                    || view.inputs != inputs
                    || view.input_state != task.input_state;
                view.dispatchable = dispatchable;
                view.metadata = metadata;
                view.inputs = inputs;
                view.input_state = task.input_state.clone();
                view.node.title = task.title.clone();
                if changed {
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn open_spec_tab(
        &mut self,
        node: Module,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if node.path.is_none() {
            return;
        }
        let Some(state) = &self.state else {
            return;
        };
        let repo = state.repo.clone();
        let workspace = self.selected.clone();
        let id = self.tabs.entry(workspace.clone()).or_default().open_spec(
            &workspace,
            &node.id,
            &node.title,
        );
        if !self.spec_tabs.contains_key(&id) {
            let spec = cx.new(|cx| SpecTab::new(self.endpoint.clone(), node, None, repo, cx));
            cx.observe(&spec, |_, _, cx| cx.notify()).detach();
            self.spec_tabs.insert(id.clone(), spec);
        }
        self.sync_panes(cx);
        self.select_tab(&id, window, cx);
    }
}

impl Render for SpecTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.title();
        let path = self.path();
        let editor_path = path.clone();
        let copy_path = path.clone();
        let reveal_path = path.clone();
        let path_text = self
            .document
            .as_ref()
            .map_or(self.node.path.as_deref().unwrap_or_default(), |doc| {
                doc.path.as_str()
            })
            .to_owned();
        let title = div()
            .id("spec-title")
            .test_support()
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(title.clone())
            .min_w_0()
            .text_ellipsis()
            .when(self.dispatchable, |title| {
                title
                    .text_size(px(PAGE_TITLE_TEXT))
                    .font_weight(PAGE_TITLE_WEIGHT)
            })
            .child(title);
        // A spec that failed to load shows its ⚠ and ↻ after the title.
        let title = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .when(!self.dispatchable, |title| title.flex_1())
            .child(title)
            .children(self.error.clone().map(|error| {
                crate::ui::kit::ErrorMark::new("spec-error", error).retry(
                    "retry-spec",
                    "Retry loading spec",
                    cx.listener(|view, _, _, cx| view.fetch(cx)),
                )
            }));
        let editor = Button::new("open-spec-editor")
            .ghost()
            .label("Open in editor")
            .icon(icon(IconName::ExternalLink))
            .accessibility_label("Open in editor")
            .h(px(CONTROL))
            .px(px(SPACE_2))
            .on_click(move |_, window, cx| {
                crate::file_viewer::path_actions::open_in_editor(editor_path.clone(), window, cx)
            });
        let copy = Button::new("copy-spec-path")
            .ghost()
            .w(px(CONTROL))
            .h(px(CONTROL))
            .icon(icon(IconName::Copy))
            .accessibility_label("Copy path")
            .tooltip("Copy path")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    copy_path.to_string_lossy().into_owned(),
                ));
            });
        let reveal = Button::new("reveal-spec-path")
            .ghost()
            .w(px(CONTROL))
            .h(px(CONTROL))
            .icon(icon(IconName::FolderOpen))
            .accessibility_label("Reveal in Finder")
            .tooltip("Reveal in Finder")
            .on_click(move |_, _, cx| cx.reveal_path(&reveal_path));
        let actions = div()
            .id("spec-path-actions")
            .test_support()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_2));
        let header = div()
            .id("spec-header")
            .test_support()
            .flex_none()
            .min_w_0()
            .border_b_1()
            .border_color(rgb(BORDER));
        let header = if self.dispatchable {
            header
                .p(px(SPACE_3))
                .flex()
                .flex_col()
                .gap(px(SPACE_2))
                .child(title)
                .when_some(self.metadata.clone(), |header, metadata| {
                    header.child(
                        div()
                            .id("spec-task-metadata")
                            .test_support()
                            .role(Role::Label)
                            .aria_label(metadata.clone())
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .text_ellipsis()
                            .child(metadata),
                    )
                })
                .when_some(self.document.as_ref(), |header, doc| {
                    let label = self.action_label();
                    header.child(
                        div()
                            .w_full()
                            .max_w(px(640.))
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_2))
                            .when(
                                doc.status.as_deref() == Some("active")
                                    && self.input_state.unfinished(),
                                |area| {
                                    let hint = match &self.input_state {
                                        SpecInputState::Waiting { name } => {
                                            format!("Waiting for {name}")
                                        }
                                        SpecInputState::Blocked { reason } => {
                                            format!("Blocked: {reason}")
                                        }
                                        _ => unreachable!(),
                                    };
                                    area.child(
                                        div()
                                            .id("spec-input-waiting")
                                            .test_support()
                                            .role(Role::Label)
                                            .aria_label(hint.clone())
                                            .text_size(px(SMALL_TEXT))
                                            .text_color(rgb(MUTED))
                                            .whitespace_normal()
                                            .child(hint),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .child(
                                        Button::new("dispatch-spec")
                                            .primary()
                                            .track_focus(&self.focus)
                                            .label(label)
                                            .accessibility_label(label)
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(CONTROL * 2.))
                                            .disabled(self.pending)
                                            .on_click(
                                                cx.listener(|view, _, _, cx| view.dispatch(cx)),
                                            ),
                                    )
                                    .children(self.dispatch_error.clone().map(|error| {
                                        crate::ui::kit::ErrorMark::new("spec-dispatch-error", error)
                                    })),
                            ),
                    )
                })
                .child(actions.child(copy).child(editor).child(reveal))
        } else {
            header
                .px(px(SPACE_2))
                .py(px(SPACE_1))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(SPACE_2))
                .child(title)
                .child(actions.child(editor).child(copy).child(reveal))
        };
        div()
            .id("spec-tab")
            .test_support()
            .role(Role::Group)
            .aria_label(format!("Spec: {}", self.title()))
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .flex()
            .flex_col()
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT))
            .when(!self.dispatchable || self.document.is_none(), |tab| {
                tab.track_focus(&self.focus)
            })
            .child(header)
            .child(
                div()
                    .id("spec-path")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(path_text.clone())
                    .flex_none()
                    .p(px(SPACE_2))
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .border_b_1()
                    .border_color(rgb(GUIDE))
                    .child(path_text),
            )
            .child(
                div()
                    .id("spec-scroll")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(px(SPACE_3))
                    .when(!self.inputs.is_empty(), |body| {
                        body.child(
                            div()
                                .id("spec-input-details")
                                .test_support()
                                .role(Role::Group)
                                .aria_label(format!("Inputs: {}", self.inputs.join(", ")))
                                .mb(px(SPACE_3))
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_1))
                                .child(
                                    div()
                                        .text_size(px(SMALL_TEXT))
                                        .text_color(rgb(MUTED))
                                        .child("Inputs"),
                                )
                                .children(
                                    self.inputs
                                        .iter()
                                        .map(|name| div().whitespace_normal().child(name.clone())),
                                )
                                .when_some(self.input_state.hint(), |details, hint| {
                                    details.child(
                                        div()
                                            .text_size(px(SMALL_TEXT))
                                            .text_color(rgb(MUTED))
                                            .whitespace_normal()
                                            .child(hint),
                                    )
                                }),
                        )
                    })
                    .when_some(self.document.as_ref(), |body, doc| {
                        body.child(
                            div()
                                .id("spec-body")
                                .test_support()
                                .role(Role::Document)
                                .aria_label(doc.body.clone())
                                .min_w_0()
                                .child(
                                    TextView::markdown(
                                        SharedString::from(format!("spec-body-{}", doc.id)),
                                        doc.body.clone(),
                                    )
                                    .style(crate::file_viewer::markdown_style())
                                    .selectable(true),
                                ),
                        )
                    })
                    .when(self.document.is_none() && self.error.is_none(), |body| {
                        body.child(
                            div()
                                .id("spec-loading")
                                .test_support()
                                .role(Role::Label)
                                .aria_label("Loading spec")
                                .text_color(rgb(MUTED))
                                .child("Loading spec…"),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{base::Root, test::TestWindowExt as _};

    fn proposal() -> TaskInfo {
        TaskInfo {
            id: "proposal".into(),
            title: "Fix login".into(),
            module: "app".into(),
            profile: Some("codex".into()),
            steps: vec![
                daemon::Step {
                    title: "Implement".into(),
                    ..Default::default()
                },
                daemon::Step {
                    title: "Verify".into(),
                    ..Default::default()
                },
            ],
            spec_file: Some(".treadle/tasks/proposal.md".into()),
            ..Default::default()
        }
    }

    fn document(status: &str) -> Document {
        Document {
            id: "proposal".into(),
            title: "Fix login".into(),
            status: Some(status.into()),
            path: ".treadle/tasks/proposal.md".into(),
            body: "# Request\n\nKeep the login assertions.".into(),
        }
    }

    fn loaded(spec: &Entity<SpecTab>, status: &str, cx: &mut App) {
        spec.update(cx, |view, cx| {
            view.generation = u64::MAX;
            view.document = Some(document(status));
            view.error = None;
            cx.notify();
        });
    }

    #[test]
    fn proposal_metadata_omits_missing_parts_and_pluralizes_steps() {
        let mut task = proposal();
        assert_eq!(
            SpecTab::task_metadata(&task, &[]).as_deref(),
            Some("app · codex · 2 steps")
        );
        task.module.clear();
        task.profile = Some(" ".into());
        task.steps.truncate(1);
        assert_eq!(
            SpecTab::task_metadata(&task, &[]).as_deref(),
            Some("1 step")
        );
        task.steps.clear();
        assert_eq!(SpecTab::task_metadata(&task, &[]), None);
        task.profile = Some("codex".into());
        assert_eq!(SpecTab::task_metadata(&task, &[]).as_deref(), Some("codex"));
    }

    #[gpui_kit::test]
    fn unfinished_inputs_approve_into_waiting_without_selecting_an_agent(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let mut task = proposal();
                task.input_task_ids = vec!["input".into()];
                task.input_state = SpecInputState::Waiting {
                    name: "Core inputs".into(),
                };
                let input = TaskInfo {
                    id: "input".into(),
                    title: "Core inputs".into(),
                    ..Default::default()
                };
                view.state = Some(super::super::test_support::state(vec![], vec![task, input]));
                view.specs_open = true;
                view.select("proposal", window, cx);
                view
            });
            *saved.borrow_mut() = Some(project.clone());
            Root::new(project, window, cx)
        });
        let project = slot.borrow().as_ref().unwrap().clone();
        cx.update_window(window.into(), |_, window, cx| {
            let spec = project.read(cx).spec_tabs["task-spec:proposal"].clone();
            loaded(&spec, "draft", cx);
            window.render_frame(cx);
            assert_eq!(window.find("dispatch-spec").label(), Some("Approve"));
            assert_eq!(
                window.find("spec-task-metadata").label(),
                Some("app · codex · 2 steps · after Core inputs")
            );
            assert_eq!(
                window.find("spec-input-details").label(),
                Some("Inputs: Core inputs")
            );
            let task = project.read(cx).state.as_ref().unwrap().tasks[0].clone();
            spec.update(cx, |view, cx| view.dispatch_result(Ok(task), cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                project.read(cx).panes.active().unwrap().id,
                "task-spec:proposal"
            );
            assert!(project.read(cx).tabs["proposal"].tabs[0].pinned());
            assert_eq!(
                window.find("spec-input-waiting").label(),
                Some("Waiting for Core inputs")
            );
            assert_eq!(window.find("dispatch-spec").label(), Some("Dispatch"));
            let spec = project.read(cx).spec_tabs["task-spec:proposal"].clone();
            spec.update(cx, |view, cx| {
                view.pending = true;
                view.dispatch_result(Err("Manual dispatch failed".into()), cx);
            });
            window.render_frame(cx);
            assert_eq!(window.find("dispatch-spec").label(), Some("Dispatch"));
            assert_eq!(
                window.find("spec-dispatch-error").label(),
                Some("Error: Manual dispatch failed")
            );
            spec.update(cx, |view, cx| {
                view.input_state = SpecInputState::Ready;
                view.document.as_mut().unwrap().status = Some("draft".into());
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("dispatch-spec").label(),
                Some("Approve and dispatch")
            );
            assert!(window.try_find("spec-input-waiting").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn task_tab_renders_loading_error_retry_markdown_file_actions_and_dispatch_states(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(780.), px(520.)), |window, cx| {
            let task = proposal();
            let spec = cx.new(|cx| {
                SpecTab::new(
                    Endpoint::parse("http://127.0.0.1:9").unwrap(),
                    Module {
                        id: task.id.clone(),
                        title: task.title.clone(),
                        path: task.spec_file.clone(),
                        ..Default::default()
                    },
                    Some(&task),
                    "/repo".into(),
                    cx,
                )
            });
            spec.update(cx, |view, _| view.generation = u64::MAX);
            *saved.borrow_mut() = Some(spec.clone());
            Root::new(spec, window, cx)
        });
        let spec = slot.borrow().as_ref().unwrap().clone();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("spec-loading").is_some());
            assert!(window.try_find("dispatch-spec").is_none());
            spec.update(cx, |view, cx| {
                view.generation = u64::MAX;
                view.error = Some("Missing spec".into());
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("spec-error").label(),
                Some("Error: Missing spec")
            );
            assert!(
                window.find("spec-error").bounds().left()
                    >= window.find("spec-title").bounds().right(),
                "the ⚠ follows the spec title"
            );
            assert_eq!(
                window.find("retry-spec").label(),
                Some("Retry loading spec")
            );
            window.click("retry-spec", cx);
            window.render_frame(cx);
            assert!(window.try_find("spec-loading").is_some());
            loaded(&spec, "draft", cx);
            window.render_frame(cx);
            assert_eq!(window.find("spec-title").label(), Some("Fix login"));
            assert_eq!(
                window.find("spec-task-metadata").label(),
                Some("app · codex · 2 steps")
            );
            let title = window.find("spec-title").bounds();
            let metadata = window.find("spec-task-metadata").bounds();
            let dispatch = window.find("dispatch-spec").bounds();
            let actions = window.find("spec-path-actions").bounds();
            let body = window.find("spec-body").bounds();
            assert!(title.bottom() <= metadata.top());
            assert!(metadata.bottom() <= dispatch.top());
            assert!(dispatch.bottom() <= actions.top());
            assert!(actions.bottom() <= body.top());
            assert!(dispatch.size.height >= px(CONTROL * 2.));
            assert_eq!(dispatch.size.width, px(640.));
            assert!(window.try_find("spec-dispatch-actions").is_none());
            assert!(
                window.find("copy-spec-path").bounds().right()
                    <= window.find("open-spec-editor").bounds().left()
            );
            assert!(
                window.find("open-spec-editor").bounds().right()
                    <= window.find("reveal-spec-path").bounds().left()
            );
            assert_eq!(
                window.find("spec-body").label(),
                Some("# Request\n\nKeep the login assertions.")
            );
            assert_eq!(
                window.find("dispatch-spec").label(),
                Some("Approve and dispatch")
            );
            assert_eq!(
                window.find("open-spec-editor").label(),
                Some("Open in editor")
            );
            assert_eq!(
                window.find("reveal-spec-path").label(),
                Some("Reveal in Finder")
            );
            window.click("copy-spec-path", cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("/repo/.treadle/tasks/proposal.md")
            );
            loaded(&spec, "active", cx);
            window.render_frame(cx);
            assert_eq!(window.find("dispatch-spec").label(), Some("Dispatch"));
            spec.read(cx).focus.clone().focus(window, cx);
            window.render_frame(cx);
            assert_eq!(window.find("dispatch-spec").focused(), Some(true));
            window.press("tab", cx);
            window.render_frame(cx);
            assert_eq!(window.find("copy-spec-path").focused(), Some(true));
            window.press("shift-tab", cx);
            window.render_frame(cx);
            assert_eq!(window.find("dispatch-spec").focused(), Some(true));
            window.press("enter", cx);
            window.render_frame(cx);
            assert!(
                spec.read(cx).pending,
                "Return must submit the focused approval"
            );
            assert_eq!(window.find("dispatch-spec").label(), Some("Dispatching…"));
            window.press("enter", cx);
            assert!(spec.read(cx).pending);
            let long_error = format!("Profile unavailable {}", "detail ".repeat(40));
            spec.update(cx, |view, cx| {
                view.dispatch_result(Err(long_error.clone()), cx)
            });
            window.render_frame(cx);
            let expected = clip(&long_error, Limit::Notification);
            assert_eq!(
                window.find("spec-dispatch-error").label(),
                Some(format!("Error: {expected}").as_str())
            );
            assert_eq!(window.find("dispatch-spec").label(), Some("Dispatch"));
            assert!(
                window.find("dispatch-spec").bounds().right()
                    <= window.find("spec-dispatch-error").bounds().left(),
                "the ⚠ follows the Dispatch button"
            );
            assert!(
                window.find("spec-dispatch-error").bounds().bottom()
                    <= window.find("spec-path-actions").bounds().top()
            );
            let mut task = proposal();
            task.status = "starting".into();
            task.agent = Some("codex".into());
            spec.update(cx, |view, cx| view.dispatch_result(Ok(task), cx));
            window.render_frame(cx);
            assert!(window.try_find("dispatch-spec").is_none());
            assert!(window.try_find("spec-task-metadata").is_none());
            assert!(window.try_find("spec-dispatch-error").is_none());
            assert!(window.try_find("spec-body").is_some());
            assert!(
                window.find("spec-header").bounds().size.height <= px(CONTROL + SPACE_1 * 2. + 1.)
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn workspace_and_specs_selection_reuse_tabs_and_accepted_queue_selects_agent(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let node = Module {
                    id: "app".into(),
                    title: "Application".into(),
                    path: Some("app/SPEC.md".into()),
                    ..Default::default()
                };
                let settled = TaskInfo {
                    id: "settled".into(),
                    settled: true,
                    ..Default::default()
                };
                view.state = Some(super::super::test_support::state(
                    vec![node],
                    vec![proposal(), settled],
                ));
                view.specs_open = true;
                view.select("proposal", window, cx);
                view
            });
            *saved.borrow_mut() = Some(project.clone());
            Root::new(project, window, cx)
        });
        let project = slot.borrow().as_ref().unwrap().clone();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                project.read(cx).panes.active().unwrap().id,
                "task-spec:proposal"
            );
            assert!(project.read(cx).tabs["proposal"].tabs[0].pinned());
            let spec = project.read(cx).spec_tabs["task-spec:proposal"].clone();
            loaded(&spec, "draft", cx);
            for state in ["starting", "working", "settled"] {
                project.update(cx, |view, cx| {
                    let task = &mut view.state.as_mut().unwrap().tasks[0];
                    *task = proposal();
                    task.status = state.into();
                    task.dispatched_at = (state == "working").then_some(1);
                    task.settled = state == "settled";
                    view.sync_spec_tabs(cx);
                });
                window.render_frame(cx);
                assert!(window.try_find("dispatch-spec").is_none(), "{state}");
                assert!(window.try_find("spec-task-metadata").is_none(), "{state}");
                assert!(window.try_find("spec-title").is_some(), "{state}");
                assert!(window.try_find("spec-body").is_some(), "{state}");
                let title = window.find("spec-title").bounds();
                let actions = window.find("spec-path-actions").bounds();
                assert!(title.top() < actions.bottom() && actions.top() < title.bottom());
            }
            project.update(cx, |view, cx| {
                view.state.as_mut().unwrap().tasks[0] = proposal();
                view.sync_spec_tabs(cx);
            });
            project.update(cx, |view, cx| {
                let node = view.state.as_ref().unwrap().modules[0].clone();
                view.open_spec_tab(node.clone(), window, cx);
                let first = view.panes.active().unwrap().id.clone();
                view.open_spec_tab(node.clone(), window, cx);
                assert_eq!(view.panes.active().unwrap().id, first);
                assert_eq!(view.spec_tabs.len(), 2);
                assert_eq!(view.spec_tabs[&first].read(cx).structural_id(), Some("app"));
                view.select("proposal", window, cx);
            });
            window.render_frame(cx);
            window.click("plan-task-proposal", cx);
            assert_eq!(
                project.read(cx).panes.active().unwrap().id,
                "task-spec:proposal"
            );
            let mut task = proposal();
            task.status = "starting".into();
            task.agent = Some("codex".into());
            spec.update(cx, |view, cx| view.dispatch_result(Ok(task), cx));
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            assert_eq!(project.read(cx).panes.active().unwrap().id, "proposal");
            assert!(
                !project.read(cx).tabs["proposal"]
                    .get("task-spec:proposal")
                    .unwrap()
                    .pinned()
            );
            project.update(cx, |view, cx| {
                view.select_tab("task-spec:proposal", window, cx);
            });
            window.render_frame(cx);
            assert!(window.try_find("dispatch-spec").is_none());
            project.update(cx, |view, cx| {
                view.close_tab("task-spec:proposal", window, cx);
                assert!(!view.spec_tabs.contains_key("task-spec:proposal"));
                view.select("settled", window, cx);
                assert_eq!(view.panes.active().unwrap().id, "report:settled");
                let node = view.state.as_ref().unwrap().modules[0].clone();
                view.open_spec_tab(node, window, cx);
                assert_eq!(view.panes.active().unwrap().id, "spec:settled:app");
                assert!(view.visible_ids().is_empty());
                view.select("root", window, cx);
                assert_eq!(view.panes.active().unwrap().id, WorkspaceTabs::OVERVIEW);
            });
        })
        .unwrap();
    }
}
