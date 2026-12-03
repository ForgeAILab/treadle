//! Workbench commands and menus. Network and Finder operations leave the UI thread.

use super::*;
use crate::command_menu;
use crate::daemon::{Mutation, MutationResult};
use crate::workspaces::settle_merged;

impl Project {
    pub(super) fn create_workspace(
        &mut self,
        name: String,
        branch: Option<String>,
        prompt: String,
        profile: Option<String>,
        approve_plan: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = self.form_generation;
        let remember = profile.clone();
        let repo = self.state.as_ref().map(|state| state.repo.clone());
        let mutation = if let Some(profile) = profile {
            let agent = profile.strip_prefix("agent:").map(str::to_string);
            let profile = agent.is_none().then(|| {
                profile
                    .strip_prefix("profile:")
                    .unwrap_or(&profile)
                    .to_string()
            });
            Mutation::RequestWorkspace {
                name,
                branch,
                prompt,
                profile,
                agent,
                approve_plan,
            }
        } else {
            Mutation::Workspace {
                name,
                branch,
                agent: Some("shell".into()),
                profile: None,
            }
        };
        let updates = daemon::mutate(self.endpoint.clone(), mutation);
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.form_generation != generation {
                        return;
                    }
                    match result {
                        Ok(MutationResult::Workspace(task)) => {
                            if let (Some(profile), Some(repo)) = (remember, repo) {
                                std::thread::spawn(move || {
                                    let _ = std::fs::write(
                                        std::path::Path::new(&repo)
                                            .join(".treadle/request-profile"),
                                        profile,
                                    );
                                });
                            }
                            view.pending_workspace = Some(task.id);
                            view.form_anchor = None;
                        }
                        Err(error) => view
                            .workspace_form
                            .update(cx, |form, cx| form.failed(error, cx)),
                        _ => {}
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn open_workspace_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form_generation = self.form_generation.wrapping_add(1);
        self.pending_workspace = None;
        let folder_project = self.state.as_ref().is_some_and(|state| !state.git);
        let state = self.state.as_ref();
        self.workspace_form.update(cx, |form, cx| {
            form.reset(window, cx);
            form.set_folder_project(folder_project, cx);
            form.set_space(state, cx);
        });
        let endpoint = self.endpoint.clone();
        let repo = self.state.as_ref().map(|state| state.repo.clone());
        let generation = self.form_generation;
        let updates = crate::settings::background(move || {
            let profiles: Vec<crate::settings::NativeProfile> =
                daemon::request_json(&endpoint, "GET", "/api/profiles", None)?;
            let config: crate::settings::Config =
                daemon::request_json(&endpoint, "GET", "/api/config", None)?;
            let agents: Vec<daemon::AgentChoice> =
                daemon::request_json(&endpoint, "GET", "/api/agents", None)?;
            let last = repo.and_then(|repo| {
                std::fs::read_to_string(
                    std::path::Path::new(&repo).join(".treadle/request-profile"),
                )
                .ok()
            });
            Ok((profiles, agents, config, last))
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.form_generation != generation {
                        return;
                    }
                    view.workspace_form.update(cx, |form, cx| match result {
                        Ok((profiles, agents, config, last)) => {
                            form.configure(profiles, agents, config, last, cx)
                        }
                        Err(error) => form.failed(error, cx),
                    });
                });
            }
        })
        .detach();
        self.form_anchor = Some("project-workspace-form");
        if self
            .state
            .as_ref()
            .is_some_and(|state| state.git && !state.has_commits)
        {
            self.workspace_form.update(cx, |form, cx| {
                form.failed("Make a first commit; workspaces branch from it.".into(), cx)
            });
        }
        if !self.projects_open {
            self.set_dock(Dock::Projects, true, window, cx);
        }
        dismiss_tooltips(window, cx);
        cx.notify();
    }

    pub(super) fn project_workspace_form(
        &self,
        row: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.form_anchor != Some("project-workspace-form") {
            return row;
        }
        let form = self.workspace_form.clone();
        let focus = form.read(cx).focus_handle(cx);
        let owner = cx.weak_entity();
        gpui_kit::base::Popover::new("project-workspace-form")
            .open(true)
            .offset(px(SPACE_1))
            .track_focus(&focus)
            .trigger_with(move |_, _, _| row)
            .on_open_change(move |open, window, cx| {
                let _ = owner.update(cx, |view, cx| {
                    if !open {
                        view.form_anchor = None;
                        view.form_generation = view.form_generation.wrapping_add(1);
                    }
                    dismiss_tooltips(window, cx);
                    cx.notify();
                });
            })
            .content(move |_, _, _| {
                div()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .rounded(px(ROW_RADIUS))
                    .child(form)
            })
            .into_any_element()
    }

    pub(super) fn new_shell(&mut self, task: String, window: &mut Window, cx: &mut Context<Self>) {
        self.new_shell_placed(task, self.panes.focused, None, window, cx);
    }

    pub(super) fn new_shell_placed(
        &mut self,
        task: String,
        pane: crate::panes::PaneId,
        split: Option<crate::panes::Zone>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_shell(task, pane, split, None, window, cx);
    }

    pub(super) fn reopen_shell(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((workspace, exited)) = self.tabs.iter().find_map(|(workspace, tabs)| {
            tabs.get(id)
                .filter(|tab| tab.kind == TabKind::Shell)
                .map(|tab| (workspace.clone(), tab.exited))
        }) else {
            return;
        };
        if !exited {
            self.terminals.remove(id);
            self.refresh(window, cx);
            self.focus_terminal(window, cx);
            cx.notify();
            return;
        }
        let pane = self
            .panes
            .containing(&crate::panes::Tab {
                workspace: workspace.clone(),
                id: id.into(),
            })
            .unwrap_or(self.panes.focused);
        self.request_shell(workspace, pane, None, Some(id.into()), window, cx);
    }

    fn request_shell(
        &mut self,
        task: String,
        pane: crate::panes::PaneId,
        split: Option<crate::panes::Zone>,
        replaced: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.state.as_ref().and_then(|state| state.workspace(&task));
        if target.is_none_or(|task| task.settled || (task.id != "root" && task.worktree.is_none()))
        {
            self.command_error =
                Some("Select an active workspace with a worktree to open a shell.".into());
            cx.notify();
            return;
        }
        if !self.pending_shells.insert(task.clone()) {
            return;
        }
        self.command_error = None;
        let viewport = self.focused_terminal_size(window, cx);
        let updates = daemon::mutate_at_size(
            self.endpoint.clone(),
            Mutation::NewShell { task: task.clone() },
            viewport,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = updates
                .recv()
                .await
                .unwrap_or_else(|_| Err("Shell request ended without a response".into()));
            let _ = view.update_in(cx, |view, window, cx| {
                view.pending_shells.remove(&task);
                match result {
                    Ok(MutationResult::Shell(shell)) => {
                        if let Some(old) = &replaced {
                            view.terminals.remove(old);
                        }
                        view.tabs
                            .entry(shell.task.clone())
                            .or_default()
                            .add_shell(&shell);
                        view.panes.focus(pane);
                        let tab = crate::panes::Tab {
                            workspace: shell.task.clone(),
                            id: shell.id.clone(),
                        };
                        view.panes.show(tab.clone());
                        if let Some(zone) = split {
                            view.panes.move_tab(&tab, view.panes.focused, zone);
                        }
                        if let Some(old) = &replaced
                            && old != &shell.id
                        {
                            if let Some(tabs) = view.tabs.get_mut(&task) {
                                tabs.remove(old);
                            }
                            view.panes.remove(&crate::panes::Tab {
                                workspace: task.clone(),
                                id: old.clone(),
                            });
                        }
                        view.sync_pane_context();
                        view.refresh(window, cx);
                        view.focus_terminal(window, cx);
                    }
                    Err(error) => view.command_error = Some(error),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.panes.active().map(|tab| tab.id.clone()) {
            self.close_tab_with_origin(&id, true, window, cx);
        }
    }

    pub(super) fn close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab_with_origin(id, false, window, cx);
    }

    fn close_tab_with_origin(
        &mut self,
        id: &str,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((workspace, tab)) = self
            .tabs
            .iter()
            .find_map(|(workspace, tabs)| tabs.get(id).map(|tab| (workspace.clone(), tab.clone())))
        else {
            return;
        };
        if tab.closing || tab.pinned() {
            return;
        }
        if matches!(
            tab.kind,
            TabKind::File
                | TabKind::Diff
                | TabKind::Plan
                | TabKind::Spec
                | TabKind::Report
                | TabKind::Overlap
        ) {
            self.plan_reviews.remove(id);
            self.spec_tabs.remove(id);
            self.memory_notes.remove(id);
            self.files.remove(id);
            self.diff_tabs.remove(id);
            self.remove_tab(&workspace, id, window, cx);
            return;
        }
        if tab.kind == TabKind::Agent {
            self.request_agent_close(id, keyboard, window, cx);
            return;
        }
        if tab.exited {
            self.remove_tab(&workspace, id, window, cx);
            if keyboard {
                self.focus_empty_page(window, cx);
            }
            return;
        }
        let id = id.to_owned();
        if let Some(tab) = self
            .tabs
            .get_mut(&workspace)
            .and_then(|tabs| tabs.get_mut(&id))
        {
            tab.closing = true;
        }
        let updates = daemon::mutate(
            self.endpoint.clone(),
            Mutation::DeleteShell { id: id.clone() },
        );
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    let exited = view
                        .tabs
                        .get(&workspace)
                        .and_then(|tabs| tabs.get(&id))
                        .is_some_and(|tab| tab.exited);
                    match result {
                        Ok(MutationResult::Deleted) => view.remove_tab(&workspace, &id, window, cx),
                        Err(_) if exited => view.remove_tab(&workspace, &id, window, cx),
                        Err(error) => {
                            if let Some(tab) = view
                                .tabs
                                .get_mut(&workspace)
                                .and_then(|tabs| tabs.get_mut(&id))
                            {
                                tab.closing = false;
                            }
                            view.command_error = Some(error);
                        }
                        _ => {}
                    }
                    if keyboard {
                        view.focus_empty_page(window, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn remove_tab(
        &mut self,
        workspace: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = self
            .tabs
            .get(workspace)
            .and_then(|tabs| tabs.get(id))
            .is_some_and(|tab| tab.kind == TabKind::Shell);
        if let Some(tabs) = self.tabs.get_mut(workspace) {
            tabs.remove(id);
        }
        self.panes.remove(&crate::panes::Tab {
            workspace: workspace.into(),
            id: id.into(),
        });
        self.sync_pane_context();
        if shell {
            self.terminals.remove(id);
        }
        self.refresh(window, cx);
        self.focus_terminal(window, cx);
        cx.notify();
    }

    pub(super) fn request_task_command(
        &mut self,
        mutation: Mutation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Mutation::Stop { task } = &mutation
            && let Some(message) = self
                .state
                .as_ref()
                .and_then(|state| state.workspace(task))
                .and_then(crate::workspaces::agent_close_warning)
        {
            let answer = window.prompt(
                PromptLevel::Warning,
                &message,
                None,
                &["Cancel", "Stop agent"],
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(1) {
                    let _ = view.update_in(cx, |view, window, cx| {
                        view.task_command(mutation, window, cx)
                    });
                }
            })
            .detach();
            return;
        }
        self.task_command(mutation, window, cx);
    }

    pub(super) fn task_command(
        &mut self,
        mutation: Mutation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settle_position = window.mouse_position();
        let wait_request = if let Mutation::WaitWorkspace { task, .. } = &mutation {
            if !self.workspace_ui.wait_pending.insert(task.clone()) {
                return;
            }
            Some(task.clone())
        } else {
            None
        };
        let inactive_close = matches!(mutation, Mutation::CloseInactiveAgent { .. });
        let stopping =
            if let Mutation::Stop { task } | Mutation::CloseInactiveAgent { task } = &mutation {
                let workspace = self
                    .state
                    .as_ref()
                    .and_then(|state| crate::workspaces::owner(state, task))
                    .map(|owner| owner.id.clone());
                let Some(state) = &mut self.state else {
                    return;
                };
                if !inactive_close && !self.workspace_ui.stops.begin(state, task) {
                    return;
                }
                if !inactive_close
                    && let Some(tabs) = workspace
                        .as_ref()
                        .and_then(|owner| self.tabs.get_mut(owner))
                {
                    tabs.remove_agent(task);
                }
                if !inactive_close {
                    self.refresh(window, cx);
                    self.focus_terminal(window, cx);
                }
                Some(task.clone())
            } else {
                None
            };
        let restart = matches!(
            mutation,
            Mutation::Dispatch { .. } | Mutation::StartAnyway { .. }
        );
        let setup_request = match &mutation {
            Mutation::Dispatch { task } | Mutation::StartAnyway { task } => Some(task.clone()),
            _ => None,
        }
        .filter(|id| {
            self.state
                .as_ref()
                .and_then(|state| state.workspace(id))
                .is_some_and(|task| task.status == "setup_failed")
        });
        if let Some(id) = &setup_request
            && !self.workspace_ui.setup_pending.insert(id.clone())
        {
            return;
        }
        let regroup = matches!(mutation, Mutation::Settle { .. });
        let updates = daemon::mutate(self.endpoint.clone(), mutation);
        self.command_error = None;
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    if let Some(id) = &wait_request {
                        view.workspace_ui.wait_pending.remove(id);
                    }
                    if let Some(id) = &setup_request {
                        view.workspace_ui.setup_pending.remove(id);
                    }
                    match result {
                        Ok(MutationResult::Uncommitted { task, count }) => {
                            view.warn_settle(task, count, settle_position, window, cx);
                        }
                        Ok(MutationResult::Task(task)) => {
                            if let Some(id) = &stopping {
                                if inactive_close && let Some(state) = &mut view.state {
                                    view.workspace_ui.stops.begin(state, id);
                                }
                                view.workspace_ui.stops.accept(id);
                            }
                            view.workspace_ui.stops.see_new_run(&task);
                            if restart {
                                view.terminals.remove(&task.id);
                            }
                            if let Some(state) = &mut view.state {
                                if task.id == "root" {
                                    state.root = task;
                                } else if let Some(existing) = state
                                    .tasks
                                    .iter_mut()
                                    .find(|existing| existing.id == task.id)
                                {
                                    *existing = task;
                                }
                            }
                            if regroup {
                                view.regroup_workspaces();
                                if let Some(selection) = &view.diff_selection {
                                    let _ = selection.send(view.selected.clone());
                                }
                            }
                            view.refresh(window, cx);
                            window.refresh();
                        }
                        Err(error) => {
                            if let Some(id) = &stopping
                                && let Some(state) = &mut view.state
                            {
                                view.workspace_ui.stops.rollback(state, id);
                                view.refresh(window, cx);
                                view.focus_terminal(window, cx);
                            }
                            view.command_error = Some(error);
                        }
                        _ => {}
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn tab_menu_items(&self, owner: WeakEntity<Project>) -> Vec<MenuEntry> {
        let id = self.selected.clone();
        let new_owner = owner.clone();
        let mut items: Vec<MenuEntry> = vec![
            command_menu::item("new-shell", "New shell")
                .on_select(move |window, cx| {
                    let _ = new_owner.update(cx, |view, cx| view.new_shell(id.clone(), window, cx));
                })
                .into(),
        ];
        if let Some(active) = self
            .tabs
            .get(&self.selected)
            .and_then(WorkspaceTabs::active)
            && let Some(session) = self.terminals.get(&active.id)
        {
            items.extend(session.menu_items());
        }
        items
    }
}

/// The ⋯ menu sits beside the row's + button, so only right-click repeats New workspace.
pub(super) fn project_commands(
    new_workspace: bool,
    connection: crate::workbench::Connection,
    git: bool,
) -> Vec<(&'static str, &'static str)> {
    let mut commands = vec![
        ("reveal", "Reveal in Finder"),
        ("copy-path", "Copy path"),
        ("close-project", "Close project"),
    ];
    if connection == crate::workbench::Connection::Stopped {
        commands.push(("start-server", "Start server"));
    }
    if !git {
        commands.push(("initialize", "Initialize git repository…"));
    }
    if new_workspace {
        commands.insert(0, ("new-workspace", "New workspace…"));
    }
    commands
}

pub(super) fn project_menu_items(
    owner: WeakEntity<Project>,
    new_workspace: bool,
    cx: &App,
) -> Vec<MenuEntry> {
    let Some(view) = owner.upgrade() else {
        return Vec::new();
    };
    let project = view.read(cx);
    let Some(path) = project
        .state
        .as_ref()
        .map(|state| state.repo.clone())
        .or_else(|| {
            project
                .path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
        })
    else {
        return Vec::new();
    };
    let endpoint = project.endpoint.url();
    let settle_merged = project
        .state
        .as_ref()
        .and_then(|state| settle_merged::Plan::new(state).menu_label());
    let commands = project_commands(
        new_workspace,
        project.connection,
        project.state.as_ref().is_none_or(|state| state.git),
    );
    let close = commands
        .iter()
        .position(|(key, _)| *key == "close-project")
        .unwrap_or(commands.len());
    let mut items: Vec<MenuEntry> = commands
        .into_iter()
        .map(|(key, label)| {
            let owner = owner.clone();
            let path = path.clone();
            let endpoint = endpoint.clone();
            command_menu::item(key, label)
                .on_select(move |window, cx| match key {
                    "new-workspace" => {
                        let _ = owner.update(cx, |view, cx| view.open_workspace_form(window, cx));
                    }
                    "reveal" => cx.reveal_path(std::path::Path::new(&path)),
                    "copy-path" => cx.write_to_clipboard(ClipboardItem::new_string(path.clone())),
                    "close-project" => {
                        let _ = owner.update(cx, |_, cx| cx.emit(ProjectEvent::Close));
                    }
                    "start-server" => cx.dispatch_action(&crate::workbench::ManageProject {
                        endpoint: endpoint.clone(),
                        operation: "start".into(),
                    }),
                    "initialize" => {
                        let _ = owner.update(cx, |_, cx| cx.emit(ProjectEvent::Initialize));
                    }
                    _ => unreachable!(),
                })
                .into()
        })
        .collect();
    if let Some(label) = settle_merged {
        items.insert(
            close,
            gpui_cn::MenuItem::new("settle-merged", label)
                .icon(Icon::from(IconName::Archive).size(px(ICON)))
                .on_select(move |window, cx| {
                    let _ = owner.update(cx, |view, cx| settle_merged::request(view, window, cx));
                })
                .into(),
        );
    }
    items
}

impl settle_merged::Host for Project {
    fn settle_endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }

    fn settle_state(&self) -> Option<&State> {
        self.state.as_ref()
    }

    fn settled(&mut self, task: TaskInfo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(existing) = self.state.as_mut().and_then(|state| {
            state
                .tasks
                .iter_mut()
                .find(|existing| existing.id == task.id)
        }) {
            *existing = task;
        }
        self.regroup_workspaces();
        if let Some(selection) = &self.diff_selection {
            let _ = selection.send(self.selected.clone());
        }
        self.refresh(window, cx);
        window.refresh();
    }

    fn settle_report(&mut self, failures: Option<String>, _: bool, cx: &mut Context<Self>) {
        self.command_error = failures;
        cx.notify();
    }
}

pub(super) fn workspace_menu_items(
    owner: WeakEntity<Project>,
    id: &str,
    cx: &App,
) -> Vec<MenuEntry> {
    let Some(view) = owner.upgrade() else {
        return Vec::new();
    };
    let Some(state) = &view.read(cx).state else {
        return Vec::new();
    };
    let Some(task) = state.workspace(id) else {
        return Vec::new();
    };
    let mut entries = lifecycle_commands(task)
        .into_iter()
        .map(|(key, label, mutation)| {
            let enabled = match key {
                "settle" => task.can_settle(),
                "hibernate" => task.can_hibernate(),
                "wake" => task.can_wake(),
                "stop" => task.agent_running(),
                _ => true,
            };
            let mut item = command_item(key, label, owner.clone(), mutation);
            if let MenuEntry::Item(control) = item {
                item = control.disabled(!enabled).into();
            }
            item
        })
        .collect::<Vec<_>>();
    let report_owner = owner.clone();
    let report_id = task.workspace.as_deref().unwrap_or(id).to_owned();
    entries.push(
        command_menu::item("open-report", "Open report")
            .icon(Icon::from(IconName::FileText).size(px(ICON)))
            .on_select(move |window, cx| {
                let _ = report_owner.update(cx, |view, cx| {
                    view.open_workspace_report(&report_id, window, cx)
                });
            })
            .into(),
    );
    if crate::workspaces::agents(state, id)
        .iter()
        .any(|t| t.attention_id.is_some())
    {
        let owner = owner.clone();
        let id = task.workspace.as_deref().unwrap_or(id).to_owned();
        entries.push(
            command_menu::item("mark-unseen", "Mark as unseen")
                .on_select(move |window, cx| {
                    let _ =
                        owner.update(cx, |view, cx| view.mark_workspace_unseen(&id, window, cx));
                })
                .into(),
        );
    }
    if task.workspace_status.plan_pending() {
        let approve_owner = owner.clone();
        let approve_id = id.to_string();
        let send_owner = owner.clone();
        let send_id = id.to_string();
        entries.insert(
            0,
            command_menu::item("review-plan", "Review plan")
                .on_select(move |window, cx| {
                    let _ = approve_owner.update(cx, |view, cx| {
                        view.open_plan_review(approve_id.clone(), window, cx)
                    });
                })
                .into(),
        );
        entries.insert(
            1,
            command_menu::item("send-back-plan", "Send back…")
                .on_select(move |window, cx| {
                    let _ = send_owner.update(cx, |view, cx| {
                        view.open_plan_note(send_id.clone(), None, String::new(), window, cx)
                    });
                })
                .into(),
        );
    }
    if !entries.is_empty() {
        entries.push(MenuEntry::Separator);
    }
    let shell_owner = owner.clone();
    let task_id = id.to_owned();
    entries.push(
        command_menu::item("new-shell", "New shell")
            .on_select(move |window, cx| {
                let _ = shell_owner.update(cx, |view, cx| {
                    view.select(&task_id, window, cx);
                    view.new_shell(task_id.clone(), window, cx);
                });
            })
            .into(),
    );
    let path = if id == "root" {
        Some(state.repo.clone())
    } else {
        task.worktree.clone()
    };
    let branch = if id == "root" {
        Some("HEAD".into())
    } else {
        task.branch.clone()
    };
    if path.is_some() || branch.is_some() {
        entries.push(MenuEntry::Separator);
    }
    if let Some(path) = &path {
        let path = path.clone();
        entries.push(
            command_menu::item("copy-path", "Copy worktree path")
                .on_select(move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                })
                .into(),
        );
    }
    if let Some(branch) = branch {
        entries.push(
            command_menu::item("copy-branch", "Copy branch")
                .on_select(move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(branch.clone()));
                })
                .into(),
        );
    }
    if let Some(path) = path {
        entries.push(MenuEntry::Separator);
        entries.push(
            command_menu::item("reveal", "Reveal in Finder")
                .on_select(move |_, cx| {
                    cx.reveal_path(std::path::Path::new(&path));
                })
                .into(),
        );
    }
    entries
}

struct ConflictBlock<'a> {
    peer: &'a str,
    resolve_pending: bool,
}

fn conflict_blocks(task: &TaskInfo) -> Vec<ConflictBlock<'_>> {
    use std::collections::BTreeMap;
    let mut peers = BTreeMap::<&str, Vec<&crate::workspace_status::WorkspaceContext>>::new();
    for context in &task.workspace_status.context {
        if context.conflict
            && !context.ignored
            && let Some(peer) = context.peer.as_deref()
        {
            peers.entry(peer).or_default().push(context);
        }
    }
    peers
        .into_iter()
        .map(|(peer, contexts)| ConflictBlock {
            peer,
            resolve_pending: contexts.iter().any(|context| context.resolve_pending),
        })
        .collect()
}

pub(super) fn overlap_tooltip(task: &TaskInfo) -> Option<String> {
    (!conflict_blocks(task).is_empty()).then(|| "Merge conflict".into())
}

pub(super) fn first_overlap_peer(task: &TaskInfo) -> Option<String> {
    conflict_blocks(task)
        .first()
        .map(|block| block.peer.to_owned())
}

pub(super) fn overlap_menu_items(owner: WeakEntity<Project>, id: &str, cx: &App) -> Vec<MenuEntry> {
    let Some(view) = owner.upgrade() else {
        return Vec::new();
    };
    let Some(task) = view
        .read(cx)
        .state
        .as_ref()
        .and_then(|state| state.workspace(id))
    else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    let blocks = conflict_blocks(task);
    let show_headers = blocks.len() > 1;
    for block in blocks {
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        let peer = block.peer;
        if show_headers {
            let name = if peer == "main" {
                "main".to_owned()
            } else {
                view.read(cx)
                    .state
                    .as_ref()
                    .and_then(|state| state.workspace(peer))
                    .map(crate::workspaces::workspace_name)
                    .unwrap_or_else(|| "the other workspace".into())
            };
            entries.push(
                gpui_cn::MenuItem::new(
                    SharedString::from(format!("overlap-header-{peer}")),
                    crate::short_text::clip(
                        &format!("With {name}"),
                        crate::short_text::Limit::Menu,
                    ),
                )
                .disabled(true)
                .into(),
            );
        }
        let overlap_owner = owner.clone();
        let workspace_id = id.to_owned();
        let overlap_peer = peer.to_owned();
        entries.push(
            gpui_cn::MenuItem::new(
                SharedString::from(format!("overlap-open-{peer}")),
                "Open overlap",
            )
            .on_select(move |window, cx| {
                let _ = overlap_owner.update(cx, |view, cx| {
                    view.open_workspace_overlap(&workspace_id, &overlap_peer, window, cx);
                });
            })
            .into(),
        );
        let resolve_owner = owner.clone();
        let resolve_id = id.to_owned();
        let resolve_peer = peer.to_owned();
        entries.push(
            gpui_cn::MenuItem::new(
                SharedString::from(format!("overlap-resolve-{peer}")),
                "Resolve",
            )
            .disabled(block.resolve_pending)
            .on_select(move |window, cx| {
                let _ = resolve_owner.update(cx, |view, cx| {
                    view.task_command(
                        Mutation::ResolveOverlap {
                            task: resolve_id.clone(),
                            peer: resolve_peer.clone(),
                            base: None,
                        },
                        window,
                        cx,
                    )
                });
            })
            .into(),
        );
        let ignore_owner = owner.clone();
        let ignore_id = id.to_owned();
        let ignore_peer = peer.to_owned();
        entries.push(
            gpui_cn::MenuItem::new(
                SharedString::from(format!("overlap-ignore-{peer}")),
                "Ignore",
            )
            .disabled(block.resolve_pending)
            .on_select(move |window, cx| {
                let _ = ignore_owner.update(cx, |view, cx| {
                    view.task_command(
                        Mutation::IgnoreOverlap {
                            task: ignore_id.clone(),
                            peer: ignore_peer.clone(),
                        },
                        window,
                        cx,
                    )
                });
            })
            .into(),
        );
    }
    entries
}

fn command_item(
    key: &'static str,
    label: &'static str,
    owner: WeakEntity<Project>,
    mutation: Mutation,
) -> MenuEntry {
    (if key == "cancel-wait" {
        gpui_cn::MenuItem::new(key, label)
    } else {
        command_menu::item(key, label)
    })
    .on_select(move |window, cx| {
        let _ = owner.update(cx, |view, cx| {
            view.request_task_command(mutation.clone(), window, cx)
        });
    })
    .into()
}

fn lifecycle_commands(task: &TaskInfo) -> Vec<(&'static str, &'static str, Mutation)> {
    if task.stage.as_ref().is_some_and(|stage| {
        stage.kind.as_deref() == Some("resume") && (stage.queued || !stage.paused_agents.is_empty())
    }) {
        return vec![
            (
                "cancel-wait",
                "Cancel wait",
                Mutation::WaitWorkspace {
                    task: task.id.clone(),
                    after: None,
                    cancel: true,
                },
            ),
            (
                "start-stage",
                "Start anyway",
                Mutation::StartStage {
                    task: task.id.clone(),
                },
            ),
        ];
    }
    if matches!(task.status.as_str(), "setting_up" | "setup_failed") {
        return setup_commands(task);
    }
    let mut commands = Vec::new();
    commands.push((
        if task.settled { "unsettle" } else { "settle" },
        if task.settled { "Unsettle" } else { "Settle" },
        Mutation::Settle {
            task: task.id.clone(),
            settled: !task.settled,
            force: false,
        },
    ));
    if task.status != "hibernated" {
        commands.push((
            "hibernate",
            "Hibernate",
            Mutation::Hibernate {
                task: task.id.clone(),
            },
        ));
    } else {
        commands.push((
            "wake",
            "Wake",
            Mutation::Wake {
                task: task.id.clone(),
            },
        ));
    }
    commands.push((
        "stop",
        "Stop agent",
        Mutation::Stop {
            task: task.id.clone(),
        },
    ));
    if !task.agent_running() && !task.settled {
        commands.push((
            "dispatch",
            "Dispatch again",
            Mutation::Dispatch {
                task: task.id.clone(),
            },
        ));
    }
    commands
}

pub(super) fn setup_commands(task: &TaskInfo) -> Vec<(&'static str, &'static str, Mutation)> {
    if task.status != "setup_failed" || task.settled {
        return Vec::new();
    }
    vec![
        (
            "retry-setup",
            "Retry",
            Mutation::Dispatch {
                task: task.id.clone(),
            },
        ),
        (
            "skip-setup",
            "Start anyway",
            Mutation::StartAnyway {
                task: task.id.clone(),
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn guest_agents_offer_the_normal_workspace_lifecycle() {
        for status in ["working", "waiting", "hibernated", "exited", "idle"] {
            let task = TaskInfo {
                id: "child".into(),
                workspace: Some("leader".into()),
                manual: true,
                status: status.into(),
                has_terminal: true,
                ..Default::default()
            };
            let labels: Vec<_> = lifecycle_commands(&task)
                .iter()
                .map(|(_, label, _)| *label)
                .collect();
            assert!(labels.contains(&"Settle"));
            assert!(labels.contains(&"Stop agent"));
            assert!(labels.contains(&if status == "hibernated" {
                "Wake"
            } else {
                "Hibernate"
            }));
            assert_eq!(
                labels.contains(&"Dispatch again"),
                matches!(status, "hibernated" | "exited")
            );
        }
    }

    #[gpui_kit::test]
    fn guest_agent_menu_offers_the_workspace_report(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let window = cx.open_window(size(px(420.), px(400.)), |window, cx| {
            Project::new(endpoint, None, None, window, cx)
        });
        let project = window.root(cx).unwrap();
        project.update(cx, |view, _| {
            view.state = Some(super::super::test_support::state(
                vec![],
                vec![TaskInfo {
                    id: "child".into(),
                    workspace: Some("leader".into()),
                    manual: true,
                    status: "working".into(),
                    has_terminal: true,
                    workspace_status: crate::workspace_status::WorkspaceStatus::new("plan_pending"),
                    ..Default::default()
                }],
            ));
        });
        cx.update(|cx| {
            let labels: Vec<_> = workspace_menu_items(project.downgrade(), "child", cx)
                .into_iter()
                .filter_map(|entry| match entry {
                    MenuEntry::Item(item) => Some(item.label().to_string()),
                    _ => None,
                })
                .collect();
            assert!(labels.iter().any(|label| label == "Open report"));
            assert!(labels.iter().any(|label| label == "Stop agent"));
        });
    }

    #[gpui_kit::test]
    fn project_menus_offer_settle_merged_only_with_a_merged_unsettled_workspace(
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
        let window = cx.open_window(size(px(420.), px(400.)), |window, cx| {
            Project::new(endpoint, None, None, window, cx)
        });
        let project = window.root(cx).unwrap();
        let merged = |id: &str, status: &str, settled: bool| {
            let mut task = TaskInfo {
                id: id.into(),
                status: status.into(),
                has_terminal: true,
                settled,
                ..Default::default()
            };
            task.workspace_status.gate = crate::workspace_status::Gate::Merged;
            task
        };
        let live = TaskInfo {
            id: "live".into(),
            status: "working".into(),
            ..Default::default()
        };
        for (tasks, label) in [
            (vec![live.clone()], None),
            (vec![live.clone(), merged("settled", "done", true)], None),
            (
                vec![
                    live.clone(),
                    merged("idle", "done", false),
                    merged("busy", "working", false),
                ],
                Some("Settle merged (2)…"),
            ),
        ] {
            project.update(cx, |view, _| {
                view.state = Some(super::super::test_support::state(vec![], tasks));
            });
            for context in [true, false] {
                cx.update(|cx| {
                    let labels: Vec<_> = project_menu_items(project.downgrade(), context, cx)
                        .into_iter()
                        .filter_map(|entry| match entry {
                            MenuEntry::Item(item) => Some(item.label().to_string()),
                            _ => None,
                        })
                        .collect();
                    let settle: Vec<_> = labels
                        .iter()
                        .filter(|label| label.starts_with("Settle merged"))
                        .map(String::as_str)
                        .collect();
                    assert_eq!(settle, label.into_iter().collect::<Vec<_>>(), "{labels:?}");
                    if label.is_some() {
                        let close = labels.iter().position(|l| l == "Close project").unwrap();
                        assert_eq!(labels[close - 1], "Settle merged (2)…");
                    }
                });
            }
        }
    }

    #[gpui_kit::test]
    fn stop_agent_menu_asks_while_busy_and_cancel_keeps_the_agent(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/private/tmp/t660-stop-not-running.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let window = cx.open_window(size(px(600.), px(400.)), |window, cx| {
            Project::new(endpoint, None, None, window, cx)
        });
        let project = window.root(cx).unwrap();
        for status in ["working", "starting", "waiting", "stuck"] {
            cx.update_window(window.into(), |_, window, cx| {
                project.update(cx, |view, cx| {
                    view.state = Some(super::super::test_support::state(
                        vec![],
                        vec![TaskInfo {
                            id: "t1".into(),
                            status: status.into(),
                            has_terminal: true,
                            agent: Some("codex".into()),
                            ..Default::default()
                        }],
                    ));
                    view.request_task_command(Mutation::Stop { task: "t1".into() }, window, cx);
                    assert!(
                        view.state
                            .as_ref()
                            .unwrap()
                            .workspace("t1")
                            .unwrap()
                            .has_terminal
                    );
                });
            })
            .unwrap();
            assert!(cx.has_pending_prompt());
            cx.simulate_prompt_answer("Cancel");
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn workspace_menus_keep_lifecycle_report_and_path_groups(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/private/tmp/t440-menu-not-running.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let window = cx.open_window(size(px(420.), px(700.)), |window, cx| {
            Project::new(endpoint, None, None, window, cx)
        });
        let project = window.root(cx).unwrap();
        for review_enabled in [None, Some(true), Some(false)] {
            for (status, settled, lifecycle) in [
                ("working", false, vec!["Settle", "Hibernate", "Stop agent"]),
                (
                    "hibernated",
                    false,
                    vec!["Settle", "Wake", "Stop agent", "Dispatch again"],
                ),
                ("working", true, vec!["Unsettle", "Hibernate", "Stop agent"]),
            ] {
                project.update(cx, |view, _| {
                    view.state = Some(super::super::test_support::state(
                        vec![],
                        vec![TaskInfo {
                            id: "t1".into(),
                            agent: Some("codex".into()),
                            status: status.into(),
                            settled,
                            has_terminal: !settled,
                            session: Some(daemon::AgentSession {
                                agent: "codex".into(),
                                id: "s1".into(),
                            }),
                            worktree: Some("/fixture/worktree".into()),
                            branch: Some("treadle/menu".into()),
                            attention_id: Some("attention".into()),
                            review_enabled,
                            ..Default::default()
                        }],
                    ));
                });
                cx.update(|cx| {
                    let labels = workspace_menu_items(project.downgrade(), "t1", cx)
                        .into_iter()
                        .map(|entry| match entry {
                            MenuEntry::Item(item) => item.label().to_string(),
                            MenuEntry::Separator => "|".into(),
                            _ => panic!("unexpected workspace menu entry"),
                        })
                        .collect::<Vec<_>>();
                    let mut expected = lifecycle;
                    expected.extend([
                        "Open report",
                        "Mark as unseen",
                        "|",
                        "New shell",
                        "|",
                        "Copy worktree path",
                        "Copy branch",
                        "|",
                        "Reveal in Finder",
                    ]);
                    assert_eq!(labels, expected, "{status}, review {review_enabled:?}");
                });
            }
        }
    }

    fn overlap(
        peer: &str,
        path: &str,
        conflict: bool,
    ) -> crate::workspace_status::WorkspaceContext {
        serde_json::from_value(serde_json::json!({
            "text": format!("Overlaps {peer} in {path}:205"),
            "summary":"", "full":"", "detail":"", "colour":"amber",
            "peer":peer, "conflict":conflict, "tell":true, "paths":[path],
            "wait":{"task":"t322","after":peer,"enabled":true,"reason":null}
        }))
        .unwrap()
    }

    fn conflict_task() -> TaskInfo {
        let mut task = TaskInfo {
            id: "t322".into(),
            ..Default::default()
        };
        task.workspace_status.context = vec![
            overlap("t319", "views.rs", true),
            overlap("t319", "commands.rs", true),
            overlap("t320", "sidebar.rs", true),
            overlap("t321", "clean.rs", false),
        ];
        task
    }

    #[test]
    fn overlap_blocks_group_peers_and_exclude_clean_or_ignored_context() {
        let mut task = conflict_task();
        task.workspace_status
            .context
            .push(task.workspace_status.context[0].clone());
        let blocks = conflict_blocks(&task);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].peer, "t319");
        assert_eq!(blocks[1].peer, "t320");
        task.workspace_status.context[1].told_at = Some(1_730_000_000_000);
        assert_eq!(overlap_tooltip(&task).as_deref(), Some("Merge conflict"));
        for context in &mut task.workspace_status.context {
            context.resolve_pending = true;
        }
        assert_eq!(overlap_tooltip(&task).as_deref(), Some("Merge conflict"));
        for context in &mut task.workspace_status.context {
            context.ignored = true;
        }
        assert!(conflict_blocks(&task).is_empty());
        assert_eq!(overlap_tooltip(&task), None);
        assert_eq!(overlap_tooltip(&TaskInfo::default()), None);
    }

    #[test]
    fn overlap_tooltip_stays_plain_for_every_shared_part_state_and_peer_count() {
        let mut task = conflict_task();
        task.workspace_status
            .context
            .push(overlap("t319", "third.rs", true));
        for state in ["checking", "ready", "needs_hand", "lost"] {
            task.workspace_status.context[0].shared_part =
                Some(crate::workspace_status::SharedPart {
                    branch: "treadle/shared/t319-t322".into(),
                    commit: "abcdef0".into(),
                    base_task: "t319".into(),
                    state: state.into(),
                    summary: "full failure details stay in report".into(),
                    log: "/tmp/check.log".into(),
                });
            assert_eq!(overlap_tooltip(&task), Some("Merge conflict".into()));
        }
        task.workspace_status.context.truncate(1);
        assert_eq!(overlap_tooltip(&task).as_deref(), Some("Merge conflict"));
    }

    #[gpui_kit::test]
    fn overlap_menus_offer_only_overlap_resolve_ignore_and_never_enter_the_context_menu(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::unix("/private/tmp/t331-overlap-not-running.sock");
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let window = cx.open_window(size(px(420.), px(700.)), |window, cx| {
            Project::new(endpoint, None, None, window, cx)
        });
        let project = window.root(cx).unwrap();
        project.update(cx, |view, _| {
            view.state = Some(super::super::test_support::state(
                vec![],
                vec![
                    conflict_task(),
                    TaskInfo {
                        id: "t319".into(),
                        branch: Some("treadle/report-pages".into()),
                        ..Default::default()
                    },
                    TaskInfo {
                        id: "t320".into(),
                        label: Some("UI polish".into()),
                        branch: Some("treadle/ignored-branch".into()),
                        ..Default::default()
                    },
                ],
            ))
        });
        let labels = |entries: Vec<MenuEntry>| {
            entries
                .into_iter()
                .filter_map(|entry| {
                    if let MenuEntry::Item(item) = entry {
                        Some(item.label().to_string())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        cx.update(|cx| {
            assert_eq!(
                labels(overlap_menu_items(project.downgrade(), "t322", cx)),
                [
                    "With report-pages",
                    "Open overlap",
                    "Resolve",
                    "Ignore",
                    "With UI polish",
                    "Open overlap",
                    "Resolve",
                    "Ignore"
                ]
            );
            let entries = overlap_menu_items(project.downgrade(), "t322", cx);
            assert_eq!(
                entries
                    .iter()
                    .filter(|entry| matches!(entry, MenuEntry::Separator))
                    .count(),
                1
            );
            for entry in entries {
                if let MenuEntry::Item(item) = entry {
                    assert_eq!(
                        item.is_disabled(),
                        item.key().starts_with("overlap-header-")
                    );
                }
            }
            assert!(
                !workspace_menu_items(project.downgrade(), "t322", cx)
                    .iter()
                    .any(|entry| entry.key().is_some_and(|key| key.starts_with("overlap-")))
            );
        });
        project.update(cx, |view, _| {
            let task = view.state.as_mut().unwrap().workspace_mut("t322").unwrap();
            for context in &mut task.workspace_status.context {
                if context.peer.as_deref() == Some("t320") {
                    context.peer = Some("main".into());
                }
            }
        });
        cx.update(|cx| {
            assert_eq!(
                labels(overlap_menu_items(project.downgrade(), "t322", cx))[0],
                "With main"
            );
        });
        project.update(cx, |view, _| {
            let task = view.state.as_mut().unwrap().workspace_mut("t322").unwrap();
            task.workspace_status
                .context
                .retain(|context| context.peer.as_deref() == Some("t319"));
            for context in &mut task.workspace_status.context {
                context.peer_landed = true;
            }
        });
        cx.update(|cx| {
            assert_eq!(
                labels(overlap_menu_items(project.downgrade(), "t322", cx)),
                ["Open overlap", "Resolve", "Ignore"]
            )
        });
        project.update(cx, |view, _| {
            let task = view.state.as_mut().unwrap().workspace_mut("t322").unwrap();
            task.workspace_status.context[1].resolve_pending = true;
        });
        cx.update(|cx| {
            let entries = overlap_menu_items(project.downgrade(), "t322", cx);
            assert_eq!(entries.len(), 3);
            for entry in entries {
                let MenuEntry::Item(item) = entry else {
                    panic!("single peer needs no separator")
                };
                assert_eq!(item.is_disabled(), item.label() != "Open overlap");
            }
        });
        project.update(cx, |view, _| {
            let task = view.state.as_mut().unwrap().workspace_mut("t322").unwrap();
            for context in &mut task.workspace_status.context {
                context.ignored = true;
            }
        });
        cx.update(|cx| assert!(overlap_menu_items(project.downgrade(), "t322", cx).is_empty()));
    }

    #[test]
    fn collision_resume_wait_offers_cancel_and_start_without_a_destructive_remove_stage_action() {
        let task = TaskInfo {
            id: "t1".into(),
            stage: Some(crate::daemon::WorkspaceStage {
                kind: Some("resume".into()),
                after: "t2".into(),
                queued: true,
                paused_agents: vec!["t1".into()],
            }),
            ..Default::default()
        };
        let commands = lifecycle_commands(&task);
        assert_eq!(
            commands.iter().map(|(key, _, _)| *key).collect::<Vec<_>>(),
            ["cancel-wait", "start-stage"]
        );
        assert!(
            matches!(&commands[0].2,Mutation::WaitWorkspace{task,after:None,cancel:true} if task=="t1")
        );
    }

    #[test]
    fn setup_recovery_controls_use_retry_dispatch_and_explicit_bypass() {
        let mut task = TaskInfo {
            id: "t1".into(),
            status: "setting_up".into(),
            ..Default::default()
        };
        assert!(lifecycle_commands(&task).is_empty());
        task.status = "setup_failed".into();
        let commands = lifecycle_commands(&task);
        assert_eq!(
            commands
                .iter()
                .map(|(_, label, _)| *label)
                .collect::<Vec<_>>(),
            ["Retry", "Start anyway"]
        );
        assert!(matches!(&commands[0].2, Mutation::Dispatch {task} if task == "t1"));
        assert!(matches!(&commands[1].2, Mutation::StartAnyway {task} if task == "t1"));
    }

    #[test]
    fn lifecycle_menu_matches_current_agent_session_and_compaction_state() {
        let mut task = TaskInfo {
            id: "t1".into(),
            has_terminal: true,
            status: "working".into(),
            session: Some(daemon::AgentSession {
                agent: "claude".into(),
                id: "s1".into(),
            }),
            ..Default::default()
        };
        let labels = |task: &TaskInfo| {
            lifecycle_commands(task)
                .iter()
                .map(|(_, label, _)| *label)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(&task), ["Settle", "Hibernate", "Stop agent"]);
        task.compacting = true;
        assert_eq!(labels(&task), ["Settle", "Hibernate", "Stop agent"]);
        assert!(!task.can_hibernate());
        task.status = "hibernated".into();
        task.compacting = false;
        assert_eq!(
            labels(&task),
            ["Settle", "Wake", "Stop agent", "Dispatch again"]
        );
        task.settled = true;
        assert_eq!(labels(&task), ["Unsettle", "Wake", "Stop agent"]);
        task.settled = false;
        task.status = "exited".into();
        assert_eq!(
            labels(&task),
            ["Settle", "Hibernate", "Stop agent", "Dispatch again"]
        );
        task.id = "root".into();
        assert_eq!(
            labels(&task),
            ["Settle", "Hibernate", "Stop agent", "Dispatch again"]
        );
        assert!(!task.can_settle());
        task.status = "hibernated".into();
        assert_eq!(
            labels(&task),
            ["Settle", "Wake", "Stop agent", "Dispatch again"]
        );
        task.id = "t1".into();
        task.status = "done".into();
        assert_eq!(labels(&task), ["Settle", "Hibernate", "Stop agent"]);
        task.exit_code = Some(0);
        assert_eq!(
            labels(&task),
            ["Settle", "Hibernate", "Stop agent", "Dispatch again"]
        );
        task.settled = true;
        assert_eq!(labels(&task), ["Unsettle", "Hibernate", "Stop agent"]);
    }
    #[test]
    fn project_menu_contains_workspace_creation_reveal_and_copy_in_order() {
        use crate::workbench::Connection;
        assert_eq!(
            super::project_commands(true, Connection::Connected, true),
            [
                ("new-workspace", "New workspace…"),
                ("reveal", "Reveal in Finder"),
                ("copy-path", "Copy path"),
                ("close-project", "Close project"),
            ]
        );
        assert_eq!(
            super::project_commands(false, Connection::Connected, true),
            [
                ("reveal", "Reveal in Finder"),
                ("copy-path", "Copy path"),
                ("close-project", "Close project")
            ]
        );
        for context in [true, false] {
            assert!(
                super::project_commands(context, Connection::Stopped, true)
                    .contains(&("start-server", "Start server"))
            );
            assert!(
                !super::project_commands(context, Connection::Reconnecting, true)
                    .iter()
                    .any(|(key, _)| *key == "start-server"),
                "never offered while the server's pid is alive"
            );
        }
        for context in [true, false] {
            assert!(
                super::project_commands(context, Connection::Connected, false)
                    .contains(&("initialize", "Initialize git repository…"))
            );
        }
        let guest = TaskInfo {
            id: "t1".into(),
            workspace: Some("root".into()),
            status: "idle".into(),
            has_terminal: true,
            ..Default::default()
        };
        assert!(!guest.can_settle());
    }
}
