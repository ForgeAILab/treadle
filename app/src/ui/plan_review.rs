use super::*;
use crate::{settings::background, workspaces};
use gpui_cn::{Input, InputEvent, InputState, SelectEvent, SelectItem, SelectState, Switch};
use gpui_kit::base::TextView;

pub(super) struct Review {
    task: String,
    snapshot: Option<daemon::PlanSnapshot>,
    selected: usize,
    note: Option<Entity<InputState>>,
    scroll: ScrollHandle,
    generation: u64,
    pub(super) focus: FocusHandle,
    actions: FocusHandle,
    _actions_focus: gpui_kit::Subscription,
    pub(super) error: Option<String>,
    runner: Option<Entity<SelectState<String>>>,
    leads: Vec<Entity<SelectState<String>>>,
    approval: Option<bool>,
    saving_approval: bool,
    config_version: u64,
    _config_watch: gpui_kit::Subscription,
}

impl Review {
    pub(super) fn selected_path(&self) -> Option<std::path::PathBuf> {
        let snapshot = self.snapshot.as_ref()?;
        let doc = snapshot.documents.get(self.selected)?;
        let root = snapshot.task.worktree.as_ref()?;
        Some(std::path::Path::new(root).join(&doc.path))
    }
}

impl Review {
    fn approval_selection(&self, cx: &App) -> Option<(String, Vec<daemon::PlanLead>)> {
        let profile = self.runner.as_ref()?.read(cx).selected_value()?.clone();
        let snapshot = self.snapshot.as_ref()?;
        if snapshot.shared_files.len() != self.leads.len() {
            return None;
        }
        let leads = snapshot
            .shared_files
            .iter()
            .zip(&self.leads)
            .map(|(peer, picker)| {
                Some(daemon::PlanLead {
                    peer: peer.peer.clone(),
                    files: peer.files.clone(),
                    lead: picker.read(cx).selected_value()?.clone(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some((profile, leads))
    }
    fn reason(&self, current: Option<&TaskInfo>) -> Option<String> {
        let current = current?;
        if let Some(reason) = &current.plan.unavailable {
            return Some(reason.clone());
        }
        let snapshot = self.snapshot.as_ref()?;
        (snapshot.task.plan.revision != current.plan.revision)
            .then(|| "Plan changed. Reload to review the latest proposal.".into())
    }

    fn revision(&self, current: Option<&TaskInfo>) -> Option<String> {
        let snapshot = self.snapshot.as_ref()?;
        let current = current?;
        (self.reason(Some(current)).is_none() && !snapshot.task.plan.revision.is_empty())
            .then(|| snapshot.task.plan.revision.clone())
    }
}

fn short_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The plan page's scroll view holds the page body, then the actions.
const ACTIONS_ITEM: usize = 1;

fn control_id(tab: &str, name: &str) -> SharedString {
    format!("{name}:{tab}").into()
}

impl Project {
    pub(super) fn open_plan_review(
        &mut self,
        task: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &self.state else {
            return;
        };
        let task = state
            .workspace(&task)
            .and_then(|task| task.workspace_status.source_task.clone())
            .filter(|source| state.workspace(source).is_some())
            .unwrap_or(task);
        let Some(owner) = workspaces::owner(state, &task) else {
            return;
        };
        let workspace = owner.id.clone();
        self.select_workspace(&task, window, cx);
        let id = format!("plan:{task}");
        self.plan_reviews.entry(id.clone()).or_insert_with(|| {
            let target = id.clone();
            let config_version = cx.global::<crate::workbench::Workbench>().config_version;
            let config_watch = cx.observe_global::<crate::workbench::Workbench>(move |view, cx| {
                let shared = cx.global::<crate::workbench::Workbench>();
                if shared.endpoint != view.endpoint {
                    return;
                }
                let Some(review) = view.plan_reviews.get_mut(&target) else {
                    return;
                };
                if review.config_version == shared.config_version {
                    return;
                }
                review.config_version = shared.config_version;
                if let Some(config) = &shared.config {
                    review.approval = Some(config.requests.approve_plan);
                    cx.notify();
                }
            });
            let actions = cx.focus_handle();
            let focused = id.clone();
            let actions_focus = cx.on_focus_in(&actions, window, move |view, _, cx| {
                if let Some(review) = view.plan_reviews.get(&focused) {
                    review.scroll.scroll_to_item(ACTIONS_ITEM);
                    cx.notify();
                }
            });
            Review {
                task,
                snapshot: None,
                selected: 0,
                note: None,
                scroll: ScrollHandle::new(),
                generation: 0,
                focus: cx.focus_handle(),
                actions,
                _actions_focus: actions_focus,
                error: None,
                runner: None,
                leads: Vec::new(),
                approval: None,
                saving_approval: false,
                config_version,
                _config_watch: config_watch,
            }
        });
        self.tabs.entry(workspace).or_default().open_plan(&id[5..]);
        self.sync_panes(cx);
        self.fetch_plan_review(&id, window, cx);
        self.select_tab(&id, window, cx);
    }

    fn fetch_plan_review(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.plan_reviews.get_mut(id) else {
            return;
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let generation = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        review.generation = generation;
        review.snapshot = None;
        review.note = None;
        review.selected = 0;
        review.error = None;
        review.runner = None;
        review.leads.clear();
        review.scroll.set_offset(point(px(0.), px(0.)));
        let endpoint = self.endpoint.clone();
        let task = review.task.clone();
        let id = id.to_string();
        let updates = background(move || {
            let snapshot = daemon::request_json::<daemon::PlanSnapshot>(
                &endpoint,
                "GET",
                &format!("/api/tasks/{}/plan", daemon::path_segment(&task)),
                None,
            )?;
            let profiles = daemon::request_json::<Vec<crate::settings::NativeProfile>>(
                &endpoint,
                "GET",
                "/api/profiles",
                None,
            )?;
            let config = daemon::request_json::<crate::settings::Config>(
                &endpoint,
                "GET",
                "/api/config/scopes",
                None,
            )?;
            Ok((snapshot, profiles, config.requests.approve_plan))
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, _, cx| {
                    let Some(review) = view
                        .plan_reviews
                        .get_mut(&id)
                        .filter(|review| review.generation == generation)
                    else {
                        return;
                    };
                    match result {
                        Ok((snapshot, profiles, approval)) => {
                            if let Some(existing) = view
                                .state
                                .as_mut()
                                .and_then(|state| state.workspace_mut(&snapshot.task.id))
                            {
                                *existing = snapshot.task.clone();
                            }
                            review.approval = Some(approval);
                            review.runner = Some(cx.new(|cx| {
                                let profiles: Vec<_> = profiles
                                    .into_iter()
                                    .filter(|p| p.enabled && p.agent != "shell")
                                    .collect();
                                let selected = snapshot
                                    .task
                                    .profile
                                    .clone()
                                    .or_else(|| {
                                        profiles
                                            .iter()
                                            .find(|p| {
                                                Some(&p.agent) == snapshot.task.agent.as_ref()
                                            })
                                            .map(|p| p.name.clone())
                                    })
                                    .filter(|name| {
                                        profiles.iter().any(|profile| &profile.name == name)
                                    });
                                let mut picker = SelectState::new(
                                    profiles
                                        .into_iter()
                                        .map(|p| SelectItem::new(p.name.clone(), p.name))
                                        .collect::<Vec<_>>(),
                                    cx,
                                );
                                picker.set_selected(selected, cx);
                                picker
                            }));
                            let workspace = snapshot
                                .task
                                .workspace
                                .as_deref()
                                .unwrap_or(&snapshot.task.id);
                            let branch = snapshot.task.branch.as_deref().unwrap_or(workspace);
                            review.leads = snapshot
                                .shared_files
                                .iter()
                                .enumerate()
                                .map(|(index, peer)| {
                                    let picker = cx.new(|cx| {
                                        let mut seen = HashSet::from([workspace.to_string()]);
                                        let mut entries = vec![SelectItem::new(
                                            workspace.to_string(),
                                            branch.to_string(),
                                        )];
                                        for candidate in
                                            snapshot.shared_files.iter().filter(|candidate| {
                                                peer.files
                                                    .iter()
                                                    .all(|file| candidate.files.contains(file))
                                            })
                                        {
                                            if seen.insert(candidate.peer.clone()) {
                                                entries.push(SelectItem::new(
                                                    candidate.peer.clone(),
                                                    candidate
                                                        .branch
                                                        .clone()
                                                        .unwrap_or_else(|| candidate.title.clone()),
                                                ));
                                            }
                                        }
                                        let mut picker = SelectState::new(entries, cx);
                                        picker.set_selected(Some(peer.lead.clone()), cx);
                                        picker
                                    });
                                    let target = id.clone();
                                    cx.subscribe(&picker, move |view, _, event, cx| {
                                        if matches!(event, SelectEvent::Changed(_)) {
                                            view.sync_plan_lead(&target, generation, index, cx);
                                        }
                                    })
                                    .detach();
                                    picker
                                })
                                .collect();
                            review.snapshot = Some(snapshot);
                        }
                        Err(error) => review.error = Some(error),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn review_revision(&self, id: &str) -> Option<String> {
        let review = self.plan_reviews.get(id)?;
        review.revision(self.state.as_ref()?.workspace(&review.task))
    }

    fn sync_plan_lead(&mut self, id: &str, generation: u64, index: usize, cx: &mut Context<Self>) {
        let Some(review) = self
            .plan_reviews
            .get(id)
            .filter(|review| review.generation == generation)
        else {
            return;
        };
        let Some(snapshot) = &review.snapshot else {
            return;
        };
        let Some(row) = snapshot.shared_files.get(index) else {
            return;
        };
        let lead = review.leads[index].read(cx).selected_value().cloned();
        for (other, picker) in snapshot.shared_files.iter().zip(&review.leads) {
            if other.files == row.files {
                picker.update(cx, |picker, cx| picker.set_selected(lead.clone(), cx));
            }
        }
        cx.notify();
    }

    fn review_approve(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(revision) = self.review_revision(id) else {
            return;
        };
        let review = &self.plan_reviews[id];
        let task = review.task.clone();
        let Some((profile, leads)) = review.approval_selection(cx) else {
            self.plan_reviews.get_mut(id).unwrap().error =
                Some("Choose an enabled profile and a lead for shared files".into());
            cx.notify();
            return;
        };
        self.plan_mutation(
            task.clone(),
            daemon::Mutation::PlanApproveOptions {
                task,
                profile: Some(profile),
                leads,
                revision: Some(revision),
            },
            window,
            cx,
        );
    }

    fn set_plan_approval(
        &mut self,
        id: &str,
        checked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = self
            .plan_reviews
            .get_mut(id)
            .filter(|review| !review.saving_approval)
        else {
            return;
        };
        review.saving_approval = true;
        review.error = None;
        let endpoint = self.endpoint.clone();
        let id = id.to_string();
        let updates = background(move || {
            daemon::request_json::<crate::settings::Config>(
                &endpoint,
                "PATCH",
                "/api/config/scopes",
                Some(serde_json::json!({
                    "scope":"project", "patches":[{"path":["requests","approve_plan"],"value":checked}]
                })),
            )
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, _, cx| {
                    if let Some(review) = view.plan_reviews.get_mut(&id) {
                        review.saving_approval = false;
                    }
                    match result {
                        Ok(config) => {
                            if cx.global::<crate::workbench::Workbench>().endpoint == view.endpoint
                            {
                                crate::workbench::saved(config.clone(), cx);
                            }
                            for review in view.plan_reviews.values_mut() {
                                review.approval = Some(config.requests.approve_plan);
                            }
                        }
                        Err(error) => {
                            if let Some(review) = view.plan_reviews.get_mut(&id) {
                                review.error = Some(error);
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

    fn review_note(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.review_revision(id).is_none() {
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("What should the agent change?"));
        let submit = id.to_string();
        cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.submit_review_note(&submit, window, cx);
            }
        })
        .detach();
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.plan_reviews.get_mut(id).unwrap().note = Some(input);
        let target = id.to_string();
        cx.defer_in(window, move |view, window, cx| {
            if let Some(input) = view
                .plan_reviews
                .get(&target)
                .and_then(|review| review.note.as_ref())
            {
                input.read(cx).focus_handle(cx).focus(window, cx);
            }
        });
        cx.notify();
    }

    fn submit_review_note(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(revision) = self.review_revision(id) else {
            return;
        };
        let review = self.plan_reviews.get_mut(id).unwrap();
        let Some(input) = &review.note else {
            return;
        };
        let note = input.read(cx).value().trim().to_string();
        if note.is_empty() {
            review.error = Some("Write a note first.".into());
            cx.notify();
            return;
        }
        let task = review.task.clone();
        self.plan_mutation(
            task.clone(),
            daemon::Mutation::PlanSendBack {
                task,
                note,
                revision: Some(revision),
            },
            window,
            cx,
        );
    }

    pub(super) fn plan_review_panel(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let review = &self.plan_reviews[id];
        let current = self
            .state
            .as_ref()
            .and_then(|state| state.workspace(&review.task));
        let reason = if current.is_none() {
            Some("Task no longer available".to_string())
        } else {
            review.reason(current)
        };
        let ready = review.revision(current).is_some();
        let pending = self.workspace_ui.plan_pending.contains(&review.task);
        let cancel_note = id.to_string();
        let mut content = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(SPACE_3))
            .w_full()
            .max_w(px(BODY_MAX_WIDTH));
        if let Some(snapshot) = &review.snapshot {
            content = content.child(page_title(
                workspaces::workspace_name(&snapshot.task).to_string(),
            ));
            content = content.child(
                section_heading("Plan")
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(
                        snapshot
                            .documents
                            .get(review.selected)
                            .and_then(|doc| doc.error.clone())
                            .map(|error| {
                                crate::ui::kit::ErrorMark::new(
                                    control_id(id, "plan-document-error"),
                                    error,
                                )
                            }),
                    ),
            );
            if let Some(doc) = snapshot.documents.get(review.selected) {
                content = content.child(
                    div()
                        .id(control_id(id, "plan-document"))
                        .role(Role::Document)
                        .aria_label(doc.body.clone())
                        .min_w_0()
                        .child(
                            TextView::markdown(
                                SharedString::from(format!(
                                    "plan-document-{id}-{}-{}",
                                    review.generation, review.selected
                                )),
                                doc.body.clone(),
                            )
                            .style(crate::file_viewer::markdown_style())
                            .selectable(true),
                        ),
                );
            } else if snapshot.task.plan.documents.is_empty() {
                content = content.child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("No plan document was found. Review the proposed steps below."),
                );
            }
            content = content.child(section_heading("Proposed steps"));
            for (index, step) in snapshot
                .task
                .steps
                .iter()
                .filter(|step| step.status == "pending")
                .enumerate()
            {
                content = content.child(
                    div()
                        .flex()
                        .gap(px(SPACE_2))
                        .min_w_0()
                        .child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(format!("{}.", index + 1)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .child(step.title.clone()),
                        ),
                );
            }
            for (label, paths) in [
                ("Owns", &snapshot.task.owns),
                ("Shares", &snapshot.task.shares),
            ] {
                content = content.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_1))
                        .child(div().text_color(rgb(MUTED)).child(label))
                        .child(div().whitespace_normal().child(if paths.is_empty() {
                            "None declared".into()
                        } else {
                            paths.join(", ")
                        })),
                );
            }
            if let Some(runner) = &review.runner {
                content = content.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(SPACE_3))
                        .child(section_heading("Runs with"))
                        .child(crate::picker::Select::new(
                            control_id(id, "plan-runner"),
                            runner,
                            "Choose profile",
                            "Runs with",
                            pending || !ready,
                        )),
                );
            }
            if !snapshot.shared_files.is_empty() {
                content = content.child(section_heading("Shared files")).child(
                    div()
                        .text_color(rgb(MUTED))
                        .child("Other branches follow the lead branch's version of these files."),
                );
                for (index, (peer, picker)) in
                    snapshot.shared_files.iter().zip(&review.leads).enumerate()
                {
                    let mut group = div()
                        .id(SharedString::from(format!(
                            "plan-peer-{id}-{}-{index}",
                            peer.peer
                        )))
                        .test_support()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_2))
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_2))
                                .child(div().min_w_0().whitespace_normal().child(format!(
                                    "{} · {}",
                                    peer.title,
                                    peer.branch.as_deref().unwrap_or(&peer.peer)
                                )))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_2))
                                        .child("Lead")
                                        .child(crate::picker::Select::new(
                                            control_id(
                                                id,
                                                &format!("plan-lead-{}-{index}", peer.peer),
                                            ),
                                            picker,
                                            "Choose lead",
                                            format!("Lead for {}", peer.title),
                                            pending || !ready,
                                        )),
                                ),
                        );
                    for file in &peer.files {
                        group =
                            group.child(div().min_w_0().whitespace_normal().child(file.clone()));
                    }
                    content = content.child(group);
                }
            }
        } else if review.error.is_none() {
            content = content.child(div().text_color(rgb(MUTED)).child("Loading plan…"));
        }
        let panel = div()
            .id(control_id(id, "plan-review"))
            .test_support()
            .role(Role::Group)
            .aria_label("Plan review")
            .aria_description(
                current
                    .map(|task| format!("Daemon plan state: {}", task.plan.state))
                    .unwrap_or_default(),
            )
            .track_focus(&review.focus)
            .capture_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && let Some(review) = view.plan_reviews.get_mut(&cancel_note)
                    && review.note.is_some()
                    && !view.workspace_ui.plan_pending.contains(&review.task)
                {
                    review.note = None;
                    review.error = None;
                    review.focus.focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT))
            .flex()
            .flex_col();
        let approval_label = format!(
            "Plans in {} need your approval",
            self.state
                .as_ref()
                .map(|state| state.repo_name())
                .unwrap_or("this project")
        );
        let approval_target = id.to_string();
        let mut page = div().flex().flex_col().min_w_0().child(
            div()
                .flex_none()
                .px(px(SPACE_3))
                .py(px(SPACE_2))
                .border_b_1()
                .border_color(rgb(BORDER))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(SPACE_2))
                .child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .child(approval_label.clone()),
                )
                .child(
                    Switch::new(control_id(id, "plan-project-approval"))
                        .checked(review.approval.unwrap_or(false))
                        .disabled(review.approval.is_none() || review.saving_approval)
                        .accessibility_label(approval_label)
                        .on_change(cx.listener(move |view, checked, window, cx| {
                            view.set_plan_approval(&approval_target, *checked, window, cx)
                        })),
                ),
        );
        if let Some(snapshot) = &review.snapshot
            && snapshot.documents.len() > 1
        {
            let mut switch = div()
                .flex()
                .min_w_0()
                .p(px(SETTINGS_SCOPE_PADDING))
                .rounded(px(SETTINGS_SCOPE_RADIUS))
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER));
            for (index, doc) in snapshot.documents.iter().enumerate() {
                let selected = review.selected == index;
                let name = short_name(&doc.path);
                let duplicate = snapshot.documents[..index]
                    .iter()
                    .filter(|other| short_name(&other.path) == name)
                    .count();
                let label = if duplicate == 0 {
                    name
                } else {
                    format!("{name} ({})", duplicate + 1)
                };
                let target = id.to_string();
                let path = doc.path.clone();
                switch = switch.child(
                    gpui_kit::base::Button::new(control_id(id, &format!("plan-doc-{index}")))
                        .role(Role::Tab)
                        .aria_selected(selected)
                        .aria_label(label.clone())
                        .h(px(SETTINGS_SCOPE_SEGMENT_HEIGHT))
                        .min_w_0()
                        .px(px(SPACE_2))
                        .rounded(px(SETTINGS_SCOPE_SEGMENT_RADIUS))
                        .border_1()
                        .border_color(transparent_black())
                        .focus_visible(|style| style.border_color(rgb(ACCENT)))
                        .when(selected, |button| button.bg(rgb(SELECTED)))
                        .when(!selected, |button| {
                            button
                                .hover(|style| style.bg(rgb(HOVER)))
                                .active(|style| style.bg(rgb(HOVER)))
                        })
                        .tooltip(move |_, cx| workspace_ui::text_tooltip(file_tooltip(&path), cx))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(review) = view.plan_reviews.get_mut(&target) {
                                review.selected = index;
                                review.scroll.set_offset(point(px(0.), px(0.)));
                                cx.notify();
                            }
                        }))
                        .child(div().min_w_0().text_ellipsis().child(label)),
                );
            }
            page = page.child(div().flex_none().p(px(SPACE_2)).min_w_0().child(switch));
        }
        page = page.child(div().p(px(SPACE_3)).min_w_0().child(content));
        let mut bar = div()
            .id(control_id(id, "plan-review-actions"))
            .test_support()
            .track_focus(&review.actions)
            .flex_none()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .p(px(SPACE_2))
            .flex()
            .flex_col()
            .gap(px(SPACE_2));
        // The error's ⚠ follows the button whose action failed, and is
        // announced as an alert as the error text was.
        let error_mark = || {
            review.error.clone().map(|error| {
                crate::ui::kit::ErrorMark::new(control_id(id, "plan-review-error"), error).alert()
            })
        };
        let mut placed = false;
        if let Some(reason) = reason {
            bar = bar.child(
                div()
                    .id(control_id(id, "plan-review-result"))
                    .test_support()
                    .whitespace_normal()
                    .child(reason),
            );
        }
        if ready {
            if let Some(input) = &review.note {
                let submit = id.to_string();
                let cancel = id.to_string();
                bar = bar
                    .child(
                        Input::new(input)
                            .accessibility_label("Note for the agent")
                            .disabled(pending),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(SPACE_2))
                            .child(
                                Button::new(control_id(id, "plan-review-send"))
                                    .primary()
                                    .label(if pending { "Sending…" } else { "Send back" })
                                    .disabled(pending)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.submit_review_note(&submit, window, cx)
                                    })),
                            )
                            .children(error_mark())
                            .child(
                                Button::new(control_id(id, "plan-review-cancel"))
                                    .ghost()
                                    .label("Cancel")
                                    .disabled(pending)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        if let Some(review) = view.plan_reviews.get_mut(&cancel) {
                                            review.note = None;
                                            review.error = None;
                                            review.focus.focus(window, cx);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    );
                placed = true;
            } else {
                let approve = id.to_string();
                let send_back = id.to_string();
                bar = bar.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(SPACE_2))
                        .child(
                            Button::new(control_id(id, "plan-review-approve"))
                                .primary()
                                .label(if pending { "Saving…" } else { "Approve" })
                                .disabled(pending || review.approval_selection(cx).is_none())
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.review_approve(&approve, window, cx)
                                })),
                        )
                        .children(error_mark())
                        .child(
                            Button::new(control_id(id, "plan-review-note"))
                                .ghost()
                                .label("Send back…")
                                .disabled(pending)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.review_note(&send_back, window, cx)
                                })),
                        ),
                );
                placed = true;
            }
        } else if !pending
            && (review.error.is_some()
                || review.snapshot.is_some()
                    && current.is_some_and(|task| task.plan.unavailable.is_none()))
        {
            let reload = id.to_string();
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new(control_id(id, "plan-review-reload"))
                            .ghost()
                            .label("Reload plan")
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.fetch_plan_review(&reload, window, cx)
                            })),
                    )
                    .children(error_mark()),
            );
            placed = true;
        }
        if !placed {
            bar = bar.children(error_mark());
        }
        panel
            .child(
                div()
                    .id(control_id(id, "plan-review-scroll"))
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .track_scroll(&review.scroll)
                    .child(page)
                    .child(bar),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt as _;

    fn task() -> TaskInfo {
        TaskInfo {
            id: "proposal".into(),
            title: "Fix login".into(),
            branch: Some("treadle/login".into()),
            worktree: Some("/repo/.treadle/worktrees/proposal".into()),
            module: "app".into(),
            plan: daemon::Plan {
                state: "pending".into(),
                documents: vec!["docs/plan.md".into(), "docs/checks.md".into()],
                revision: "first".into(),
                unavailable: None,
            },
            workspace_status: crate::workspace_status::WorkspaceStatus::new("plan_pending"),
            steps: vec![daemon::Step {
                id: "1".into(),
                title: "Keep the login assertions".into(),
                status: "pending".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn loaded(view: &mut Project, cx: &mut Context<Project>) {
        let review = view.plan_reviews.get_mut("plan:proposal").unwrap();
        // Ignore the real network request in this native rendering fixture.
        review.generation = u64::MAX;
        review.error = None;
        review.approval = Some(true);
        review.runner = Some(cx.new(|cx| {
            let mut picker = SelectState::new(
                vec![
                    SelectItem::new("codex".to_string(), "codex"),
                    SelectItem::new("claude".to_string(), "claude"),
                ],
                cx,
            );
            picker.set_selected(Some("codex".into()), cx);
            picker
        }));
        review.snapshot = Some(daemon::PlanSnapshot {
            task: view.state.as_ref().unwrap().tasks[0].clone(),
            shared_files: Vec::new(),
            documents: vec![
                daemon::PlanDocument {
                    path: "docs/plan.md".into(),
                    body: "# Login plan\n\nKeep the existing assertions.\n".into(),
                    error: None,
                },
                daemon::PlanDocument {
                    path: "docs/checks.md".into(),
                    body: "# Verification\n\nRun without retries.\n".into(),
                    error: None,
                },
            ],
        });
    }

    #[gpui_kit::test]
    fn plan_tab_switches_documents_validates_notes_and_retires_stale_actions(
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
                view.state = Some(super::super::test_support::state(
                    vec![super::super::test_support::module("app", None)],
                    vec![task()],
                ));
                view.specs_open = true;
                view.spec_expansion.select("app");
                view.open_plan_review("proposal".into(), window, cx);
                loaded(&mut view, cx);
                view
            });
            saved.replace(Some(project.clone()));
            Root::new(project, window, cx)
        });
        let project = slot.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            project.update(cx, |view, cx| {
                view.open_plan_note("proposal".into(), None, String::new(), window, cx);
                assert_eq!(view.plan_dialog.as_ref().unwrap().revision.as_deref(), Some("first"));
                view.state.as_mut().unwrap().tasks[0].plan.revision = "second".into();
                assert_eq!(view.plan_dialog.as_ref().unwrap().revision.as_deref(), Some("first"));
            });
            window.render_frame(cx);
            window.click("submit-plan-note", cx);
            project.update(cx, |view, _| {
                assert_eq!(view.plan_dialog.as_ref().unwrap().error.as_deref(), Some("Write a note first."));
                assert!(view.workspace_ui.plan_pending.is_empty());
                view.state.as_mut().unwrap().tasks[0].plan.revision = "first".into();
                view.plan_dialog = None;
            });
            window.render_frame(cx);
            let view = project.read(cx);
            assert_eq!(view.panes.active().unwrap().id, "plan:proposal");
            assert_eq!(
                view.tabs["proposal"].get("plan:proposal").unwrap().title,
                "Plan"
            );
            assert_eq!(
                view.tabs["proposal"].get("plan:proposal").unwrap().kind,
                TabKind::Plan
            );
            assert!(window.try_find("plan-review:plan:proposal").is_some());
            assert!(
                window
                    .try_find("plan-review-approve:plan:proposal")
                    .is_some()
            );
            window.click("plan-doc-1:plan:proposal", cx);
            assert_eq!(project.read(cx).plan_reviews["plan:proposal"].selected, 1);
            assert_eq!(
                project.read(cx).plan_reviews["plan:proposal"].selected_path(),
                Some(std::path::PathBuf::from(
                    "/repo/.treadle/worktrees/proposal/docs/checks.md"
                ))
            );
            window.right_click("plan:proposal", cx);
            window.render_frame(cx);
            let menu: ElementId = "agent-tab-menu-plan:proposal".into();
            window.click(
                ElementId::NamedChild(menu.into(), "tab-copy-path".into()),
                cx,
            );
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("/repo/.treadle/worktrees/proposal/docs/checks.md")
            );
            window.render_frame(cx);
            window.click("plan-review-note:plan:proposal", cx);
            window.render_frame(cx);
            assert!(
                project.read(cx).plan_reviews["plan:proposal"]
                    .note
                    .is_some()
            );
            window.click("plan-review-send:plan:proposal", cx);
            assert_eq!(
                project.read(cx).plan_reviews["plan:proposal"]
                    .error
                    .as_deref(),
                Some("Write a note first.")
            );
            assert!(project.read(cx).workspace_ui.plan_pending.is_empty());
            window.click("plan-review-cancel:plan:proposal", cx);
            window.render_frame(cx);
            assert!(window.try_find("plan-review-agent").is_none());
            assert!(
                window
                    .try_find("picker-plan-runner:plan:proposal")
                    .is_some()
            );
            assert_eq!(
                project.read(cx).plan_reviews["plan:proposal"]
                    .runner
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .selected_value()
                    .map(String::as_str),
                Some("codex")
            );
            project.update(cx, |view, cx| {
                let review = view.plan_reviews.get_mut("plan:proposal").unwrap();
                review.snapshot.as_mut().unwrap().shared_files = vec![daemon::PlanSharedFiles {
                    peer: "peer".into(),
                    title: "Session work".into(),
                    branch: Some("treadle/session".into()),
                    files: vec!["login.test.ts".into()],
                    lead: "peer".into(),
                }];
                review.leads = vec![cx.new(|cx| {
                    let mut picker = SelectState::new(
                        vec![
                            SelectItem::new("peer".to_string(), "Session"),
                            SelectItem::new("proposal".to_string(), "Login"),
                        ],
                        cx,
                    );
                    picker.set_selected(Some("proposal".into()), cx);
                    picker
                })];
                review.runner.as_ref().unwrap().update(cx, |picker, cx| {
                    picker.set_selected(Some("claude".into()), cx)
                });
                let (profile, leads) = review.approval_selection(cx).unwrap();
                assert_eq!(profile, "claude");
                assert_eq!(leads[0].peer, "peer");
                assert_eq!(leads[0].files, ["login.test.ts"]);
                assert_eq!(leads[0].lead, "proposal");
            });
            window.render_frame(cx);
            assert!(window.try_find("plan-peer-plan:proposal-peer-0").is_some());
            project.update(cx, |view, _| {
                let review = view.plan_reviews.get_mut("plan:proposal").unwrap();
                let selected = review.selected;
                review.snapshot.as_mut().unwrap().documents[selected].body = (0..80)
                    .map(|index| {
                        format!("Paragraph {index}: review the proposed login change.\n\n")
                    })
                    .collect();
                review.generation -= 1;
            });
            window.render_frame(cx);
            assert!(
                project.read(cx).plan_reviews["plan:proposal"]
                    .scroll
                    .max_offset()
                    .y
                    > px(0.),
                "long Plan content must extend beyond the viewport"
            );
            project.update(cx, |view, _| {
                view.plan_reviews["plan:proposal"]
                    .scroll
                    .set_offset(point(px(0.), px(-200.)));
            });
            window.render_frame(cx);
            assert!(
                project.read(cx).plan_reviews["plan:proposal"]
                    .scroll
                    .offset()
                    .y
                    < px(0.),
                "long plans must scroll to the lead controls"
            );
            project.update(cx, |view, _| {
                view.plan_dialog = None;
                view.state.as_mut().unwrap().tasks[0].plan.revision = "second".into();
            });
            window.render_frame(cx);
            assert!(
                window
                    .try_find("plan-review-approve:plan:proposal")
                    .is_none()
            );
            assert!(
                window
                    .try_find("plan-review-reload:plan:proposal")
                    .is_some()
            );
            project.update(cx, |view, cx| {
                view.review_approve("plan:proposal", window, cx);
                assert!(view.workspace_ui.plan_pending.is_empty());
                let plan = &mut view.state.as_mut().unwrap().tasks[0].plan;
                plan.state = "approved".into();
                plan.unavailable = Some("Plan approved".into());
            });
            window.render_frame(cx);
            assert!(
                window
                    .try_find("plan-review-result:plan:proposal")
                    .is_some()
            );
            assert!(
                window
                    .try_find("plan-review-approve:plan:proposal")
                    .is_none()
            );
            assert!(
                window
                    .try_find("plan-review-reload:plan:proposal")
                    .is_none()
            );
            project.update(cx, |view, cx| view.close_tab("plan:proposal", window, cx));
            assert!(project.read(cx).plan_reviews.is_empty());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn plan_page_scrolls_as_one_view_through_its_actions(cx: &mut TestAppContext) {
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
                view.state = Some(super::super::test_support::state(
                    vec![super::super::test_support::module("app", None)],
                    vec![task()],
                ));
                view.open_plan_review("proposal".into(), window, cx);
                loaded(&mut view, cx);
                let review = view.plan_reviews.get_mut("plan:proposal").unwrap();
                review.snapshot.as_mut().unwrap().documents[0].body = (0..80)
                    .map(|index| format!("Paragraph {index}: review the proposed change.\n\n"))
                    .collect();
                view
            });
            saved.replace(Some(project.clone()));
            Root::new(project, window, cx)
        });
        let project = slot.borrow_mut().take().unwrap();
        let scroll = "plan-review-scroll:plan:proposal";
        let offset = |cx: &App| {
            project.read(cx).plan_reviews["plan:proposal"]
                .scroll
                .offset()
                .y
        };
        cx.update_window(window.into(), |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let panel = window.find("plan-review:plan:proposal").bounds();
            assert_eq!(
                window.find(scroll).bounds(),
                panel,
                "the scroll view is the whole page, with no bar beside it"
            );
            for part in [
                "plan-project-approval:plan:proposal",
                "plan-doc-1:plan:proposal",
                "picker-plan-runner:plan:proposal",
                "plan-review-actions:plan:proposal",
                "plan-review-approve:plan:proposal",
                "plan-review-note:plan:proposal",
            ] {
                assert!(
                    window.within(scroll).try_find(part).is_some(),
                    "{part} scrolls with the page"
                );
            }
            assert!(
                window
                    .find("plan-project-approval:plan:proposal")
                    .bounds()
                    .top()
                    >= panel.top()
            );
            assert!(
                window
                    .find("plan-review-actions:plan:proposal")
                    .bounds()
                    .top()
                    > panel.bottom(),
                "a long plan starts with the actions below the fold"
            );

            project.update(cx, |view, cx| view.review_note("plan:proposal", window, cx));
            window.render_frame(cx);
            window.render_frame(cx);
            let actions = window.find("plan-review-actions:plan:proposal").bounds();
            assert!(offset(cx) < px(0.));
            assert!(
                actions.top() >= panel.top() && actions.bottom() <= panel.bottom(),
                "focus moving into the actions scrolls them into view: {actions:?} in {panel:?}"
            );
            window.click("plan-review-cancel:plan:proposal", cx);
            window.render_frame(cx);
            assert!(
                project.read(cx).plan_reviews["plan:proposal"]
                    .note
                    .is_none()
            );

            project.update(cx, |view, _| {
                let scroll = &view.plan_reviews["plan:proposal"].scroll;
                scroll.set_offset(point(px(0.), -scroll.max_offset().y));
            });
            window.render_frame(cx);
            let approve = window.find("plan-review-approve:plan:proposal").bounds();
            assert!(approve.top() >= panel.top() && approve.bottom() <= panel.bottom());
            assert!(
                window
                    .find("plan-project-approval:plan:proposal")
                    .bounds()
                    .bottom()
                    < panel.top(),
                "the approval row scrolls away with the page"
            );
            window.click("plan-review-approve:plan:proposal", cx);
            assert!(
                project
                    .read(cx)
                    .workspace_ui
                    .plan_pending
                    .contains("proposal"),
                "Approve still works from the bottom of the page"
            );
            project.update(cx, |view, _| {
                view.workspace_ui.plan_pending.clear();
                view.plan_reviews["plan:proposal"]
                    .scroll
                    .set_offset(point(px(0.), px(-20.)));
            });
            window.render_frame(cx);
            window.click("plan-doc-1:plan:proposal", cx);
            window.render_frame(cx);
            assert_eq!(project.read(cx).plan_reviews["plan:proposal"].selected, 1);
            assert_eq!(offset(cx), px(0.), "switching documents returns to the top");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn approval_setting_updates_an_open_plan_without_approving_it(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        let original = endpoint.clone();
        let _window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            crate::workbench::init(endpoint.clone(), cx);
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(super::super::test_support::state(vec![], vec![task()]));
                view.open_plan_review("proposal".into(), window, cx);
                loaded(&mut view, cx);
                view
            });
            saved.replace(Some(project.clone()));
            Root::new(project, window, cx)
        });
        let project = slot.borrow_mut().take().unwrap();
        cx.update(|cx| crate::workbench::saved(crate::settings::Config::default(), cx));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                project.read(cx).plan_reviews["plan:proposal"].approval,
                Some(false)
            );
            assert_eq!(
                project.read(cx).state.as_ref().unwrap().tasks[0].plan.state,
                "pending"
            );
        });
        cx.update(|cx| {
            cx.update_global::<crate::workbench::Workbench, _>(|shared, _| {
                shared.endpoint = Endpoint::parse("http://127.0.0.1:8").unwrap()
            });
            let mut config = crate::settings::Config::default();
            config.requests.approve_plan = true;
            crate::workbench::saved(config, cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                project.read(cx).plan_reviews["plan:proposal"].approval,
                Some(false)
            )
        });
        cx.update(|cx| {
            cx.update_global::<crate::workbench::Workbench, _>(|shared, _| {
                shared.endpoint = original
            });
            let mut config = crate::settings::Config::default();
            config.requests.approve_plan = true;
            crate::workbench::saved(config, cx);
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(
                project.read(cx).plan_reviews["plan:proposal"].approval,
                Some(true)
            )
        });
    }

    #[gpui_kit::test]
    fn row_report_and_notification_reuse_the_same_plan_tab(cx: &mut TestAppContext) {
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
                view.state = Some(super::super::test_support::state(
                    vec![super::super::test_support::module("app", None)],
                    vec![task()],
                ));
                view.specs_open = true;
                view.spec_expansion.select("app");
                view.workspace_groups
                    .regroup(&view.state.as_ref().unwrap().tasks);
                view
            });
            saved.replace(Some(project.clone()));
            Root::new(project, window, cx)
        });
        let project = slot.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("workspace-proposal", cx);
            assert!(project.read(cx).plan_reviews.contains_key("plan:proposal"));
            assert!(window.try_find("workspace-agent-proposal").is_none());
            assert!(window.try_find("pending-decision-proposal").is_none());
            let report = project.read(cx).workspace_ui.report.clone();
            report.update(cx, |_, cx| {
                cx.emit(crate::workspace_report::ShowPlan("proposal".into()))
            });
            project.update(cx, |view, cx| {
                view.pending_notification = Some("proposal".into());
                view.select_notification(window, cx);
            });
            assert_eq!(project.read(cx).plan_reviews.len(), 1);
            assert_eq!(project.read(cx).panes.active().unwrap().id, "plan:proposal");
        })
        .unwrap();
    }
}
