//! Multi-agent UI. This child module shares the workbench's commands and tokens.

use super::*;
use crate::{
    workspace_report::{ReportView, Unsettle},
    workspaces,
};
use gpui_cn::MenuItem;
use gpui_kit::base::ElementExt as _;

pub(super) fn check_hint(status: &str) -> &'static str {
    match status {
        "waiting" => "Waiting for check",
        "working" => "Check running",
        "passed" => "Check passed",
        "idle" => "Check idle",
        _ => "Check failed",
    }
}

fn check_icon(tab: &crate::workspace_tabs::Tab, background: u32) -> AnyElement {
    let color = match tab.status.as_str() {
        "working" => ACCENT,
        "passed" => GREEN,
        "waiting" | "idle" => MUTED,
        _ => RED,
    };
    workspaces::icon_with_badge_hint(
        icon(IconName::Terminal),
        Some(color),
        background,
        check_hint(&tab.status).into(),
    )
    .into_any_element()
}

fn shell_icon(tab: &crate::workspace_tabs::Tab, background: u32) -> AnyElement {
    workspaces::icon_with_badge(
        icon(if tab.is_run {
            IconName::Play
        } else {
            IconName::Terminal
        }),
        Some(if tab.status == "working" {
            GREEN
        } else {
            MUTED
        }),
        background,
    )
    .into_any_element()
}

pub(super) fn fill_tab<T: Styled>(element: T) -> T {
    element
        .h_full()
        .min_h_0()
        .flex_none()
        .flex()
        .items_stretch()
}

// A column, so the wrapped row stretches across the panel instead of shrinking to its text.
fn fixed_row<T: Styled>(element: T) -> T {
    element
        .h(px(ROW))
        .w_full()
        .min_h_0()
        .flex_none()
        .flex()
        .flex_col()
        .items_stretch()
}

/// Default's To approve list on its Overview: what is expanded and the
/// archives in flight.
#[derive(Default)]
pub(super) struct DraftList {
    pub(super) all: bool,
    pub(super) waiting_open: bool,
    pub(super) archiving: HashSet<String>,
    pub(super) errors: HashMap<String, String>,
}

pub(super) struct WorkspaceUi {
    pub(super) attention_notice: Option<Instant>,
    pub(super) seen_dwell: workspaces::SeenDwell,
    unseen_hold: Option<String>,
    seen_pending: HashSet<(String, bool)>,
    _attention_clock: Task<()>,
    pub wait_pending: HashSet<String>,
    fixture_check_tooltip_shown: Rc<Cell<bool>>,
    pub(super) step_menus: HashMap<String, Entity<MenuState>>,
    pub(super) plan_pending: HashSet<String>,
    pub(super) drafts: DraftList,
    expansion: PlanExpansion,
    menu: Entity<MenuState>,
    pending: HashSet<String>,
    pending_tabs: HashMap<String, String>,
    pub(super) setup_pending: HashSet<String>,
    pub(super) wake_inputs: HashMap<String, Entity<crate::terminal_pane::WakeInput>>,
    pub(super) report: Entity<ReportView>,
    reports: HashMap<String, Entity<ReportView>>,
    overlaps: HashMap<String, Entity<ReportView>>,
    settle_warning: Option<SettleWarning>,
    close_warning: Option<CloseWarning>,
    pub(super) stops: crate::agent_stops::AgentStops,
}

#[derive(Clone)]
struct CloseWarning {
    task: String,
    message: String,
    keyboard: bool,
}

#[derive(Clone)]
struct SettleWarning {
    task: String,
    title: String,
    count: usize,
    position: Point<Pixels>,
}
impl SettleWarning {
    fn message(&self) -> String {
        workspaces::settle_warning(&self.title, self.count)
    }
}

impl WorkspaceUi {
    pub(super) fn toggle(&mut self, id: &str) {
        self.expansion.toggle(id);
    }
    pub(super) fn select(&mut self, id: &str) {
        self.seen_dwell.reset();
        self.unseen_hold = None;
        self.expansion.select(id);
    }
    fn new_report(
        endpoint: Endpoint,
        window: &mut Window,
        cx: &mut Context<Project>,
    ) -> Entity<ReportView> {
        let report = cx.new(|cx| ReportView::new(endpoint, cx));
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_report::ShowOverlap, window, cx| {
                view.open_workspace_overlap(&event.workspace, &event.peer, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_report::ShowConflictFile, window, cx| {
                view.select(&event.workspace, window, cx);
                view.open_changes_conflict(event.path.clone(), window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_report::ShowAgent, window, cx| {
                view.open_agent_terminal(&event.0, window, cx);
            },
        )
        .detach();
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
            |view, _, event: &crate::workspace_report::ShowFile, window, cx| {
                view.open_workspace_file(event.workspace.clone(), &event.path, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::image_viewer::OpenImages, window, cx| {
                view.open_images(event, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_report::ShowMerge, window, cx| {
                view.open_merge_workspace(&event.0, window, cx);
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
        cx.subscribe_in(&report, window, |view, _, event: &Unsettle, window, cx| {
            view.task_command(
                daemon::Mutation::Settle {
                    task: event.0.clone(),
                    settled: false,
                    force: false,
                },
                window,
                cx,
            );
        })
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_report::ShowPlan, window, cx| {
                view.open_plan_review(event.0.clone(), window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            &report,
            window,
            |view, _, event: &crate::workspace_report::PlanDecision, window, cx| {
                if event.add_agent {
                    view.open_plan_review(event.task.clone(), window, cx);
                } else if event.send_back {
                    view.open_plan_note(event.task.clone(), None, String::new(), window, cx);
                } else {
                    view.open_plan_review(event.task.clone(), window, cx);
                }
            },
        )
        .detach();
        report
    }

    pub(super) fn new(endpoint: Endpoint, window: &mut Window, cx: &mut Context<Project>) -> Self {
        cx.observe_window_activation(window, |view, window, _| {
            view.workspace_ui.seen_dwell.reset();
            if !window.is_window_active() {
                view.workspace_ui.unseen_hold = None;
            }
        })
        .detach();
        let attention_clock = cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if view
                    .update_in(cx, |view, window, cx| view.observe_attention(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let menu = cx.new(MenuState::new);
        let report = Self::new_report(endpoint, window, cx);
        Self {
            attention_notice: None,
            seen_dwell: workspaces::SeenDwell::default(),
            unseen_hold: None,
            seen_pending: HashSet::new(),
            _attention_clock: attention_clock,
            wait_pending: HashSet::new(),
            fixture_check_tooltip_shown: Rc::new(Cell::new(false)),
            step_menus: HashMap::new(),
            plan_pending: HashSet::new(),
            drafts: Default::default(),
            expansion: PlanExpansion::default(),
            menu,
            pending: HashSet::new(),
            pending_tabs: HashMap::new(),
            setup_pending: HashSet::new(),
            wake_inputs: HashMap::new(),
            reports: HashMap::from([("root".into(), report.clone())]),
            overlaps: HashMap::new(),
            report,
            settle_warning: None,
            close_warning: None,
            stops: crate::agent_stops::AgentStops::default(),
        }
    }
}

impl Project {
    pub(super) fn spec_dispatched(&mut self, task: TaskInfo, cx: &mut Context<Self>) {
        let workspace = task.workspace.clone().unwrap_or_else(|| task.id.clone());
        let id = task.id.clone();
        if let Some(existing) = self
            .state
            .as_mut()
            .and_then(|state| state.workspace_mut(&id))
        {
            *existing = task;
        }
        self.workspace_ui.pending_tabs.insert(workspace, id);
        self.sync_workspace_ui(cx);
        cx.notify();
    }
    pub(super) fn open_workspace_overlap(
        &mut self,
        task: &str,
        peer: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &self.state else { return };
        let Some(workspace) = workspaces::owner(state, task).map(|task| task.id.clone()) else {
            return;
        };
        let name = if peer == "main" {
            "main".to_owned()
        } else {
            state
                .workspace(peer)
                .map(workspaces::workspace_name)
                .unwrap_or_else(|| "the other workspace".to_owned())
        };
        self.select(&workspace, window, cx);
        let tab = self
            .tabs
            .entry(workspace.clone())
            .or_default()
            .open_overlap(&workspace, peer, &name);
        if !self.workspace_ui.overlaps.contains_key(&tab) {
            let view = WorkspaceUi::new_report(self.endpoint.clone(), window, cx);
            view.update(cx, |view, _| view.set_overlap_target(peer.into(), name));
            self.workspace_ui.overlaps.insert(tab.clone(), view);
        }
        self.select_tab(&tab, window, cx);
        self.refresh(window, cx);
        self.tab_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn check_wait_mark(
        &self,
        id: impl Into<SharedString>,
        workspace: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.into();
        let capture_tooltip = std::env::var_os("TREADLE_FIXTURE_RUN").is_some()
            && std::env::var("TREADLE_FIXTURE_CHECK_WAIT_TOOLTIP").as_deref() == Ok(workspace)
            && &*id != "project-check-wait";
        let shown = self.workspace_ui.fixture_check_tooltip_shown.clone();
        let workspace = workspace.to_owned();
        let button = Button::new(id)
            .ghost()
            .h(px(ROW))
            .w(px(ROW))
            .p_0()
            .accessibility_label("Waiting for check")
            .child(status_marks::observed_icon(
                icon(IconName::Clock).text_color(rgb(MUTED)),
            ))
            .on_click(cx.listener(move |view, _, window, cx| {
                dismiss_tooltips(window, cx);
                cx.stop_propagation();
                if view
                    .tabs
                    .get(&workspace)
                    .is_some_and(|tabs| tabs.tabs.iter().any(|tab| tab.is_check))
                {
                    view.open_check_workspace(&workspace, None, window, cx);
                } else {
                    view.open_workspace_report(&workspace, window, cx);
                }
            }))
            .tooltip_at(Placement::Bottom, "Waiting for check");
        div()
            .flex_none()
            .child(button)
            .when(capture_tooltip, |mark| {
                mark.on_prepaint(move |bounds, window, cx| {
                    if shown.replace(true) {
                        return;
                    }
                    window.defer(cx, move |window, cx| {
                        if let Some(overlay) = gpui_cn::TooltipHost::overlay(window, cx) {
                            let request = gpui_kit::base::TooltipRequest::new(bounds, |_, cx| {
                                LiveTooltip::build(TooltipText::Label("Waiting for check"), cx)
                            })
                            .with_placement(Placement::Bottom)
                            .with_show_delay(Duration::ZERO);
                            overlay.update(cx, |overlay, cx| {
                                overlay.request_show(request, window, cx)
                            });
                        }
                    });
                })
            })
            .into_any_element()
    }

    fn observe_attention(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() || self.managed && !self.presented {
            self.workspace_ui.seen_dwell.reset();
            self.workspace_ui.unseen_hold = None;
            return;
        }
        if self.workspace_ui.unseen_hold.as_deref() == Some(&self.selected) {
            return;
        }
        let targets: Vec<_> = self
            .state
            .as_ref()
            .map(|state| {
                workspaces::agents(state, &self.selected)
                    .into_iter()
                    .filter(|t| t.unseen)
                    .filter_map(|t| t.attention_id.as_ref().map(|id| (t.id.clone(), id.clone())))
                    .collect()
            })
            .unwrap_or_default();
        let key = (!targets.is_empty()).then(|| format!("{}:{targets:?}", self.selected));
        if self.workspace_ui.seen_dwell.observe(key, Instant::now()) {
            self.workspace_ui.seen_dwell.reset();
            for (task, id) in targets {
                self.write_attention(task, id, true, false, window, cx);
            }
        }
    }

    pub(super) fn mark_workspace_unseen(
        &mut self,
        workspace: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets: Vec<_> = self
            .state
            .as_ref()
            .map(|state| {
                workspaces::agents(state, workspace)
                    .into_iter()
                    .filter_map(|t| t.attention_id.as_ref().map(|id| (t.id.clone(), id.clone())))
                    .collect()
            })
            .unwrap_or_default();
        self.workspace_ui.seen_dwell.reset();
        if self.selected == workspace {
            self.workspace_ui.unseen_hold = Some(workspace.into());
        }
        for (task, id) in targets {
            self.write_attention(task, id, false, true, window, cx);
        }
    }

    fn write_attention(
        &mut self,
        task: String,
        identity: String,
        seen: bool,
        manual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ui.seen_pending.insert((task.clone(), seen)) {
            return;
        }
        let endpoint = self.endpoint.clone();
        let path = format!("/api/tasks/{}/seen", daemon::path_segment(&task));
        let body = serde_json::json!({"attention_id":identity,"seen":seen});
        let updates = crate::settings::background(move || {
            daemon::request_json::<TaskInfo>(&endpoint, "POST", &path, Some(body))
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.workspace_ui.seen_pending.remove(&(task.clone(), seen));
                    let held = view.workspace_ui.unseen_hold.clone();
                    let current = view
                        .state
                        .as_mut()
                        .and_then(|state| state.workspace_mut(&task));
                    if let Some(current) =
                        current.filter(|t| t.attention_id.as_deref() == Some(&identity))
                    {
                        match result {
                            Ok(result) => {
                                current.unseen = result.unseen;
                                let workspace = current.workspace.as_deref().unwrap_or(&current.id);
                                if seen && held.as_deref() == Some(workspace) {
                                    view.write_attention(
                                        task.clone(),
                                        identity.clone(),
                                        false,
                                        true,
                                        window,
                                        cx,
                                    );
                                }
                            }
                            Err(error) if manual => view.command_error = Some(error),
                            Err(_) => {}
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn open_check_workspace(
        &mut self,
        workspace: &str,
        log: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(workspace, window, cx);
        if let Some(id) = self
            .tabs
            .get(workspace)
            .and_then(|tabs| tabs.tabs.iter().find(|tab| tab.is_check))
            .map(|tab| tab.id.clone())
        {
            self.select_tab(&id, window, cx);
        } else if let Some(log) = log {
            cx.open_with_system(&std::path::PathBuf::from(log));
        }
    }

    pub(super) fn open_workspace_report(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .as_ref()
            .is_none_or(|state| state.workspace(id).is_none())
        {
            return;
        }
        self.select_workspace(id, window, cx);
        if self.grid.is_none() {
            let owner = self.selected.clone();
            let settled = self
                .state
                .as_ref()
                .and_then(|s| s.workspace(&owner))
                .is_some_and(|t| t.settled);
            let tab = self
                .tabs
                .entry(owner)
                .or_default()
                .open_report(&self.selected, settled);
            self.select_tab(&tab, window, cx);
            self.refresh(window, cx);
            self.tab_focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn request_agent_close(
        &mut self,
        id: &str,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.state.as_ref().and_then(|state| state.workspace(id)) else {
            return;
        };
        if let Some(message) = workspaces::agent_close_warning(task) {
            self.workspace_ui.close_warning = Some(CloseWarning {
                task: id.into(),
                message,
                keyboard,
            });
            dismiss_tooltips(window, cx);
            cx.notify();
        } else {
            self.stop_agent(id, keyboard, window, cx);
        }
    }

    fn stop_agent(
        &mut self,
        id: &str,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace_ui.close_warning = None;
        self.task_command(daemon::Mutation::Stop { task: id.into() }, window, cx);
        if keyboard {
            self.focus_empty_page(window, cx);
        }
    }

    fn cancel_agent_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_ui.close_warning = None;
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn agent_close_confirmation(
        &self,
        id: &str,
        tab: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(warning) = self
            .workspace_ui
            .close_warning
            .as_ref()
            .filter(|warning| warning.task == id)
            .cloned()
        else {
            return tab;
        };
        let owner = cx.weak_entity();
        let cancel_owner = owner.clone();
        let stop_owner = owner.clone();
        fill_tab(gpui_kit::base::Popover::new(SharedString::from(format!(
            "agent-close-{}",
            warning.task
        ))))
        .open(true)
        .offset(px(SPACE_1))
        .trigger_with(move |_, _, _| tab)
        .on_open_change(move |open, window, cx| {
            if !open {
                let _ = owner.update(cx, |view, cx| view.cancel_agent_close(window, cx));
            }
        })
        .content(move |_, _, _| {
            div()
                .w(px(280.))
                .p(px(SPACE_3))
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .rounded(px(ROW_RADIUS))
                .text_color(rgb(TEXT))
                .text_size(px(SMALL_TEXT))
                .flex()
                .flex_col()
                .gap(px(SPACE_3))
                .child(div().whitespace_normal().child(warning.message))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(SPACE_2))
                        .child(
                            Button::new("cancel-agent-close")
                                .ghost()
                                .label("Cancel")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| {
                                    let _ = cancel_owner
                                        .update(cx, |view, cx| view.cancel_agent_close(window, cx));
                                }),
                        )
                        .child(
                            Button::new("confirm-agent-close")
                                .label("Stop and close")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| {
                                    let _ = stop_owner.update(cx, |view, cx| {
                                        view.stop_agent(&warning.task, warning.keyboard, window, cx)
                                    });
                                }),
                        ),
                )
        })
        .into_any_element()
    }

    pub(super) fn warn_settle(
        &mut self,
        task: String,
        count: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(record) = self.state.as_ref().and_then(|state| state.workspace(&task)) else {
            return;
        };
        if record.settled {
            return;
        }
        self.workspace_ui.settle_warning = Some(SettleWarning {
            task,
            title: record.title.clone(),
            count,
            position,
        });
        dismiss_tooltips(window, cx);
        cx.notify();
    }

    fn cancel_settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_ui.settle_warning = None;
        self.focus_terminal(window, cx);
        cx.notify();
    }

    pub(super) fn settle_confirmation(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(warning) = self.workspace_ui.settle_warning.as_ref().cloned() else {
            return None;
        };
        let owner = cx.weak_entity();
        let cancel_owner = owner.clone();
        let confirm_owner = owner.clone();
        let position = warning.position;
        let popover = gpui_kit::base::Popover::new(SharedString::from(format!(
            "settle-warning-{}",
            warning.task
        )))
        .open(true)
        .offset(px(SPACE_1))
        .trigger_with(|_, _, _| div().size(px(1.)).into_any_element())
        .on_open_change(move |open, window, cx| {
            if !open {
                let _ = owner.update(cx, |view, cx| view.cancel_settle(window, cx));
            }
        })
        .content(move |_, _, _| {
            div()
                .w(px(280.))
                .p(px(SPACE_3))
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .rounded(px(ROW_RADIUS))
                .text_color(rgb(TEXT))
                .text_size(px(SMALL_TEXT))
                .flex()
                .flex_col()
                .gap(px(SPACE_3))
                .child(div().whitespace_normal().child(warning.message()))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(SPACE_2))
                        .child(
                            Button::new("cancel-settle")
                                .ghost()
                                .label("Cancel")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| {
                                    let _ = cancel_owner
                                        .update(cx, |view, cx| view.cancel_settle(window, cx));
                                }),
                        )
                        .child(
                            Button::new("force-settle")
                                .label("Settle anyway")
                                .h(px(ROW))
                                .on_click(move |_, window, cx| {
                                    let _ = confirm_owner.update(cx, |view, cx| {
                                        if view.workspace_ui.settle_warning.take().is_some() {
                                            view.task_command(
                                                daemon::Mutation::Settle {
                                                    task: warning.task.clone(),
                                                    settled: true,
                                                    force: true,
                                                },
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                                }),
                        ),
                )
        })
        .into_any_element();
        Some(
            div()
                .absolute()
                .left(position.x)
                .top(position.y)
                .size(px(1.))
                .child(popover)
                .into_any_element(),
        )
    }

    pub(super) fn ensure_report_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut needed: HashSet<String> = self
            .panes
            .panes()
            .into_iter()
            .filter_map(|pane| pane.active.as_ref())
            .filter(|tab| {
                self.tabs
                    .get(&tab.workspace)
                    .and_then(|tabs| tabs.get(&tab.id))
                    .is_some_and(|tab| tab.kind == TabKind::Report)
            })
            .map(|tab| tab.workspace.clone())
            .collect();
        if self
            .state
            .as_ref()
            .and_then(|state| state.workspace(&self.selected))
            .is_some()
        {
            needed.insert(self.selected.clone());
        }
        for workspace in needed {
            if !self.workspace_ui.reports.contains_key(&workspace) {
                let report = WorkspaceUi::new_report(self.endpoint.clone(), window, cx);
                self.workspace_ui.reports.insert(workspace, report);
            }
        }
    }

    pub(super) fn sync_workspace_ui(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let steps: HashSet<_> = state
            .tasks
            .iter()
            .filter(|task| task.workspace_status.plan_pending())
            .flat_map(|task| {
                task.steps
                    .iter()
                    .filter(|step| step.status == "pending")
                    .map(|step| format!("{}.{}", task.id, step.id))
            })
            .collect();
        self.workspace_ui
            .step_menus
            .retain(|key, _| steps.contains(key));
        for key in steps {
            self.workspace_ui
                .step_menus
                .entry(key)
                .or_insert_with(|| cx.new(MenuState::new));
        }
        self.tabs
            .retain(|id, _| state.workspace(id).is_some_and(|t| t.workspace.is_none()));
        for owner in state.workspaces().filter(|t| t.workspace.is_none()) {
            let members = workspaces::agents(&state, &owner.id);
            for shell in members.iter().flat_map(|task| &task.shells) {
                if (shell.is_run || shell.check.is_some())
                    && self
                        .tabs
                        .get(&owner.id)
                        .and_then(|tabs| tabs.get(&shell.id))
                        .is_some_and(|tab| tab.run_generation < shell.run_generation)
                {
                    self.terminals.remove(&shell.id);
                    self.shell_visibility.remove(&shell.id);
                }
            }
            let tabs = self.tabs.entry(owner.id.clone()).or_default();
            tabs.sync_overview(owner.id == "root");
            tabs.sync_agents(&members);
            for member in &members {
                tabs.sync_spec(member);
            }
            self.tabs
                .get_mut(&owner.id)
                .unwrap()
                .sync_report(&owner.id, owner.settled);
        }
        self.sync_spec_tabs(cx);
        if self
            .workspace_ui
            .close_warning
            .as_ref()
            .is_some_and(|warning| {
                !self
                    .tabs
                    .values()
                    .any(|tabs| tabs.get(&warning.task).is_some())
            })
        {
            self.workspace_ui.close_warning = None;
        }
        let ready: Vec<_> = self
            .workspace_ui
            .pending_tabs
            .iter()
            .filter(|(owner, id)| {
                self.tabs
                    .get(*owner)
                    .is_some_and(|tabs| tabs.get(id).is_some())
            })
            .map(|(owner, id)| (owner.clone(), id.clone()))
            .collect();
        for (owner, id) in ready {
            self.set_selection(owner.clone());
            if let Some(pane) = self.pending_agent_panes.remove(&owner) {
                self.panes.focus(pane);
            }
            self.panes.show(crate::panes::Tab {
                workspace: owner.clone(),
                id: id.clone(),
            });
            if let Some(tabs) = self.tabs.get_mut(&owner) {
                tabs.select(&id);
            }
            self.workspace_ui.pending_tabs.remove(&owner);
        }
        self.workspace_ui
            .reports
            .retain(|id, _| state.workspace(id).is_some());
        let visible: HashSet<_> = if self.grid.is_none() && (!self.managed || self.presented) {
            self.panes
                .panes()
                .into_iter()
                .filter_map(|pane| pane.active.as_ref())
                .filter(|tab| {
                    self.tabs
                        .get(&tab.workspace)
                        .and_then(|tabs| tabs.get(&tab.id))
                        .is_some_and(|tab| tab.kind == TabKind::Report)
                })
                .map(|tab| tab.workspace.clone())
                .collect()
        } else {
            HashSet::new()
        };
        for (id, report) in &self.workspace_ui.reports {
            report.update(cx, |view, cx| {
                view.set_overlap_names(state.workspaces(), cx);
                view.set_agents(
                    workspaces::agents(&state, id)
                        .into_iter()
                        .cloned()
                        .collect(),
                );
                if let Some(task) = state.workspace(id) {
                    if id == &self.selected || visible.contains(id) {
                        view.visit_workspace(task);
                    } else {
                        view.leave_workspace();
                    }
                }
                view.select(
                    state
                        .workspace(id)
                        .filter(|_| visible.contains(id))
                        .cloned(),
                    cx,
                );
            });
        }
        if let Some(report) = self.workspace_ui.reports.get(&self.selected) {
            self.workspace_ui.report = report.clone();
        }
        self.workspace_ui
            .overlaps
            .retain(|id, _| self.tabs.values().any(|tabs| tabs.get(id).is_some()));
        for (id, overlap) in &self.workspace_ui.overlaps {
            let Some((workspace, tab)) = self.tabs.iter().find_map(|(workspace, tabs)| {
                tabs.get(id).map(|tab| (workspace.clone(), tab.clone()))
            }) else {
                continue;
            };
            let visible = self.grid.is_none()
                && (!self.managed || self.presented)
                && self.panes.panes().iter().any(|pane| {
                    pane.active
                        .as_ref()
                        .is_some_and(|tab| tab.id == *id && tab.workspace == workspace)
                });
            overlap.update(cx, |view, cx| {
                view.set_overlap_names(state.workspaces(), cx);
                view.set_agents(
                    workspaces::agents(&state, &workspace)
                        .into_iter()
                        .cloned()
                        .collect(),
                );
                view.select(state.workspace(&workspace).filter(|_| visible).cloned(), cx);
                cx.notify();
            });
            if let Some(name) = tab
                .overlap_peer
                .as_deref()
                .and_then(|peer| state.workspace(peer))
                .map(workspaces::workspace_name)
            {
                self.tabs
                    .get_mut(&workspace)
                    .unwrap()
                    .get_mut(id)
                    .unwrap()
                    .title = format!("Overlap: {name}");
            }
        }
    }

    pub(super) fn overlap_panel(&self, id: &str) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .children(self.workspace_ui.overlaps.get(id).cloned())
            .into_any_element()
    }

    pub(super) fn report_panel(&self, workspace: &str, _cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(self.workspace_ui.reports.get(workspace).cloned())
            .into_any_element()
    }

    pub(super) fn workspace_row(
        &self,
        task: &TaskInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let members = self
            .state
            .as_ref()
            .map(|s| workspaces::agents(s, &task.id))
            .unwrap_or_else(|| vec![task]);
        let listed = self
            .state
            .as_ref()
            .filter(|_| !task.settled)
            .map(|s| workspaces::sidebar_agents(s, &task.id))
            .unwrap_or_default();
        let listed: Vec<_> = listed
            .into_iter()
            .filter(|task| task.plan.state != "pending")
            .collect();
        let mut projected = task.clone();
        projected.progress = workspaces::progress(&members);
        projected.need_since = workspaces::oldest_need(&members);
        projected.unseen = members.iter().any(|t| t.unseen);
        projected.attention_id = members.iter().find_map(|t| t.attention_id.clone());
        let activity = self
            .state
            .as_ref()
            .map(|state| {
                self.tree_activity
                    .workspace(state, &task.id, crate::workspace_report::now_ms())
            })
            .unwrap_or_default();
        let shells: Vec<_> = self
            .tabs
            .get(&task.id)
            .into_iter()
            .flat_map(|tabs| &tabs.tabs)
            .filter(|tab| tab.kind == TabKind::Shell)
            .collect();
        let has_children = !listed.is_empty() || !shells.is_empty();
        let open = has_children && self.workspace_ui.expansion.is_open(&task.id);
        let selection = if self.managed && !self.presented {
            workspaces::SidebarSelection::None
        } else {
            workspaces::sidebar_selection(
                &task.id,
                &self.selected,
                open,
                self.tabs
                    .get(&task.id)
                    .and_then(|tabs| tabs.selected.as_deref()),
                &listed,
            )
        };
        let mut row = div().flex().flex_col().child(self.owner_row(
            &projected,
            activity,
            selection == workspaces::SidebarSelection::Worktree
                && !(open
                    && shells.iter().any(|shell| {
                        self.selected == task.id
                            && self
                                .tabs
                                .get(&task.id)
                                .and_then(|tabs| tabs.selected.as_deref())
                                == Some(&shell.id)
                    })),
            has_children,
            open,
            window,
            cx,
        ));
        if open {
            for task in listed {
                let workspace = projected.id.clone();
                let tab = task.id.clone();
                let owner = cx.weak_entity();
                let tooltip_id = tab.clone();
                let menu_owner = cx.weak_entity();
                let menu_id = task.id.clone();
                let selected = selection == workspaces::SidebarSelection::Agent(&task.id);
                let label = workspaces::numbered_agent_label(task, &members);
                let description = workspaces::agent_description_as(task, &label);
                let presentation = workspaces::agent_presentation(task);
                let agent_row = tree_row(
                    2,
                    selected,
                    TreeButton::new(SharedString::from(format!("workspace-agent-{}", task.id)))
                        .accessibility_label(if let Some(app) = &task.controlling {
                            format!("{} · controlling {app}", description.clone())
                        } else {
                            description.clone()
                        })
                        .on_click(cx.listener(move |view, _, window, cx| {
                            dismiss_tooltips(window, cx);
                            view.select(&workspace, window, cx);
                            view.select_tab(&tab, window, cx);
                        })),
                    None,
                    sidebar_agent_icon(task),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .min_w_0()
                        .child(truncated(label).when(presentation.agent_dimmed(), |label| {
                            label.text_color(rgb(MUTED))
                        }))
                        .when(task.controlling.is_some(), |row| {
                            row.child(
                                div()
                                    .text_size(px(DETAIL_TEXT))
                                    .text_color(rgb(ACCENT))
                                    .child("Controlling"),
                            )
                        }),
                    // The age and the phase mark form one group at the right edge.
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_1))
                        .children(workspaces::need_age(
                            task.need_since,
                            crate::workspace_report::now_ms(),
                        ))
                        .child(trailing(
                            sidebar_agent_phase(
                                task,
                                self.icon_tooltips.borrow().sidebar_pause.is_none()
                                    && !self
                                        .overlap_menus
                                        .get(&projected.id)
                                        .is_some_and(|menu| menu.read(cx).is_open())
                                    && !self
                                        .workspace_menus
                                        .get(&projected.id)
                                        .is_some_and(|menu| menu.read(cx).is_open())
                                    && !self
                                        .workspace_agent_menus
                                        .get(&task.id)
                                        .is_some_and(|menu| menu.read(cx).is_open())
                                    && !self
                                        .spec_task_menus
                                        .get(&task.id)
                                        .is_some_and(|menu| menu.read(cx).is_open()),
                                window,
                                cx,
                            ),
                            None,
                        )),
                )
                .id(SharedString::from(format!("sidebar-agent-{}", task.id)))
                .when(self.icon_tooltips.borrow().sidebar_pause.is_none(), |row| {
                    super::glance::trigger(
                        row,
                        SharedString::from(format!("sidebar-agent-{}", task.id)),
                        owner.clone(),
                        tooltip_id.clone(),
                    )
                });
                let agent_row = if let Some(menu) = self.workspace_agent_menus.get(&task.id) {
                    ContextMenu::new(SharedString::from(format!("stage-menu-{}", task.id)), menu)
                        .h(px(ROW))
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_stretch()
                        .items(move |_, cx| {
                            commands::workspace_menu_items(menu_owner.clone(), &menu_id, cx)
                        })
                        .child(agent_row)
                        .into_any_element()
                } else {
                    agent_row.into_any_element()
                };
                row = row.child(agent_row);
            }
            for shell in shells {
                row = row.child(self.shell_row(task, shell, cx));
            }
        }
        row.into_any_element()
    }

    #[cfg(test)]
    pub(super) fn contract_shell_row(
        &self,
        workspace: &TaskInfo,
        tab: &crate::workspace_tabs::Tab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.shell_row(workspace, tab, cx)
    }

    #[cfg(test)]
    pub(super) fn contract_open_agents(&mut self, id: &str) {
        if !self.workspace_ui.expansion.is_open(id) {
            self.workspace_ui.toggle(id);
        }
    }

    fn shell_row(
        &self,
        workspace: &TaskInfo,
        tab: &crate::workspace_tabs::Tab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id.clone();
        let selected = self.selected == workspace.id
            && self
                .tabs
                .get(&workspace.id)
                .and_then(|tabs| tabs.selected.as_deref())
                == Some(&tab.id);
        let workspace_id = workspace.id.clone();
        let row = tree_row(
            2,
            selected,
            TreeButton::new(SharedString::from(format!("workspace-shell-{id}")))
                .accessibility_label(format!(
                    "Shell {} in {}{}",
                    tab.title,
                    workspace.title,
                    if tab.status == "working" {
                        ", running"
                    } else {
                        ""
                    }
                ))
                .on_click(cx.listener(move |view, _, window, cx| {
                    dismiss_tooltips(window, cx);
                    view.select(&workspace_id, window, cx);
                    view.select_tab(&id, window, cx);
                })),
            None,
            if tab.is_check {
                check_icon(tab, PANEL)
            } else {
                shell_icon(tab, PANEL)
            },
            truncated(tab.title.clone()),
            port_chips::chip(format!("sidebar-ports-{}", tab.id), &tab.ports),
        )
        .id(SharedString::from(format!("sidebar-shell-{}", tab.id)))
        .when(tab.exited && !tab.is_check, |row| row.opacity(0.55));
        if let Some(menu) = self.sidebar_shell_menus.get(&tab.id) {
            let owner = cx.weak_entity();
            let id = tab.id.clone();
            fixed_row(ContextMenu::new(
                SharedString::from(format!("sidebar-shell-menu-{id}")),
                menu,
            ))
            .items(move |_, cx| {
                owner
                    .upgrade()
                    .map(|view| view.read(cx).tab_context_items(&id, owner.clone(), cx))
                    .unwrap_or_default()
            })
            .child(row)
            .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    pub(super) fn workspace_tab(
        &self,
        index: usize,
        count: usize,
        tab: crate::workspace_tabs::Tab,
        selected: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id.clone();
        let close_id = id.clone();
        let warning_id = id.clone();
        let active = selected == Some(&id);
        let group: SharedString = format!("terminal-tab-{id}").into();
        let task = self.state.as_ref().and_then(|s| s.workspace(&tab.id));
        let mut title = if tab.kind == TabKind::Spec {
            self.spec_tabs
                .get(&tab.id)
                .map(|spec| spec.read(cx).title())
                .unwrap_or_else(|| {
                    crate::short_text::clip(&tab.title, crate::short_text::Limit::Row)
                })
        } else if tab.kind == TabKind::Agent {
            tab.title.clone()
        } else {
            self.files
                .get(&tab.id)
                .map(|viewer| {
                    viewer
                        .read(cx)
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_else(|| tab.title.clone())
        };
        if let Some(session) = self.terminals.get(&tab.id) {
            let terminal = session.terminal.read(cx);
            if !terminal.title().is_empty() {
                if tab.kind == TabKind::Shell && tab.title.starts_with("Shell ") {
                    title = terminal.title().to_string();
                }
            }
        }
        let description = if tab.is_check {
            check_hint(&tab.status).into()
        } else if tab.kind == TabKind::Spec {
            "Spec".into()
        } else if tab.kind == TabKind::Report {
            if tab.pinned() {
                "Pinned report"
            } else {
                "Report"
            }
            .into()
        } else if tab.kind == TabKind::Overlap {
            crate::short_text::clip(&tab.title, crate::short_text::Limit::Tooltip)
        } else if matches!(tab.kind, TabKind::File | TabKind::Plan) {
            file_tooltip(&title)
        } else if tab.kind == TabKind::Agent {
            self.state
                .as_ref()
                .and_then(|state| state.workspace(&tab.id))
                .map(|task| workspaces::agent_description_as(task, &title))
                .unwrap_or_else(|| {
                    crate::short_text::clip(&title, crate::short_text::Limit::Tooltip)
                })
        } else {
            crate::short_text::clip(&title, crate::short_text::Limit::Tooltip)
        };
        let label = gpui_kit::base::Tab::new(SharedString::from(id.clone()))
            .group(group.clone())
            .selected(active)
            .accessibility_label(description.clone());
        // An agent tab hovers its glance card; other tabs keep their text.
        let label = if tab.kind == TabKind::Agent && task.is_some() {
            super::glance::trigger(
                label,
                SharedString::from(id.clone()),
                cx.weak_entity(),
                id.clone(),
            )
        } else {
            label.tooltip({
                let description = description.clone();
                move |_, cx| text_tooltip(description.clone(), cx)
            })
        };
        let mut label = label
            .set_position(index + 1, count)
            .h_full()
            .min_w(px(112.))
            .max_w(px(240.))
            .px(px(SPACE_2))
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .bg(rgb(if active { BACKGROUND } else { TAB_BAR }))
            .border_r_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(if active { TEXT } else { MUTED }))
            .when(tab.exited && !tab.is_check, |tab| tab.opacity(0.55))
            .when(!active, |tab| tab.hover(|style| style.bg(rgb(HOVER))))
            .on_click(cx.listener(move |view, _, window, cx| view.select_tab(&id, window, cx)))
            .child(if tab.kind == TabKind::Overlap {
                if self
                    .workspace_ui
                    .overlaps
                    .get(&tab.id)
                    .is_some_and(|view| view.read(cx).has_overlap_conflict())
                {
                    icon(IconName::TriangleAlert)
                        .text_color(rgb(AMBER))
                        .into_any_element()
                } else {
                    icon(IconName::FileText).into_any_element()
                }
            } else if matches!(tab.kind, TabKind::Report | TabKind::Spec) {
                icon(IconName::FileText).into_any_element()
            } else if tab.kind == TabKind::Overview {
                icon(IconName::House).into_any_element()
            } else if tab.kind == TabKind::Plan {
                super::status_marks::plan_icon().into_any_element()
            } else if tab.kind == TabKind::Diff {
                icon(IconName::FileDiff).into_any_element()
            } else if tab.kind == TabKind::File {
                icon(
                    if crate::image_viewer::format(std::path::Path::new(&title)).is_some() {
                        IconName::Image
                    } else {
                        IconName::File
                    },
                )
                .into_any_element()
            } else if tab.is_check {
                check_icon(&tab, if active { BACKGROUND } else { TAB_BAR })
            } else if tab.kind == TabKind::Shell {
                shell_icon(&tab, if active { BACKGROUND } else { TAB_BAR })
            } else {
                workspaces::icon_with_badge_hint(
                    workspaces::agent_icon(if tab.kind == TabKind::Shell {
                        Some("shell")
                    } else {
                        task.and_then(|t| t.agent.as_deref())
                    }),
                    if tab.kind == TabKind::Agent {
                        workspaces::badge_color(
                            BadgeRow::AgentTab,
                            task.map(workspaces::agent_activity)
                                .unwrap_or_else(|| Activity::from_status(&tab.status)),
                        )
                    } else {
                        None
                    },
                    if active { BACKGROUND } else { TAB_BAR },
                    task.map(workspaces::activity_hint)
                        .unwrap_or_else(|| "Idle".into()),
                )
                .into_any_element()
            })
            .child(div().flex_1().min_w_0().child(truncated(title)))
            .aria_description(description);
        if tab.kind == TabKind::Shell {
            label = label.child(port_chips::chip(
                format!("tab-ports-{}", tab.id),
                &tab.ports,
            ));
        }
        if !tab.pinned() {
            label = label.child(
                div()
                    .opacity(if active { 1. } else { 0. })
                    .group_hover(group, |style| style.opacity(1.))
                    .child(
                        Button::new(SharedString::from(format!("close-tab-{close_id}")))
                            .ghost()
                            .w(px(16.))
                            .h(px(16.))
                            .p_0()
                            .disabled(tab.closing)
                            .accessibility_label(format!("Close {}", tab.title))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                cx.stop_propagation();
                                view.close_tab(&close_id, window, cx);
                            }))
                            .child(Icon::from(IconName::X).size(px(12.))),
                    ),
            );
        }
        let label = self.drag_tab(&tab, label, cx);
        let tab = if let Some(menu) = self.tab_context_menus.get(&tab.id) {
            let owner = cx.weak_entity();
            let task = tab.id;
            fill_tab(ContextMenu::new(
                SharedString::from(format!("agent-tab-menu-{task}")),
                menu,
            ))
            .items(move |_, cx| {
                owner
                    .upgrade()
                    .map(|view| view.read(cx).tab_context_items(&task, owner.clone(), cx))
                    .unwrap_or_default()
            })
            .child(label)
            .into_any_element()
        } else if let Some(session) = self.terminals.get(&tab.id) {
            let owner = cx.weak_entity();
            let terminal_id = tab.id.clone();
            fill_tab(ContextMenu::new(
                SharedString::from(format!("shell-tab-menu-{}", tab.id)),
                &session.tab_menu,
            ))
            .items(move |_, cx| {
                owner
                    .upgrade()
                    .and_then(|view| {
                        view.read(cx)
                            .terminals
                            .get(&terminal_id)
                            .map(Session::menu_items)
                    })
                    .unwrap_or_default()
            })
            .child(label)
            .into_any_element()
        } else {
            label.into_any_element()
        };
        let tab = self.agent_close_confirmation(&warning_id, tab, cx);
        self.bulk_close_confirmation(&warning_id, tab, cx)
    }

    pub(super) fn new_terminal_menu(
        &self,
        pane: crate::panes::PaneId,
        cx: &mut Context<Self>,
    ) -> DropdownMenu {
        let owner = cx.weak_entity();
        DropdownMenu::new(
            SharedString::from(format!("add-workspace-terminal-{pane}")),
            self.pane_menus
                .get(&pane)
                .map(|menus| &menus.0)
                .unwrap_or(&self.workspace_ui.menu),
        )
        .menu_width(px(160.))
        .trigger(tab_bar_trigger(
            "add-workspace-terminal",
            IconName::Plus,
            "Add shell or agent",
            &self.icon_tooltips,
        ))
        .items(move |_, cx| {
            owner
                .upgrade()
                .map(|view| view.read(cx).add_terminal_items(pane, owner.clone()))
                .unwrap_or_default()
        })
    }

    fn add_terminal_items(
        &self,
        pane: crate::panes::PaneId,
        owner: WeakEntity<Project>,
    ) -> Vec<MenuEntry> {
        let workspace = self
            .panes
            .pane(pane)
            .and_then(|pane| {
                pane.active
                    .as_ref()
                    .map(|tab| tab.workspace.clone())
                    .or_else(|| pane.empty_workspace.clone())
            })
            .unwrap_or_else(|| self.selected.clone());
        let task = self
            .state
            .as_ref()
            .and_then(|state| state.workspace(&workspace));
        workspaces::terminal_choices(
            self.state
                .as_ref()
                .map(|state| state.agents.as_slice())
                .unwrap_or_default(),
        )
        .cloned()
        .map(|agent| {
            let enabled = workspaces::add_terminal_action(&agent.name).is_some_and(|action| {
                task.is_some_and(|task| self.terminal_choice_enabled(task, action))
            });
            let owner = owner.clone();
            let workspace = workspace.clone();
            MenuItem::new(
                format!("add-{}", agent.name),
                crate::short_text::clip(&agent.label, crate::short_text::Limit::Menu),
            )
            .icon(workspaces::agent_icon(Some(&agent.name)))
            .disabled(!enabled)
            .on_select(move |window, cx| {
                let _ = owner.update(cx, |view, cx| {
                    view.panes.focus(pane);
                    view.sync_pane_context();
                    if let Some(action) = workspaces::add_terminal_action(&agent.name) {
                        view.add_terminal_choice(&workspace, action, window, cx);
                    }
                });
            })
            .into()
        })
        .collect()
    }

    fn new_agent(
        &mut self,
        owner: String,
        agent: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace_ui.pending.insert(owner.clone()) {
            return;
        }
        self.pending_agent_panes
            .insert(owner.clone(), self.panes.focused);
        self.command_error = None;
        let viewport = self.focused_terminal_size(window, cx);
        let updates = daemon::mutate_at_size(
            self.endpoint.clone(),
            daemon::Mutation::AddAgent {
                owner: owner.clone(),
                profile: None,
                agent: Some(agent),
            },
            viewport,
        );
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    view.workspace_ui.pending.remove(&owner);
                    match result {
                        Ok(daemon::MutationResult::Task(task)) => {
                            view.workspace_ui
                                .pending_tabs
                                .insert(owner.clone(), task.id.clone());
                            if let Some(state) = &mut view.state {
                                if !state.tasks.iter().any(|t| t.id == task.id) {
                                    state.tasks.push(task);
                                }
                            }
                            view.regroup_workspaces();
                            view.refresh(window, cx);
                            view.focus_terminal(window, cx);
                        }
                        Err(error) => view.command_error = Some(error),
                        _ => {
                            view.command_error =
                                Some("The daemon returned an unexpected agent response".into())
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn add_terminal_choice(
        &mut self,
        workspace: &str,
        action: workspaces::AddTerminalAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            workspaces::AddTerminalAction::Shell => self.new_shell(workspace.into(), window, cx),
            workspaces::AddTerminalAction::Agent(agent) => {
                self.new_agent(workspace.into(), agent.into(), window, cx)
            }
        }
    }

    pub(super) fn terminal_choice_enabled(
        &self,
        task: &TaskInfo,
        action: workspaces::AddTerminalAction,
    ) -> bool {
        match action {
            workspaces::AddTerminalAction::Shell => {
                !task.settled
                    && !matches!(task.status.as_str(), "setting_up" | "setup_failed")
                    && (task.id == "root" || task.worktree.is_some())
                    && !self.pending_shells.contains(&task.id)
            }
            workspaces::AddTerminalAction::Agent(_) => {
                workspaces::can_add_agent(task) && !self.workspace_ui.pending.contains(&task.id)
            }
        }
    }
}

pub(super) fn text_tooltip(text: String, cx: &mut App) -> AnyView {
    LiveTooltip::build(TooltipText::Name(text), cx)
}

fn sidebar_agent_icon(task: &TaskInfo) -> impl IntoElement {
    let icon = workspaces::badged_agent_icon(task, BadgeRow::Agent, PANEL).id("sidebar-agent-icon");
    #[cfg(test)]
    let icon = gpui_kit::test::TestSupportExt::test_support(icon);
    icon
}

fn sidebar_agent_phase(
    task: &TaskInfo,
    tooltip_enabled: bool,
    window: &mut Window,
    cx: &mut Context<Project>,
) -> Option<AnyElement> {
    let phase = &workspaces::attention_presentation(task, &workspaces::agent_presentation(task));
    phase.agent_row_mark().then(|| {
        let mark = specs_panel::status(phase).id("sidebar-agent-phase");
        #[cfg(test)]
        let mark = gpui_kit::test::TestSupportExt::test_support(mark);
        let status = div()
            .id("sidebar-agent-status")
            .child(mark)
            .role(Role::Label)
            .aria_label(phase.short_name())
            .when(tooltip_enabled, |mark| {
                mark.managed_tooltip_with(
                    Some(Placement::Bottom),
                    {
                        let owner = cx.weak_entity();
                        let id = task.id.clone();
                        move |cx| {
                            LiveTooltip::build(
                                TooltipText::AgentStatus(owner.clone(), id.clone()),
                                cx,
                            )
                        }
                    },
                    window,
                    cx,
                )
            });
        #[cfg(test)]
        let status = gpui_kit::test::TestSupportExt::test_support(status);
        status.into_any_element()
    })
}

#[cfg(test)]
mod context_menu_tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{
        base::Root,
        test::{TestQueryExt as _, TestWindowExt as _},
    };

    struct Host {
        project: Entity<Project>,
        parent: Entity<MenuState>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let parent = self.parent.clone();
            self.project.update(cx, |view, cx| {
                let tabs = view.tabs["owner"].tabs.clone();
                let tab_count = tabs.len();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div().h(px(32.)).flex().children(
                            tabs.into_iter()
                                .enumerate()
                                .map(|(i, tab)| view.workspace_tab(i, tab_count, tab, Some("owner"), cx)),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .child(
                                ContextMenu::new("nested-workspace", &parent)
                                    .w(px(280.))
                                    .h_full()
                                    .items(|_, _| {
                                        vec![
                                            gpui_cn::MenuItem::new("parent", "Parent workspace")
                                                .into(),
                                        ]
                                    })
                                    .child(view.project_tree(window, cx)),
                            )
                            .child(div().w(px(400.)).h_full().child(view.specs(window, cx))),
                    )
            })
        }
    }

    #[gpui_kit::test]
    fn context_menus_have_one_panel_at_the_innermost_project_row_tab_or_spec(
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
        let mut outer = None;
        let window = cx.open_window(size(px(900.), px(650.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                let owner = TaskInfo {
                    id: "owner".into(), module: "core".into(), agent: Some("codex".into()),
                    status: "working".into(), has_terminal: true,
                    workspace_status: crate::workspace_status::WorkspaceStatus::new("plan_pending"),
                    worktree: Some("/fixture".into()),
                    steps: serde_json::from_value(serde_json::json!([{"id":"1", "title":"Check menus", "status":"pending"}])).unwrap(),
                    shells: serde_json::from_value(serde_json::json!([{"id":"owner.1", "task":"owner", "title":"Shell 1", "cwd":"/fixture"}])).unwrap(),
                    ..Default::default()
                };
                let child = TaskInfo {
                    id: "child".into(), module: "core".into(), agent: Some("claude".into()),
                    workspace: Some("owner".into()),
                    status: "idle".into(), has_terminal: true, dispatched_at: Some(1),
                    ..Default::default()
                };
                view.state = Some(super::super::test_support::state(
                    vec![super::super::test_support::module("core", None)], vec![owner, child]));
                view.regroup_workspaces();
                view.project_open = true;
                view.workspace_ui.expansion.select("owner");
                view.spec_expansion.select("core");
                for id in ["root", "owner", "child"] {
                    for menus in [
                        &mut view.workspace_menus,
                        &mut view.workspace_agent_menus,
                        &mut view.spec_task_menus,
                    ] {
                        let menu = cx.new(MenuState::new);
                        cx.observe(&menu, |_, _, cx| cx.notify()).detach();
                        menus.insert(id.into(), menu);
                    }
                }
                for id in ["owner", "owner.1"] {
                    let menu = cx.new(MenuState::new);
                    cx.observe(&menu, |_, _, cx| cx.notify()).detach();
                    view.tab_context_menus.insert(id.into(), menu);
                }
                let shell = cx.new(MenuState::new);
                cx.observe(&shell, |_, _, cx| cx.notify()).detach();
                view.sidebar_shell_menus.insert("owner.1".into(), shell);
                view.sync_workspace_ui(cx);
                for menu in view.workspace_ui.step_menus.values() {
                    cx.observe(menu, |_, _, cx| cx.notify()).detach();
                }
                view
            });
            let parent = cx.new(MenuState::new);
            outer = Some(parent.clone());
            let host = cx.new(|cx| {
                cx.observe(&project, |_, _, cx| cx.notify()).detach();
                cx.observe(&parent, |_, _, cx| cx.notify()).detach();
                Host { project, parent }
            });
            Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let mut failures = Vec::new();
            for (target, first) in [
                ("repo", "New workspace…"),
                ("workspace-owner", "Review plan"),
                ("workspace-agent-owner", "Review plan"),
                ("workspace-agent-child", "Settle"),
                ("workspace-shell-owner.1", "Close"),
                ("owner", "Close"),
                ("owner.1", "Close"),
                ("plan-task-owner", "Review plan"),
                ("plan-task-child", "Settle"),
                ("plan-step-owner-1", "Rename"),
            ] {
                if window.try_find(target).is_none() {
                    failures.push(format!("{target}: missing target"));
                    continue;
                }
                window.right_click(target, cx);
                window.render_frame(cx);
                let panels = window.find_all_by_role(Role::Menu).len();
                if panels != 1 {
                    failures.push(format!("{target}: {panels} panels, expected 1"));
                }
                let items = window.find_all_by_role(Role::MenuItem);
                if items.first().and_then(|item| item.label()) != Some(first) {
                    failures.push(format!("{target}: expected first item {first:?}"));
                }
                assert!(
                    !outer.as_ref().unwrap().read(cx).is_open(),
                    "{target} opened its parent"
                );
                window.press("escape", cx);
                window.render_frame(cx);
                assert!(
                    window.find_all_by_role(Role::Menu).is_empty(),
                    "{target} did not dismiss"
                );
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        })
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{base::Root, test::TestWindowExt as _};

    #[gpui_kit::test]
    fn sidebar_lists_the_owner_and_its_three_guest_agents(cx: &mut TestAppContext) {
        struct Sidebar(Entity<Project>);
        impl Render for Sidebar {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0
                    .update(cx, |view, cx| view.workspace_tree(window, cx))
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
        let agent = |id: &str, status: &str| TaskInfo {
            id: id.into(),
            title: id.into(),
            label: Some(format!("{id} flow")),
            status: status.into(),
            agent: Some("codex".into()),
            has_terminal: true,
            workspace_status: crate::workspace_status::WorkspaceStatus::new(status),
            ..Default::default()
        };
        let window = cx.open_window(size(px(420.), px(360.)), |window, cx| {
            let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            view.update(cx, |view, cx| {
                let mut tasks = vec![
                    agent("leader", "working"),
                    agent("merge", "waiting"),
                    agent("settle", "working"),
                    agent("spec", "idle"),
                ];
                for task in &mut tasks[1..] {
                    task.workspace = Some("leader".into());
                    task.manual = true;
                }
                view.state = Some(super::super::test_support::state(vec![], tasks));
                let mut tabs = WorkspaceTabs::default();
                tabs.sync_agents(&workspaces::agents(view.state.as_ref().unwrap(), "leader"));
                view.tabs.insert("leader".into(), tabs);
                view.regroup_workspaces();
                view.selected = "leader".into();
                view.contract_open_agents("leader");
                cx.notify();
            });
            Root::new(cx.new(|_| Sidebar(view)), window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let leader = window
                .find("workspace-agent-leader")
                .label()
                .unwrap()
                .to_string();
            assert!(leader.ends_with("Working"), "{leader}");
            for id in ["merge", "settle", "spec"] {
                assert!(
                    window
                        .try_find(SharedString::from(format!("workspace-agent-{id}")))
                        .is_some(),
                    "{id} is missing"
                );
            }
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn default_alone_opens_on_its_pinned_overview(cx: &mut TestAppContext) {
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    let pane = view.panes.pane(view.panes.focused).cloned().unwrap();
                    view.terminal_pane(&pane, size(px(700.), px(600.)), cx)
                })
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
        let window = cx.open_window(size(px(700.), px(632.)), |window, cx| {
            let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            captured.replace(Some(project.clone()));
            Root::new(cx.new(|_| Host(project)), window, cx)
        });
        let project = saved.borrow_mut().take().unwrap();
        let overview = crate::panes::Tab {
            workspace: "root".into(),
            id: WorkspaceTabs::OVERVIEW.into(),
        };
        cx.update_window(window.into(), |_, window, cx| {
            project.update(cx, |view, cx| {
                view.state = Some(super::super::test_support::state(
                    vec![],
                    vec![TaskInfo {
                        id: "one".into(),
                        title: "One".into(),
                        status: "idle".into(),
                        worktree: Some("/fixture".into()),
                        ..Default::default()
                    }],
                ));
                view.sync_workspace_ui(cx);
                let root = &view.tabs["root"];
                assert_eq!(root.tabs[0].kind, TabKind::Overview);
                assert!(root.tabs[0].pinned());
                assert_eq!(root.selected.as_deref(), Some(WorkspaceTabs::OVERVIEW));
                assert!(view.tabs["one"].get(WorkspaceTabs::OVERVIEW).is_none());
                view.select("one", window, cx);
                assert!(view.tabs["one"].tabs.is_empty());
                view.select("root", window, cx);
                assert_eq!(view.panes.active(), Some(&overview));
                view.close_tab(WorkspaceTabs::OVERVIEW, window, cx);
                assert!(view.tabs["root"].get(WorkspaceTabs::OVERVIEW).is_some());
                assert_eq!(view.panes.active(), Some(&overview));
            });
            window.refresh();
            window.render_frame(cx);
            assert!(window.find(WorkspaceTabs::OVERVIEW).visible());
            assert!(window.try_find("close-tab-overview:root").is_none());
            assert!(window.find("empty-new-workspace").visible());
            assert!(window.find("empty-choose-project-agent").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn report_visit_starts_before_opening_report_and_resets_after_leaving(cx: &mut TestAppContext) {
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        let window = cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
            cx.open_window(Default::default(), |window, cx| {
                let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
                cx.new(|_| Host(project))
            })
            .unwrap()
        });
        window
            .update(cx, |host, window, cx| {
                host.0.update(cx, |view, cx| {
                    view.state = Some(super::super::test_support::state(
                        vec![],
                        vec![
                            TaskInfo {
                                id: "one".into(),
                                unseen: true,
                                last_seen_at: Some(20),
                                ..Default::default()
                            },
                            TaskInfo {
                                id: "two".into(),
                                ..Default::default()
                            },
                        ],
                    ));
                    view.select("one", window, cx);
                    assert_eq!(
                        view.workspace_ui.reports["one"].read(cx).visit_cutoff(),
                        Some(20)
                    );
                    let task = view.state.as_mut().unwrap().workspace_mut("one").unwrap();
                    task.unseen = false;
                    task.last_seen_at = Some(30);
                    view.open_workspace_report("one", window, cx);
                    assert_eq!(
                        view.workspace_ui.reports["one"].read(cx).visit_cutoff(),
                        Some(20)
                    );
                    view.select("two", window, cx);
                    assert_eq!(
                        view.workspace_ui.reports["one"].read(cx).visit_cutoff(),
                        None
                    );
                    view.open_workspace_report("one", window, cx);
                    assert_eq!(
                        view.workspace_ui.reports["one"].read(cx).visit_cutoff(),
                        None
                    );
                })
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn report_panes_keep_their_own_workspace_data(cx: &mut TestAppContext) {
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        let window = cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
            cx.open_window(Default::default(), |window, cx| {
                let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
                cx.new(|_| Host(project))
            })
            .unwrap()
        });
        window
            .update(cx, |host, window, cx| {
                host.0.update(cx, |view, cx| {
                    view.state = Some(super::super::test_support::state(
                        vec![],
                        ["one", "two"]
                            .map(|id| TaskInfo {
                                id: id.into(),
                                ..Default::default()
                            })
                            .to_vec(),
                    ));
                    for id in ["one", "two"] {
                        view.open_workspace_report(id, window, cx);
                    }
                    view.panes = Default::default();
                    let tab = |id: &str| crate::panes::Tab {
                        workspace: id.into(),
                        id: format!("report:{id}"),
                    };
                    view.panes.show(tab("one"));
                    view.panes.show(tab("two"));
                    view.panes
                        .move_tab(&tab("two"), 1, crate::panes::Zone::Right);
                    view.sync_workspace_ui(cx);
                    let reports = &view.workspace_ui.reports;
                    assert_ne!(reports["one"].entity_id(), reports["two"].entity_id());
                    assert_eq!(reports["one"].read(cx).workspace_id(), Some("one"));
                    assert_eq!(reports["two"].read(cx).workspace_id(), Some("two"));
                })
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn shell_run_and_check_badges_keep_the_agent_geometry_and_state_colours(
        cx: &mut TestAppContext,
    ) {
        struct Marks(Vec<(crate::workspace_tabs::Tab, u32)>);
        impl Render for Marks {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .flex()
                    .flex_col()
                    .bg(rgb(PANEL))
                    .children(self.0.iter().map(|(tab, _)| {
                        div()
                            .id(SharedString::from(tab.id.clone()))
                            .test_support()
                            .h(px(ROW))
                            .w(px(160.))
                            .child(if tab.is_check {
                                check_icon(tab, PANEL)
                            } else {
                                shell_icon(tab, PANEL)
                            })
                    }))
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut cases = Vec::new();
        for (kind, state, color) in [
            ("check", "waiting", MUTED),
            ("check", "working", ACCENT),
            ("check", "passed", GREEN),
            ("check", "failed", RED),
            ("shell", "working", GREEN),
            ("shell", "idle", MUTED),
            ("run", "working", GREEN),
            ("run", "idle", MUTED),
        ] {
            let id = format!("{kind}-{state}");
            let mut task = TaskInfo {
                id: id.clone(),
                ..Default::default()
            };
            task.workspace_status.check_slot_wait = state == "waiting";
            task.shells.push(daemon::ShellInfo {
                id: format!("{id}.1"),
                task: id,
                title: kind.into(),
                running: state == "working",
                is_run: kind == "run",
                check: (kind == "check").then(|| daemon::CheckShell {
                    passed: match state {
                        "passed" => Some(true),
                        "failed" => Some(false),
                        _ => None,
                    },
                }),
                ..Default::default()
            });
            let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
            tabs.sync_agents(&[&task]);
            cases.push((tabs.tabs[0].clone(), color));
        }
        let expected = cases.clone();
        let window = cx.open_window(size(px(200.), px(300.)), |window, cx| {
            let marks = cx.new(|_| Marks(cases));
            Root::new(marks, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let scale = window.scale_factor();
            for (tab, color) in expected {
                let badge = window
                    .within(SharedString::from(tab.id.clone()))
                    .find("activity-badge");
                let bounds = badge.bounds();
                assert_eq!(
                    bounds.size,
                    size(
                        px(BADGE_DOT + 2. * BADGE_RING),
                        px(BADGE_DOT + 2. * BADGE_RING)
                    )
                );
                assert!(
                    window.painted_quads().iter().any(|quad| {
                        quad.background.as_solid() == Some(rgb(color).into())
                            && quad.bounds.origin.x.0 == f32::from(bounds.origin.x) * scale
                            && quad.bounds.origin.y.0 == f32::from(bounds.origin.y) * scale
                            && quad.bounds.size.width.0 == f32::from(bounds.size.width) * scale
                    }),
                    "{} must paint the contracted dot",
                    tab.id
                );
            }
        })
        .unwrap();
    }

    struct SidebarHost(Entity<Project>);

    #[gpui_kit::test]
    fn collision_sidebar_icon_has_three_actions_and_supports_pointer_and_keyboard(
        cx: &mut TestAppContext,
    ) {
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    let task = view
                        .state
                        .as_ref()
                        .unwrap()
                        .workspace("t1")
                        .unwrap()
                        .clone();
                    div()
                        .w(px(250.))
                        .bg(rgb(PANEL))
                        .child(view.workspace_row(&task, window, cx))
                })
            }
        }
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(Endpoint::unix("/tmp/treadle-collision-ui.sock"), cx);
        });
        let mut project_handle = None;
        let window = cx.open_window(size(px(250.), px(160.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut view = Project::new(
                    Endpoint::unix("/tmp/treadle-collision-ui.sock"),
                    None,
                    None,
                    window,
                    cx,
                );
                let task = TaskInfo {
                    id: "t1".into(),
                    title: "Worker".into(),
                    branch: Some("treadle/worker".into()),
                    worktree: Some("/repo/t1".into()),
                    agent: Some("codex".into()),
                    has_terminal: true,
                    workspace_status: crate::workspaces::collision_test_status(),
                    ..Default::default()
                };
                view.state = Some(test_support::state(
                    vec![],
                    vec![
                        task,
                        TaskInfo {
                            id: "t247".into(),
                            branch: Some("treadle/report-pages".into()),
                            ..Default::default()
                        },
                    ],
                ));
                view.selected = "t1".into();
                view.overlap_menus
                    .insert("t1".into(), cx.new(MenuState::new));
                view.workspace_menus
                    .insert("t1".into(), cx.new(MenuState::new));
                view.workspace_agent_menus
                    .insert("t1".into(), cx.new(MenuState::new));
                view
            });
            project_handle = Some(project.clone());
            Root::new(cx.new(|_| Host(project)), window, cx)
        });
        let project = project_handle.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let row = window.find("workspace-t1");
            let reason = window.find("workspace-overlap-t1");
            assert_eq!(row.bounds().size.height, px(ROW));
            assert!(row.bounds().size.width >= px(50.));
            assert_eq!(reason.bounds().size.height, px(ROW));
            assert_eq!(reason.bounds().size.width, px(ROW));
            assert_eq!(reason.bounds().origin.y, row.bounds().origin.y);
            assert!(reason.bounds().right() <= px(250.));
            assert_eq!(reason.label(), Some("Merge conflict"));
            assert!(!reason.label().unwrap().contains("src/daemon/views.rs"));
            window.click("workspace-overlap-t1", cx);
            window.render_frame(cx);
            let menu = project.read(cx).overlap_menus["t1"].clone();
            assert!(!menu.read(cx).is_open());
            assert!(
                project.read(cx).tabs["t1"]
                    .selected
                    .as_ref()
                    .is_some_and(|id| project.read(cx).tabs["t1"]
                        .get(id)
                        .is_some_and(|tab| tab.overlap_peer.as_deref() == Some("t247")))
            );
            window.right_click("workspace-overlap-t1", cx);
            window.render_frame(cx);
            assert!(menu.read(cx).is_open());
            let labels: Vec<_> =
                super::super::commands::overlap_menu_items(project.downgrade(), "t1", cx)
                    .into_iter()
                    .filter_map(|entry| match entry {
                        gpui_cn::MenuEntry::Item(item) => Some(item.label().to_string()),
                        _ => None,
                    })
                    .collect();
            assert_eq!(labels, ["Open overlap", "Resolve", "Ignore"]);
            window.press("escape", cx);
            window.render_frame(cx);
            assert!(!menu.read(cx).is_open());
            for _ in 0..8 {
                if window.find("workspace-overlap-t1").focused() == Some(true) {
                    break;
                }
                window.press("tab", cx);
                window.render_frame(cx);
            }
            assert_eq!(window.find("workspace-overlap-t1").focused(), Some(true));
            window.press("enter", cx);
            window.render_frame(cx);
            assert!(!menu.read(cx).is_open(), "Enter opens the overlap tab");
            window.press("escape", cx);
            window.right_click("workspace-t1", cx);
            window.render_frame(cx);
            assert!(project.read(cx).workspace_menus["t1"].read(cx).is_open());
            assert!(
                !super::super::commands::workspace_menu_items(project.downgrade(), "t1", cx)
                    .iter()
                    .any(|entry| entry.key().is_some_and(|key| key.starts_with("overlap-")))
            );
            assert!(
                !project.read(cx).workspace_agent_menus["t1"]
                    .read(cx)
                    .is_open()
            );
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            project.update(cx, |view, cx| {
                view.open_workspace_overlap("t1", "t247", window, cx);
                let id = view.panes.active().unwrap().id.clone();
                let tab = view.tabs["t1"].get(&id).unwrap();
                assert_eq!(tab.kind, TabKind::Overlap);
                assert_eq!(tab.title, "Overlap: report-pages");
                assert!(!view.terminals.contains_key(&id));
                assert!(
                    !view.tabs["t1"]
                        .tabs
                        .iter()
                        .any(|tab| tab.kind == TabKind::Report)
                );
                let entity = view.workspace_ui.overlaps[&id].entity_id();
                view.open_workspace_overlap("t1", "t247", window, cx);
                assert_eq!(view.panes.active().unwrap().id, id);
                assert_eq!(view.workspace_ui.overlaps[&id].entity_id(), entity);
                view.pending_notification = Some(format!(
                    "overlap:{}",
                    serde_json::to_string(&("t1", "t247")).unwrap()
                ));
                let state = view.state.take();
                view.select_notification(window, cx);
                assert!(view.pending_notification.is_some());
                view.state = state;
                view.select_notification(window, cx);
                assert!(view.pending_notification.is_none());
                assert_eq!(view.panes.active().unwrap().id, id);
                assert_eq!(view.workspace_ui.overlaps[&id].entity_id(), entity);
                assert_eq!(
                    view.workspace_ui.overlaps[&id].read(cx).workspace_id(),
                    Some("t1")
                );
                view.open_workspace_overlap("t1", "main", window, cx);
                assert_eq!(view.tabs["t1"].active().unwrap().title, "Overlap: main");
                view.close_tab(&id, window, cx);
                assert!(view.tabs["t1"].get(&id).is_none());
            });
        })
        .unwrap();
    }

    impl Render for SidebarHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                let root = view.state.as_ref().unwrap().root.clone();
                div()
                    .w(px(250.))
                    .bg(rgb(PANEL))
                    .child(view.workspace_row(&root, window, cx))
            })
        }
    }

    #[gpui_kit::test]
    fn sidebar_agents_and_claude_review_keep_badges_without_trailing_busy_glyphs(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(Endpoint::unix("/tmp/treadle-sidebar-test.sock"), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(250.), px(220.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(
                    Endpoint::unix("/tmp/treadle-sidebar-test.sock"),
                    None,
                    None,
                    window,
                    cx,
                );
                let mut tasks = ["codex", "claude", "smith", "pi", "shell"]
                    .map(|agent| TaskInfo {
                        id: agent.into(),
                        agent: Some(agent.into()),
                        workspace: Some("root".into()),
                        has_terminal: true,
                        ..Default::default()
                    })
                    .to_vec();
                tasks.push(TaskInfo {
                    id: "claude-review".into(),
                    agent: Some("claude".into()),
                    profile: Some("claude-review".into()),
                    review_of: Some("codex".into()),
                    workspace: Some("root".into()),
                    has_terminal: true,
                    ..Default::default()
                });
                view.state = Some(super::super::test_support::state(vec![], tasks));
                if !view.workspace_ui.expansion.is_open("root") {
                    view.workspace_ui.toggle("root");
                }
                view
            });
            project = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                SidebarHost(view)
            });
            Root::new(host, window, cx)
        });
        let project = project.unwrap();
        for workspace_phase in [
            "working",
            "conflicts",
            "held",
            "check_failed",
            "merge_queued",
            "merged",
        ] {
            for definition in crate::workspace_status::DEFINITIONS
                .iter()
                .filter(|definition| {
                    matches!(
                        definition.key,
                        "working"
                            | "checking"
                            | "waiting"
                            | "stuck"
                            | "hibernated"
                            | "idle"
                            | "exited"
                    )
                })
            {
                let phase = definition.key;
                let status = "idle";
                let label = definition.name;
                let busy = matches!(
                    phase,
                    "starting" | "setting_up" | "working" | "checking" | "reviewing" | "merging"
                );
                let glyph = crate::workspace_status::WorkspaceStatus::new(phase)
                    .agent_row_mark()
                    .then_some(definition.glyph);
                if busy {
                    assert!(
                        definition.glyph.is_empty(),
                        "{phase} must have no busy glyph"
                    );
                }
                let color = crate::workspace_status::WorkspaceStatus::new(phase).color();
                project.update(cx, |view, cx| {
                    for task in &mut view.state.as_mut().unwrap().tasks {
                        task.phase = if task.review_of.is_some() {
                            "reviewing"
                        } else {
                            "done"
                        }
                        .into();
                        task.workspace_status =
                            crate::workspace_status::WorkspaceStatus::new(workspace_phase);
                        let own = crate::workspace_status::WorkspaceStatus::new(phase);
                        task.workspace_status.agents = vec![crate::workspace_status::AgentStatus {
                            task: task.id.clone(),
                            who: task.agent.clone().unwrap(),
                            now: own.name.clone(),
                            needs: own.needs.clone(),
                            colour: own.colour,
                            status: own,
                        }];
                        task.status = if task.review_of.is_some() {
                            "working"
                        } else {
                            status
                        }
                        .into();
                    }
                    cx.notify();
                });
                cx.run_until_parked();
                cx.update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    for agent in ["codex", "claude", "smith", "pi", "shell", "claude-review"] {
                        let row =
                            window.within(SharedString::from(format!("workspace-agent-{agent}")));
                        let icon = row.find("sidebar-agent-icon");
                        let badge = row.find("activity-badge");
                        assert!(icon.visible() && badge.visible());
                        if busy {
                            let expected = crate::workspace_status::WorkspaceStatus::new(phase)
                                .short_name()
                                .to_owned();
                            assert_eq!(badge.label(), Some(expected.as_str()));
                            assert_eq!(
                                workspaces::agent_activity(
                                    project
                                        .read(cx)
                                        .state
                                        .as_ref()
                                        .unwrap()
                                        .workspace(agent)
                                        .unwrap()
                                ),
                                Activity::Working
                            );
                        }
                        assert_eq!(icon.bounds().size, size(px(ICON), px(ICON)));
                        assert_eq!(badge.bounds().size.width, px(BADGE_DOT + 2. * BADGE_RING));
                        assert!(badge.bounds().center().x > icon.bounds().center().x);
                        assert!(badge.bounds().center().y > icon.bounds().center().y);
                        let mark = row.try_find("sidebar-agent-phase");
                        assert_eq!(mark.is_some(), glyph.is_some());
                        if let Some(mark) = mark {
                            assert!(mark.visible());
                            assert!(mark.bounds().left() > icon.bounds().right());
                            assert_eq!(mark.bounds().right(), px(250. - ROW_INSET - SPACE_2));
                        }
                        let action =
                            window.find(SharedString::from(format!("workspace-agent-{agent}")));
                        assert!(action.label().unwrap().contains(label));
                        if agent == "claude-review" {
                            assert!(action.label().unwrap().contains("claude-review"));
                        }
                        let tooltip =
                            TooltipText::Agent(project.downgrade(), agent.into()).current(cx);
                        assert!(tooltip.contains(label), "{tooltip}");
                    }
                    if let Some(glyph) = glyph {
                        assert_eq!(specs_panel::glyph(phase), glyph);
                        assert_eq!(specs_panel::status_color(phase), color);
                    }
                })
                .unwrap();
            }
        }
    }

    #[test]
    fn confirmation_wrappers_preserve_the_tab_and_row_cross_axis_size() {
        let mut outer = fill_tab(div());
        let mut inner = fill_tab(div());
        for style in [outer.style(), inner.style()] {
            assert_eq!(style.size.height, Some(relative(1.).into()));
            assert_eq!(style.display, Some(Display::Flex));
            assert_eq!(style.align_items, Some(AlignItems::Stretch));
        }
        let mut row = fixed_row(div());
        assert_eq!(row.style().size.height, Some(px(ROW).into()));
        assert_eq!(row.style().align_items, Some(AlignItems::Stretch));
        assert_eq!(row.style().flex_direction, Some(FlexDirection::Column));
    }

    #[gpui_kit::test]
    fn open_status_tooltip_follows_every_status_without_pointer_motion(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(Endpoint::unix("/tmp/treadle-live-tooltip.sock"), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(480.), px(200.)), |window, cx| {
            let owner = cx.new(|cx| {
                let mut owner = Project::new(
                    Endpoint::unix("/tmp/treadle-live-tooltip.sock"),
                    None,
                    None,
                    window,
                    cx,
                );
                owner.state = Some(super::super::test_support::state(vec![], vec![]));
                owner
            });
            project = Some(owner.clone());
            let tooltip =
                LiveTooltip::build(TooltipText::Status(owner.downgrade(), "root".into()), cx);
            Root::new(tooltip, window, cx)
        });
        let project = project.unwrap();
        // Only the tooltip is mounted; its owner is not a parent that can repaint it.
        for definition in crate::workspace_status::DEFINITIONS {
            let status = crate::workspace_status::WorkspaceStatus::new(definition.key);
            let description = status.short_name().to_owned();
            project.update(cx, |owner, cx| {
                owner.state.as_mut().unwrap().root.workspace_status = status;
                cx.notify();
            });
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.find("workbench-tooltip").label(),
                    Some(description.as_str())
                );
            })
            .unwrap();
        }
        project.update(cx, |owner, cx| {
            owner.state.as_mut().unwrap().root.workspace_status =
                crate::workspaces::collision_test_status();
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let tooltip = window.find("workbench-tooltip");
            assert!(tooltip.bounds().size.height < px(50.));
            assert!(!tooltip.label().unwrap().contains("src/daemon/views.rs"));
        })
        .unwrap();
    }
    #[test]
    fn warning_explains_that_files_are_preserved_and_sidebar_rows_have_fixed_height() {
        let warning = SettleWarning {
            task: "t1".into(),
            title: "Render tests".into(),
            count: 3,
            position: point(px(100.), px(100.)),
        };
        assert_eq!(
            warning.message(),
            "Render tests has 3 uncommitted files. Settling stops its agents and keeps the files in the worktree."
        );
        let mut row = tree_row(
            0,
            false,
            TreeButton::new("sidebar-row"),
            None,
            icon(IconName::Folder),
            "Row",
            div(),
        );
        assert_eq!(row.style().size.height, Some(px(ROW).into()));
    }

    #[gpui_kit::test]
    fn settle_confirmation_remains_visible_without_the_sidebar(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/private/tmp/t660-settle-not-running.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(super::super::test_support::state(
                    vec![],
                    vec![TaskInfo {
                        id: "t1".into(),
                        title: "Render tests".into(),
                        ..Default::default()
                    }],
                ));
                view.projects_open = false;
                view.specs_open = false;
                view.warn_settle("t1".into(), 3, point(px(450.), px(150.)), window, cx);
                view
            });
            project = Some(view.clone());
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("force-settle").visible());
            assert_eq!(window.find("force-settle").label(), Some("Settle anyway"));
            assert!(window.find("force-settle").bounds().left() > px(300.));
            window.click("cancel-settle", cx);
            window.render_frame(cx);
            assert!(
                project
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .workspace_ui
                    .settle_warning
                    .is_none()
            );
        })
        .unwrap();
    }
    #[test]
    fn tab_bar_controls_have_the_full_tab_cell_geometry() {
        let tooltips = Rc::new(RefCell::new(IconTooltips::default()));
        for (id, icon) in [
            ("add-workspace-terminal", IconName::Plus),
            ("terminal-menu", IconName::ChevronDown),
        ] {
            let mut button = tab_bar_trigger(id, icon, "Menu", &tooltips);
            assert_eq!(button.style().size.height, Some(px(TAB_HEIGHT).into()));
            assert_eq!(button.style().size.width, Some(px(TAB_HEIGHT).into()));
        }
    }
}
