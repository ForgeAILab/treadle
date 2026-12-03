use super::*;

impl Project {
    pub fn new(
        endpoint: Endpoint,
        grid: Option<usize>,
        notification_clicks: Option<gpui_kit::base::async_util::Receiver<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal_updates = crate::terminal_preferences::watch();
        let terminal_poll = cx.spawn_in(window, async move |view, cx| {
            while let Ok(settings) = terminal_updates.recv().await {
                if view
                    .update_in(cx, |view, window, cx| {
                        view.sync_terminal_settings(settings, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let (updates, health) = daemon::poll_state(endpoint.clone());
        let watchdog = health.clone();
        cx.spawn_in(window, async move |view, cx| {
            loop {
                let due = Instant::now() + Duration::from_millis(250);
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                window_chrome::log_ui_stall(due, Instant::now());
                if view
                    .update_in(cx, |view, window, cx| {
                        view.sync_connection(&watchdog, false, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let poll = cx.spawn_in(window, async move |view, cx| {
            while let Ok(update) = updates.recv().await {
                if view
                    .update_in(cx, |view, window, cx| {
                        let state_updated = update.result.is_ok();
                        match update.result {
                            Ok(mut state) => {
                                view.memory.update(cx, |memory, cx| {
                                    memory.replace(state.memory.clone(), cx)
                                });
                                crate::permissions::observe(&view.endpoint, &state, cx);
                                let fixture_update = view.daemon_update.seed_fixture(&mut state);
                                if view.daemon_update.observe(&state) && !fixture_update {
                                    cx.emit(ProjectEvent::CheckUpdate);
                                }
                                let focus_setup = state
                                    .workspace(&view.selected)
                                    .is_some_and(|task| task.status == "setup_failed")
                                    && view
                                        .state
                                        .as_ref()
                                        .and_then(|state| state.workspace(&view.selected))
                                        .is_none_or(|task| task.status != "setup_failed");
                                view.workspace_ui.stops.observe(&mut state);
                                view.tree_activity
                                    .poll(&state, crate::workspace_report::now_ms());
                                view.update_sidebar_pointer(window, cx);
                                if view.sidebar_activity.can_regroup(Instant::now()) {
                                    view.workspace_groups.regroup(&state.tasks);
                                } else {
                                    view.workspace_groups.sync(&state.tasks);
                                }
                                let settled = |state: &State| {
                                    state
                                        .workspace(&view.selected)
                                        .is_some_and(|task| task.settled)
                                };
                                if view
                                    .state
                                    .as_ref()
                                    .is_some_and(|old| settled(old) != settled(&state))
                                {
                                    if let Some(selection) = &view.diff_selection {
                                        let _ = selection.send(view.selected.clone());
                                    }
                                }
                                view.state = Some(state);
                                let approved_plans: Vec<_> = view
                                    .plan_reviews
                                    .keys()
                                    .filter(|id| {
                                        id.strip_prefix("plan:")
                                            .and_then(|task| view.state.as_ref()?.workspace(task))
                                            .is_some_and(|task| task.plan.state == "approved")
                                    })
                                    .cloned()
                                    .collect();
                                for id in approved_plans {
                                    view.close_tab(&id, window, cx);
                                }
                                view.error = None;
                                view.refresh(window, cx);
                                if focus_setup {
                                    view.focus_empty_page(window, cx);
                                }
                                if let Some(id) = view.pending_workspace.clone()
                                    && view
                                        .state
                                        .as_ref()
                                        .is_some_and(|state| state.workspace(&id).is_some())
                                {
                                    view.pending_workspace = None;
                                    view.select(&id, window, cx);
                                }
                                view.select_notification(window, cx);
                                let requests = view
                                    .state
                                    .as_ref()
                                    .map(|state| state.open_files.clone())
                                    .unwrap_or_default();
                                for request in requests {
                                    if request.id > view.last_open_file {
                                        view.last_open_file = request.id;
                                        view.open_file(
                                            request.workspace,
                                            request.path,
                                            request.line,
                                            request.column,
                                            window,
                                            cx,
                                        );
                                    }
                                }
                            }
                            Err(message) => {
                                view.memory.update(cx, |memory, cx| {
                                    memory.disconnected(message.clone(), cx)
                                });
                                view.error = daemon::poll_error(
                                    message,
                                    update.reconnecting,
                                    view.state.is_some(),
                                );
                            }
                        }
                        view.sync_connection(&health, state_updated, window, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let (diff_selection, diff_poll) = if grid.is_none() {
            let (selection, updates) = daemon::poll_diff(endpoint.clone());
            let _ = selection.send(
                if window.is_visible() {
                    "root"
                } else {
                    "@hidden"
                }
                .into(),
            );
            let poll = cx.spawn_in(window, async move |view, cx| {
                while let Ok(update) = updates.recv().await {
                    if view
                        .update(cx, |view, cx| {
                            if update.id != view.selected {
                                return;
                            }
                            let changed = update.result.is_ok();
                            let previous_error = view.diff_error.clone();
                            update.apply(&mut view.diff, &mut view.diff_error);
                            if changed {
                                view.diff_generation = view.diff_generation.wrapping_add(1);
                                view.sync_file_changes(cx);
                            }
                            if changed || previous_error != view.diff_error {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            (Some(selection), Some(poll))
        } else {
            (None, None)
        };
        let workspace_form = cx.new(|cx| WorkspaceForm::new(window, cx));
        cx.subscribe_in(
            &workspace_form,
            window,
            |view, _, event, window, cx| match event {
                FormEvent::Create {
                    name,
                    branch,
                    prompt,
                    profile,
                    approve_plan,
                } => view.create_workspace(
                    name.clone(),
                    branch.clone(),
                    prompt.clone(),
                    profile.clone(),
                    *approve_plan,
                    cx,
                ),
                FormEvent::Cancel => {
                    view.form_anchor = None;
                    view.form_generation = view.form_generation.wrapping_add(1);
                    view.focus_terminal(window, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        let tab_menu = cx.new(MenuState::new);
        let project_menu = cx.new(MenuState::new);
        let project_actions_menu = cx.new(MenuState::new);
        for menu in [&project_menu, &project_actions_menu] {
            cx.subscribe_in(menu, window, |view, _, _, window, cx| {
                view.icon_tooltips.borrow_mut().sidebar_pause = Some(window.mouse_position());
                dismiss_tooltips(window, cx);
                cx.notify();
            })
            .detach();
        }
        let project_focus = cx.focus_handle().tab_stop(false);
        cx.on_focus_in(&project_focus, window, |_, _, cx| cx.notify())
            .detach();
        cx.on_focus_out(&project_focus, window, |_, _, _, cx| cx.notify())
            .detach();
        let workspace_ui = WorkspaceUi::new(endpoint.clone(), window, cx);
        let tab_focus = cx.focus_handle();
        let panels = cx.new(|cx| crate::monitor::Panels::new(endpoint.clone(), window, cx));
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &panels,
            window,
            |view, _, event: &crate::monitor::OpenWorkspace, window, cx| {
                view.open_workspace_for_need(&event.0, window, cx);
            },
        )
        .detach();
        if grid.is_some() {
            tab_focus.focus(window, cx);
        }
        let notification_clicks = notification_clicks.map(|clicks| {
            cx.spawn_in(window, async move |view, cx| {
                while let Ok(id) = clicks.recv().await {
                    if view
                        .update_in(cx, |view, window, cx| {
                            cx.activate(true);
                            window.activate_window();
                            view.pending_notification = Some(id);
                            view.select_notification(window, cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        Self {
            memory: Self::memory_panel(endpoint.clone(), window, cx),
            memory_notes: HashMap::new(),
            path: None,
            merge_report: Self::new_merge_report(endpoint.clone(), window, cx),
            merge_selected: None,
            files_tree: Self::file_browser(window, cx),
            inspector_tab: InspectorTab::Specs,
            inspector_focus: cx.focus_handle(),
            managed: false,
            presented: true,
            connection: crate::workbench::Connection::Connected,
            daemon_update: Default::default(),
            panels,
            restore_tab: None,
            workspace_ui,
            endpoint,
            grid,
            state: None,
            workspace_groups: WorkspaceGroups::default(),
            sidebar_activity: SidebarActivity::default(),
            tree_activity: ActivityHistory::default(),
            sidebar_bounds: Rc::default(),
            terminals: HashMap::new(),
            files: HashMap::new(),
            diff_tabs: HashMap::new(),
            plan_reviews: HashMap::new(),
            spec_tabs: HashMap::new(),
            last_open_file: 0,
            terminal_settings: Default::default(),
            _terminal_poll: terminal_poll,
            selected: "root".into(),
            error: None,
            project_open: true,
            projects_open: true,
            specs_open: true,
            changes_open: true,
            diff_tree: false,
            changes_conflicts_only: false,
            spec_expansion: PlanExpansion::default(),
            task_expansion: PlanExpansion::default(),
            collapsed_directories: HashSet::new(),
            diff: None,
            diff_generation: 0,
            diff_error: None,
            changes_reveal: None,
            changes_list: ListState::new(0, ListAlignment::Top, px(ROW * 10.)),
            changes_rows: Rc::default(),
            changes_cache: Default::default(),
            diff_selection,
            tabs: HashMap::new(),
            tab_scroll: HashMap::new(),
            panes: Default::default(),
            pane_menus: HashMap::new(),
            tab_context_menus: HashMap::new(),
            run_pending: HashSet::new(),
            sidebar_shell_menus: HashMap::new(),
            shell_visibility: HashSet::new(),
            drop_zone: None,
            bulk_close: None,
            rename_shell: None,
            plan_dialog: None,
            pane_area: size(px(0.), px(0.)),
            pane_minimum: size(px(160.), px(128.)),
            panel_widths: Default::default(),
            live_panel_widths: (PROJECT_WIDTH, INSPECTOR_WIDTH),
            pending_agent_panes: HashMap::new(),
            workspace_menus: HashMap::new(),
            workspace_agent_menus: HashMap::new(),
            spec_task_menus: HashMap::new(),
            overlap_menus: HashMap::new(),
            project_menu,
            project_actions_menu,
            project_focus,
            tab_menu,
            workspace_form,
            form_anchor: None,
            form_generation: 0,
            pending_workspace: None,
            pending_notification: None,
            command_error: None,
            pending_shells: HashSet::new(),
            tab_focus,
            empty_focus: cx.focus_handle(),
            empty_agent_focus: cx.focus_handle(),
            project_scroll: PanelScroll::default(),
            specs_scroll: PanelScroll::default(),
            icon_tooltips: Rc::default(),
            _poll: poll,
            _diff_poll: diff_poll,
            _sidebar_idle: None,
            _notification_clicks: notification_clicks,
        }
    }

    pub(super) fn sync_connection(
        &mut self,
        health: &daemon::StatePollHealth,
        state_updated: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let mut stream_notice = None;
        if state_updated {
            for (id, session) in &self.terminals {
                session.stream_health.observe(
                    self.state
                        .as_ref()
                        .and_then(|state| state.workspace(id))
                        .and_then(|task| task.last_output_at),
                    now,
                );
            }
        }
        if !self.managed || self.presented {
            for id in self.visible_ids() {
                let selected = self
                    .tabs
                    .get(&self.selected)
                    .is_some_and(|tabs| tabs.get(&id).is_some());
                if !selected {
                    continue;
                }
                let task = self.state.as_ref().and_then(|state| state.workspace(&id));
                let expected = task.is_some_and(TaskInfo::agent_running)
                    || self
                        .tabs
                        .get(&self.selected)
                        .and_then(|tabs| tabs.get(&id))
                        .is_some_and(|tab| tab.kind == TabKind::Shell && !tab.exited);
                let Some(session) = self
                    .terminals
                    .get(&id)
                    .filter(|session| expected && !session.snapshot)
                else {
                    continue;
                };
                if matches!(
                    session.terminal.read(cx).status(),
                    gpui_cn::terminal::TerminalStatus::Exited(_)
                        | gpui_cn::terminal::TerminalStatus::Failed(_)
                ) {
                    session.stream_health.closed();
                }
                let notice = session.stream_health.current(now);
                if let Some(notice) = notice {
                    stream_notice = Some(notice);
                    if session.stream_health.should_reconnect(now) {
                        self.open_terminal(&id, window, cx);
                    }
                }
            }
        }
        let (state_stale, state_error) = health.notice(now);
        let reconnecting = state_stale || stream_notice.is_some();
        let error =
            state_error.or_else(|| stream_notice.map(|notice| format!("Reconnecting… {notice}")));
        let connection = crate::workbench::Connection::from_server(
            daemon::server_lease_state(&self.endpoint),
            reconnecting,
        );
        let server_changed = self
            .daemon_update
            .observe_server(daemon::server_status(&self.endpoint));
        if connection == crate::workbench::Connection::Connected
            && !self.daemon_update.updating()
            && !self
                .daemon_update
                .server
                .as_ref()
                .is_some_and(|server| server.starting)
        {
            self.daemon_update.server_popup_open = false;
        }
        let stale_changed = self.sidebar_activity.set_board_stale(state_stale);
        if self.connection != connection || self.error != error || stale_changed || server_changed {
            self.connection = connection;
            self.error = error;
            crate::workbench::record_poll_for(&self.endpoint, connection, cx);
            cx.notify();
        }
    }

    fn sync_terminal_settings(
        &mut self,
        settings: crate::terminal_colors::TerminalSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if settings == self.terminal_settings {
            return;
        }
        let rebuild = settings.scrollback_lines != self.terminal_settings.scrollback_lines
            || settings.term != self.terminal_settings.term
            || (settings.cursor_style == crate::terminal_colors::CursorStyle::Auto
                && self.terminal_settings.cursor_style != settings.cursor_style)
            || (settings.cursor_blink.is_none() && self.terminal_settings.cursor_blink.is_some());
        let font_size_changed = settings.font_size != self.terminal_settings.font_size;
        self.terminal_settings = settings.clone();
        if rebuild {
            // Reconnect viewers to rebuild the engine's immutable history limit.
            // The daemon continues owning the same PTYs and replays their output.
            self.terminals.clear();
            self.refresh(window, cx);
        } else {
            for session in self.terminals.values_mut() {
                session.option_as_meta = settings.option_as_meta;
                if font_size_changed {
                    session.passive_base_font.set(None);
                }
                session.terminal.update(cx, |terminal, cx| {
                    if font_size_changed {
                        terminal.reset_font_size(cx);
                    }
                    terminal.set_colors(crate::theme::terminal_colors(&settings), cx);
                    terminal.set_appearance(crate::terminal_preferences::appearance(&settings), cx);
                });
            }
        }
        cx.notify();
    }

    pub(super) fn visible_ids(&self) -> Vec<String> {
        let Some(state) = &self.state else {
            return Vec::new();
        };
        if let Some(count) = self.grid {
            state
                .workspaces()
                .filter(|task| task.has_terminal)
                .take(count)
                .map(|task| task.id.clone())
                .collect()
        } else {
            self.panes
                .panes()
                .into_iter()
                .filter_map(|pane| pane.active.as_ref())
                .filter(|tab| {
                    self.tabs
                        .get(&tab.workspace)
                        .and_then(|tabs| tabs.get(&tab.id))
                        .is_some_and(|tab| matches!(tab.kind, TabKind::Agent | TabKind::Shell))
                })
                .map(|tab| tab.id.clone())
                .collect()
        }
    }

    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.state else { return };
        self.terminals.retain(|id, _| {
            state
                .workspace(id)
                .is_some_and(TaskInfo::has_agent_terminal)
                || state
                    .workspaces()
                    .any(|task| task.shells.iter().any(|shell| shell.id == *id))
        });
        if state.workspace(&self.selected).is_none() {
            self.set_selection("root".into());
        }
        // Workspace projection, pending agent selection, and report visibility.
        self.ensure_report_views(window, cx);
        self.sync_workspace_ui(cx);
        self.sync_merge_panel(window, cx);
        if let Some(tab) = self.restore_tab.take()
            && let Some(tabs) = self.tabs.get_mut(&self.selected)
        {
            tabs.select(&tab);
        }
        self.sync_panes(cx);
        if let Some(state) = &self.state {
            spec_tree::sync_expansion(state, &mut self.spec_expansion);
            for task in state.workspaces() {
                if (task.status != "hibernated" || task.paused)
                    && let Some(session) = self.terminals.get_mut(&task.id)
                {
                    session.snapshot = false;
                }
                if let Some(session) = self.terminals.get(&task.id) {
                    session.sync_input(task, cx);
                }
                self.tab_scroll.entry(task.id.clone()).or_default();
                for menus in [
                    &mut self.workspace_menus,
                    &mut self.workspace_agent_menus,
                    &mut self.spec_task_menus,
                    &mut self.overlap_menus,
                ] {
                    if !menus.contains_key(&task.id) {
                        let menu = cx.new(MenuState::new);
                        cx.subscribe_in(&menu, window, |view, _, event, window, cx| {
                            if matches!(event, MenuEvent::Opened | MenuEvent::Closed) {
                                view.icon_tooltips.borrow_mut().sidebar_pause =
                                    Some(window.mouse_position());
                                dismiss_tooltips(window, cx);
                                cx.notify();
                            }
                        })
                        .detach();
                        menus.insert(task.id.clone(), menu);
                    }
                }
            }
        }
        let visible = if !self.managed || self.presented {
            self.visible_ids()
        } else {
            Vec::new()
        };
        if self.grid.is_some() && !visible.contains(&self.selected) {
            self.selected = visible.first().cloned().unwrap_or_else(|| "root".into());
        }
        for id in &visible {
            self.open_terminal(id, window, cx);
        }
        for (id, session) in &self.terminals {
            let visible = visible.contains(id);
            if visible != self.shell_visibility.contains(id)
                && self
                    .tabs
                    .values()
                    .any(|tabs| tabs.get(id).is_some_and(|tab| tab.kind == TabKind::Shell))
            {
                if visible {
                    self.shell_visibility.insert(id.clone());
                } else {
                    self.shell_visibility.remove(id);
                }
                let _ = daemon::mutate(
                    self.endpoint.clone(),
                    daemon::Mutation::ShellVisibility {
                        id: id.clone(),
                        visible,
                    },
                );
            }
            if visible && !session.terminal.read(cx).is_visible() {
                session.reveal();
            }
            session
                .terminal
                .update(cx, |terminal, cx| terminal.set_visible(visible, cx));
        }
    }

    fn open_terminal(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((owner, kind, exited, is_check)) = self.tabs.iter().find_map(|(owner, tabs)| {
            tabs.get(id)
                .map(|tab| (owner.clone(), tab.kind, tab.exited, tab.is_check))
        }) else {
            return;
        };
        let hosted_dormant = kind == TabKind::Shell
            && self
                .state
                .as_ref()
                .and_then(|state| state.workspace(&owner))
                .and_then(|task| task.shells.iter().find(|shell| shell.id == id))
                .and_then(|shell| shell.terminal_status.as_deref())
                .is_some_and(|status| matches!(status, "closed_when_idle" | "lost_control"));
        if matches!(
            kind,
            TabKind::File
                | TabKind::Plan
                | TabKind::Spec
                | TabKind::Report
                | TabKind::Overlap
                | TabKind::Overview
        ) || (exited && kind == TabKind::Shell && !is_check && !hosted_dormant)
        {
            return;
        }
        let now = Instant::now();
        let mut reconnect_notice = None;
        if let Some(session) = self.terminals.get(id) {
            if hosted_dormant {
                return;
            }
            let expected = kind == TabKind::Shell
                || self
                    .state
                    .as_ref()
                    .and_then(|state| state.workspace(id))
                    .is_some_and(TaskInfo::agent_running);
            if expected && !session.snapshot {
                if matches!(
                    session.terminal.read(cx).status(),
                    gpui_cn::terminal::TerminalStatus::Exited(_)
                        | gpui_cn::terminal::TerminalStatus::Failed(_)
                ) {
                    session.stream_health.closed();
                }
                reconnect_notice = session.stream_health.current(now);
                if reconnect_notice.is_some() && !session.stream_health.should_reconnect(now) {
                    return;
                }
            }
            let restarting = !exited
                && (expected && !session.snapshot && session.stream_health.should_reconnect(now)
                    || kind == TabKind::Shell
                        && crate::terminal_pane::reconnect_shell(
                            session.terminal.read(cx).status(),
                            true,
                        )
                    || kind == TabKind::Agent
                        && self
                            .state
                            .as_ref()
                            .and_then(|state| state.workspace(id))
                            .is_some_and(|task| {
                                crate::terminal_pane::reconnect_agent(
                                    session.terminal.read(cx).status(),
                                    task.agent_running(),
                                    task.status == "hibernated",
                                    session.snapshot,
                                )
                            }));
            if !restarting {
                return;
            }
            if let Some(notice) = reconnect_notice {
                eprintln!("terminal {id} reconnecting: {notice}");
            }
            self.terminals.remove(id);
        }
        let (source, peer) = StreamSource::new();
        let settings = self.terminal_settings.clone();
        let snapshot = kind == TabKind::Agent
            && self
                .state
                .as_ref()
                .and_then(|state| state.workspace(id))
                .is_some_and(|task| task.status == "hibernated" && !task.paused);
        let (stream, stream_health) = match kind {
            TabKind::File
            | TabKind::Diff
            | TabKind::Plan
            | TabKind::Spec
            | TabKind::Report
            | TabKind::Overlap
            | TabKind::Overview => return,
            TabKind::Agent if snapshot => {
                let worktree = self
                    .state
                    .as_ref()
                    .and_then(|state| state.workspace(id))
                    .and_then(|task| task.worktree.clone());
                if let Some(worktree) = worktree {
                    daemon::connect_snapshot_watched(
                        self.endpoint.clone(),
                        id.into(),
                        worktree.into(),
                        self.state
                            .as_ref()
                            .and_then(|state| state.workspace(id))
                            .is_some_and(|task| task.workspace.is_some()),
                        peer,
                    )
                } else {
                    daemon::connect_terminal_watched(self.endpoint.clone(), id.into(), peer)
                }
            }
            TabKind::Agent => {
                daemon::connect_terminal_watched(self.endpoint.clone(), id.into(), peer)
            }
            TabKind::Shell => daemon::connect_shell_watched(self.endpoint.clone(), id.into(), peer),
        };
        let (source, input) =
            crate::terminal_input::with_input(crate::terminal_pane::PassiveSource::new(
                Engine::new(
                    source,
                    EngineOptions::default()
                        .with_respond_to_queries(false)
                        .with_scrollback_lines(Some(settings.scrollback_lines))
                        .with_terminfo_name(settings.term.to_string()),
                ),
                stream_health.clone(),
            ));
        let terminal = cx.new(|cx| {
            TerminalState::new(
                source,
                crate::terminal_preferences::config(&settings),
                window,
                cx,
            )
        });
        cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
        let tab_id = id.to_owned();
        cx.subscribe(&terminal, move |view, _, event, cx| {
            match event {
                TerminalEvent::Focused => {
                    if !view.visible_ids().contains(&tab_id) {
                        return;
                    }
                    view.set_selection(owner.clone());
                    if let Some(tabs) = view.tabs.get_mut(&owner) {
                        tabs.select(&tab_id);
                    }
                    view.panes.show(crate::panes::Tab {
                        workspace: owner.clone(),
                        id: tab_id.clone(),
                    });
                }
                TerminalEvent::Bell => crate::notifications::bell(),
                TerminalEvent::Notification { title, body } => {
                    let messages = vec![crate::notifications::Notification {
                        task_id: owner.clone(),
                        task_title: crate::short_text::clip(&title, crate::short_text::Limit::Row),
                        body: crate::short_text::clip(
                            &body,
                            crate::short_text::Limit::Notification,
                        ),
                    }];
                    let messages = if let Some(state) = &view.state {
                        crate::notifications::qualify(&state.name, &state.repo, messages)
                    } else {
                        messages
                    };
                    let _ = crate::notifications::deliver(messages);
                }
                TerminalEvent::TitleChanged | TerminalEvent::CwdChanged => {}
                TerminalEvent::Exited(_) | TerminalEvent::Failed(_) => {
                    // Socket closure is not process exit; daemon state owns tab lifecycle.
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        let reset_owner = cx.weak_entity();
        let reset_id = id.to_owned();
        let mut session = Session::new(terminal, stream, snapshot, input, cx, move |window, cx| {
            let _ = reset_owner.update(cx, |view, cx| {
                view.task_command(
                    daemon::Mutation::ResetModes {
                        id: reset_id.clone(),
                    },
                    window,
                    cx,
                )
            });
        });
        if let Some(notice) = reconnect_notice {
            stream_health.retrying(notice, now);
        }
        stream_health.observe(
            self.state
                .as_ref()
                .and_then(|state| state.workspace(id))
                .and_then(|task| task.last_output_at),
            now,
        );
        session.stream_health = stream_health;
        cx.observe(&session.menu, |_, _, cx| cx.notify()).detach();
        cx.observe(&session.tab_menu, |_, _, cx| cx.notify())
            .detach();
        session.option_as_meta = settings.option_as_meta;
        if kind == TabKind::Shell && !is_check {
            let history = cx.new(|cx| {
                crate::terminal_pane::HistoryView::new(
                    self.endpoint.clone(),
                    id.into(),
                    &settings,
                    window,
                    cx,
                )
            });
            cx.observe(&history, |_, _, cx| cx.notify()).detach();
            session.history = Some(history);
        }
        if kind == TabKind::Agent {
            let input = self
                .workspace_ui
                .wake_inputs
                .entry(id.into())
                .or_insert_with(|| {
                    let input = cx.new(|_| {
                        crate::terminal_pane::WakeInput::new(self.endpoint.clone(), id.into())
                    });
                    cx.observe(&input, |_, _, cx| cx.notify()).detach();
                    input
                })
                .clone();
            session.wake_input = Some(input);
            if let Some(task) = self.state.as_ref().and_then(|s| s.workspace(id)) {
                session.sync_input(task, cx);
            }
        }
        self.terminals.insert(id.into(), session);
    }

    pub(super) fn select_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let owner = self
            .tabs
            .iter()
            .find_map(|(owner, tabs)| tabs.get(id).map(|_| owner.clone()));
        let Some(owner) = owner else { return };
        self.set_selection(owner.clone());
        self.panes.show(crate::panes::Tab {
            workspace: owner.clone(),
            id: id.into(),
        });
        if let Some(tabs) = self.tabs.get_mut(&owner) {
            tabs.select(id);
        }
        self.refresh(window, cx);
        self.focus_terminal(window, cx);
        cx.emit(ProjectEvent::Selected);
        cx.notify();
    }

    pub(super) fn set_selection(&mut self, id: String) {
        if self.selected != id {
            self.task_expansion.select(&id);
            self.workspace_ui.select(&id);
            self.selected = id;
            self.diff = None;
            self.diff_generation = self.diff_generation.wrapping_add(1);
            self.changes_conflicts_only = false;
            self.diff_error = None;
            if let Some(selection) = &self.diff_selection {
                let _ = selection.send(self.selected.clone());
            }
        }
    }

    pub(super) fn select(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_workspace_for_need(id, window, cx);
    }

    pub(super) fn select_workspace(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The workspace owns the pane; each task retains its own agent tab.
        let requested = id.to_string();
        let owner = if self.grid.is_none() {
            self.state
                .as_ref()
                .and_then(|s| {
                    let task = s.workspace(id).or_else(|| {
                        s.workspaces()
                            .find(|task| task.shells.iter().any(|shell| shell.id == id))
                    })?;
                    crate::workspaces::owner(s, &task.id)
                })
                .map(|t| t.id.clone())
        } else {
            None
        };
        let id = owner.as_deref().unwrap_or(id);
        if self
            .state
            .as_ref()
            .and_then(|state| state.workspace(id))
            .is_none()
            || (self.grid.is_some() && !self.visible_ids().iter().any(|visible| visible == id))
        {
            return;
        }
        self.set_selection(id.to_owned());
        self.task_expansion.select(&requested);
        self.workspace_ui.select(id);
        if let Some(state) = &self.state {
            spec_tree::open_task(state, &requested, &mut self.spec_expansion);
        }
        self.regroup_workspaces();
        self.reveal_workspace(id);
        self.refresh(window, cx);
        if select_task_tab(&mut self.tabs, id, &requested) && self.grid.is_some() {
            self.refresh(window, cx);
        }
        if self.grid.is_none() {
            let selected = self.tabs.get(id).and_then(|tabs| tabs.selected.clone());
            if let Some(tab) = selected {
                self.show_workspace_tabs(id, &tab);
            } else {
                self.panes.keep_workspace(id);
                self.panes.show_empty(id.into());
            }
            self.sync_pane_context();
            self.refresh(window, cx);
        }
        self.focus_terminal(window, cx);
        cx.emit(ProjectEvent::Selected);
        cx.notify();
    }

    pub(super) fn select_notification(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.pending_notification.as_deref()
            && self.state.as_ref().is_some_and(|state| {
                let overlap = crate::notifications::overlap_target(target);
                let task = overlap
                    .as_ref()
                    .map(|(task, _)| task.as_str())
                    .unwrap_or(target);
                state.workspace(task).is_some()
            })
        {
            let target = self.pending_notification.take().unwrap();
            if let Some((workspace, peer)) = crate::notifications::overlap_target(&target) {
                self.open_workspace_overlap(&workspace, &peer, window, cx);
            } else {
                self.open_workspace_for_need(&target, window, cx);
                cx.emit(crate::monitor::OpenWorkspace(target));
            }
        }
    }

    pub(super) fn focus_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(spec) = self
            .panes
            .active()
            .and_then(|tab| self.spec_tabs.get(&tab.id))
        {
            spec.read(cx).focus.clone().focus(window, cx);
            return;
        }
        if let Some(review) = self
            .panes
            .active()
            .and_then(|tab| self.plan_reviews.get(&tab.id))
        {
            review.focus.focus(window, cx);
            return;
        }
        if let Some(viewer) = self
            .panes
            .active()
            .and_then(|tab| self.memory_notes.get(&tab.id))
        {
            viewer.read(cx).focus.clone().focus(window, cx);
            return;
        }
        if let Some(viewer) = self.panes.active().and_then(|tab| self.files.get(&tab.id)) {
            viewer.read(cx).focus_handle(cx).focus(window, cx);
            return;
        }
        if self.managed && !self.presented {
            return;
        }
        if self
            .state
            .as_ref()
            .and_then(|state| state.workspace(&self.selected))
            .is_some_and(|task| task.status == "setup_failed")
        {
            self.focus_empty_page(window, cx);
            return;
        }
        if self
            .state
            .as_ref()
            .and_then(|s| s.workspace(&self.selected))
            .is_some_and(|t| t.settled)
        {
            self.tab_focus.focus(window, cx);
            return;
        }
        if let Some(pane) = self.panes.pane(self.panes.focused)
            && let Some(index) = pane
                .tabs
                .iter()
                .position(|tab| pane.active.as_ref() == Some(tab))
            && let Some(scroll) = self.tab_scroll.get(&format!("pane-{}", pane.id))
        {
            scroll.scroll_to_item(index);
            let scroll = scroll.clone();
            // A newly mounted workspace strip needs its bounds/overflow first.
            window.defer(cx, move |window, _| {
                scroll.scroll_to_item(index);
                window.refresh();
            });
        }
        if let Some(session) = self
            .panes
            .active()
            .and_then(|tab| self.terminals.get(&tab.id))
        {
            session
                .terminal
                .read(cx)
                .focus_handle()
                .clone()
                .focus(window, cx);
        } else {
            self.tab_focus.focus(window, cx);
        }
    }
}

fn select_task_tab(tabs: &mut HashMap<String, WorkspaceTabs>, workspace: &str, task: &str) -> bool {
    let Some(tabs) = tabs.get_mut(workspace) else {
        return false;
    };
    tabs.select_leading(workspace, task);
    true
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use core::prelude::v1::test;

    #[gpui_kit::test]
    fn closed_selected_terminal_shows_reconnecting_and_replaces_its_stream(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_cn::terminal::{FixtureSource, TerminalConfig};
        use gpui_kit::base::Root;
        use gpui_kit::test::TestWindowExt as _;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let project = cx.new(|cx| {
                let endpoint = Endpoint::unix("/tmp/treadle-disconnected-terminal-test.sock");
                let mut view = Project::new(endpoint, None, None, window, cx);
                let mut task = super::super::test_support::task("t1", "app");
                task.has_terminal = true;
                task.status = "working".into();
                task.last_output_at = Some(100);
                let state = super::super::test_support::state(vec![], vec![task]);
                view.tabs
                    .entry("t1".into())
                    .or_default()
                    .sync_agents(&crate::workspaces::agents(&state, "t1"));
                view.state = Some(state);
                view.selected = "t1".into();
                view.panes.show(crate::panes::Tab {
                    workspace: "t1".into(),
                    id: "t1".into(),
                });
                let (source, input) =
                    crate::terminal_input::with_input(FixtureSource::new("quiet terminal"));
                let terminal =
                    cx.new(|cx| TerminalState::new(source, TerminalConfig::default(), window, cx));
                let original = terminal.entity_id();
                let mut session = Session::new(
                    terminal,
                    daemon::TerminalStream {
                        resize: std::sync::mpsc::channel().0,
                        output: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                        live_output: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                    },
                    false,
                    input,
                    cx,
                    |_, _| {},
                );
                session.snapshot = true;
                session.stream_health.delivered();
                view.terminals.insert("t1".into(), session);
                let health = daemon::StatePollHealth::default();
                view.sync_connection(&health, true, window, cx);
                assert_eq!(view.connection, crate::workbench::Connection::Connected);
                assert_eq!(view.terminals["t1"].terminal.entity_id(), original);
                view.terminals["t1"].stream_health.closed();
                view.terminals["t1"].stream_health.current(Instant::now());
                view.open_terminal("t1", window, cx);
                assert_eq!(view.terminals["t1"].terminal.entity_id(), original);
                view.terminals.get_mut("t1").unwrap().stream_health = Default::default();
                view.terminals["t1"].stream_health.delivered();
                view.sync_connection(&health, true, window, cx);
                view.terminals.get_mut("t1").unwrap().snapshot = false;
                view.state
                    .as_mut()
                    .unwrap()
                    .workspace_mut("t1")
                    .unwrap()
                    .last_output_at = Some(101);
                view.sync_connection(&health, true, window, cx);
                assert_eq!(
                    view.terminals["t1"]
                        .stream_health
                        .current(Instant::now() + Duration::from_secs(3)),
                    Some("Terminal output delayed")
                );
                view.terminals["t1"].stream_health.delivered();
                view.terminals["t1"].stream_health.closed();
                view.sync_connection(&health, false, window, cx);
                assert_eq!(view.connection, crate::workbench::Connection::Reconnecting);
                assert!(
                    !view.sidebar_activity.board_stale(),
                    "a stalled stream leaves the board live"
                );
                assert_eq!(
                    view.error.as_deref(),
                    Some("Reconnecting… Terminal stream closed")
                );
                assert_ne!(view.terminals["t1"].terminal.entity_id(), original);
                assert!(
                    view.terminals["t1"].history.is_none(),
                    "agent tabs never request archived shell history"
                );
                view
            });
            Root::new(project, window, cx)
        });
        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
    }

    #[test]
    fn owner_and_guest_clicks_select_their_own_tabs_and_specs_rows() {
        let mut owner = super::super::test_support::task("t97", "core");
        owner.has_terminal = true;
        let mut guest = super::super::test_support::task("t104", "core");
        guest.has_terminal = true;
        guest.workspace = Some(owner.id.clone());
        let state = super::super::test_support::state(vec![], vec![owner, guest]);
        let mut tabs = HashMap::new();
        tabs.entry("t97".into())
            .or_insert_with(WorkspaceTabs::default)
            .sync_agents(&crate::workspaces::agents(&state, "t97"));
        for requested in ["t104", "t97", "t104", "t97"] {
            let workspace = crate::workspaces::owner(&state, requested).unwrap();
            assert_eq!(workspace.id, "t97");
            assert!(select_task_tab(&mut tabs, &workspace.id, requested));
            assert_eq!(tabs["t97"].active().unwrap().id, requested);
            assert_eq!(
                spec_tree::selected_task(&workspace.id, tabs.get(&workspace.id)),
                Some(requested)
            );
            tabs.get_mut("t97")
                .unwrap()
                .sync_agents(&crate::workspaces::agents(&state, "t97"));
            assert_eq!(
                spec_tree::selected_task(&workspace.id, tabs.get(&workspace.id)),
                Some(requested)
            );
        }
        assert_eq!(spec_tree::selected_task("draft", None), Some("draft"));
        assert_eq!(
            spec_tree::selected_task("draft", Some(&WorkspaceTabs::default())),
            Some("draft")
        );
    }

    #[gpui_kit::test]
    fn replacing_and_evicting_terminal_sessions_closes_their_websockets(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::base::Root;
        use std::sync::mpsc;
        use tungstenite::{Message, error::Error as WsError};

        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });

        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (accepted_tx, accepted_rx) = mpsc::channel();
        let (closed_tx, closed_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            use std::io::Write as _;
            use std::os::fd::AsRawFd as _;
            let mut readers = Vec::new();
            let mut ws_count = 0usize;
            while ws_count < 3 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut peek = [0u8; 4];
                let n = unsafe {
                    libc::recv(
                        socket.as_raw_fd(),
                        peek.as_mut_ptr().cast(),
                        peek.len(),
                        libc::MSG_PEEK,
                    )
                };
                if n == 4 && &peek != b"GET " {
                    let _ = socket.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\n{}");
                    continue;
                }
                let index = ws_count;
                ws_count += 1;
                let mut ws = tungstenite::accept(socket).unwrap();
                let _ = ws.send(Message::Binary(b"hello".to_vec().into()));
                accepted_tx.send(index).unwrap();
                let closed_tx = closed_tx.clone();
                readers.push(std::thread::spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while Instant::now() < deadline {
                        match ws.read() {
                            Ok(Message::Close(_))
                            | Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                                let _ = closed_tx.send(index);
                                return true;
                            }
                            Ok(_) => {}
                            Err(WsError::Io(e))
                                if matches!(
                                    e.kind(),
                                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                                ) => {}
                            Err(_) => {
                                let _ = closed_tx.send(index);
                                return true;
                            }
                        }
                    }
                    false
                }));
            }
            readers
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });

        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut view = Project::new(
                    Endpoint::unix("/tmp/treadle-unused-poll-socket.sock"),
                    None,
                    None,
                    window,
                    cx,
                );
                view.endpoint = endpoint.clone();
                let mut task = super::super::test_support::task("t1", "app");
                task.has_terminal = true;
                task.status = "working".into();
                task.shells.push(crate::daemon::ShellInfo {
                    id: "t1.1".into(),
                    task: "t1".into(),
                    title: "Shell".into(),
                    cwd: "/repo".into(),
                    running: true,
                    ..Default::default()
                });
                let state = super::super::test_support::state(vec![], vec![task]);
                view.state = Some(state);
                view.selected = "t1".into();
                view.refresh(window, cx);
                // Connection 0: agent t1
                accepted_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                // Select shell t1.1 -> Connection 1
                view.select_tab("t1.1", window, cx);
                accepted_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                // Switch back to t1 and force reconnect replacement -> Connection 2
                view.select_tab("t1", window, cx);
                view.terminals["t1"].stream_health.delivered();
                view.terminals["t1"].stream_health.closed();
                let health = daemon::StatePollHealth::default();
                view.sync_connection(&health, false, window, cx);
                accepted_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                // Connection 0 (replaced t1) must close promptly
                let first_closed = closed_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("replaced terminal session leaked its old websocket");
                assert_eq!(first_closed, 0);

                // Now remove task t1 (and its shell t1.1) from daemon state
                view.state = Some(super::super::test_support::state(vec![], vec![]));
                view.refresh(window, cx);
                assert!(
                    !view.terminals.contains_key("t1"),
                    "deleted task stayed in Project::terminals"
                );
                assert!(
                    !view.terminals.contains_key("t1.1"),
                    "deleted shell stayed in Project::terminals"
                );
                view
            });
            Root::new(project, window, cx)
        });
        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
        let closed = server.join().unwrap();
        assert_eq!(
            closed,
            vec![true, true, true],
            "all replaced/evicted websockets must close"
        );
    }
}
